//! Tether relay API. Wire contract: `docs/api.md`. Flat files under the data dir, no database.
//!
//! Layout: `policy.json`, `policy-history/<serial>.json`, `server-keys.json` (signed server key
//! list, docs/key-rotation.md), `access.json` (signed access list, trust `access.rs`), `key-resets.json` (signed host key resets, read by hbbs), `devices.json`, `nonces.json`,
//! `diag/tickets.json` + `diag/<ticket>.zip`, `custom/<id>.json` (custom TetherQS apps),
//! `invites.json` (invitation links, `invites.rs`),
//! `audit/<YYYY-MM-DD>.jsonl` (session audit log, `audit.rs`), `team/roster.json` + `team/tags.json`
//! (technician access, `team.rs`), `team-audit/<YYYY-MM-DD>.jsonl` + `team-audit/head` (what support
//! staff read and changed, `teamaudit.rs`), `download/…` (served by Caddy; `download/<channel>/releases.json`,
//! the signed release index, by this server with `ETag: "<serial>"`), `release-generation` (the
//! release generation G, bumped on every index or manifest change, read by hbbs for its push hint;
//! docs/update-design.md), `tmp/`.

mod audit;
mod invites;
mod maczip;
mod metrics;
mod oidc;
mod prune;
mod proposals;
mod status;
mod team;
mod teamaudit;

use std::collections::{BTreeMap, HashMap};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::mem::ManuallyDrop;
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::unix::io::FromRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tether_trust::policy::{resolve, Bundle, PROFILE_CUSTOMER};
use tether_trust::version::{below_minimum, compare};
use tether_trust::{access, custom, envelope, hostkey::HostKeyReset, release, reqauth, serverkeys::KeyList, VerifyingKey};
use tiny_http::{Header, Request, Response, Server};

const DAY: u64 = 86_400;
/// Test-only settings (`TETHER_TEST_*`) are compiled in: debug builds and the `test-hooks` feature
/// (`scripts/test-relay.sh`), never a production build (`cargo build --release`).
pub(crate) const TEST_HOOKS: bool = cfg!(any(debug_assertions, feature = "test-hooks"));
/// Devices kept (oldest seen dropped first). 10 000 users plus reinstalls within DEVICE_TTL need
/// headroom; 50 000 is ~7 MB of devices.json and ~30 MB of memory, 40 MB at the peak while
/// loading (measured, docs/scaling.md; MemoryMax=64M).
const MAX_DEVICES: usize = 50_000;
const DEVICE_TTL: u64 = 180 * DAY;
const HB_UUID_INTERVAL: u64 = 60;
/// A device not heard of for this long may come back with another heartbeat key, or without one
/// (a restored disk with a new machine uuid, an older app).
const HB_KEY_KEEP: u64 = 7 * DAY;
/// Log lines about heartbeats that were ignored for that reason.
const HB_IGNORED_LOG_PER_MIN: u32 = 10;
const HB_IP_PER_MIN: u32 = 30;
const HISTORY_KEEP: usize = 50;
const TICKET_OPEN: u64 = DAY;
const DIAG_KEEP: u64 = 7 * DAY;
/// Closed (archived) tickets, with their upload, are kept this long after closing.
const DIAG_ARCHIVE_KEEP: u64 = 90 * DAY;
const MIN_FREE: u64 = 2 << 30;
/// 404 body for a ticket this relay has but that takes no upload (docs/api.md).
const TICKET_NOT_OPEN: &str = "ticket not open";
const TICKET_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

const LIMIT_SMALL: u64 = 4096;
const LIMIT_HEARTBEAT: u64 = 2048;
const LIMIT_POLICY: u64 = 256 << 10;
const LIMIT_SERVER_KEYS: u64 = 16 << 10;
const LIMIT_ACCESS: u64 = access::MAX_DOC as u64;
const LIMIT_PAGE: u64 = 512 << 10;
const LIMIT_DIAG: u64 = 2 << 20;
const LIMIT_RELEASE: u64 = 200 << 20;
const LIMIT_CUSTOM: u64 = 300 << 10;
const CUSTOM_MAX_DAYS: u64 = 366;
const Q_IP_PER_MIN: u32 = 30;
/// A prepared `/q/` copy goes when its app was not downloaded for this long (about 35-70 MB each;
/// the next download prepares it again).
const QCACHE_IDLE: u64 = 7 * DAY;
/// Never removed when newer than this.
const QCACHE_FRESH: Duration = Duration::from_secs(3600);

/// Requests served at once; more get 503. Each holds at most one in-memory body (LIMIT_PAGE).
const MAX_WORKERS: usize = 32;
/// Longest wait for one read or write on a client connection, the next request on a kept-alive
/// one included (the patched tiny_http starts every connection with the same timeouts).
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// Large uploads read at once, per kind (release, diagnostics); more get 503 with Retry-After, so
/// slow uploads never hold more than 2 * MAX_UPLOADS + 1 of the MAX_WORKERS (heartbeats keep the
/// rest). A release upload gets its slot once its signature is verified over the body's hash,
/// which it names in `reqauth::BODY_HEADER`.
const MAX_UPLOADS: usize = 4;
/// Uploads whose signature can only be checked after the body (Tether Manage up to 0.7.1 does not
/// name the hash): made-up ones block each other, not the uploads above.
const MAX_UNPROVEN_UPLOADS: usize = 1;
/// A body read that averages under MIN_RATE bytes/s once MIN_RATE_AFTER has passed is aborted.
const MIN_RATE: u64 = 16 << 10;
const MIN_RATE_AFTER: Duration = Duration::from_secs(30);

static STOP: AtomicBool = AtomicBool::new(false);
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
static RELEASE_UPLOADS: AtomicUsize = AtomicUsize::new(0);
static UNPROVEN_UPLOADS: AtomicUsize = AtomicUsize::new(0);
static DIAG_UPLOADS: AtomicUsize = AtomicUsize::new(0);

type Resp = Response<Box<dyn Read + Send>>;
type Later = Box<dyn FnOnce(&Mutex<App>) -> Result<Resp, Resp> + Send>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Heartbeat {
    uuid: String,
    id: String,
    profile: String,
    version: String,
    os: String,
    serial: u64,
    /// Serial of the server key list the device applied (absent: none).
    #[serde(default)]
    server_keys_serial: u64,
    /// Release index serial the device accepted (0: none). Sent only to relays that answered a
    /// heartbeat with `{"releases": G}` (older relays reject unknown fields).
    #[serde(default)]
    release_serial: u64,
    /// One of [`UPDATE_STATES`].
    #[serde(default)]
    update_state: String,
    /// The version being downloaded / staged / waited for.
    #[serde(default)]
    update_version: String,
    /// Only in the heartbeat of the process that lets sessions in: the access list it applies.
    #[serde(default)]
    access: Option<HostAccess>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostAccess {
    /// 0: no usable list.
    serial: u64,
    mode: access::Mode,
}

/// `update_state` values (docs/api.md "Heartbeat").
const UPDATE_STATES: [&str; 9] = ["", "idle", "waiting-rollout", "downloading", "staged", "waiting-idle", "failed", "stale", "halted"];

#[derive(Serialize, Deserialize, Clone)]
struct Device {
    uuid: String,
    id: String,
    profile: String,
    version: String,
    os: String,
    serial: u64,
    #[serde(default)]
    server_keys_serial: u64,
    #[serde(default)]
    release_serial: u64,
    #[serde(default)]
    update_state: String,
    #[serde(default)]
    update_version: String,
    ip: String,
    /// The window's last heartbeat. 0: only its hosting process reported so far.
    last_seen: u64,
    /// The key of its signed heartbeats (`reqauth::heartbeat_key`), empty while none was signed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    key: String,
    /// The newest time in a heartbeat signed with `key`, by the device's clock.
    #[serde(default)]
    signed_at: u64,
    /// The hosting process's last report, checked against the same `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    access: Option<AccessReport>,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
struct AccessReport {
    serial: u64,
    mode: access::Mode,
    last_seen: u64,
    /// As `Device::signed_at`, for the reports alone: both processes may sign in the same second.
    #[serde(default)]
    signed_at: u64,
}

impl Device {
    fn reported(&self) -> u64 {
        self.access.map_or(0, |a| a.last_seen)
    }

    /// The newest heartbeat of either process.
    fn heard(&self) -> u64 {
        self.last_seen.max(self.reported())
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Ticket {
    ticket: String,
    note: String,
    created: u64,
    uploaded: Option<u64>,
    size: Option<u64>,
    /// Closed by an admin: archived, no more uploads (docs/api.md "Diagnostics tickets").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed: Option<u64>,
}

impl Ticket {
    /// open → uploaded → closed; open → expired (24 h without an upload) → closed or removed.
    fn state(&self, t: u64) -> &'static str {
        match (self.closed, self.uploaded) {
            (Some(_), _) => "closed",
            (None, Some(_)) => "uploaded",
            (None, None) if t < self.created + TICKET_OPEN => "open",
            _ => "expired",
        }
    }

    /// Removed (with its zip) after this time.
    fn keep_until(&self) -> u64 {
        match self.closed {
            Some(c) => c + DIAG_ARCHIVE_KEEP,
            None => self.uploaded.unwrap_or(self.created) + DIAG_KEEP,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TicketRequest {
    note: String,
    /// Open this ticket ID instead of a random one: Tether Manage opens the ticket it got from
    /// the first relay on the others too, so the upload works on whichever relay the client uses.
    #[serde(default)]
    ticket: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomRequest {
    profile: serde_json::Value,
    token: String,
    expires: u64,
    channel: String,
}

/// A custom app as kept in memory (and listed): everything but its profile, which is up to
/// LIMIT_CUSTOM and read from `custom/<id>.json` when a download or the macOS app needs it.
#[derive(Serialize, Deserialize, Clone)]
struct CustomMeta {
    id: String,
    name: String,
    token: String,
    expires: u64,
    channel: String,
    created: u64,
    downloads: u64,
    last_download: Option<u64>,
}

/// `custom/<id>.json`. The signed profile is kept as sent; TetherQS verifies it itself.
#[derive(Serialize, Deserialize)]
struct CustomApp {
    #[serde(flatten)]
    meta: CustomMeta,
    profile: serde_json::Value,
}

fn read_custom(data: &Path, id: &str) -> io::Result<CustomApp> {
    serde_json::from_slice(&fs::read(data.join("custom").join(format!("{id}.json")))?).map_err(io::Error::other)
}

/// Just the header fields of a stored bundle (history listing, startup).
#[derive(Deserialize)]
struct BundleMeta {
    serial: u64,
    issued_at: u64,
}

/// A request body, read before the state lock is taken: a slow client holds only its own worker.
enum Body {
    Mem(Vec<u8>),
    /// The large uploads (release, diagnostics), streamed to a temp file that is removed on drop
    /// unless the handler renamed it into place. `nonce`: of the admin signature already
    /// verified over the file (release uploads), still to be checked for replay. `session`: the
    /// sign-in session whose key verified it, taken before the body (a session that ends
    /// meanwhile is still refused, never taken for the admin key at that index).
    File { path: PathBuf, len: u64, nonce: Option<(String, usize)>, session: Option<(VerifyingKey, team::ManageCaller)> },
    /// A software list (`PUT /api/status/sbom`); the handler takes the buffer out (no copy under
    /// the state lock).
    Sbom(Vec<u8>),
}

impl Body {
    fn bytes(&self, limit: u64) -> Result<&[u8], Resp> {
        match self {
            Body::Mem(b) | Body::Sbom(b) if b.len() as u64 <= limit => Ok(b),
            _ => Err(too_large()),
        }
    }

    fn file(&self) -> Result<(&Path, u64), Resp> {
        match self {
            Body::File { path, len, .. } => Ok((path, *len)),
            Body::Mem(_) | Body::Sbom(..) => Err(internal("upload not streamed to a file")),
        }
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        if let Body::File { path, .. } = self {
            let _ = fs::remove_file(path);
        }
    }
}

/// Fails a body read once its whole-body deadline has passed (a minute plus 64 KiB/s of the
/// limit; 200 MiB: about 55 min) or, after MIN_RATE_AFTER, while it averages under MIN_RATE: a
/// trickle would otherwise hold its worker until the deadline. IO_TIMEOUT bounds each read.
struct Deadline<R> {
    r: R,
    start: Instant,
    end: Instant,
    n: u64,
}

impl<R: Read> Deadline<R> {
    fn new(r: R, limit: u64) -> Self {
        let start = Instant::now();
        Deadline { r, start, end: start + Duration::from_secs(60 + limit / (64 << 10)), n: 0 }
    }
}

impl<R: Read> Read for Deadline<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let took = self.start.elapsed();
        if Instant::now() > self.end || (took > MIN_RATE_AFTER && self.n < MIN_RATE * took.as_secs()) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = self.r.read(buf)?;
        self.n += n as u64;
        Ok(n)
    }
}

/// One of the `max` slots of a pool (uploads, hbbs lookups, list reads), released on drop.
pub(crate) struct UploadSlot(&'static AtomicUsize);

impl UploadSlot {
    pub(crate) fn take(pool: &'static AtomicUsize, max: usize) -> Option<Self> {
        if pool.fetch_add(1, Ordering::SeqCst) < max {
            return Some(UploadSlot(pool));
        }
        pool.fetch_sub(1, Ordering::SeqCst);
        None
    }
}

impl Drop for UploadSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A request being served; given back also when its handler panics.
struct WorkerSlot(Arc<AtomicUsize>);

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        metrics::ACTIVE.fetch_sub(1, Ordering::Relaxed);
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// tiny_http does not expose a request's socket: find it by its peer address among our fds.
fn with_socket(peer: SocketAddr, f: impl Fn(&TcpStream)) {
    let Ok(fds) = fs::read_dir("/proc/self/fd") else { return };
    for fd in fds.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok()) {
        // Borrowed, never closed here; getpeername fails on anything that is not a TCP connection.
        let s = ManuallyDrop::new(unsafe { TcpStream::from_raw_fd(fd) });
        if s.peer_addr().is_ok_and(|a| a == peer) {
            f(&s);
        }
    }
}

/// Sets the read and write timeouts of a request's socket.
fn set_io_timeouts(peer: SocketAddr, t: Duration) {
    with_socket(peer, |s| {
        let _ = s.set_read_timeout(Some(t));
        let _ = s.set_write_timeout(Some(t));
    });
}

struct App {
    data: PathBuf,
    keys: Vec<VerifyingKey>,
    started: u64,
    devices: HashMap<String, Device>,
    devices_dirty: bool,
    ip_hits: HashMap<String, (u64, u32)>,
    q_hits: HashMap<String, (u64, u32)>,
    audit_ip_hits: HashMap<String, (u64, u32)>,
    audit_dev_hits: HashMap<String, (u64, u32)>,
    audit: audit::Log,
    custom: Vec<CustomMeta>,
    /// Set by a handler (`App::defer`) whose file work runs after the state lock is released.
    later: Option<Later>,
    nonces: HashMap<String, u64>,
    /// Per source address (`rate_ip`) of member, sign-in and Manage-session requests: when each of
    /// its nonces leaves the replay window, oldest first ([`NONCES_PER_IP`]).
    nonce_ips: HashMap<String, std::collections::VecDeque<u64>>,
    /// Nonces used since they were last written: `serve` appends them to `nonces.log` after the
    /// state lock is released and before the answer goes out ([`persist_nonces`]).
    nonces_new: Vec<(String, u64)>,
    /// Lines in `nonces.log`: beyond [`NONCE_LOG_MAX`] the map is written to `nonces.json` instead.
    nonces_logged: usize,
    /// Nonces recorded since start: `serve` compares it around `route`, so only a request that
    /// recorded one waits for `nonces.json` (an unsigned request never does).
    nonces_used: u64,
    tickets: Vec<Ticket>,
    policy_serial: Option<u64>,
    server_keys_serial: Option<u64>,
    access_serial: Option<u64>,
    /// `key-resets.json`: one per device ID, read by hbbs too (group tether-api).
    key_resets: Vec<(HostKeyReset, envelope::Signed)>,
    team: team::Team,
    invites: invites::Invites,
    /// The team audit log, and this request's record (submitted by `serve` with the answer's status).
    team_audit: teamaudit::Log,
    audit_pending: Option<teamaudit::Rec>,
    status: status::Status,
    /// Release generation G (`release-generation`).
    release_gen: u64,
    /// Per channel: serial and expiry of the stored `releases.json`.
    indexes: HashMap<String, (u64, u64)>,
    /// The same for `releases-v2.json` (release::INDEX_V2_FILE: with xz copies, for new builds).
    indexes_v2: HashMap<String, (u64, u64)>,
    /// The same for `monitor.json` (release::MONITOR_INDEX_FILE: the device-status agent's index).
    monitor_indexes: HashMap<String, (u64, u64)>,
    /// Devices that reported a newly staged update, by (profile, version), since start.
    downloads: std::collections::BTreeMap<(String, String), u64>,
}

/// `/download/<channel>/releases.json` (or `releases-v2.json`, `monitor.json`) → (channel, file name).
fn release_index_channel(p: &str) -> Option<(&str, &str)> {
    let (ch, rest) = p.strip_prefix("/download/")?.split_once('/')?;
    (is_index_file(rest) && valid_channel(ch)).then_some((ch, rest))
}

fn is_index_file(name: &str) -> bool {
    release::index_apps(name).is_some()
}

/// Distinct (profile, version) series in the download counter; heartbeats are unauthenticated.
const MAX_DOWNLOAD_SERIES: usize = 64;

/// Serial and expiry of a stored release index (verified against the key it names: it was
/// checked against the trusted keys on upload).
fn index_meta(raw: &[u8], name: &str) -> Option<(u64, u64)> {
    let doc: envelope::Signed = serde_json::from_slice(raw).ok()?;
    let key = tether_trust::key_from_b64(&doc.key).ok()?;
    let i = release::Index::from_json_for(&envelope::open(&doc, &[key]).ok()?, release::index_apps(name)?).ok()?;
    Some((i.serial, i.expires))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn hdr(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("valid header")
}

fn text(code: u16, msg: &str) -> Resp {
    Response::from_string(msg)
        .with_status_code(code)
        .with_header(hdr("Content-Type", "text/plain; charset=utf-8"))
        .boxed()
}

fn empty(code: u16) -> Resp {
    Response::empty(code).boxed()
}

fn json<T: Serialize>(v: &T) -> Resp {
    Response::from_data(serde_json::to_vec(v).unwrap_or_default())
        .with_header(hdr("Content-Type", "application/json"))
        .boxed()
}

fn not_found() -> Resp {
    text(404, "not found")
}

fn admin_disabled() -> Resp {
    text(503, "admin API disabled: ADMIN_PUB_KEY not set")
}

fn too_large() -> Resp {
    text(413, "body too large")
}

fn internal(e: impl std::fmt::Display) -> Resp {
    eprintln!("error: {e}");
    text(500, "internal error")
}

fn header(rq: &Request, name: &str) -> Option<String> {
    rq.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_owned())
}

/// Caddy sets X-Forwarded-For; trust it only from the local proxy.
fn client_ip(rq: &Request) -> String {
    let peer = rq.remote_addr().map(|a| a.ip());
    if peer.is_some_and(|ip| ip.is_loopback()) {
        if let Some(xff) = header(rq, "X-Forwarded-For") {
            let first = xff.split(',').next().unwrap_or("").trim();
            if !first.is_empty() && first.len() <= 64 {
                return first.to_owned();
            }
        }
    }
    peer.map(|ip| ip.to_string()).unwrap_or_default()
}

/// The client as the per-IP rate limits count it: an IPv6 client has a whole /64 to send from.
pub(crate) fn rate_ip(rq: &Request) -> String {
    let ip = client_ip(rq);
    match ip.parse::<std::net::Ipv6Addr>() {
        Ok(a) => match a.to_ipv4_mapped() {
            // `::ffff:1.2.3.4` from a proxy is that IPv4 client, not part of one shared /64.
            Some(v4) => v4.to_string(),
            None => std::net::Ipv6Addr::from(u128::from(a) & (!0 << 64)).to_string(),
        },
        Err(_) => ip,
    }
}

/// True if the request announces a body its route does not take (only POST and PUT routes take
/// one), or an upgrade (tiny_http then hands out the rest of the connection as the body).
fn unwanted_body(rq: &Request) -> bool {
    header(rq, "Connection").is_some_and(|v| v.to_ascii_lowercase().contains("upgrade"))
        || (!matches!(rq.method().as_str(), "POST" | "PUT") && (rq.body_length().is_some_and(|n| n > 0) || header(rq, "Transfer-Encoding").is_some()))
}

fn read_body(rq: &mut Request, limit: u64) -> Result<Vec<u8>, Resp> {
    if rq.body_length().is_some_and(|n| n as u64 > limit) {
        return Err(too_large());
    }
    let mut buf = Vec::new();
    Deadline::new(rq.as_reader(), limit)
        .take(limit + 1)
        .read_to_end(&mut buf)
        .map_err(|e| {
            metrics::body_error(&e);
            text(400, "could not read body")
        })?;
    if buf.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(buf)
}

fn tmp_path(data: &Path) -> PathBuf {
    data.join("tmp").join(format!("{}-{}", std::process::id(), TMP_SEQ.fetch_add(1, Ordering::SeqCst) + 1))
}

fn check_space(data: &Path, incoming: u64) -> Result<(), Resp> {
    if disk_free(data).saturating_sub(incoming) < MIN_FREE {
        return Err(text(507, "insufficient storage"));
    }
    Ok(())
}

/// Streams the body to a new temp file (mode `mode`), enforcing `limit`.
fn body_to_file(rq: &mut Request, data: &Path, limit: u64, mode: u32) -> Result<Body, Resp> {
    if rq.body_length().is_some_and(|n| n as u64 > limit) {
        return Err(too_large());
    }
    check_space(data, rq.body_length().map_or(limit, |n| n as u64))?;
    let expect = rq.body_length().map(|n| n as u64);
    let tmp = tmp_path(data);
    let r = (|| -> io::Result<u64> {
        let mut f = OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
        let n = io::copy(&mut Deadline::new(rq.as_reader(), limit).take(limit + 1), &mut f)?;
        f.sync_all()?;
        Ok(n)
    })();
    let body = Body::File { path: tmp, len: *r.as_ref().unwrap_or(&0), nonce: None, session: None };
    match r {
        // A client gone before its Content-Length arrived: not an upload (a diagnostics ticket
        // would be used up by a truncated zip).
        Ok(n) if expect.is_some_and(|e| e != n) => Err(text(400, "request body incomplete")),
        Ok(n) if n <= limit => Ok(body),
        Ok(_) => Err(too_large()),
        Err(e) => {
            metrics::body_error(&e);
            match e.kind() {
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Err(text(408, "request body too slow")),
                _ => Err(internal(format!("upload failed: {e}"))),
            }
        }
    }
}

/// What this relay accepts as request signature (api.env): v2 signatures name the relay they are
/// for, which must be one of `RELAY_HOST` (this relay's public host names, comma-separated; not
/// set: no v2); v1 signatures (older apps, not bound to a relay) until `TETHER_SIG_V1=off`.
pub(crate) fn sig_relay() -> reqauth::Relay<'static> {
    static CONF: std::sync::OnceLock<(Vec<String>, bool)> = std::sync::OnceLock::new();
    let (hosts, v1) = CONF.get_or_init(|| {
        let hosts = std::env::var("RELAY_HOST").unwrap_or_default().split(',').map(reqauth::host_of).filter(|h| !h.is_empty()).collect();
        (hosts, std::env::var("TETHER_SIG_V1").map_or(true, |v| v.trim() != "off"))
    });
    reqauth::Relay { hosts, v1: *v1 }
}

/// The admin signature of a request under any of `keys`. Needs no state, so a large body is
/// checked before the state lock; the returned nonce still goes through `App::use_nonce`.
/// The nonce and the index of the key that signed.
fn verify_sig(keys: &[VerifyingKey], rq: &Request, method: &str, url: &str, digest: &str, t: u64) -> Result<(String, usize), Resp> {
    let sig = header(rq, reqauth::HEADER).ok_or_else(|| text(401, "missing signature"))?;
    let mut err = String::new();
    for (i, key) in keys.iter().enumerate() {
        let mut nonce = String::new();
        match reqauth::verify_request_for(&sig, key, sig_relay(), method, url, digest, t, |n| {
            nonce = n.to_owned();
            true
        }) {
            Ok(()) => return Ok((nonce, i)),
            // A mismatch under one key says nothing; keep the more specific reason.
            Err(e) if err.is_empty() || e != "signature does not match" => err = e,
            Err(_) => {}
        }
    }
    Err(text(401, &err))
}

/// Reads the body a route takes, before any state is locked: the large uploads to a temp file,
/// everything else into memory up to the largest in-memory limit (LIMIT_PAGE); each handler
/// still applies its own limit. An upload is first checked as far as it can be without its body
/// and needs one of its kind's slots; a release upload's signature is verified here, before the
/// body when it names the hash.
fn read_request_body(app: &Mutex<App>, rq: &mut Request, data: &Path) -> Result<Body, Resp> {
    let url = rq.url().to_owned();
    let path = url.split('?').next().unwrap_or("");
    let (limit, mode, keys, pool) = match (rq.method().as_str(), path) {
        ("PUT", p) if p.starts_with("/api/admin/release/") => (LIMIT_RELEASE, 0o640, Some(lock(app).release_precheck(rq, p)?), &RELEASE_UPLOADS),
        ("POST", p) if p.starts_with("/api/diag/") => {
            lock(app).open_ticket(&p["/api/diag/".len()..], now())?;
            (LIMIT_DIAG, 0o600, None, &DIAG_UPLOADS)
        }
        // Status: off and size answered before the body is read.
        ("POST" | "DELETE", "/api/status") | ("POST", "/api/status/enroll") | ("PUT" | "DELETE", "/api/status/sbom") if status::conf().off => return Err(status::off()),
        // A device's own DELETE is honoured also with STATUS_SBOM off: a list stored before must not come back.
        ("PUT", "/api/status/sbom") if !status::conf().sbom => return Err(not_found()),
        // The software list: size from Content-Length (required), the cheap checks and the global
        // budget, then the body; only the declared bytes are read, and all of them.
        ("PUT", "/api/status/sbom") => {
            let Some(n) = rq.body_length() else { return Err(text(411, "length required")) };
            if n as u64 > status::conf().sbom_max {
                return Err(too_large());
            }
            lock(app).sbom_precheck(rq)?;
            // A body that does not arrive costs its sender a failure, not the budget.
            return match read_body(rq, n as u64) {
                Ok(b) if b.len() == n => Ok(Body::Sbom(b)),
                r => {
                    lock(app).sbom_unread(rq);
                    Err(r.err().unwrap_or_else(|| text(400, "request body incomplete")))
                }
            };
        }
        ("POST", "/api/status") => return read_body(rq, status::LIMIT_STATUS).map(Body::Mem),
        ("POST", "/api/status/enroll") => return read_body(rq, tether_trust::status::ENROLL_MAX as u64).map(Body::Mem),
        _ => return read_body(rq, LIMIT_PAGE).map(Body::Mem),
    };
    // The timestamp was current when the upload began (precheck); a slow upload may outlast the skew.
    let t = now();
    let named = header(rq, reqauth::BODY_HEADER).filter(|_| keys.is_some());
    let proven = match (&keys, &named) {
        (Some((keys, _)), Some(digest)) => {
            let v = verify_sig(keys, rq, "PUT", &url, digest, t)?;
            if lock(app).nonces.contains_key(&v.0) {
                return Err(text(401, "replayed request"));
            }
            Some(v)
        }
        _ => None,
    };
    let (pool, max) = if keys.is_some() && proven.is_none() { (&UNPROVEN_UPLOADS, MAX_UNPROVEN_UPLOADS) } else { (pool, MAX_UPLOADS) };
    let _slot = UploadSlot::take(pool, max).ok_or_else(|| text(503, "too many uploads at once, retry later").with_header(hdr("Retry-After", "30")))?;
    let mut body = body_to_file(rq, data, limit, mode)?;
    if let (Some((keys, by)), Body::File { path, nonce, session, .. }) = (keys, &mut body) {
        let digest = with_mapped(path, reqauth::body_digest).map_err(internal)?;
        *nonce = Some(match proven {
            Some(v) if named.as_deref() == Some(&digest) => v,
            Some(_) => return Err(text(401, "signature does not match")),
            None => verify_sig(&keys, rq, "PUT", &url, &digest, t)?,
        });
        *session = by;
    }
    Ok(body)
}

/// `STATUS_TRACE_LOCK=1` (a diagnosis setting, off by default): every state-lock hold over 20 ms
/// is logged with what held it (`lock held <ms> ms: <what>`).
pub(crate) fn traced(what: impl FnOnce() -> String, held: Duration) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var("STATUS_TRACE_LOCK").as_deref() == Ok("1")) && held > Duration::from_millis(20) {
        eprintln!("lock held {} ms: {}", held.as_millis(), what());
    }
}

/// Serialises the writers of `nonces.json` and `nonces.log`: what is written is taken inside it,
/// so lines are appended in order and an older snapshot never replaces a newer file.
static NONCE_FILE: Mutex<()> = Mutex::new(());

/// Nonces remembered at most (every signed request's for the replay window, 601 s; an upload's
/// longer): a map full of live nonces refuses new signed requests `503` rather than grow.
const NONCES_MAX: usize = 100_000;
/// Lines appended to `nonces.log` before the whole map is written to `nonces.json` again.
const NONCE_LOG_MAX: usize = 10_000;
/// A `nonces.json` larger than this is not read (this relay writes at most `NONCES_MAX` entries).
const NONCE_FILE_MAX: u64 = 16 << 20;
/// Live nonces of member, sign-in and Manage-session requests from one source address (`rate_ip`):
/// beyond it that address is refused `429`, so many keys from one address cannot fill the map. One
/// key holds at most about `KEY_PER_MIN` (120) x the replay window (601 s), about 1 200.
const NONCES_PER_IP: usize = 10_000;

/// `n`, or in test builds `TETHER_TEST_<name>` (`NONCES_MAX`, `NONCE_LOG_MAX`, `DEVICE_NONCES_MAX`, `TEAM_READS_PER_HOUR`).
fn test_or(name: &str, n: usize) -> usize {
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    if let Some(n) = std::env::var(format!("TETHER_TEST_{name}")).ok().and_then(|v| v.parse().ok()) {
        return n;
    }
    let _ = name;
    n
}

fn nonces_max() -> usize {
    test_or("NONCES_MAX", NONCES_MAX)
}

fn nonces_per_ip() -> usize {
    test_or("NONCES_PER_IP", NONCES_PER_IP)
}

/// Writes the nonces used since the last write without the state lock: appended to `nonces.log`
/// (synced), or, once the log has `NONCE_LOG_MAX` lines, the whole map to `nonces.json` (synced,
/// renamed) and the log removed. The lock is held only to take the new nonces (the map is copied
/// only for the full write). Persisted so a restart does not reopen the replay window; called
/// before the answer, so a nonce is durable when its request is answered. A failed write (disk
/// full) is only logged: the nonce still blocks replays in memory, and deletes that free space
/// must work.
fn persist_nonces(app: &Mutex<App>) {
    let _file = NONCE_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let (new, snap, data, logged) = {
        let mut a = lock(app);
        if a.nonces_new.is_empty() {
            return; // a request that came later wrote it already, with this nonce in it
        }
        let new = std::mem::take(&mut a.nonces_new);
        a.nonces_logged += new.len();
        // Only the copy is made under the lock (NONCES_MAX entries of 32 characters, measured: about
        // 9 MB more and 8 ms in a release build); it is serialised and written outside.
        let snap = (a.nonces_logged > test_or("NONCE_LOG_MAX", NONCE_LOG_MAX)).then(|| a.nonces.clone());
        let logged = std::mem::take(&mut a.nonces_logged);
        if snap.is_none() {
            a.nonces_logged = logged;
        }
        (new, snap, a.data.clone(), logged)
    };
    let append = || {
        let f = OpenOptions::new().append(true).create(true).mode(0o600).open(data.join("nonces.log"))?;
        let mut w = BufWriter::new(&f);
        for n in &new {
            serde_json::to_writer(&mut w, n).map_err(io::Error::other)?;
            w.write_all(b"\n")?;
        }
        w.flush()?;
        drop(w);
        f.sync_data()
    };
    let r = match snap {
        Some(snap) => {
            let tmp = tmp_path(&data);
            let r = (|| {
                let f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
                let mut w = BufWriter::new(&f);
                serde_json::to_writer(&mut w, &snap).map_err(io::Error::other)?;
                w.flush()?;
                drop(w);
                f.sync_all()?;
                fs::rename(&tmp, data.join("nonces.json"))?;
                // A crash before this leaves lines that are in nonces.json too: read twice, harmless.
                match fs::remove_file(data.join("nonces.log")) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                    _ => Ok(()),
                }
            })();
            match r {
                Ok(()) => Ok(()),
                // The log stays in force: these nonces go to it too, and its line count is kept,
                // so the next request tries again.
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    eprintln!("error: nonces.json: {e}");
                    lock(app).nonces_logged += logged;
                    append()
                }
            }
        }
        None => append(),
    };
    if let Err(e) = r {
        eprintln!("error: nonces.json/nonces.log: {e}");
    }
}

/// `nonces.json` and the lines appended to `nonces.log` since (all of them: the map bounds what a
/// request adds, and a log that could not be compacted keeps growing; a torn last line is skipped
/// and ended, so the next line is not glued to it), the expired left out; and the number of lines.
fn load_nonces(data: &Path) -> (HashMap<String, u64>, usize) {
    let p = data.join("nonces.json");
    let mut m: HashMap<String, u64> = if fs::metadata(&p).is_ok_and(|m| m.len() > NONCE_FILE_MAX) {
        eprintln!("error: nonces.json is too large; not read");
        HashMap::new()
    } else {
        load_json(&p)
    };
    let mut lines = 0;
    let log = data.join("nonces.log");
    if let Ok(f) = File::open(&log) {
        let (mut r, mut l, mut ended) = (BufReader::new(f), Vec::new(), true);
        while io::BufRead::read_until(&mut r, b'\n', &mut l).is_ok_and(|n| n > 0) {
            lines += 1;
            ended = l.ends_with(b"\n");
            if let Ok((n, t)) = serde_json::from_slice::<(String, u64)>(&l) {
                m.insert(n, t);
            }
            l.clear();
        }
        // A last line without its newline (a crash while appending) is ended before anything is
        // appended, or the next line would be glued to it.
        if !ended {
            if let Err(e) = OpenOptions::new().append(true).open(&log).and_then(|mut f| f.write_all(b"\n").and_then(|_| f.sync_data())) {
                eprintln!("error: nonces.log: {e}");
            }
        }
    }
    let t = now();
    m.retain(|_, seen| t < *seen + reqauth::NONCE_TTL_SECS);
    (m, lines)
}

/// Tests only (`TETHER_TEST_ADMIN_READ_PAUSE`, ms): a list read holds its slot this long.
pub(crate) fn test_pause() {
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    if let Some(ms) = std::env::var("TETHER_TEST_ADMIN_READ_PAUSE").ok().and_then(|v| v.parse().ok()) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

fn lock(app: &Mutex<App>) -> MutexGuard<'_, App> {
    app.lock().unwrap_or_else(|e| e.into_inner()) // a panicked request leaves the state usable
}

/// For a response sent without reading (all of) the body: tiny_http would read the rest after
/// the response, holding its caller for as long as a slow client keeps sending.
fn refuse(peer: Option<SocketAddr>, resp: Resp) -> Resp {
    if let Some(p) = peer {
        with_socket(p, |s| {
            let _ = s.shutdown(Shutdown::Read);
        });
    }
    resp.with_header(hdr("Connection", "close"))
}

/// One request on its own worker thread. Only routing holds the state lock; the body is read
/// before it, file work a handler deferred (`App::defer`) and the response written after it,
/// each read and write bounded by IO_TIMEOUT.
fn serve(app: &Mutex<App>, data: &Path, mut rq: Request) {
    let (start, endpoint) = (Instant::now(), metrics::endpoint(rq.method().as_str(), rq.url()));
    let peer = rq.remote_addr().copied();
    if let Some(p) = peer {
        set_io_timeouts(p, IO_TIMEOUT);
    }
    let resp = if unwanted_body(&rq) {
        Err(text(400, "unexpected request body"))
    } else if endpoint == metrics::METRICS {
        let page = match peer {
            Some(p) if p.ip().is_loopback() => lock(app).metrics_now(),
            _ => None,
        };
        Ok(match page {
            Some(now) => text(200, &metrics::render(&now, data)).with_header(hdr("Content-Type", "text/plain; version=0.0.4")),
            None => not_found(),
        })
    } else {
        read_request_body(app, &mut rq, data).map(|mut body| {
            // A member signature is checked before the lock (up to 2000 keys without `kid`).
            let verified = team::member_verify(app, &rq, &body);
            let (r, later, nonce, pending, sessions) = {
                let mut a = lock(app);
                let held = Instant::now();
                let used = a.nonces_used;
                a.team.verified = verified;
                let r = a.route(&mut rq, &mut body);
                a.team.verified = None;
                let pending = a.audit_pending.take().map(|rec| (a.team_audit.clone(), rec));
                let out = (r, a.later.take(), a.nonces_used != used, pending, std::mem::take(&mut a.team.sessions_dirty));
                traced(|| format!("{} {}", rq.method(), rq.url().split('?').next().unwrap_or("")), held.elapsed());
                out
            };
            if nonce {
                persist_nonces(app);
            }
            if sessions {
                team::persist_sessions(app);
            }
            let resp = match (r, later) {
                (Ok(_), Some(f)) => f(app),
                (r, _) => r,
            }
            .unwrap_or_else(|e| e);
            // Before the answer goes out: a later request sees it.
            if let Some((log, rec)) = pending {
                log.submit(rec.answered(resp.status_code().0));
            }
            resp
        })
    };
    // Err: refused before (all of) the body was read.
    let resp = resp.unwrap_or_else(|e| refuse(peer, e));
    let code = resp.status_code().0;
    // The timeouts stay: tiny_http reads the next request's head and a small body on its own
    // thread, and an idle kept-alive connection is closed after IO_TIMEOUT (the proxy reconnects).
    let _ = rq.respond(resp);
    if endpoint != metrics::METRICS {
        metrics::observe(endpoint, code, start.elapsed());
    }
}

fn disk_free(p: &Path) -> u64 {
    let Ok(c) = CString::new(p.as_os_str().as_bytes()) else { return 0 };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return 0;
    }
    s.f_bavail as u64 * s.f_frsize as u64
}

/// `verify_request` needs the body as one slice; mapping the temp file keeps a 200 MiB upload out
/// of anonymous memory (MemoryMax=64M; page cache is reclaimable). The file is private to us.
fn with_mapped<T>(path: &Path, f: impl FnOnce(&[u8]) -> T) -> io::Result<T> {
    let file = File::open(path)?;
    let len = file.metadata()?.len() as usize;
    if len == 0 {
        return Ok(f(&[]));
    }
    unsafe {
        let p = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, file.as_raw_fd(), 0);
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        libc::madvise(p, len, libc::MADV_SEQUENTIAL); // lets the kernel drop pages behind the hash
        let r = f(std::slice::from_raw_parts(p as *const u8, len));
        libc::munmap(p, len);
        Ok(r)
    }
}

fn mkdirs(p: &Path, mode: u32) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(mode).create(p)
}

fn random_bytes(buf: &mut [u8]) -> io::Result<()> {
    File::open("/dev/urandom")?.read_exact(buf)
}

fn valid_channel(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && s != "."
        && s != ".."
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `<channel>/<path>` → absolute path under `download/`, or 400.
fn release_path(data: &Path, rel: &str) -> Result<PathBuf, Resp> {
    let bad = || text(400, "invalid release path");
    let (channel, path) = rel.split_once('/').ok_or_else(bad)?;
    if !valid_channel(channel) || !path.split('/').all(valid_segment) {
        return Err(bad());
    }
    Ok(data.join("download").join(channel).join(path))
}

/// Count a request from `ip` in the current minute; false when over `limit`.
fn rate_ok(hits: &mut HashMap<String, (u64, u32)>, ip: String, t: u64, limit: u32) -> bool {
    let h = hits.entry(ip).or_insert((t, 0));
    if t >= h.0 + 60 {
        *h = (t, 0);
    }
    h.1 += 1;
    h.1 <= limit
}

fn valid_custom_id(s: &str) -> bool {
    (1..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `<Name>-Support` (+ `.exe`/`.zip`, and the macOS bundle name), name reduced to
/// `[A-Za-z0-9 _.-]` (safe inside the quoted header value; no `[` for `custom::mac_id_from_bundle`).
fn download_base(name: &str) -> String {
    let n: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '-')).collect();
    let n = n.trim_matches(|c| c == ' ' || c == '.');
    format!("{}-Support", if n.is_empty() { "TetherQS" } else { n })
}

/// A `/q/` download streamed by tether-api itself (no proxy in front that follows X-Accel-Redirect).
fn download(body: impl Read + Send + 'static, len: u64, ctype: &str, disposition: &str) -> Resp {
    Response::new(
        tiny_http::StatusCode(200),
        vec![
            hdr("Content-Type", ctype),
            hdr("Content-Disposition", disposition),
            hdr("Cache-Control", "no-store"),
            hdr("X-Content-Type-Options", "nosniff"),
        ],
        Box::new(body) as Box<dyn Read + Send>,
        Some(len as usize),
        None,
    )
    .with_chunked_threshold(usize::MAX) // tiny_http would switch to chunked above 32 KiB
}

/// Log-safe token prefix (full tokens are never logged).
fn token_hint(t: &str) -> &str {
    &t[..t.len().min(6)]
}

fn valid_heartbeat(hb: &Heartbeat) -> Result<(), String> {
    let graphic = |s: &str| s.bytes().all(|b| b.is_ascii_graphic());
    if !(8..=64).contains(&hb.uuid.len()) || !hb.uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("bad uuid".into());
    }
    if hb.id.len() > 32 || !graphic(&hb.id) {
        return Err("bad id".into());
    }
    if hb.profile != "technician" && hb.profile != "customer" {
        return Err("bad profile".into());
    }
    if hb.version.is_empty() || hb.version.len() > 32 || !graphic(&hb.version) {
        return Err("bad version".into());
    }
    if hb.os.len() > 128 || hb.os.chars().any(char::is_control) {
        return Err("bad os".into());
    }
    if !UPDATE_STATES.contains(&hb.update_state.as_str()) {
        return Err("bad update_state".into());
    }
    if !hb.update_version.is_empty() && !release::valid_version(&hb.update_version) {
        return Err("bad update_version".into());
    }
    Ok(())
}

/// The key a heartbeat is signed with (`reqauth::KEY_HEADER`) and the time in the signature, which
/// the caller judges. `None` if it is not signed for this relay by the key it names.
fn heartbeat_signer(rq: &Request, uuid: &str, body: &[u8]) -> Option<(String, u64)> {
    let (sig, key) = (header(rq, reqauth::HEADER)?, header(rq, reqauth::KEY_HEADER)?);
    let k = tether_trust::key_from_b64(&key).ok()?;
    // The last `ts=`, as the verification reads it.
    let ts = sig.split_whitespace().rev().find_map(|p| p.strip_prefix("ts="))?.parse().ok()?;
    // A repeated one changes nothing (HB_UUID_INTERVAL), so its nonce is not kept.
    let ok = reqauth::device_uuid(&sig) == Some(uuid) && reqauth::verify_device_request(&sig, &k, sig_relay().hosts, "POST", "/api/heartbeat", &reqauth::body_digest(body), ts, |_| true).is_ok();
    ok.then(|| (tether_trust::key_to_b64(&k), ts))
}

/// Serial and issue time of a stored signed policy, verified against the key it names (so history
/// stays readable after an admin key rotation; it was checked against trusted keys on upload).
fn stored_meta(raw: &[u8]) -> Option<BundleMeta> {
    let doc: envelope::Signed = serde_json::from_slice(raw).ok()?;
    let key = tether_trust::key_from_b64(&doc.key).ok()?;
    serde_json::from_slice(&envelope::open(&doc, &[key]).ok()?).ok()
}

/// A signed-in person's or key entry's request for an admin route their Tether Manage roles do not allow.
const SESSION_REFUSED: &str = "your Tether Manage role does not allow this; signing and publishing need a key holder's Tether Manage with its keys unlocked";

/// Whether a session or key entry with Tether Manage `roles` may use admin route `method rest` (design 12.4):
/// every role reads status, devices, host keys, session and team audit, policy history and releases; Operator
/// also diagnostics tickets, device removal and revocations; PolicyEditor policy and team
/// proposals (and reads the team document), Publisher release proposals, KeyHolder reads and
/// deletes every proposal. Nothing else: publishing anything needs the admin signature.
fn session_may(method: &str, rest: &str, roles: &[tether_trust::team::ManageRole]) -> bool {
    use tether_trust::team::ManageRole::{KeyHolder, Operator, PolicyEditor, Publisher};
    let any = |set: &[tether_trust::team::ManageRole]| roles.iter().any(|r| set.contains(r));
    match (method, rest) {
        ("GET", "status" | "devices" | "status/devices" | "status/revoked" | "audit" | "team-audit" | "policy-history" | "releases" | "host-keys") | ("POST", "audit-event") => !roles.is_empty(),
        ("GET", r) if r.starts_with("policy-history/") => !roles.is_empty(),
        ("GET", "diag") | ("POST", "diag-ticket" | "status/revoke") => any(&[Operator]),
        ("GET" | "POST" | "DELETE", r) if r.starts_with("diag/") => any(&[Operator]),
        ("DELETE", r) if r.starts_with("status/") => any(&[Operator]),
        ("GET", "team") => any(&[PolicyEditor, KeyHolder]),
        (m, r) if r.starts_with("proposals/") => {
            let editor = match r["proposals/".len()..].split('/').next() {
                Some("policy" | "team") => PolicyEditor,
                Some("release") => Publisher,
                _ => return false,
            };
            if m == "PUT" { any(&[editor]) } else { any(&[editor, KeyHolder]) }
        }
        _ => false,
    }
}

/// The `serial` of a signed envelope's payload, opened with the key it names: only for an
/// audit record of an admin-signed request (the handler verifies it against the trusted keys).
fn envelope_serial(v: &serde_json::Value) -> Option<u64> {
    let doc: envelope::Signed = serde_json::from_value(v.clone()).ok()?;
    let key = tether_trust::key_from_b64(&doc.key).ok()?;
    serde_json::from_slice::<serde_json::Value>(&envelope::open(&doc, &[key]).ok()?).ok()?["serial"].as_u64()
}

/// [`envelope_serial`] for a host key reset.
fn key_reset_named(v: &serde_json::Value) -> Option<HostKeyReset> {
    let key = tether_trust::key_from_b64(v["key"].as_str()?).ok()?;
    HostKeyReset::open(v.to_string().as_bytes(), &[key]).ok()
}

/// The team audit event and detail of an admin route that changes something (or reads a
/// diagnostics upload): serials, versions, ids and paths, never the documents themselves. `None`:
/// a read the log does not record.
fn admin_change(method: &str, rest: &str, body: &[u8]) -> Option<(&'static str, serde_json::Value)> {
    use serde_json::{json, Value};
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let serial = |v: &Value| envelope_serial(v).map_or(Value::Null, |s| json!({"serial": s}));
    let t = |s: &str| Value::from(teamaudit::text(s));
    let ticket = |r: &str| json!({"ticket": t(r.trim_start_matches("diag/").trim_end_matches("/close"))});
    Some(match (method, rest) {
        ("PUT", "policy") => ("policy-publish", serial(&v)),
        ("PUT", "server-keys") => ("server-keys-publish", serial(&v)),
        ("PUT", "access") => ("access-publish", serial(&v)),
        // The document as it names itself, as above.
        ("POST", "host-keys") => ("host-key-reset", key_reset_named(&v).map_or(Value::Null, |r| json!({"id": r.id, "device": r.device[..16]}))),
        // A signed document names its serial; a plain roster (before the first one) only its size.
        ("PUT", "team") if v.get("team").is_some() => ("team-publish", serial(&v["team"])),
        ("PUT", "team") => ("team-publish", json!({"plain_roster": true, "members": v["members"].as_array().map_or(0, |m| m.len())})),
        ("PUT", "download-page") => ("download-page-publish", json!({"bytes": body.len()})),
        ("POST", "diag-ticket") => ("diag-ticket", v["ticket"].as_str().map_or(Value::Null, |k| json!({"ticket": t(k)}))),
        ("POST", r) if r.starts_with("diag/") => ("diag-close", ticket(r)),
        ("DELETE", r) if r.starts_with("diag/") => ("diag-delete", ticket(r)),
        ("GET", r) if r.starts_with("diag/") => ("diag-download", ticket(r)),
        ("POST", "releases/prune") => ("release-prune", json!({"dry_run": v["dry_run"].as_bool().unwrap_or(true)})),
        ("PUT", r) if r.starts_with("custom/") => ("custom-app-publish", json!({"id": t(&r["custom/".len()..]), "channel": v["channel"].as_str().map(t), "expires": v["expires"].as_u64()})),
        ("DELETE", r) if r.starts_with("custom/") => ("custom-app-delete", json!({"id": t(&r["custom/".len()..])})),
        // An index upload becomes `release-index-publish` with its serial (put_release).
        ("PUT", r) if r.starts_with("release/") => ("release-upload", json!({"path": t(&r["release/".len()..])})),
        ("DELETE", r) if r.starts_with("release/") => ("release-delete", json!({"path": t(&r["release/".len()..])})),
        // The id (and serial, author) are added by the handler (proposals.rs).
        ("PUT", r) if r.starts_with("proposals/") => ("proposal-put", json!({"kind": t(&r["proposals/".len()..])})),
        ("DELETE", r) if r.starts_with("proposals/") => ("proposal-delete", json!({"kind": t(r["proposals/".len()..].split('/').next().unwrap_or(""))})),
        _ => return None,
    })
}

fn load_json<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> T {
    // From a reader: devices.json at MAX_DEVICES is ~7 MB, not read into memory first.
    match File::open(p) {
        Ok(f) => serde_json::from_reader(BufReader::new(f)).unwrap_or_else(|e| {
            eprintln!("warning: ignoring unreadable {}: {e}", p.display());
            T::default()
        }),
        Err(_) => T::default(),
    }
}

const KEY_RESETS_FILE: &str = "key-resets.json";
/// Host key resets kept; hbbs needs one until the host has registered, and after a relay restore.
const KEY_RESETS_MAX: usize = 2000;

/// The stored resets that one of `keys` signed (hbbs takes no other either).
fn load_key_resets(data: &Path, keys: &[VerifyingKey]) -> Vec<(HostKeyReset, envelope::Signed)> {
    let docs: Vec<envelope::Signed> = load_json(&data.join(KEY_RESETS_FILE));
    let n = docs.len();
    let out: Vec<_> = docs
        .into_iter()
        .filter_map(|d| {
            let raw = serde_json::to_vec(&d).ok()?;
            Some((HostKeyReset::open(&raw, keys).ok()?, d))
        })
        .collect();
    if out.len() < n {
        eprintln!("warning: {KEY_RESETS_FILE}: {} of {n} not signed by a trusted admin key", n - out.len());
    }
    out
}

/// A JSON response serialized into an (already unlinked) temp file instead of a buffer: a
/// device list at MAX_DEVICES is ~7 MB, and MAX_WORKERS of them must fit in MemoryMax.
pub(crate) fn json_file(data: &Path, write: impl FnOnce(&mut BufWriter<&File>) -> serde_json::Result<()>) -> Result<Resp, Resp> {
    let tmp = tmp_path(data);
    let mut f = OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&tmp).map_err(internal)?;
    let _ = fs::remove_file(&tmp);
    let mut w = BufWriter::new(&f);
    write(&mut w).map_err(internal)?;
    w.flush().map_err(internal)?;
    drop(w);
    f.rewind().map_err(internal)?;
    Ok(Response::from_file(f).with_header(hdr("Content-Type", "application/json")).with_chunked_threshold(usize::MAX).boxed())
}

impl App {
    fn open(data: PathBuf, keys: Vec<VerifyingKey>, audit_days: u64, audit_max: u64, team_audit: (u64, u64)) -> io::Result<Self> {
        mkdirs(&data, 0o750)?;
        mkdirs(&data.join("download"), 0o750)?;
        for d in ["policy-history", "diag", "custom", "tmp"] {
            mkdirs(&data.join(d), 0o700)?;
        }
        for e in fs::read_dir(data.join("tmp"))? {
            let _ = fs::remove_file(e?.path());
        }
        let devices: Vec<Device> = load_json(&data.join("devices.json"));
        let policy_serial = fs::read(data.join("policy.json")).ok().and_then(|b| stored_meta(&b)).map(|m| m.serial);
        let server_keys_serial = fs::read(data.join("server-keys.json")).ok().and_then(|b| stored_meta(&b)).map(|m| m.serial);
        let access_serial = fs::read(data.join("access.json")).ok().and_then(|b| stored_meta(&b)).map(|m| m.serial);
        let release_gen = fs::read_to_string(data.join("release-generation")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        let (mut indexes, mut indexes_v2, mut monitor_indexes) = (HashMap::new(), HashMap::new(), HashMap::new());
        for e in fs::read_dir(data.join("download"))?.flatten() {
            let ch = e.file_name().to_string_lossy().into_owned();
            for (name, map) in [(release::INDEX_FILE, &mut indexes), (release::INDEX_V2_FILE, &mut indexes_v2), (release::MONITOR_INDEX_FILE, &mut monitor_indexes)] {
                if let Some(m) = fs::read(e.path().join(name)).ok().and_then(|b| index_meta(&b, name)) {
                    map.insert(ch.clone(), m);
                }
            }
        }
        let mut custom: Vec<CustomMeta> = Vec::new();
        for e in fs::read_dir(data.join("custom"))?.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "json") {
                match fs::read(&p).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                    Ok(c) => custom.push(c),
                    Err(e) => eprintln!("warning: ignoring unreadable {}: {e}", p.display()),
                }
            }
        }
        let (nonces, nonces_logged) = load_nonces(&data);
        let mut app = App {
            q_hits: HashMap::new(),
            audit_ip_hits: HashMap::new(),
            audit_dev_hits: HashMap::new(),
            audit: audit::Log::open(data.join("audit"), audit_days, audit_max, now())?,
            team: team::Team::open(&data)?,
            invites: invites::Invites::open(&data),
            team_audit: teamaudit::Log::start(data.join("team-audit"), team_audit.0, team_audit.1, true)?,
            audit_pending: None,
            status: status::Status::open(&data),
            custom,
            later: None,
            devices: devices.into_iter().map(|d| (d.uuid.clone(), d)).collect(),
            devices_dirty: false,
            ip_hits: HashMap::new(),
            nonces,
            nonce_ips: HashMap::new(),
            nonces_new: Vec::new(),
            nonces_logged,
            nonces_used: 0,
            tickets: load_json(&data.join("diag/tickets.json")),
            policy_serial,
            server_keys_serial,
            access_serial,
            release_gen,
            indexes,
            indexes_v2,
            monitor_indexes,
            downloads: Default::default(),
            started: now(),
            key_resets: load_key_resets(&data, &keys),
            keys,
            data,
        };
        app.invites_check_owners();
        Ok(app)
    }

    /// Writes `dest` through a temp file, fsync and rename; `write` streams into it.
    fn write_atomic_with(&self, dest: &Path, mode: u32, write: impl FnOnce(&mut BufWriter<&File>) -> io::Result<()>) -> io::Result<()> {
        let tmp = tmp_path(&self.data);
        let r = (|| {
            let f = OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
            let mut w = BufWriter::new(&f);
            write(&mut w)?;
            w.flush()?;
            drop(w);
            f.sync_all()?;
            fs::rename(&tmp, dest)
        })();
        if r.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        r
    }

    fn write_atomic(&self, dest: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
        self.write_atomic_with(dest, mode, |w| w.write_all(bytes))
    }

    fn save<T: Serialize + ?Sized>(&self, name: &str, v: &T) -> io::Result<()> {
        self.write_atomic_with(&self.data.join(name), 0o600, |w| serde_json::to_writer(w, v).map_err(io::Error::other))
    }

    fn check_space(&self, incoming: u64) -> Result<(), Resp> {
        check_space(&self.data, incoming)
    }

    /// The admin signature; the index of the admin key that made it.
    fn auth(&mut self, rq: &Request, method: &str, url: &str, body: &[u8]) -> Result<usize, Resp> {
        let (nonce, i) = verify_sig(&self.keys, rq, method, url, &reqauth::body_digest(body), now())?;
        self.use_nonce(nonce, 0, None)?;
        Ok(i)
    }

    /// Replay check of a verified signature's nonce, remembered `keep` s longer than
    /// NONCE_TTL_SECS (stored as seen that much later; a refused replay does not renew it).
    fn use_nonce(&mut self, nonce: String, keep: u64, ip: Option<&str>) -> Result<(), Resp> {
        if self.nonces.contains_key(&nonce) {
            return Err(text(401, "replayed request"));
        }
        self.remember_nonce(nonce, now() + keep, ip)
    }

    /// Whether one more nonce may be remembered: a map full of nonces still in their window is
    /// `503`; `ip` (a member, sign-in or Manage-session request's `rate_ip`) with `NONCES_PER_IP`
    /// live ones is `429`. The admin key's own requests pass `None`.
    pub(crate) fn nonce_room(&mut self, ip: Option<&str>) -> Result<(), Resp> {
        let t = now();
        if self.nonces.len() >= nonces_max() {
            self.nonces.retain(|_, seen| t < *seen + reqauth::NONCE_TTL_SECS);
            if self.nonces.len() >= nonces_max() {
                eprintln!("error: {} signed requests within the replay window: new ones refused until older ones expire", self.nonces.len());
                return Err(text(503, "too many signed requests, retry later").with_header(hdr("Retry-After", "60")));
            }
        }
        if let Some(q) = ip.and_then(|ip| self.nonce_ips.get_mut(ip)) {
            while q.front().is_some_and(|&e| e <= t) {
                q.pop_front();
            }
            if q.len() >= nonces_per_ip() {
                return Err(text(429, "too many signed requests from this address").with_header(hdr("Retry-After", "60")));
            }
        }
        Ok(())
    }

    /// Remembers a nonce (not seen before) as seen at `at`; it is written before this request is
    /// answered. No room ([`App::nonce_room`]): refused, nothing remembered.
    pub(crate) fn remember_nonce(&mut self, nonce: String, at: u64, ip: Option<&str>) -> Result<(), Resp> {
        self.nonce_room(ip)?;
        if let Some(ip) = ip {
            self.nonce_ips.entry(ip.to_owned()).or_default().push_back(at + reqauth::NONCE_TTL_SECS);
        }
        self.nonces_new.push((nonce.clone(), at));
        self.nonces.insert(nonce, at);
        self.nonces_used += 1;
        Ok(())
    }

    /// The checks a release upload must pass before its body is read (the signature covers the
    /// body, so it is verified after): the admin API is on, the path is valid, a signature with a
    /// current timestamp is there. The trusted keys, for that verification, and the sign-in
    /// session they are the key of (`None`: the admin keys).
    fn release_precheck(&self, rq: &Request, path: &str) -> Result<(Vec<VerifyingKey>, Option<(VerifyingKey, team::ManageCaller)>), Resp> {
        if self.keys.is_empty() {
            return Err(admin_disabled());
        }
        release_path(&self.data, &path["/api/admin/release/".len()..])?;
        let sig = header(rq, reqauth::HEADER).ok_or_else(|| text(401, "missing signature"))?;
        let ts = sig.split_whitespace().find_map(|p| p.strip_prefix("ts=")?.parse::<u64>().ok());
        if !ts.is_some_and(|ts| now().abs_diff(ts) <= reqauth::MAX_SKEW_SECS) {
            return Err(text(401, "request timestamp outside allowed clock skew"));
        }
        // A sign-in session's or Tether Manage key entry's upload is verified with its key, then refused and recorded (`admin`),
        // like every other admin route a session may not use, also if the session ends meanwhile.
        Ok(match self.release_session(rq) {
            Some((k, c)) => (vec![k], Some((k, c))),
            None => (self.keys.clone(), None),
        })
    }

    /// Index of the open diagnostics ticket `ticket`, or 404: body `ticket not open` when this
    /// relay has it but it is used, expired or closed (the apps then stop instead of trying the
    /// next relay, which may still have the code open), `not found` when unknown.
    fn open_ticket(&self, ticket: &str, t: u64) -> Result<usize, Resp> {
        match self.tickets.iter().position(|k| k.ticket == ticket) {
            Some(i) if self.tickets[i].state(t) == "open" => Ok(i),
            Some(_) => Err(text(404, TICKET_NOT_OPEN)),
            None => Err(not_found()),
        }
    }

    /// Lets `f` make the response after the state lock is released (file work that needs no
    /// state, or takes the lock again itself); the response returned here is replaced by f's.
    fn defer(&mut self, f: impl FnOnce(&Mutex<App>) -> Result<Resp, Resp> + Send + 'static) -> Result<Resp, Resp> {
        self.later = Some(Box::new(f));
        Ok(empty(500))
    }

    fn route(&mut self, rq: &mut Request, body: &mut Body) -> Result<Resp, Resp> {
        let url = rq.url().to_owned();
        let path = url.split('?').next().unwrap_or("");
        let method = rq.method().as_str().to_owned();
        match (method.as_str(), path) {
            ("GET", "/api/policy") => self.get_signed(rq, self.policy_serial, "policy.json", "no policy published"),
            ("GET", "/api/server-keys") => self.get_signed(rq, self.server_keys_serial, "server-keys.json", "no server key list published"),
            // `no-cache`: a stale copy at a proxy would hold back a removal.
            ("GET", "/api/access") => Ok(self.get_signed(rq, self.access_serial, "access.json", "no access list published")?.with_header(hdr("Cache-Control", "no-cache"))),
            ("GET", p) if release_index_channel(p).is_some() => {
                let (ch, name) = release_index_channel(p).unwrap_or_default();
                let serial = self.index_map(name).get(ch).map(|m| m.0);
                let r = self.get_signed(rq, serial, &format!("download/{ch}/{name}"), "no release index published")?;
                Ok(r.with_header(hdr("Cache-Control", "no-cache")))
            }
            ("POST", "/api/heartbeat") => self.heartbeat(rq, body),
            ("POST", "/api/status/enroll") => self.status_enroll(rq, body, &url),
            ("POST", "/api/status") => self.status_post(rq, body, &url),
            ("DELETE", "/api/status") => self.status_delete(rq, body, &url),
            ("PUT", "/api/status/sbom") => self.status_sbom_put(rq, body, &url),
            ("DELETE", "/api/status/sbom") => self.status_sbom_delete(rq, body, &url),
            ("POST", "/api/audit/conn") => self.audit_post(rq, body, "conn"),
            ("POST", "/api/audit/file") => self.audit_post(rq, body, "file"),
            ("POST", "/api/audit/alarm") => self.audit_post(rq, body, "alarm"),
            ("POST", p) if p.starts_with("/api/diag/") => self.diag_upload(body, &p["/api/diag/".len()..]),
            ("POST", p) if p.starts_with("/api/invite/") => self.invite_public(rq, body, &p["/api/invite/".len()..]),
            ("GET", p) if p.starts_with("/q/") => self.q(rq, &p["/q/".len()..]),
            ("GET", "/api/team/config") => self.team_config(rq),
            (m, p) if p.starts_with("/api/team/") => self.team_route(rq, body, m, &url, &p["/api/team/".len()..]),
            (m, p) if p.starts_with("/api/admin/") => self.admin(rq, body, m, &url, &p["/api/admin/".len()..]),
            _ => Err(not_found()),
        }
    }

    /// A stored signed document (policy, server key list, access list) with `ETag: "<serial>"`.
    fn get_signed(&self, rq: &Request, serial: Option<u64>, file: &str, missing: &str) -> Result<Resp, Resp> {
        let serial = serial.ok_or_else(|| text(404, missing))?;
        // Deleted on disk (scripts/release-index-v1.sh removes releases-v2.json): gone at once,
        // whatever the serial cached at start says.
        if !self.data.join(file).is_file() {
            return Err(text(404, missing));
        }
        let etag = format!("\"{serial}\"");
        if let Some(inm) = header(rq, "If-None-Match") {
            if inm.split(',').map(|t| t.trim().trim_start_matches("W/")).any(|t| t == etag || t == "*") {
                return Ok(empty(304).with_header(hdr("ETag", &etag)));
            }
        }
        let doc = fs::read(self.data.join(file)).map_err(internal)?;
        Ok(Response::from_data(doc)
            .with_chunked_threshold(usize::MAX) // the size is known: no chunks above 32 KiB
            .with_header(hdr("Content-Type", "application/json"))
            .with_header(hdr("ETag", &etag))
            .boxed())
    }

    fn heartbeat(&mut self, rq: &mut Request, body: &Body) -> Result<Resp, Resp> {
        let t = now();
        let body = body.bytes(LIMIT_HEARTBEAT)?;
        let hb: Heartbeat = serde_json::from_slice(body).map_err(|e| text(400, &e.to_string()))?;
        valid_heartbeat(&hb).map_err(|e| text(400, &e))?;
        // Known devices are limited per uuid only: a site behind one NAT IP has hundreds of them.
        // The per-IP limit is for new uuids, which would push real devices out of the list.
        // The window and the hosting process share a uuid, not the interval.
        let host = hb.access.is_some();
        match self.devices.get(&hb.uuid) {
            Some(d) if t < (if host { d.reported() } else { d.last_seen }) + HB_UUID_INTERVAL => return Err(text(429, "heartbeat too frequent")),
            Some(_) => {}
            None if !rate_ok(&mut self.ip_hits, rate_ip(rq), t, HB_IP_PER_MIN) => return Err(text(429, "too many requests")),
            None => {}
        }
        if !self.devices.contains_key(&hb.uuid) && self.devices.len() >= MAX_DEVICES {
            if let Some(oldest) = self.devices.values().min_by_key(|d| d.heard()).map(|d| d.uuid.clone()) {
                self.devices.remove(&oldest);
            }
        }
        let known = self.devices.get(&hb.uuid).filter(|d| !d.key.is_empty());
        // A known device's clock may be wrong: its signature then counts if it is newer than its last one.
        let last = known.map_or(0, |d| if host { d.access.map_or(0, |a| a.signed_at) } else { d.signed_at });
        let signer = heartbeat_signer(rq, &hb.uuid, body).filter(|(key, ts)| t.abs_diff(*ts) <= reqauth::MAX_SKEW_SECS || known.is_some_and(|d| d.key == *key && last < *ts));
        let (key, ts) = signer.unwrap_or_default();
        // A device that signs its heartbeats: one that is not signed by it changes nothing. It is
        // answered as any other, so a device whose key changed goes on until HB_KEY_KEEP is over.
        if known.is_some_and(|d| d.key != key && t < d.heard() + HB_KEY_KEEP) {
            if rate_ok(&mut self.ip_hits, "ignored heartbeats".into(), t, HB_IGNORED_LOG_PER_MIN) {
                eprintln!("heartbeat of {} ignored: not signed with the key of this device, or its clock went back", hb.uuid);
            }
            return Ok(json(&serde_json::json!({ "releases": self.release_gen })));
        }
        let signed_at = known.filter(|d| d.key == key).map_or(ts, |_| ts.max(last));
        let access = match hb.access {
            Some(a) => Some(AccessReport { serial: a.serial, mode: a.mode, last_seen: t, signed_at }),
            // Not one that came before the device's key was known, or under another key.
            None => self.devices.get(&hb.uuid).filter(|d| d.key == key).and_then(|d| d.access),
        };
        // The hosting process reports beside the window: what the window sent stays.
        if let Some(d) = self.devices.get_mut(&hb.uuid).filter(|d| host && d.last_seen > 0) {
            if d.key != key {
                (d.key, d.signed_at) = (key, 0);
            }
            d.access = access;
            self.devices_dirty = true;
            return Ok(json(&serde_json::json!({ "releases": self.release_gen })));
        }
        let ip = client_ip(rq);
        let d = Device {
            uuid: hb.uuid,
            id: hb.id,
            profile: hb.profile,
            version: hb.version,
            os: hb.os,
            serial: hb.serial,
            server_keys_serial: hb.server_keys_serial,
            release_serial: hb.release_serial,
            update_state: hb.update_state,
            update_version: hb.update_version,
            ip,
            last_seen: if host { 0 } else { t },
            signed_at: if host { 0 } else { signed_at },
            key,
            access,
        };
        // "Downloads by version": a device reporting a staged update it did not report before.
        let staged = |s: &str| matches!(s, "staged" | "waiting-idle");
        let prev = self.devices.get(&d.uuid).filter(|p| staged(&p.update_state)).map(|p| p.update_version.clone());
        if !host && staged(&d.update_state) && !d.update_version.is_empty() && prev.as_deref() != Some(&d.update_version) {
            let k = (d.profile.clone(), d.update_version.clone());
            if self.downloads.contains_key(&k) || self.downloads.len() < MAX_DOWNLOAD_SERIES {
                *self.downloads.entry(k).or_default() += 1;
            }
        }
        self.devices.insert(d.uuid.clone(), d);
        self.devices_dirty = true;
        // The release generation: a device that sees it change checks for updates (≤ 15 min).
        Ok(json(&serde_json::json!({ "releases": self.release_gen })))
    }

    /// `POST /api/audit/<kind>` from a host (unauthenticated, see audit.rs). Success is an empty
    /// 2xx body: the client retries anything else except a 4xx other than 408/429.
    fn audit_post(&mut self, rq: &mut Request, body: &Body, kind: &str) -> Result<Resp, Resp> {
        let t = now();
        let src = client_ip(rq);
        if !rate_ok(&mut self.audit_ip_hits, rate_ip(rq), t, audit::IP_PER_MIN) {
            return Err(text(429, "too many requests"));
        }
        let body = body.bytes(audit::LIMIT)?;
        let (uuid, nonce, mut rec) = audit::parse(kind, body).map_err(|e| text(400, &e))?;
        if !rate_ok(&mut self.audit_dev_hits, uuid, t, audit::DEVICE_PER_MIN) {
            return Err(text(429, "too many requests"));
        }
        if self.audit.seen(&nonce) {
            return Ok(empty(204));
        }
        if let Err(e) = self.check_space(audit::LIMIT) {
            self.audit.lost(t);
            return Err(e);
        }
        rec.insert("ts".into(), t.into());
        rec.insert("src".into(), src.into());
        match self.audit.append(nonce, rate_ip(rq), &rec, t).inspect_err(|_| self.audit.lost(t)) {
            Ok(()) => Ok(empty(204)),
            Err(audit::Refused::Full) => {
                metrics::AUDIT_REFUSED[0].fetch_add(1, Ordering::Relaxed);
                Err(text(507, "audit log full"))
            }
            Err(audit::Refused::Source) => {
                metrics::AUDIT_REFUSED[1].fetch_add(1, Ordering::Relaxed);
                Err(text(429, "too many audit records from this address today"))
            }
            Err(audit::Refused::Io(e)) => Err(internal(format!("audit log: {e}"))),
        }
    }

    /// `GET /api/admin/audit?since=<unix>&until=<unix>&limit=<n>&device=<id or uuid>`.
    fn audit_read(&mut self, url: &str) -> Result<Resp, Resp> {
        let (mut since, mut until, mut limit, mut device) = (0, None, 1000, String::new());
        for kv in url.split_once('?').map_or("", |(_, q)| q).split('&').filter(|s| !s.is_empty()) {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            let bad = || text(400, &format!("bad {k}"));
            match k {
                "since" => since = v.parse().map_err(|_| bad())?,
                "until" => until = Some(v.parse().map_err(|_| bad())?),
                "limit" => limit = v.parse::<usize>().ok().filter(|n| (1..=audit::READ_MAX).contains(n)).ok_or_else(bad)?,
                "device" => device = audit::unescape(v),
                _ => return Err(text(400, &format!("unknown parameter {k}"))),
            }
        }
        self.audit_answer(since, until, limit, device)
    }

    /// The session audit records asked for, read after the state lock is released. Who asks for a
    /// period (`until`) is told when its beginning is no longer there: `X-Audit-Expired: 1`.
    pub(crate) fn audit_answer(&mut self, since: u64, until: Option<u64>, limit: usize, device: String) -> Result<Resp, Resp> {
        let (dir, data) = (self.audit.dir.clone(), self.data.clone());
        let expired = until.is_some() && self.audit.expired(since, now());
        self.defer(move |_| {
            let r = audit::response(&dir, &data, since, until, limit, &device)?;
            Ok(if expired { r.with_header(hdr("X-Audit-Expired", "1")) } else { r })
        })
    }

    /// `GET /api/admin/host-keys`: what hbbs saw (devices that asked for a known ID with another
    /// key) and the resets this relay holds. `mode` null: hbbs did not answer or is older.
    fn host_keys(&mut self) -> Result<Resp, Resp> {
        let resets: Vec<envelope::Signed> = self.key_resets.iter().map(|r| r.1.clone()).collect();
        let data = self.data.clone();
        self.defer(move |_| {
            let mut v = serde_json::json!({"mode": null, "admin_key": null, "changes": []});
            let hbbs = hbbs_host_keys(&status::conf().hbbs).and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok());
            if let Some(got) = hbbs.filter(|g| g["mode"].is_string() && g["changes"].is_array()) {
                v = got;
            }
            v["resets"] = serde_json::to_value(resets).map_err(internal)?;
            json_file(&data, |w| serde_json::to_writer(w, &v))
        })
    }

    /// `POST /api/admin/host-keys`: an admin-signed reset. The newest per ID stays, on every relay
    /// alike, whatever order they arrive in.
    fn put_host_key_reset(&mut self, body: &[u8]) -> Result<Resp, Resp> {
        let reset = HostKeyReset::open(body, &self.keys).map_err(|e| text(400, &e))?;
        let doc: envelope::Signed = serde_json::from_slice(body).map_err(|e| text(400, &e.to_string()))?;
        match self.key_resets.iter().find(|r| r.0.id == reset.id) {
            Some(r) if r.0 == reset => return Ok(empty(204)),
            Some(r) if r.0.at >= reset.at => return Err(text(409, "this device id has a newer reset")),
            _ => {}
        }
        let mut next: Vec<_> = self.key_resets.iter().filter(|r| r.0.id != reset.id).cloned().collect();
        next.push((reset, doc));
        next.sort_by_key(|r| std::cmp::Reverse(r.0.at));
        next.truncate(KEY_RESETS_MAX);
        let docs: Vec<&envelope::Signed> = next.iter().map(|r| &r.1).collect();
        let bytes = serde_json::to_vec(&docs).map_err(internal)?;
        self.check_space(bytes.len() as u64)?;
        self.write_atomic(&self.data.join(KEY_RESETS_FILE), &bytes, 0o640).map_err(internal)?;
        self.key_resets = next;
        Ok(empty(204))
    }

    /// A session's request for an admin route its roles do not allow: recorded (the route's own
    /// event, or `admin-refused` with the route) and answered `403`.
    fn session_refused(&mut self, rq: &Request, c: team::ManageCaller, method: &str, url: &str, rest: &str, body: &[u8]) -> Resp {
        self.audit_admin(rq, c.actor.clone(), method, url, rest, body);
        if self.audit_pending.is_none() {
            let route = format!("{method} /api/admin/{}", teamaudit::text(rest));
            self.audit_pending = Some(teamaudit::Rec::new("admin-refused", Some(c.actor), Some(client_ip(rq)), teamaudit::Target::default(), serde_json::json!({"route": route})));
        }
        text(403, SESSION_REFUSED)
    }

    /// The actor of a request with the admin signature of key `key`.
    fn admin_actor(&self, key: usize) -> teamaudit::Actor {
        teamaudit::Actor { key_fingerprint: tether_trust::team::key_id(&self.keys[key]), name: "admin".into(), oid: None, upn: None }
    }

    /// The team audit record of an admin request that reads or changes a device's data.
    fn audit_admin(&mut self, rq: &Request, actor: teamaudit::Actor, method: &str, url: &str, rest: &str, body: &[u8]) {
        if let ("GET", r @ ("status/devices" | "devices")) = (method, rest) {
            self.audit_pending = self.team.reads.read(if r == "devices" { "device-list" } else { "status-device-list" }, actor, Some(client_ip(rq)), now());
            return;
        }
        let (event, target, detail) = match (method, rest) {
            ("DELETE", r) if r.starts_with("status/") => ("remove", self.audit_target(&r["status/".len()..]), serde_json::Value::Null),
            ("POST", "status/revoke") => {
                let id = serde_json::from_slice::<serde_json::Value>(body).ok().and_then(|v| v["id"].as_str().filter(|i| tether_trust::status::valid_token_id(i)).map(str::to_owned));
                ("revoke", teamaudit::Target::default(), id.map_or(serde_json::Value::Null, |i| serde_json::json!({"token": i})))
            }
            ("GET", "audit") => ("session-audit-read", team::query_param(url, "device").map(|d| teamaudit::Target::asked(&d)).unwrap_or_default(), serde_json::Value::Null),
            ("GET", "team-audit") => ("team-audit-read", teamaudit::Target::default(), teamaudit::Query::parse(url).map(|q| q.detail()).unwrap_or_default()),
            // Every change an admin makes (design 12.5: what changed, never a document's contents).
            (m, r) => match admin_change(m, r, body) {
                Some((event, detail)) => (event, teamaudit::Target::default(), detail),
                None => return,
            },
        };
        self.audit_pending = Some(teamaudit::Rec::new(event, Some(actor), Some(client_ip(rq)), target, detail));
    }

    /// `GET /api/admin/team-audit?since&until&actor&device&customer&event&limit&cursor` (teamaudit.rs
    /// `read`): written into an unlinked temp file after the state lock is released, then sent.
    fn team_audit_read(&mut self, url: &str) -> Result<Resp, Resp> {
        static READING: AtomicUsize = AtomicUsize::new(0);
        let q = teamaudit::Query::parse(url).map_err(|e| text(400, &e))?;
        // One at a time relay-wide: each may wait 2 s for the queue and scan the whole log.
        let slot = UploadSlot::take(&READING, 1).ok_or_else(|| text(429, "busy").with_header(hdr("Retry-After", "2")))?;
        let (log, data) = (self.team_audit.clone(), self.data.clone());
        self.defer(move |_| {
            let _slot = slot;
            test_pause();
            // Everything submitted before this read is in the files.
            log.flush(Duration::from_secs(2));
            let head = log.head();
            let tmp = tmp_path(&data);
            let mut f = OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&tmp).map_err(internal)?;
            let _ = fs::remove_file(&tmp);
            let mut w = BufWriter::new(&f);
            teamaudit::read(&log.dir, &q, &head, &mut w).and_then(|_| w.flush()).map_err(internal)?;
            drop(w);
            f.rewind().map_err(internal)?;
            Ok(Response::from_file(f).with_header(hdr("Content-Type", "application/json")).with_chunked_threshold(usize::MAX).boxed())
        })
    }

    fn diag_upload(&mut self, body: &Body, ticket: &str) -> Result<Resp, Resp> {
        let t = now();
        let idx = self.open_ticket(ticket, t)?;
        let (tmp, size) = body.file()?;
        fs::rename(tmp, self.data.join("diag").join(format!("{ticket}.zip"))).map_err(internal)?;
        self.tickets[idx].uploaded = Some(t);
        self.tickets[idx].size = Some(size);
        let tickets = self.tickets.clone();
        self.save("diag/tickets.json", &tickets).map_err(internal)?;
        Ok(empty(204))
    }

    fn admin(&mut self, rq: &mut Request, body: &Body, method: &str, url: &str, rest: &str) -> Result<Resp, Resp> {
        if self.keys.is_empty() {
            return Err(admin_disabled());
        }
        if let Some(rel) = rest.strip_prefix("release/") {
            let dest = release_path(&self.data, rel)?;
            return match method {
                "PUT" => {
                    if let Body::File { nonce: Some((nonce, key)), session, .. } = body {
                        // Verified with the session's key (release_precheck): a person never uploads.
                        if let Some((k, c)) = session {
                            let ip = rate_ip(rq);
                            self.key_limit(tether_trust::key_to_b64(k), now())?;
                            self.use_nonce(nonce.clone(), 0, Some(ip.as_str()))?;
                            return Err(self.session_refused(rq, c.clone(), method, url, rest, &[]));
                        }
                        self.audit_admin(rq, self.admin_actor(*key), method, url, rest, &[]);
                    }
                    self.put_release(body, &dest)
                }
                "DELETE" => {
                    let b = body.bytes(LIMIT_SMALL)?;
                    // Only with the admin signature (a session's release upload already failed it).
                    if let Some(c) = self.manage_session(rq, method, url, b) {
                        return Err(self.session_refused(rq, c?, method, url, rest, b));
                    }
                    let key = self.auth(rq, method, url, b)?;
                    self.audit_admin(rq, self.admin_actor(key), method, url, rest, b);
                    self.delete_guarded(&dest, url)
                }
                _ => Err(not_found()),
            };
        }
        let limit = match (method, rest) {
            ("PUT", "policy") => LIMIT_POLICY,
            ("PUT", "server-keys") => LIMIT_SERVER_KEYS,
            ("PUT", "access") => LIMIT_ACCESS,
            ("PUT", "download-page") => LIMIT_PAGE,
            ("PUT", "team") => team::LIMIT_TEAM,
            ("POST", "diag-ticket") => LIMIT_SMALL,
            ("POST", "releases/prune") => prune::LIMIT_PRUNE,
            ("PUT", r) if r.starts_with("custom/") => LIMIT_CUSTOM,
            ("DELETE", r) if r.starts_with("custom/") => LIMIT_SMALL,
            ("GET", "policy-history" | "devices" | "diag" | "releases" | "status" | "custom" | "audit" | "team" | "team-audit") => LIMIT_SMALL,
            ("GET" | "POST", "host-keys") => LIMIT_SMALL,
            ("GET", r) if r.starts_with("diag/") || r.starts_with("policy-history/") => LIMIT_SMALL,
            ("POST", r) if r.starts_with("diag/") && r.ends_with("/close") => LIMIT_SMALL,
            ("DELETE", r) if r.starts_with("diag/") => LIMIT_SMALL,
            ("DELETE", r) if r.starts_with("status/") => LIMIT_SMALL,
            ("POST", "status/revoke") | ("GET", "status/revoked" | "status/devices") => LIMIT_SMALL,
            ("PUT", r) if r.starts_with("proposals/") => proposals::LIMIT_PROPOSAL,
            ("POST", "audit-event") => LIMIT_SMALL,
            ("GET" | "DELETE", r) if r.starts_with("proposals/") => LIMIT_SMALL,
            _ => return Err(not_found()),
        };
        let body = body.bytes(limit)?;
        // A person signed in at this relay or a key entry (named by `kid`) with a Tether Manage role,
        // for the routes their role allows; every other admin route needs the admin signature.
        let session = match self.manage_session(rq, method, url, body) {
            Some(c) => {
                let c = c?;
                if !session_may(method, rest, &c.roles) {
                    return Err(self.session_refused(rq, c, method, url, rest, body));
                }
                Some(c)
            }
            None => None,
        };
        let actor = match &session {
            Some(c) => c.actor.clone(),
            None => {
                let key = self.auth(rq, method, url, body)?;
                self.admin_actor(key)
            }
        };
        self.audit_admin(rq, actor.clone(), method, url, rest, body);
        match (method, rest) {
            (m, r) if r.starts_with("proposals/") => self.proposals(m, &r["proposals/".len()..], body, &actor, session.as_ref()),
            // What Tether Manage did on its own (an export): recorded as it says, marked self-reported.
            ("POST", "audit-event") => {
                let (event, detail) = teamaudit::manage_posted(body).map_err(|e| text(400, &e))?;
                self.audit_pending = Some(teamaudit::Rec { self_reported: true, ..teamaudit::Rec::new(event, Some(actor), Some(client_ip(rq)), teamaudit::Target::default(), detail) });
                Ok(empty(204))
            }
            ("PUT", "policy") => self.put_policy(body),
            ("PUT", "server-keys") => self.put_server_keys(body),
            ("PUT", "access") => self.put_access(body),
            ("GET", "host-keys") => self.host_keys(),
            ("POST", "host-keys") => self.put_host_key_reset(body),
            ("PUT", "team") => self.put_team(body),
            ("GET", "team") => self.get_team(),
            ("PUT", "download-page") => {
                self.check_space(body.len() as u64)?;
                let dest = self.data.join("download/index.html");
                self.write_atomic(&dest, body, 0o640).map_err(internal)?;
                Ok(empty(204))
            }
            ("POST", "diag-ticket") => self.new_ticket(body),
            ("POST", "releases/prune") => self.prune(body),
            ("PUT", r) if r.starts_with("custom/") => self.put_custom(&r["custom/".len()..], body),
            ("DELETE", r) if r.starts_with("custom/") => self.delete_custom(&r["custom/".len()..]),
            ("GET", "custom") => Ok(json(&self.custom)),
            ("GET", "policy-history") => self.policy_history(),
            ("GET", "devices") => {
                let mut v: Vec<&Device> = self.devices.values().collect();
                v.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
                json_file(&self.data, |w| serde_json::to_writer(w, &v))
            }
            ("GET", "diag") => self.list_tickets(url),
            ("POST", r) if r.starts_with("diag/") => self.close_ticket(r["diag/".len()..].strip_suffix("/close").unwrap_or_default()),
            ("DELETE", r) if r.starts_with("diag/") => self.delete_ticket(&r["diag/".len()..]),
            ("DELETE", r) if r.starts_with("status/") => {
                let by = session.as_ref().map_or("an admin".to_owned(), |c| format!("{} (Tether Manage)", c.actor.name));
                self.admin_status_delete(&r["status/".len()..], &by, false, None)
            }
            ("POST", "status/revoke") => self.status_revoke(body),
            ("GET", "status/revoked") => self.status_revoked(),
            ("GET", "status/devices") => self.status_devices(url),
            ("GET", "audit") => self.audit_read(url),
            ("GET", "team-audit") => self.team_audit_read(url),
            ("GET", "releases") => self.list_releases(),
            ("GET", r) if r.starts_with("policy-history/") => {
                // The signed document exactly as published, so another admin PC can restore it.
                let serial: u64 = r["policy-history/".len()..].parse().map_err(|_| not_found())?;
                let doc = fs::read(self.data.join("policy-history").join(format!("{serial}.json"))).map_err(|_| not_found())?;
                Ok(Response::from_data(doc).with_header(hdr("Content-Type", "application/json")).boxed())
            }
            ("GET", "status") => Ok(json(&serde_json::json!({
                "version": metrics::BUILD,
                // Reads team documents whose key entries have `manage`; `version` need not name a release.
                "manage_entries": true,
                "disk_free": disk_free(&self.data),
                "devices": self.devices.len(),
                "policy_serial": self.policy_serial,
                "server_keys_serial": self.server_keys_serial,
                // Present (`null` without a list): this relay takes access lists.
                "access_serial": self.access_serial,
                "release_generation": self.release_gen,
                "release_indexes": self.indexes.iter().map(|(c, (s, e))| (c.clone(), serde_json::json!({"serial": s, "expires": e}))).collect::<serde_json::Map<_, _>>(),
                "uptime": now().saturating_sub(self.started),
                "last_prune": prune::last(&self.data),
            }))),
            (_, r) => {
                let ticket = r.strip_prefix("diag/").unwrap_or("");
                if !self.tickets.iter().any(|k| k.ticket == ticket && k.uploaded.is_some()) {
                    return Err(not_found());
                }
                let f = File::open(self.data.join("diag").join(format!("{ticket}.zip"))).map_err(|_| not_found())?;
                Ok(Response::from_file(f).with_header(hdr("Content-Type", "application/zip")).boxed())
            }
        }
    }

    fn put_policy(&mut self, body: &[u8]) -> Result<Resp, Resp> {
        let payload = envelope::open_json(body, &self.keys).map_err(|e| text(400, &e))?;
        // Not Bundle::from_json, which leaves out what it cannot read: what is published here must be exact.
        let bundle: Bundle = serde_json::from_slice(&payload).map_err(|e| text(400, &format!("invalid policy: {e}")))?;
        bundle.validate().map_err(|e| text(400, &e))?;
        if self.policy_serial.is_some_and(|s| bundle.serial <= s) {
            return Err(text(409, "serial must be greater than the current policy's"));
        }
        self.check_space(body.len() as u64)?;
        let hist = self.data.join("policy-history");
        self.write_atomic(&hist.join(format!("{}.json", bundle.serial)), body, 0o600).map_err(internal)?;
        self.write_atomic(&self.data.join("policy.json"), body, 0o600).map_err(internal)?;
        self.policy_serial = Some(bundle.serial);
        self.invites_check_owners();
        let mut serials = history_serials(&hist);
        serials.sort_unstable_by(|a, b| b.cmp(a));
        for s in serials.iter().skip(HISTORY_KEEP) {
            let _ = fs::remove_file(hist.join(format!("{s}.json")));
        }
        Ok(empty(204))
    }

    /// The server key list devices trust (docs/key-rotation.md). Verified and validated like a
    /// policy; serials only go up.
    fn put_server_keys(&mut self, body: &[u8]) -> Result<Resp, Resp> {
        let list = KeyList::open(body, &self.keys).map_err(|e| text(400, &e))?;
        if self.server_keys_serial.is_some_and(|s| list.serial <= s) {
            return Err(text(409, "serial must be greater than the current server key list's"));
        }
        self.check_space(body.len() as u64)?;
        self.write_atomic(&self.data.join("server-keys.json"), body, 0o600).map_err(internal)?;
        self.server_keys_serial = Some(list.serial);
        Ok(empty(204))
    }

    /// Which technician keys may connect to which computers (trust `access.rs`). Only the
    /// computers judge by it; the relay stores and serves it.
    fn put_access(&mut self, body: &[u8]) -> Result<Resp, Resp> {
        let list = access::AccessList::open(body, &self.keys).map_err(|e| text(400, &e))?;
        if self.access_serial.is_some_and(|s| list.serial <= s) {
            return Err(text(409, "serial must be greater than the current access list's"));
        }
        self.check_space(body.len() as u64)?;
        self.write_atomic(&self.data.join("access.json"), body, 0o600).map_err(internal)?;
        self.access_serial = Some(list.serial);
        Ok(empty(204))
    }

    fn policy_history(&self) -> Result<Resp, Resp> {
        let hist = self.data.join("policy-history");
        let mut out: Vec<_> = history_serials(&hist)
            .into_iter()
            .filter_map(|s| fs::read(hist.join(format!("{s}.json"))).ok().and_then(|b| stored_meta(&b)))
            .map(|m| serde_json::json!({"serial": m.serial, "issued_at": m.issued_at}))
            .collect();
        out.sort_by_key(|v| std::cmp::Reverse(v["serial"].as_u64()));
        Ok(json(&out))
    }

    fn new_ticket(&mut self, body: &[u8]) -> Result<Resp, Resp> {
        let req: TicketRequest = serde_json::from_slice(body).map_err(|e| text(400, &e.to_string()))?;
        if req.note.chars().count() > 256 {
            return Err(text(413, "note longer than 256 characters"));
        }
        let ticket = match req.ticket {
            Some(t) => {
                if t.len() != 8 || !t.bytes().all(|c| TICKET_ALPHABET.contains(&c)) {
                    return Err(text(400, "ticket must be 8 characters of the ticket alphabet"));
                }
                if self.tickets.iter().any(|k| k.ticket == t) {
                    return Err(text(409, "ticket exists"));
                }
                t
            }
            None => loop {
                let mut b = [0u8; 8];
                random_bytes(&mut b).map_err(internal)?;
                let t: String = b.iter().map(|x| TICKET_ALPHABET[(x & 31) as usize] as char).collect();
                if !self.tickets.iter().any(|k| k.ticket == t) {
                    break t;
                }
            },
        };
        let created = now();
        self.tickets.push(Ticket { ticket: ticket.clone(), note: req.note, created, uploaded: None, size: None, closed: None });
        let tickets = self.tickets.clone();
        self.save("diag/tickets.json", &tickets).map_err(internal)?;
        Ok(json(&serde_json::json!({"ticket": ticket, "expires": created + TICKET_OPEN})))
    }

    /// Active tickets (open, uploaded, expired), or with `?archived=1` the closed ones; each with
    /// its `state`.
    fn list_tickets(&self, url: &str) -> Result<Resp, Resp> {
        let archived = match url.split_once('?').map(|q| q.1) {
            None => false,
            Some("archived=1") => true,
            Some(q) => return Err(text(400, &format!("unknown parameter {q}"))),
        };
        let t = now();
        let v: Vec<serde_json::Value> = self
            .tickets
            .iter()
            .filter(|k| k.closed.is_some() == archived)
            .map(|k| {
                let mut v = serde_json::to_value(k).unwrap_or_default();
                v["state"] = k.state(t).into();
                v
            })
            .collect();
        Ok(json(&v))
    }

    fn save_tickets(&self) -> Result<(), Resp> {
        self.save("diag/tickets.json", &self.tickets).map_err(internal)
    }

    /// Archive: no more uploads; the entry and its zip stay DIAG_ARCHIVE_KEEP. Closing again is a no-op.
    fn close_ticket(&mut self, ticket: &str) -> Result<Resp, Resp> {
        let k = self.tickets.iter_mut().find(|k| k.ticket == ticket).ok_or_else(not_found)?;
        if k.closed.is_none() {
            k.closed = Some(now());
            self.save_tickets()?;
            eprintln!("diag ticket {ticket} closed");
        }
        Ok(empty(204))
    }

    /// Removes the ticket and its zip for good, in any state.
    fn delete_ticket(&mut self, ticket: &str) -> Result<Resp, Resp> {
        let i = self.tickets.iter().position(|k| k.ticket == ticket).ok_or_else(not_found)?;
        let k = self.tickets.remove(i);
        if let Err(e) = self.save_tickets() {
            self.tickets.insert(i, k);
            return Err(e);
        }
        // The ticket is a validated entry of the list, so this path stays inside diag/.
        let _ = fs::remove_file(self.data.join("diag").join(format!("{ticket}.zip")));
        eprintln!("diag ticket {ticket} deleted");
        Ok(empty(204))
    }

    fn put_custom(&mut self, id: &str, body: &[u8]) -> Result<Resp, Resp> {
        let req: CustomRequest = serde_json::from_slice(body).map_err(|e| text(400, &e.to_string()))?;
        let doc = serde_json::to_vec(&req.profile).map_err(internal)?;
        let p = custom::open(&doc, &self.keys).map_err(|e| text(400, &e))?;
        if p.id != id || !valid_custom_id(id) {
            return Err(text(400, "profile id does not match the path"));
        }
        if !custom::valid_token(&req.token) {
            return Err(text(400, "token must be 43 characters base64url"));
        }
        let t = now();
        if req.expires <= t || req.expires > t + CUSTOM_MAX_DAYS * DAY {
            return Err(text(400, "expires must be in the future, at most 366 days ahead"));
        }
        if !valid_channel(&req.channel) {
            return Err(text(400, "invalid channel"));
        }
        if self.custom.iter().any(|c| c.token == req.token && c.id != id) {
            return Err(text(409, "token is used by another custom app"));
        }
        let old = self.custom.iter().position(|c| c.id == id);
        // The same link (token) keeps its counters; a new token is a new link.
        let (created, downloads, last_download) = match old.map(|i| &self.custom[i]) {
            Some(o) if o.token == req.token => (o.created, o.downloads, o.last_download),
            _ => (t, 0, None),
        };
        let meta = CustomMeta { id: id.to_owned(), name: p.name, token: req.token, expires: req.expires, channel: req.channel, created, downloads, last_download };
        self.check_space(body.len() as u64)?;
        self.save(&format!("custom/{id}.json"), &CustomApp { meta: meta.clone(), profile: req.profile }).map_err(internal)?;
        qcache_drop(&self.data, id, "", "");
        match old {
            Some(i) => self.custom[i] = meta,
            None => self.custom.push(meta),
        }
        Ok(empty(204))
    }

    fn delete_custom(&mut self, id: &str) -> Result<Resp, Resp> {
        let i = self.custom.iter().position(|c| c.id == id && valid_custom_id(id)).ok_or_else(not_found)?;
        fs::remove_file(self.data.join("custom").join(format!("{id}.json"))).map_err(internal)?;
        qcache_drop(&self.data, id, "", "");
        self.custom.remove(i);
        Ok(empty(204))
    }

    /// `GET /q/<token>` (Windows exe, or the macOS zip for a Mac browser), `/q/<token>/windows`,
    /// `/q/<token>/mac`, `/q/m/<mac id>` (the signed profile of a macOS custom app), and `/q/i` (the
    /// invitation page, invites.rs). One rate limit for all of them.
    fn q(&mut self, rq: &Request, rest: &str) -> Result<Resp, Resp> {
        let limited = !rate_ok(&mut self.q_hits, rate_ip(rq), now(), Q_IP_PER_MIN);
        if limited && (rest == "i" || rest.starts_with("m/")) {
            return Err(text(429, "too many requests"));
        }
        if let Some(id) = rest.strip_prefix("m/") {
            return self.custom_profile(id);
        }
        if rest == "i" {
            return self.invite_page();
        }
        if limited {
            return Err(q_error(429));
        }
        let ua = header(rq, "User-Agent").unwrap_or_default();
        let (token, mac) = match rest.split_once('/') {
            // Mac browsers (Safari, Chrome, Firefox, Edge) all say "Macintosh"; iPhones say "like Mac OS X".
            None => (rest, ua.contains("Macintosh")),
            Some((t, "windows")) => (t, false),
            Some((t, "mac")) => (t, true),
            _ => return Err(q_error(404)),
        };
        // shortcut: an iPad that asks for desktop pages (its default) says "Macintosh" and gets the
        // Mac file; a hint for it needs a page with a script in front of every Mac download.
        let phone = token == rest && ["iPhone", "iPad", "iPod", "Android"].iter().any(|p| ua.contains(p));
        self.custom_download(rq, token, mac, phone)
    }

    /// The signed profile of the custom app whose token gives this mac id (`custom::mac_id`).
    /// Also after the link expired: copies downloaded before keep working, as on Windows; a
    /// deleted app answers 404.
    fn custom_profile(&self, id: &str) -> Result<Resp, Resp> {
        if !custom::valid_mac_id(id) {
            return Err(not_found());
        }
        let c = self.custom.iter().find(|c| custom::mac_id(&c.token) == id).ok_or_else(not_found)?;
        let app = read_custom(&self.data, &c.id).map_err(internal)?;
        Ok(json(&app.profile).with_header(hdr("Cache-Control", "no-store")))
    }

    /// The channel's current TetherQS.exe plus the signed profile trailer, or for macOS its
    /// TetherQS zip with the `.app` named `<Name>-Support [<mac id>].app`. Unknown, revoked and
    /// expired tokens get the same 404. Reading the release and preparing the copy (up to 200 MB,
    /// with fsync) run after the state lock is released. A `phone` gets a page, not a file.
    fn custom_download(&mut self, rq: &Request, token: &str, mac: bool, phone: bool) -> Result<Resp, Resp> {
        let t = now();
        if !custom::valid_token(token) {
            return Err(q_error(404));
        }
        let c = self.custom.iter().find(|c| c.token == token && t < c.expires).ok_or_else(|| q_error(404))?.clone();
        if phone {
            return Ok(q_phone(&c.name, token));
        }
        let (data, token) = (self.data.clone(), token.to_owned());
        let accel = header(rq, "X-Tether-Accel").as_deref() == Some("1");
        self.defer(move |app| {
            let resp = custom_file(&data, &c, &token, mac, accel).map_err(|r| q_error(r.status_code().0))?;
            lock(app).count_download(&c.id, &token, t);
            Ok(resp)
        })
    }

    /// Counts a `/q/` download in memory and in `custom/<id>.json`, unless the link changed since.
    fn count_download(&mut self, id: &str, token: &str, t: u64) {
        let Some(c) = self.custom.iter_mut().find(|c| c.id == id && c.token == token) else { return };
        c.downloads += 1;
        c.last_download = Some(t);
        let meta = c.clone();
        let r = read_custom(&self.data, id).and_then(|f| self.save(&format!("custom/{id}.json"), &CustomApp { meta, profile: f.profile }));
        if let Err(e) = r {
            eprintln!("custom app {id}: could not save the download count: {e}");
        }
    }

    /// The signature over the body was verified before the state lock (`read_request_body`).
    fn put_release(&mut self, body: &Body, dest: &Path) -> Result<Resp, Resp> {
        let Body::File { path: tmp, len, nonce: Some((nonce, _)), session: None } = body else { return Err(internal("release upload not verified")) };
        // A replay that began while the timestamp was current may still be sending for as long
        // as a body may take (`Deadline`), so the nonce is kept that much longer, plus the skew.
        self.use_nonce(nonce.clone(), 60 + LIMIT_RELEASE / (64 << 10) + reqauth::MAX_SKEW_SECS, None)?;
        let index = self.index_channel(dest);
        let mut new_index = None;
        let mut indexes = Vec::new();
        if let Some(ch) = &index {
            // Before it is read into memory (under the state lock): an upload may be 200 MiB.
            if *len > release::MAX_INDEX as u64 {
                return Err(too_large());
            }
            // The signed release index: verified like a policy, serials only go up. The same
            // document again (Manage's "publish to missing relays") is accepted unchanged.
            let raw = fs::read(tmp).map_err(internal)?;
            let apps = release::index_apps(&ch.1).expect("index_channel names an index file");
            let ix = release::Index::open_for(&raw, &self.keys, &ch.0, apps).map_err(|e| text(400, &e))?;
            if let Some((cur, _)) = self.index_map(&ch.1).get(&ch.0) {
                if ix.serial < *cur || (ix.serial == *cur && fs::read(dest).ok().as_deref() != Some(&raw[..])) {
                    return Err(text(409, "serial must be greater than the current release index's"));
                }
            }
            new_index = Some((ch.clone(), (ix.serial, ix.expires)));
            if let Some(rec) = self.audit_pending.as_mut() {
                rec.event = "release-index-publish";
                rec.detail = serde_json::json!({"channel": ch.0, "file": ch.1, "serial": ix.serial, "expires": ix.expires});
            }
            if ch.1 == release::INDEX_FILE {
                // The one it replaces too: it may be from before this record was kept.
                indexes.extend(fs::read(dest).ok().and_then(|raw| prune::stored_index(&raw, apps).ok()));
                indexes.push(ix);
            }
        }
        mkdirs(dest.parent().expect("under download/"), 0o750).map_err(internal)?;
        fs::rename(tmp, dest).map_err(internal)?;
        // Only now: after a failed rename the old index is still what is served.
        if let Some(((ch, name), m)) = new_index {
            self.index_map_mut(&name).insert(ch, m);
        }
        self.note_releases(&indexes);
        self.bump_generation(dest);
        Ok(empty(204))
    }

    /// Remembers per version whether it was halted when an index last named it: an index has only the
    /// newest version, and [`customer_release`] must not go back to one that was halted as well.
    // shortcut: this relay's own memory; a Halt that never reached it is unknown here. Upgrade by
    // carrying the halted versions in the signed index.
    fn note_releases(&self, indexes: &[release::Index]) {
        if indexes.is_empty() {
            return;
        }
        let mut seen = releases_seen(&self.data);
        for ix in indexes {
            for (app, e) in &ix.releases {
                seen.entry(format!("{}/{app}", ix.channel)).or_default().insert(e.version.clone(), e.halted);
            }
        }
        if let Err(e) = self.save(RELEASES_SEEN, &seen) {
            eprintln!("{RELEASES_SEEN}: {e}");
        }
    }

    fn index_map(&self, name: &str) -> &HashMap<String, (u64, u64)> {
        match name {
            release::INDEX_V2_FILE => &self.indexes_v2,
            release::MONITOR_INDEX_FILE => &self.monitor_indexes,
            _ => &self.indexes,
        }
    }

    fn index_map_mut(&mut self, name: &str) -> &mut HashMap<String, (u64, u64)> {
        match name {
            release::INDEX_V2_FILE => &mut self.indexes_v2,
            release::MONITOR_INDEX_FILE => &mut self.monitor_indexes,
            _ => &mut self.indexes,
        }
    }

    /// The `releases` hint of status answers: the sum of the stored `monitor.json` serials over
    /// all channels (a status post names no channel). It changes on every upload but can also go
    /// down (an index deleted, a relay rebuilt), so agents compare it with `!=`, never `>`.
    fn status_releases(&self) -> u64 {
        self.monitor_indexes.values().map(|m| m.0).sum()
    }

    /// `download/<channel>/releases.json` (or `releases-v2.json`, `monitor.json`) → (channel, file name).
    fn index_channel(&self, dest: &Path) -> Option<(String, String)> {
        let rel = dest.strip_prefix(self.data.join("download")).ok()?;
        let mut it = rel.iter();
        let ch = it.next()?.to_str()?.to_owned();
        let name = it.next()?.to_str()?.to_owned();
        (is_index_file(&name) && it.next().is_none()).then_some((ch, name))
    }

    /// Every change of a Tether index or a `latest.json` bumps G, written for hbbs
    /// (`release-generation`, group-readable: hbbs's user is in group tether-api, see install.sh).
    /// `monitor.json` does not: Tether clients do not read it (its hint is [`Self::status_releases`]).
    fn bump_generation(&mut self, dest: &Path) {
        if !dest.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == release::INDEX_FILE || n == release::INDEX_V2_FILE || n == "latest.json") {
            return;
        }
        self.release_gen += 1;
        let (gen, path) = (self.release_gen, self.data.join("release-generation"));
        if let Err(e) = self.write_atomic(&path, format!("{gen}\n").as_bytes(), 0o644) {
            eprintln!("release-generation: {e}");
        }
    }

    fn delete_release(&mut self, dest: &Path) -> Result<Resp, Resp> {
        if !dest.is_file() {
            return Err(not_found());
        }
        fs::remove_file(dest).map_err(internal)?;
        if let Some((ch, name)) = self.index_channel(dest) {
            self.index_map_mut(&name).remove(&ch);
        }
        self.bump_generation(dest);
        self.remove_empty_dirs(dest.parent().expect("under download/"));
        Ok(empty(204))
    }

    /// Removes `dir` and its parents up to `download/` while they are empty.
    fn remove_empty_dirs(&self, dir: &Path) {
        let root = self.data.join("download");
        let mut dir = Some(dir);
        while let Some(d) = dir.filter(|d| *d != root) {
            if fs::remove_dir(d).is_err() {
                break; // not empty
            }
            dir = d.parent();
        }
    }

    fn list_releases(&self) -> Result<Resp, Resp> {
        let root = self.data.join("download");
        let seen = releases_seen(&self.data);
        let mut out = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for e in fs::read_dir(&dir).map_err(internal)?.flatten() {
                let (p, Ok(meta)) = (e.path(), e.metadata()) else { continue };
                if meta.is_dir() {
                    stack.push(p);
                    continue;
                }
                let rel = p.strip_prefix(&root).unwrap_or(&p).to_string_lossy().into_owned();
                let Some((channel, path)) = rel.split_once('/') else { continue }; // index.html
                let modified = meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                let mut row = serde_json::json!({"channel": channel, "path": path, "size": meta.len(), "modified": modified});
                if path.rsplit_once('/').and_then(|(dir, file)| {
                    let (app, platform) = dir.split_once('/')?;
                    Some(held(&seen, &format!("{channel}/{dir}"), &release::file_version(app, platform, file)?))
                }) == Some(true)
                {
                    row["held"] = true.into();
                }
                out.push(row);
            }
        }
        out.sort_by(|a, b| (a["channel"].as_str(), a["path"].as_str()).cmp(&(b["channel"].as_str(), b["path"].as_str())));
        Ok(json(&out))
    }

    /// Values for `/metrics` (`metrics.rs`).
    fn metrics_now(&self) -> Option<metrics::Now> {
        let t = now();
        let active: Vec<&Device> = self.devices.values().filter(|d| d.last_seen + DAY > t).collect();
        let mut by_version: HashMap<(String, String), u64> = HashMap::new();
        let mut states: HashMap<String, u64> = HashMap::new();
        for d in &active {
            *by_version.entry((d.profile.clone(), d.version.clone())).or_default() += 1;
            let s = if d.update_state.is_empty() { "unknown" } else { d.update_state.as_str() };
            *states.entry(s.to_owned()).or_default() += 1;
        }
        Some(metrics::Now {
            max_workers: MAX_WORKERS,
            devices: self.devices.len(),
            devices_24h: active.len(),
            release_generation: self.release_gen,
            indexes: self.indexes.iter().map(|(c, (s, e))| (c.clone(), *s, *e)).collect(),
            monitor_expires: self.monitor_indexes.iter().map(|(c, (_, e))| (c.clone(), *e)).collect(),
            by_version: metrics::top(by_version, metrics::MAX_VERSION_SERIES),
            update_states: states.into_iter().collect(),
            downloads: self.downloads.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            status_hosts: self.status_hosts(t),
            status_sbom: self.status_sbom(),
            team_audit: [&self.team_audit.counters.written, &self.team_audit.counters.queue_full, &self.team_audit.counters.log_full, &self.team_audit.counters.write_failed].map(|c| c.load(Ordering::Relaxed)),
        })
    }

    /// Periodic housekeeping: expiry, rate-limit and nonce pruning, device flush.
    fn maintain(&mut self) {
        let held = Instant::now();
        self.maintain_now();
        traced(|| "maintain".into(), held.elapsed());
    }

    fn maintain_now(&mut self) {
        let t = now();
        let before = self.devices.len();
        self.devices.retain(|_, d| d.heard() + DEVICE_TTL > t);
        self.devices_dirty |= self.devices.len() != before;
        self.ip_hits.retain(|_, (start, _)| t < *start + 60);
        self.q_hits.retain(|_, (start, _)| t < *start + 60);
        self.audit_ip_hits.retain(|_, (start, _)| t < *start + 60);
        self.audit_dev_hits.retain(|_, (start, _)| t < *start + 60);
        self.audit.prune(t);
        self.team.maintain(t);
        self.invites_maintain(t);
        for r in self.team.reads.due(t, false) {
            self.team_audit.submit(r);
        }
        // Pruned in memory only: the file keeps the old entries until the next write (harmless:
        // the first maintain after a restart prunes them again).
        self.nonces.retain(|_, seen| t < *seen + reqauth::NONCE_TTL_SECS);
        self.nonce_ips.retain(|_, q| {
            while q.front().is_some_and(|&e| e <= t) {
                q.pop_front();
            }
            !q.is_empty()
        });
        let diag = self.data.join("diag");
        let n = self.tickets.len();
        self.tickets.retain(|k| {
            let keep = t < k.keep_until();
            if !keep {
                let _ = fs::remove_file(diag.join(format!("{}.zip", k.ticket)));
            }
            keep
        });
        if self.tickets.len() != n {
            let tickets = self.tickets.clone();
            let _ = self.save("diag/tickets.json", &tickets).map_err(internal);
        }
        self.qcache_sweep(t);
        self.flush_devices();
        // Last: it queues the status writer's tick, whose writes then do not overlap the fsyncs above.
        self.status_maintain(t);
    }

    /// Removes prepared `/q/` copies nobody needs: of deleted or expired apps, and of apps not
    /// downloaded for [`QCACHE_IDLE`]. Not a fresh one: its first download may still be running.
    fn qcache_sweep(&self, t: u64) {
        for e in fs::read_dir(self.data.join("qcache")).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let used = self.custom.iter().any(|c| t < c.expires && c.last_download.unwrap_or(c.created) + QCACHE_IDLE > t && name.starts_with(&format!("{}--", c.id)));
            let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).unwrap_or_default();
            if !used && age > QCACHE_FRESH {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    fn flush_devices(&mut self) {
        if self.devices_dirty {
            // Straight from the map into the file: no copy of up to MAX_DEVICES devices.
            let write = |w: &mut BufWriter<&File>| serde::Serializer::collect_seq(&mut serde_json::Serializer::new(w), self.devices.values()).map_err(io::Error::other);
            if self.write_atomic_with(&self.data.join("devices.json"), 0o600, write).map_err(internal).is_ok() {
                self.devices_dirty = false;
            }
        }
    }
}


/// Per `<channel>/<app>/<platform>` the versions the stored indexes named, and whether halted.
type Seen = BTreeMap<String, BTreeMap<String, bool>>;
const RELEASES_SEEN: &str = "releases-seen.json";

fn releases_seen(data: &Path) -> Seen {
    fs::read(data.join(RELEASES_SEEN)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Not to be offered instead of a halted version: `version` was halted itself, or no index ever
/// named it (a cancelled publish). Versions below the oldest one noted are from before the record.
fn held(seen: &Seen, app: &str, version: &str) -> bool {
    let Some(seen) = seen.get(app) else { return false };
    seen.get(version).copied().unwrap_or_else(|| seen.keys().any(|v| compare(v, version).is_some_and(std::cmp::Ordering::is_lt)))
}

/// The file of the TetherQS published in `channel` for `platform`, and its version (`latest.json`).
/// While that version is halted: the newest older one still here that was published and not halted,
/// if the minimum versions allow it.
fn customer_release(data: &Path, channel: &str, platform: &str) -> Option<(PathBuf, String)> {
    let dir = data.join("download").join(channel).join("customer").join(platform);
    let m: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("latest.json")).ok()?).ok()?;
    let file = dir.join(m["platforms"][platform]["url"].as_str()?.rsplit('/').next().filter(|f| valid_segment(f))?);
    let version = m["version"].as_str().unwrap_or_default().to_owned();
    let index = fs::read(data.join("download").join(channel).join(release::INDEX_FILE)).ok().and_then(|raw| prune::stored_index(&raw, release::index_apps(release::INDEX_FILE)?).ok());
    let halted = index.and_then(|mut ix| ix.releases.remove(&format!("customer/{platform}"))).filter(|e| e.halted && e.version == version);
    let Some(halted) = halted else { return file.is_file().then_some((file, version)) };
    let policy = resolve(invites::published(data).as_ref(), PROFILE_CUSTOMER, "", None);
    let too_old = |v: &str| [halted.minimum_version.as_str(), policy.get("update.minimum-version")].iter().any(|min| below_minimum(v, min));
    let (seen, key) = (releases_seen(data), format!("{channel}/customer/{platform}"));
    let older = fs::read_dir(&dir).ok()?.flatten().filter_map(|e| {
        let (app, p, v) = release::build_of(e.file_name().to_str()?)?;
        (app == "customer" && p == platform && compare(&v, &version).is_some_and(std::cmp::Ordering::is_lt) && !too_old(&v) && !held(&seen, &key, &v)).then(|| (e.path(), v))
    });
    older.max_by(|a, b| compare(&a.1, &b.1).unwrap_or(std::cmp::Ordering::Equal))
}

/// A small page for whoever opened a `/q/` link in a browser, in English and German.
fn q_page(code: u16, title: &str, body: &str) -> Resp {
    let title = invites::escape(title);
    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta name=\"robots\" content=\"noindex\">\n<title>{title}</title>\n\
         <style>:root {{ color-scheme: light dark; }} body {{ max-width: 36rem; margin: 0 auto; padding: 2.5rem 1.25rem; font: 17px/1.5 system-ui, -apple-system, \"Segoe UI\", sans-serif; }}</style>\n\
         </head>\n<body>\n<main>\n<h1>{title}</h1>\n{body}\n</main>\n</body>\n</html>\n"
    );
    Response::from_string(html)
        .with_status_code(code)
        .with_header(hdr("Content-Type", "text/html; charset=utf-8"))
        .with_header(hdr("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"))
        .with_header(hdr("Cache-Control", "no-store"))
        .with_header(hdr("Referrer-Policy", "no-referrer"))
        .with_header(hdr("X-Content-Type-Options", "nosniff"))
        .boxed()
}

/// Why a `/q/` link gives no file. Every link that is not valid gets the same answer.
fn q_error(code: u16) -> Resp {
    let (en, de) = match code {
        404 => (
            "This link is no longer valid. Ask your support contact for a new one.",
            "Dieser Link ist nicht mehr gültig. Bitten Sie Ihren Support um einen neuen.",
        ),
        429 => (
            "Too many requests from your network. Please wait a minute and try again.",
            "Zu viele Anfragen aus Ihrem Netzwerk. Bitte warten Sie eine Minute und versuchen Sie es noch einmal.",
        ),
        _ => (
            "This download is not available at the moment. Please try again later or ask your support contact.",
            "Dieser Download ist zurzeit nicht verfügbar. Bitte versuchen Sie es später noch einmal oder fragen Sie Ihren Support.",
        ),
    };
    q_page(code, "Download", &format!("<p>{en}</p>\n<p lang=\"de\">{de}</p>"))
}

fn q_phone(name: &str, token: &str) -> Resp {
    let body = format!(
        "<p>Open this link on the computer that needs help.</p>\n<p lang=\"de\">Öffnen Sie diesen Link auf dem Computer, der Hilfe braucht.</p>\n\
         <p>Files for the computer: <a href=\"/q/{token}/windows\">Windows</a>, <a href=\"/q/{token}/mac\">Mac</a></p>"
    );
    q_page(200, name, &body)
}

/// The `/q/` download of custom app `c` (no state lock held: reads the release and the profile,
/// may prepare a copy).
fn custom_file(data: &Path, c: &CustomMeta, token: &str, mac: bool, accel: bool) -> Result<Resp, Resp> {
    let (platform, ctype, ext) = if mac {
        ("darwin-universal", "application/zip", "zip")
    } else {
        ("windows-x86_64", "application/vnd.microsoft.portable-executable", "exe")
    };
    let exe = (|| {
        let (path, _) = customer_release(data, &c.channel, platform)?;
        let f = File::open(&path).ok()?;
        let meta = f.metadata().ok()?;
        Some((f, meta, path.file_name()?.to_str()?.to_owned()))
    })();
    let Some((mut f, meta, file)) = exe else {
        eprintln!("custom app {} (token {}…): no {platform} TetherQS release in channel {}, or it is halted and there is no older one", c.id, token_hint(token), c.channel);
        return Err(text(503, "no release"));
    };
    // Deleted since the lookup: the same 404 as an unknown token.
    let doc = serde_json::to_vec(&read_custom(data, &c.id).map_err(|_| not_found())?.profile).map_err(internal)?;
    // The prepared copy is named after what it is made of (any SHA-256 would do), so a copy built
    // from a profile or token that changed meanwhile is never taken for the current one.
    let key = custom::mac_id(&format!("{token}\n{}", String::from_utf8_lossy(&doc)));
    let base = download_base(&c.name);
    let disposition = format!("attachment; filename=\"{base}.{ext}\"");
    let id = &c.id;
    // Behind the Caddyfile's handle_response (it sets X-Tether-Accel): answer with the path of a
    // prepared copy and let Caddy send it, so a slow download does not hold a worker.
    let accel_resp = |rel: &str| empty(204).with_header(hdr("X-Accel-Redirect", rel)).with_header(hdr("Content-Type", ctype)).with_header(hdr("Content-Disposition", &disposition));
    // Always prepared on disk, streamed file to file (tether-api runs with MemoryMax=64M): the zip
    // with its bundle renamed, or the exe with the trailer (custom::attach_plan; inside the
    // Authenticode table if the exe is signed, which changes two 4-byte size fields).
    let rel = if mac {
        let bundle = custom::mac_bundle_name(&base, &custom::mac_id(token));
        qcache(data, id, &key, &file, &meta, |out| maczip::rename_app(&mut f, out, &bundle).map(drop))?
    } else {
        qcache(data, id, &key, &file, &meta, |out| {
            let (patches, tail) = custom::attach_plan(&mut f, &doc)?;
            f.rewind()?;
            io::copy(&mut f, out)?;
            for (at, b) in patches {
                out.seek(io::SeekFrom::Start(at))?;
                out.write_all(&b)?;
            }
            out.seek(io::SeekFrom::End(0))?;
            out.write_all(&tail)
        })?
    };
    if accel {
        return Ok(accel_resp(&rel));
    }
    let f = File::open(data.join(rel.trim_start_matches('/'))).map_err(internal)?;
    let len = f.metadata().map_err(internal)?.len();
    Ok(download(f, len, ctype, &disposition))
}

/// `qcache/<id>--<key>--<release file>`: the release with this app's trailer (exe) or renamed
/// bundle (zip), as Caddy serves it for `/q/` (path relative to the data dir). Rebuilt when the
/// release is newer; other copies of the app's platform are
/// removed, and every profile or token change drops them all. Concurrent first downloads each
/// write their own temp file and rename it into place. The directory is not under `download/`,
/// so it is reachable only through the X-Accel-Redirect of a valid token.
fn qcache(data: &Path, id: &str, key: &str, file: &str, meta: &fs::Metadata, write: impl FnOnce(&mut File) -> io::Result<()>) -> Result<String, Resp> {
    let dir = data.join("qcache");
    mkdirs(&dir, 0o750).map_err(internal)?;
    let name = format!("{id}--{key}--{file}");
    let dest = dir.join(&name);
    let fresh = fs::metadata(&dest).is_ok_and(|m| m.modified().ok() >= meta.modified().ok());
    if !fresh {
        qcache_drop(data, id, Path::new(file).extension().and_then(|e| e.to_str()).unwrap_or(""), &name);
        check_space(data, meta.len()).inspect_err(|_| eprintln!("custom app {id}: no space to prepare the download from {file}"))?;
        let tmp = tmp_path(data);
        let r = (|| {
            let mut f = OpenOptions::new().write(true).create_new(true).mode(0o640).open(&tmp)?;
            write(&mut f)?;
            f.sync_all()?;
            fs::rename(&tmp, &dest)
        })();
        if let Err(e) = r {
            let _ = fs::remove_file(&tmp);
            eprintln!("custom app {id}: could not prepare the download from {file}: {e}");
            return Err(text(503, "not prepared"));
        }
    }
    Ok(format!("/qcache/{name}"))
}

/// Removes the prepared `/q/` copies of an app (its profile or token changed, or it was
/// revoked), or with `ext` only those of one platform (`exe`, `zip`), except `keep`.
fn qcache_drop(data: &Path, id: &str, ext: &str, keep: &str) {
    let prefix = format!("{id}--");
    for e in fs::read_dir(data.join("qcache")).into_iter().flatten().flatten() {
        if e.file_name().to_str().is_some_and(|n| n.starts_with(&prefix) && n.ends_with(ext) && n != keep) {
            let _ = fs::remove_file(e.path());
        }
    }
}

fn history_serials(hist: &Path) -> Vec<u64> {
    fs::read_dir(hist)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

const HBBS_PEER_DEFAULT: &str = "127.0.0.1:21122";
/// The whole lookup of an ID's key at hbbs, all URLs together.
const HBBS_TIMEOUT: Duration = Duration::from_secs(2);
/// hbbs's answer to `/peer-pk` is about 130 bytes; anything longer is not one.
const HBBS_ANSWER_MAX: usize = 256;
/// `/host-keys`: at most 1000 entries of about 400 bytes.
const HBBS_HOST_KEYS_MAX: usize = 1 << 20;
/// hbbs lookups running at once (their threads, until each really ends); more are refused at
/// once, so a hung hbbs or a dropped address cannot hold the relay's workers.
const HBBS_LOOKUPS_MAX: usize = 4;
static HBBS_LOOKUPS: AtomicUsize = AtomicUsize::new(0);

/// `HBBS_PEER_URL`: comma-separated `http://<host>:<port>[/]`, or `off`; `host:port` of each.
/// Plain HTTP only: hbbs's health port has no TLS, and the relay carries no TLS client (it runs
/// in 64 MB; hbbs is on the same host or its private network, `PEER_LOOKUP_FROM`).
fn hbbs_peer_urls(v: &str) -> Result<Vec<String>, String> {
    match v.trim() {
        "" => return Ok(vec![HBBS_PEER_DEFAULT.into()]),
        "off" => return Ok(Vec::new()),
        _ => {}
    }
    v.split(',')
        .map(|u| {
            let u = u.trim();
            if u.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")) {
                return Err(format!("{u}: https is not supported: hbbs's health port is plain HTTP"));
            }
            let a = u.strip_prefix("http://").ok_or_else(|| format!("{u}: not an http:// URL"))?;
            let a = a.strip_suffix('/').unwrap_or(a);
            if a.contains(['/', '?', '#', '@']) {
                return Err(format!("{u}: no path, query or user name: expected http://<host>:<port>"));
            }
            let Some((h, Ok(_))) = a.rsplit_once(':').map(|(h, p)| (h, p.parse::<u16>())) else {
                return Err(format!("{u}: expected http://<host>:<port>"));
            };
            match h.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
                Some(v6) if v6.parse::<std::net::Ipv6Addr>().is_ok() => Ok(a.to_owned()),
                None if h.contains(':') => Err(format!("{u}: an IPv6 address must be in brackets, as http://[::1]:21122")),
                None if !h.is_empty() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)) => Ok(a.to_owned()),
                _ => Err(format!("{u}: expected http://<host>:<port>")),
            }
        })
        .collect()
}

/// The key hbbs holds for `id` (already checked against hbbs's ID rule), asking `hosts` in
/// order, all within [`HBBS_TIMEOUT`]: `Ok(Some(key))` from the first that has it, `Ok(None)`
/// when one answered 404 and none had it, `Err` when none gave a usable answer, or at once when
/// [`HBBS_LOOKUPS_MAX`] lookups are running.
pub(crate) fn hbbs_peer_pk(hosts: &[String], id: &str) -> Result<Option<String>, ()> {
    let id = id.to_owned();
    ask_hbbs(hosts, move |h, until| peer_pk_answer(&hbbs_get(h, &format!("/peer-pk/{id}"), HBBS_ANSWER_MAX, until)?))
}

/// hbbs's `/host-keys` document, from the first of `hosts` that has it.
fn hbbs_host_keys(hosts: &[String]) -> Option<String> {
    ask_hbbs(hosts, |h, until| Ok(http_answer(&hbbs_get(h, "/host-keys", HBBS_HOST_KEYS_MAX, until)?)?.map(str::to_owned))).ok()?
}

fn ask_hbbs(hosts: &[String], ask: impl FnMut(&str, Instant) -> Result<Option<String>, ()> + Send + 'static) -> Result<Option<String>, ()> {
    let slot = UploadSlot::take(&HBBS_LOOKUPS, HBBS_LOOKUPS_MAX).ok_or(())?;
    let deadline = Instant::now() + HBBS_TIMEOUT;
    let hosts = hosts.to_vec();
    let (tx, rx) = std::sync::mpsc::channel();
    // On its own thread: a host name lookup has no timeout of its own. The thread holds the slot
    // until it ends, so threads stuck there are bounded too.
    std::thread::spawn(move || {
        let r = ask_in_turn(&hosts, deadline, ask);
        drop(slot);
        let _ = tx.send(r);
    });
    rx.recv_timeout(HBBS_TIMEOUT).unwrap_or(Err(()))
}

/// `ask` each of `hosts` in order until one has the key, each an equal share of the time left
/// until `deadline` (a hung or dropping one leaves the next its turn); none once it has passed.
fn ask_in_turn(hosts: &[String], deadline: Instant, mut ask: impl FnMut(&str, Instant) -> Result<Option<String>, ()>) -> Result<Option<String>, ()> {
    let mut r = Err(());
    for (i, h) in hosts.iter().enumerate() {
        // Time is up (a host name lookup has no timeout and may have outlasted it): no further
        // host name is resolved, the caller has stopped waiting.
        if Instant::now() >= deadline {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match ask(h, Instant::now() + left / (hosts.len() - i) as u32) {
            Ok(Some(k)) => return Ok(Some(k)),
            Ok(None) => r = Ok(None),
            Err(()) => {}
        }
    }
    r
}

/// One `GET <path>`: every step within `deadline`; the raw answer, of at most `max` bytes.
fn hbbs_get(host: &str, path: &str, max: usize, deadline: Instant) -> Result<Vec<u8>, ()> {
    use std::net::ToSocketAddrs;
    let left = || deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or(());
    let addrs: Vec<_> = host.to_socket_addrs().map_err(drop)?.collect();
    // Every address of the host in turn, each with an equal share of the time left.
    let mut s = (0..addrs.len()).find_map(|i| TcpStream::connect_timeout(&addrs[i], left().ok()? / (addrs.len() - i) as u32).ok()).ok_or(())?;
    s.set_write_timeout(Some(left()?)).map_err(drop)?;
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).map_err(drop)?;
    let mut buf = vec![0u8; max.min(16 << 10) + 1];
    let mut n = 0;
    while n <= max {
        if n == buf.len() {
            buf.resize((2 * n).min(max + 1), 0);
        }
        s.set_read_timeout(Some(left()?)).map_err(drop)?;
        match s.read(&mut buf[n..]).map_err(drop)? {
            0 => {
                buf.truncate(n);
                return Ok(buf);
            }
            k => n += k,
        }
    }
    Err(())
}

/// The body of hbbs's answer, strictly: `None` for `404`, or that of a `200` with a
/// `Content-Length`. Anything else (a redirect too) is no answer.
fn http_answer(raw: &[u8]) -> Result<Option<&str>, ()> {
    let raw = std::str::from_utf8(raw).map_err(drop)?;
    let (head, body) = raw.split_once("\r\n\r\n").ok_or(())?;
    let mut lines = head.split("\r\n");
    let mut status = lines.next().ok_or(())?.split(' ');
    if !matches!(status.next(), Some("HTTP/1.1" | "HTTP/1.0")) {
        return Err(());
    }
    match status.next() {
        Some("404") => return Ok(None),
        Some("200") => {}
        _ => return Err(()),
    }
    let len = lines.find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim()));
    if len != Some(body.len().to_string().as_str()) {
        return Err(());
    }
    Ok(Some(body))
}

/// The key in hbbs's answer to `/peer-pk/<id>`: `<standard base64 of a 32-byte key>\n`.
fn peer_pk_answer(raw: &[u8]) -> Result<Option<String>, ()> {
    let Some(body) = http_answer(raw)? else { return Ok(None) };
    let key = body.strip_suffix('\n').ok_or(())?;
    if key.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(());
    }
    tether_trust::key_from_b64(key).map_err(drop)?;
    Ok(Some(key.to_owned()))
}

fn main() {
    let mut data = PathBuf::from("/var/lib/tether-api");
    let mut listen = "127.0.0.1:21120".to_owned();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match (a.as_str(), args.next()) {
            ("--data", Some(v)) => data = v.into(),
            ("--listen", Some(v)) => listen = v,
            _ => {
                eprintln!("usage: tether-api [--data <dir>] [--listen <addr:port>]");
                std::process::exit(2);
            }
        }
    }
    let keys: Vec<VerifyingKey> = match std::env::var("ADMIN_PUB_KEY")
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .map(tether_trust::key_from_b64)
        .collect()
    {
        Ok(k) => k,
        Err(e) => {
            eprintln!("ADMIN_PUB_KEY: {e}");
            std::process::exit(1);
        }
    };
    if keys.is_empty() {
        eprintln!("warning: ADMIN_PUB_KEY is empty; admin endpoints are disabled");
    }
    if sig_relay().hosts.is_empty() {
        eprintln!("warning: RELAY_HOST is not set; v2 request signatures (current apps) are refused");
    }
    if TEST_HOOKS && !cfg!(debug_assertions) {
        eprintln!("warning: built with the test-hooks feature (test-only settings): not a production build");
    }
    // AUDIT_RETENTION_DAYS (default 90, 0 = do not store) and AUDIT_MAX_MB (default 1000), api.env.
    let env_num = |k: &str, d: u64| match std::env::var(k) {
        Ok(v) if !v.trim().is_empty() => v.trim().parse().unwrap_or_else(|_| {
            eprintln!("{k}: not a number");
            std::process::exit(1);
        }),
        _ => d,
    };
    let (audit_days, audit_max) = (env_num("AUDIT_RETENTION_DAYS", 90), env_num("AUDIT_MAX_MB", 1000).saturating_mul(1 << 20));
    // The team audit log (teamaudit.rs): TEAM_AUDIT_RETENTION_DAYS (90), TEAM_AUDIT_MAX_MB (2048).
    let team_audit = (env_num("TEAM_AUDIT_RETENTION_DAYS", 90), env_num("TEAM_AUDIT_MAX_MB", 2048).saturating_mul(1 << 20));
    // Staff sign-in sessions last at most this long (1 to 1440 minutes; default 60), whatever the token says.
    let _ = team::SESSION_MAX_MINUTES.set(env_num("TEAM_SESSION_MAX_MINUTES", 60).clamp(1, 1440));
    status::set_conf(status::Conf {
        off: std::env::var("STATUS").is_ok_and(|v| v.trim() == "off"),
        rps: env_num("STATUS_TARGET_RPS", 10).max(1),
        max_devices: env_num("STATUS_MAX_DEVICES", 20_000) as usize,
        sbom: std::env::var("STATUS_SBOM").is_ok_and(|v| v.trim() == "on"),
        sbom_max: env_num("STATUS_SBOM_MAX_KB", 512).saturating_mul(1 << 10),
        sbom_rps: env_num("STATUS_SBOM_RPS", 2).max(1),
        sbom_total: env_num("STATUS_SBOM_MAX_TOTAL_MB", 2048).saturating_mul(1 << 20),
        hbbs: hbbs_peer_urls(&std::env::var("HBBS_PEER_URL").unwrap_or_default()).unwrap_or_else(|e| {
            eprintln!("HBBS_PEER_URL: {e}");
            std::process::exit(1);
        }),
    });
    let mut app = App::open(data.clone(), keys, audit_days, audit_max, team_audit).unwrap_or_else(|e| {
        eprintln!("data dir: {e}");
        std::process::exit(1);
    });
    let server = Server::http(&listen).unwrap_or_else(|e| {
        eprintln!("listen {listen}: {e}");
        std::process::exit(1);
    });
    // Software search: only with the software lists on and a signed team document in force (its
    // `sbom` permission and customer scopes; the plain roster has neither), decided once at start.
    if std::env::var("STATUS_SOFTWARE_SEARCH").is_ok_and(|v| v.trim() == "on") {
        if !status::conf().sbom {
            eprintln!("warning: STATUS_SOFTWARE_SEARCH=on needs STATUS_SBOM=on: software search stays off");
        } else if !app.team.signed() {
            eprintln!("warning: STATUS_SOFTWARE_SEARCH=on needs a signed team document (permission sbom, customer scopes): none is in force, software search stays off until one is published and the relay restarted");
        } else {
            status::SEARCH.store(true, Ordering::Relaxed);
            eprintln!("status: software search on");
        }
    }
    app.maintain(); // before announcing readiness: retention applies from the first request
    match server.server_addr().to_ip() {
        Some(a) => println!("listening on {a}"),
        None => println!("listening"),
    }
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
    }
    let app = Arc::new(Mutex::new(app));
    status::start_writer(&app);
    let data = Arc::new(data);
    let busy = Arc::new(AtomicUsize::new(0));
    let mut last_maint = now();
    while !STOP.load(Ordering::SeqCst) {
        match server.recv_timeout(Duration::from_secs(1)) {
            Ok(Some(rq)) if busy.load(Ordering::SeqCst) >= MAX_WORKERS => {
                // This thread takes every request: it must not read a refused one's body.
                let resp = refuse(rq.remote_addr().copied(), text(503, "busy"));
                let _ = rq.respond(resp);
                metrics::BUSY_REJECTED.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Some(rq)) => {
                busy.fetch_add(1, Ordering::SeqCst);
                let (app, data, busy) = (app.clone(), data.clone(), busy.clone());
                metrics::ACTIVE.fetch_add(1, Ordering::Relaxed);
                let slot = WorkerSlot(busy);
                let started = std::thread::Builder::new().spawn(move || {
                    let _slot = slot;
                    serve(&app, &data, rq);
                });
                // The request and its slot were dropped; the next one may get a thread again.
                if let Err(e) = started {
                    eprintln!("request thread: {e}");
                }
            }
            Ok(None) => {}
            Err(e) => {
                // The accept thread has ended: let systemd start a working process.
                eprintln!("accept: {e}");
                lock(&app).flush_devices();
                std::process::exit(1);
            }
        }
        if now() >= last_maint + 60 {
            lock(&app).maintain();
            last_maint = now();
        }
    }
    // Let running requests finish (each read and write is bounded by IO_TIMEOUT).
    let t = Instant::now();
    while busy.load(Ordering::SeqCst) > 0 && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    lock(&app).flush_devices();
    lock(&app).invites_maintain(now());
    status::flush_at_exit(&app);
    let log = {
        let mut a = lock(&app);
        for r in a.team.reads.due(now(), true) {
            a.team_audit.submit(r);
        }
        a.team_audit.clone()
    };
    log.flush(Duration::from_secs(5));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hbbs_hosts_are_not_asked_once_the_time_is_up() {
        let hosts = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let mut asked = Vec::new();
        // The first one overruns (as a hung host name lookup does): the others are not asked.
        let r = ask_in_turn(&hosts, Instant::now() + Duration::from_millis(50), |h, _| {
            asked.push(h.to_owned());
            std::thread::sleep(Duration::from_millis(80));
            Ok(None)
        });
        assert_eq!((r, asked), (Ok(None), vec!["a".to_owned()]));
        // In time: in order, until one has the key.
        let mut asked = Vec::new();
        let r = ask_in_turn(&hosts, Instant::now() + Duration::from_secs(5), |h, _| {
            asked.push(h.to_owned());
            if h == "b" { Ok(Some("k".into())) } else { Err(()) }
        });
        assert_eq!((r, asked), (Ok(Some("k".to_owned())), vec!["a".to_owned(), "b".to_owned()]));
    }
}
