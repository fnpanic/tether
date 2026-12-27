//! Tether: a TURN server (RFC 5766, UDP) inside hbbs, on hbbs's own UDP port (21116), so a
//! WebRTC session that cannot form a direct pair is relayed over UDP instead of hbbr's
//! TCP/WebSocket leg. The core's WebRTC data channel (KCP-style SCTP, see
//! vendor/rustdesk/Cargo.toml) recovers a loss within about an RTT, where TCP holds every later
//! byte back (head-of-line blocking) and shrinks its window.
//!
//! Single port: every allocation's relayed address is `<public IP>:21116`, the port the relays
//! already open. hbbs hands each datagram to `Turn::dispatch` first: TURN requests and the
//! ChannelData of known TURN clients go to the TURN server, datagrams from a peer an allocation
//! has sent to go to that allocation, everything else (rendezvous, STUN binding) stays with hbbs.
//! Peers are told apart by their address, which is what a relayed address normally does by port.
//!
//! Credentials follow the TURN REST API (draft-uberti-behave-turn-rest): username
//! `<unix expiry>:<tag>`, password `base64(HMAC-SHA1(secret, username))`. The secret is random per
//! hbbs process and never leaves it: hbbs issues a credential for itself in `PunchHole.turn_server`
//! (over the host's TLS WebSocket) for each WebRTC offer. Clients carry no TURN secret.
//!
//! Abuse limits (a TURN server sends wherever it is told): no relaying to or from private,
//! loopback, link-local, CGNAT, multicast or reserved addresses, IPv4-mapped/embedded forms of
//! those, or the relay's own public address; at most `TURN_MAX_ALLOCATIONS` allocations,
//! `TURN_MAX_ALLOCATIONS_PER_IP` of them per client IP, and `MAX_PEERS` peers per allocation; a per-allocation bandwidth cap; a credential opens new
//! allocations only for `CREDENTIAL_TTL`.

use async_trait::async_trait;
use hbb_common::log;
use tokio::{net::UdpSocket, sync::mpsc};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use turn::allocation::MAX_PEERS;
use turn::auth::{generate_auth_key, AuthHandler};
use turn::relay::RelayAddressGenerator;
use turn::server::config::{ConnConfig, ServerConfig};
use turn::server::Server;
use webrtc_util::Conn;

/// How long a credential handed out by hbbs opens new allocations.
pub const CREDENTIAL_TTL: u64 = 300;
/// After expiry the allocation made with a credential may keep refreshing (same client address
/// only) this long, so a session outlives its credential.
const SESSION_MAX: u64 = 12 * 3600;
const QUEUE: usize = 512;
/// Unauthenticated TURN requests (the first Allocate of each session) per second, all clients.
/// The nonce table (200 000) holds more than six minutes of them, a session needs seconds.
const UNAUTH_PER_SEC: usize = 500;
/// The share of one source ([`source`]) of these, so one sender does not use up everyone's.
/// shortcut: forged sender addresses still can (sessions then take hbbr); stateless nonces would
/// remove the need for a budget, should that ever be abused.
const UNAUTH_PER_SOURCE: u32 = 25;
/// Sources counted per second; past that many only the common budget counts.
const UNAUTH_SOURCES_MAX: usize = 10_000;
/// Client addresses remembered for ChannelData and Send indications: those whose last
/// authenticated request is the most recent (a client refreshes its permissions every few minutes).
const MAX_CLIENTS: usize = 10_000;
/// A peer an allocation has not sent to for this long is no longer routed to it (RFC 5766
/// permission lifetime).
const PEER_TTL: Duration = Duration::from_secs(300);
/// Credentials whose first client address is remembered (one per verified Allocate).
const FIRST_USE_MAX: usize = 100_000;
pub const REALM: &str = "tether";

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn password(secret: &str, username: &str) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret.as_bytes());
    base64::encode(ring::hmac::sign(&key, username.as_bytes()).as_ref())
}

/// A fresh credential pair. Compatible with coturn's `use-auth-secret`.
pub fn credential(secret: &str, tag: &str, now: u64) -> (String, String) {
    let username = format!("{}:{}", now + CREDENTIAL_TTL, tag);
    let pass = password(secret, &username);
    (username, pass)
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{:02X}", b),
        })
        .collect()
}

/// `turn://user:pass@host:port`, the form the core's `get_ice_server_from_url` takes.
pub fn turn_url(host: &str, port: u16, secret: &str, tag: &str) -> String {
    let (u, p) = credential(secret, tag, now_secs());
    format!("turn://{}:{}@{}:{}", pct(&u), pct(&p), host, port)
}

/// Addresses a public TURN relay must never send to or accept from.
pub fn forbidden_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return forbidden_v4(v4);
            }
            let s = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || s[0] & 0xfe00 == 0xfc00 // unique local
                || s[0] & 0xffc0 == 0xfe80 // link local
                || s[0] == 0x2001 && s[1] == 0x0db8 // documentation
                || s[0..6] == [0, 0, 0, 0, 0, 0] // IPv4-compatible (deprecated)
                || s[0] == 0x0064 && s[1] == 0xff9b // NAT64 well-known prefix, embeds any IPv4
                || s[0] == 0x2002 // 6to4, embeds any IPv4
        }
    }
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        || ip.is_documentation()
        || o[0] == 0
        || o[0] >= 240
        || o[0] == 100 && o[1] & 0xc0 == 64 // 100.64.0.0/10 CGNAT
        || o[0] == 192 && o[1] == 0 && o[2] == 0 // 192.0.0.0/24
        || o[0] == 198 && o[1] & 0xfe == 18 // 198.18.0.0/15 benchmarking
}

fn v4(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(a) => match a.ip().to_ipv4_mapped() {
            Some(ip) => SocketAddr::new(IpAddr::V4(ip), a.port()),
            None => addr,
        },
        _ => addr,
    }
}

/// A client as the limits per address count it: an IPv6 client has a whole /64 to send from.
fn source(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(a) if a.to_ipv4_mapped().is_none() => IpAddr::V6((u128::from(a) & (!0 << 64)).into()),
        _ => ip,
    }
}

/// STUN method of a STUN-framed datagram (magic cookie present), `None` for anything else.
fn stun_method(b: &[u8]) -> Option<u16> {
    if b.len() < 20 || b[0] & 0xc0 != 0 || b[4..8] != [0x21, 0x12, 0xA4, 0x42] {
        return None;
    }
    let t = u16::from_be_bytes([b[0], b[1]]);
    Some(((t & 0x3e00) >> 2) | ((t & 0x00e0) >> 1) | (t & 0x000f))
}

/// First STUN attribute of type `typ`: (offset of its header, value).
fn stun_attr(b: &[u8], typ: u16) -> Option<(usize, &[u8])> {
    let mut i = 20;
    while i + 4 <= b.len() {
        let t = u16::from_be_bytes([b[i], b[i + 1]]);
        let n = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if t == typ {
            return b.get(i + 4..i + 4 + n).map(|v| (i, v));
        }
        i += 4 + ((n + 3) & !3);
    }
    None
}


fn is_channel_data(b: &[u8]) -> bool {
    b.len() >= 4 && (0x40..=0x4f).contains(&b[0]) && {
        let n = u16::from_be_bytes([b[2], b[3]]) as usize;
        n + 4 <= b.len() && b.len() <= (n + 4 + 3) & !3
    }
}

/// Validates TURN REST credentials. A credential opens allocations until it expires; after that
/// only the client address that used it first may go on refreshing, up to `SESSION_MAX`.
pub struct RestAuth {
    secret: String,
    /// Username -> (first client address, credential expiry).
    first_use: Mutex<HashMap<String, (SocketAddr, u64)>>,
}

impl RestAuth {
    pub fn new(secret: String) -> Self {
        Self { secret, first_use: Default::default() }
    }

    pub fn check(&self, username: &str, src: SocketAddr, now: u64) -> Result<String, String> {
        let expiry: u64 = username
            .split(':')
            .next()
            .and_then(|e| e.parse().ok())
            .ok_or("malformed username")?;
        if expiry >= now {
            if expiry > now + CREDENTIAL_TTL + 60 {
                return Err("credential lifetime too long".into());
            }
        } else if expiry + SESSION_MAX < now || self.first_use.lock().unwrap().get(username).map(|f| f.0) != Some(src) {
            return Err(format!("expired credential {username}"));
        }
        Ok(password(&self.secret, username))
    }

    /// The username of a STUN request whose MESSAGE-INTEGRITY is valid under this secret.
    fn verified_user(&self, b: &[u8]) -> Option<String> {
        let (at, mac) = stun_attr(b, 0x0008).filter(|(_, v)| v.len() == 20)?;
        let user = std::str::from_utf8(stun_attr(&b[..at], 0x0006)?.1).ok()?;
        let key = generate_auth_key(user, REALM, &password(&self.secret, user));
        // The HMAC covers the message up to the attribute, with the length field ending after it.
        let mut msg = b[..at].to_vec();
        msg[2..4].copy_from_slice(&((at - 20 + 24) as u16).to_be_bytes());
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key);
        ring::hmac::verify(&key, &msg, mac).ok()?;
        Some(user.to_owned())
    }

    /// Remembers the first client address of a credential (verified requests only, see `dispatch`).
    fn record_first_use(&self, username: &str, src: SocketAddr, now: u64) {
        let Some(expiry) = username.split(':').next().and_then(|e| e.parse::<u64>().ok()) else { return };
        if expiry < now {
            return;
        }
        let mut first = self.first_use.lock().unwrap();
        if first.len() >= FIRST_USE_MAX && !first.contains_key(username) {
            first.retain(|_, f| f.1 + SESSION_MAX >= now);
            if first.len() >= FIRST_USE_MAX {
                return; // full of live sessions: this one cannot refresh past its credential
            }
        }
        first.entry(username.to_owned()).or_insert((src, expiry));
    }
}

struct Auth(Arc<Turn>);

impl AuthHandler for Auth {
    fn peer_allowed(&self, peer: SocketAddr) -> bool {
        self.0.allowed(peer)
    }

    fn auth_handle(&self, username: &str, realm: &str, src: SocketAddr) -> Result<Vec<u8>, turn::Error> {
        match self.0.auth.check(username, src, now_secs()) {
            Ok(pass) => Ok(generate_auth_key(username, realm, &pass)),
            Err(e) => {
                log::debug!("TURN auth from {src} refused: {e}");
                Err(turn::Error::Other(e))
            }
        }
    }
}

/// Byte budget per second, refilled continuously. Over budget the datagram is dropped (UDP).
struct Bucket {
    rate: f64,
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn new(rate: usize) -> Mutex<Self> {
        Mutex::new(Self { rate: rate as f64, tokens: rate as f64 / 4., at: Instant::now() })
    }
    fn take(&mut self, n: usize) -> bool {
        let now = Instant::now();
        self.tokens = (self.tokens + now.duration_since(self.at).as_secs_f64() * self.rate).min(self.rate / 4.);
        self.at = now;
        if self.tokens < n as f64 {
            return false;
        }
        self.tokens -= n as f64;
        true
    }
}

type Tx = mpsc::Sender<(Vec<u8>, SocketAddr)>;
type Rx = tokio::sync::Mutex<mpsc::Receiver<(Vec<u8>, SocketAddr)>>;

pub struct TurnConfig {
    /// Name clients reach this hbbs at (RELAY_HOST), used in the handed-out URL.
    pub host: String,
    pub port: u16,
    /// Fixed relay address; otherwise `host` is resolved every minute (DuckDNS follows the VM).
    pub public_ip: Option<Ipv4Addr>,
    pub max_allocations: usize,
    /// Allocations one client IP may hold at a time (a session takes one per side; an office NAT
    /// is one IP for all its hosts).
    pub max_allocations_per_ip: usize,
    /// Per allocation, bytes per second in each direction.
    pub bandwidth: usize,
    /// Lab only: relay to private addresses and to the relay's own address (local and VM tests).
    pub allow_private: bool,
}

impl TurnConfig {
    /// From hbbs's environment: on when `RELAY_HOST` is set, unless `TURN=0`.
    pub fn from_env(port: u16) -> Option<Self> {
        let var = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        if var("TURN").as_deref() == Some("0") {
            return None;
        }
        Some(Self {
            host: var("RELAY_HOST")?,
            port,
            public_ip: var("TURN_PUBLIC_IP").and_then(|v| v.parse().ok()),
            max_allocations: var("TURN_MAX_ALLOCATIONS").and_then(|v| v.parse().ok()).unwrap_or(64),
            max_allocations_per_ip: var("TURN_MAX_ALLOCATIONS_PER_IP").and_then(|v| v.parse().ok()).unwrap_or(16),
            bandwidth: var("TURN_BANDWIDTH_MBPS")
                .and_then(|v| v.parse::<f64>().ok())
                .map_or(4 << 20, |m| (m * 1024. * 1024. / 8.) as usize),
            allow_private: var("TURN_ALLOW_PRIVATE_PEERS").as_deref() == Some("1"),
        })
    }
}

pub struct Turn {
    cfg: TurnConfig,
    secret: String,
    public_ip: AtomicU32,
    /// A duplicate of hbbs's UDP socket, for sending from the TURN tasks.
    sock: Mutex<Option<Arc<UdpSocket>>>,
    control: Tx,
    clients: Mutex<HashMap<SocketAddr, Instant>>,
    /// Client IP ([`source`]) of the request the TURN crate is handling (its read loop handles one at a time),
    /// which `allocate_conn` is not told.
    handling: Mutex<IpAddr>,
    /// Open allocations per client IP.
    per_ip: Mutex<HashMap<IpAddr, usize>>,
    /// Peer address -> (allocation id, its queue, last sent to).
    peers: Mutex<HashMap<SocketAddr, (u64, Tx, Instant)>>,
    auth: RestAuth,
    live: AtomicUsize,
    next_id: AtomicU64,
    server: Mutex<Option<Server>>,
    /// Unauthenticated TURN requests per second (see `dispatch`).
    unauth: Mutex<Bucket>,
    /// ... and of each source in the current second (since when).
    unauth_by_source: Mutex<(Instant, HashMap<IpAddr, u32>)>,
}

static TURN: once_cell::sync::OnceCell<Arc<Turn>> = once_cell::sync::OnceCell::new();

/// The running TURN server, if hbbs started one.
pub fn get() -> Option<&'static Arc<Turn>> {
    TURN.get()
}

impl Turn {
    /// Builds and starts the server; `set_socket` must follow before anything is relayed.
    pub async fn start(cfg: TurnConfig) -> Result<Arc<Self>, turn::Error> {
        let secret = hex(&sodiumoxide::randombytes::randombytes(32));
        let (control, rx) = mpsc::channel(QUEUE);
        let t = Arc::new(Self {
            public_ip: AtomicU32::new(cfg.public_ip.map_or(0, u32::from)),
            cfg,
            secret: secret.clone(),
            sock: Default::default(),
            control,
            clients: Default::default(),
            handling: Mutex::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
            per_ip: Default::default(),
            peers: Default::default(),
            auth: RestAuth::new(secret),
            live: AtomicUsize::new(0),
            next_id: AtomicU64::new(1),
            server: Default::default(),
            unauth: Bucket::new(UNAUTH_PER_SEC),
            unauth_by_source: Mutex::new((Instant::now(), HashMap::new())),
        });
        let server = Server::new(ServerConfig {
            conn_configs: vec![ConnConfig {
                conn: Arc::new(ControlConn { turn: t.clone(), rx: tokio::sync::Mutex::new(rx) }),
                relay_addr_generator: Box::new(Relays(t.clone())),
            }],
            realm: REALM.to_owned(),
            auth_handler: Arc::new(Auth(t.clone())),
            channel_bind_timeout: Duration::from_secs(600),
            alloc_close_notify: None,
        })
        .await?;
        *t.server.lock().unwrap() = Some(server);
        if t.cfg.public_ip.is_none() {
            let w = Arc::downgrade(&t);
            tokio::spawn(async move {
                while let Some(t) = w.upgrade() {
                    match tokio::net::lookup_host((t.cfg.host.as_str(), 0)).await {
                        Ok(mut a) => {
                            if let Some(IpAddr::V4(ip)) = a.find(|a| a.is_ipv4()).map(|a| a.ip()) {
                                if t.public_ip.swap(ip.into(), Ordering::SeqCst) != u32::from(ip) {
                                    log::info!("TURN relay address {ip}");
                                }
                            }
                        }
                        Err(e) => log::warn!("TURN: cannot resolve {}: {e}", t.cfg.host),
                    }
                    drop(t);
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            });
        }
        log::info!(
            "TURN on udp :{} for {} (max {} allocations, {} per client IP, {} Mbit/s each){}",
            t.cfg.port,
            t.cfg.host,
            t.cfg.max_allocations,
            t.cfg.max_allocations_per_ip,
            t.cfg.bandwidth * 8 / 1024 / 1024,
            if t.cfg.allow_private { ", private peers allowed: lab only" } else { "" }
        );
        Ok(t)
    }

    /// Registers the process-wide instance used by `get`.
    pub fn install(t: Arc<Self>) {
        TURN.set(t).ok();
    }

    pub async fn close(&self) {
        let server = self.server.lock().unwrap().take();
        if let Some(s) = server {
            s.close().await.ok();
        }
    }

    /// hbbs's UDP socket (again after hbbs re-created it).
    pub fn set_socket(&self, sock: &UdpSocket) {
        let dup = socket2::SockRef::from(sock).try_clone().and_then(|s| {
            let s: std::net::UdpSocket = s.into();
            s.set_nonblocking(true)?;
            UdpSocket::from_std(s)
        });
        match dup {
            Ok(s) => *self.sock.lock().unwrap() = Some(Arc::new(s)),
            Err(e) => log::error!("TURN: cannot share the UDP socket: {e}"),
        }
    }

    /// Tether metrics: open allocations and the cap.
    pub fn open_allocations(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }
    pub fn max_allocations(&self) -> usize {
        self.cfg.max_allocations
    }

    fn public_ip(&self) -> Option<Ipv4Addr> {
        Some(Ipv4Addr::from(self.public_ip.load(Ordering::SeqCst))).filter(|ip| !ip.is_unspecified())
    }

    /// A `turn://` URL with a fresh credential, or empty while the relay address is unknown.
    pub fn url(&self, tag: &str) -> String {
        if self.public_ip().is_none() || self.sock.lock().unwrap().is_none() {
            return String::new();
        }
        let tag: String = tag.chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect();
        // Unique: two sessions with one credential would count as one client address (`first_use`).
        let tag = tag + &hex(&sodiumoxide::randombytes::randombytes(4));
        turn_url(&self.cfg.host, self.cfg.port, &self.secret, &tag)
    }

    fn allowed(&self, peer: SocketAddr) -> bool {
        let ip = v4(peer).ip();
        // Lab mode (all on one machine) also allows the relay's own address.
        self.cfg.allow_private || (Some(ip) != self.public_ip().map(IpAddr::V4) && !forbidden_peer(ip))
    }

    /// Takes the datagram if it is TURN's; `false` leaves it to hbbs.
    pub fn dispatch(&self, b: &[u8], from: SocketAddr) -> bool {
        let from = v4(from);
        let to_control = match stun_method(b) {
            // The TURN crate stores a nonce for each 401/438 it answers: 200 000 at most in the
            // patched copy (server/patched/turn), where upstream keeps every unused one for good.
            // Requests that are not authenticated are capped, so a flood cannot push the nonces
            // of sessions being set up out of that table.
            Some(3) | Some(4) | Some(8) | Some(9) => {
                if !self.admit(b, from) {
                    crate::metrics::TURN_UNAUTH_DROPPED.inc();
                    return true;
                }
                true
            }
            // Send indications and ChannelData carry no credential: from known clients only.
            Some(6) => self.clients.lock().unwrap().contains_key(&from),
            _ => is_channel_data(b) && self.clients.lock().unwrap().contains_key(&from),
        };
        if to_control {
            crate::metrics::TURN_REQUESTS.inc();
            if self.control.try_send((b.to_vec(), from)).is_err() {
                crate::metrics::TURN_QUEUE_DROPPED.inc();
                log::debug!("TURN control queue full, dropped");
            }
            return true;
        }
        // A peer is the exact address an allocation sent to within PEER_TTL: other sockets behind
        // the same NAT (a host's rendezvous socket) stay with hbbs, and so does anything that
        // parses as a rendezvous message, whatever address an allocation was told to send to.
        let tx = match self.peers.lock().unwrap().get(&from) {
            Some(p) if p.2.elapsed() < PEER_TTL => p.1.clone(),
            _ => return false,
        };
        let rendezvous = hbb_common::protobuf::Message::parse_from_bytes(b)
            .map_or(false, |m: hbb_common::rendezvous_proto::RendezvousMessage| m.union.is_some());
        if rendezvous {
            return false;
        }
        tx.try_send((b.to_vec(), from)).ok();
        true
    }

    /// Whether a TURN request goes on to the server. Authenticated (a valid MESSAGE-INTEGRITY
    /// under a credential `RestAuth::check` still accepts from this address): always, and only
    /// such a request claims its credential's first use and makes its sender a known client.
    /// Anything else (the first Allocate of a session, a bad or expired credential): within its
    /// source's `UNAUTH_PER_SOURCE`, then within `UNAUTH_PER_SEC`.
    fn admit(&self, b: &[u8], from: SocketAddr) -> bool {
        let now = now_secs();
        match self.auth.verified_user(b).filter(|u| self.auth.check(u, from, now).is_ok()) {
            Some(user) => {
                self.auth.record_first_use(&user, from, now);
                self.client(from);
                true
            }
            None => self.source_has_room(from.ip()) && self.unauth.lock().unwrap().take(1),
        }
    }

    fn source_has_room(&self, ip: IpAddr) -> bool {
        let mut s = self.unauth_by_source.lock().unwrap();
        if s.0.elapsed() >= Duration::from_secs(1) {
            *s = (Instant::now(), HashMap::new());
        }
        let ip = source(ip);
        if s.1.len() >= UNAUTH_SOURCES_MAX && !s.1.contains_key(&ip) {
            return true;
        }
        let n = s.1.entry(ip).or_insert(0);
        *n += 1;
        *n <= UNAUTH_PER_SOURCE
    }

    fn client(&self, from: SocketAddr) {
        let mut c = self.clients.lock().unwrap();
        if c.len() >= MAX_CLIENTS && !c.contains_key(&from) {
            // Full: the client heard of longest ago makes room (its Allocate succeeded, so a new
            // one must not be left out).
            if let Some(oldest) = c.iter().min_by_key(|(_, at)| **at).map(|(a, _)| *a) {
                c.remove(&oldest);
            }
        }
        c.insert(from, Instant::now());
    }

    async fn send_to(&self, b: &[u8], to: SocketAddr) -> std::io::Result<usize> {
        let sock = self.sock.lock().unwrap().clone();
        let Some(sock) = sock else { return Ok(b.len()) };
        let to = match (sock.local_addr()?, to) {
            (SocketAddr::V6(_), SocketAddr::V4(a)) => SocketAddr::new(IpAddr::V6(a.ip().to_ipv6_mapped()), a.port()),
            _ => to,
        };
        sock.send_to(b, to).await
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unsupported<T>() -> webrtc_util::Result<T> {
    Err(webrtc_util::Error::Other("not supported".into()))
}

/// The TURN server's listener: what `dispatch` routed to it, answers out of hbbs's socket.
struct ControlConn {
    turn: Arc<Turn>,
    rx: Rx,
}

#[async_trait]
impl Conn for ControlConn {
    async fn connect(&self, _: SocketAddr) -> webrtc_util::Result<()> {
        unsupported()
    }
    async fn recv(&self, _: &mut [u8]) -> webrtc_util::Result<usize> {
        unsupported()
    }
    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        match self.rx.lock().await.recv().await {
            Some((b, from)) => {
                *self.turn.handling.lock().unwrap() = source(from.ip());
                let n = b.len().min(buf.len());
                buf[..n].copy_from_slice(&b[..n]);
                Ok((n, from))
            }
            None => Err(webrtc_util::Error::Other("closed".into())),
        }
    }
    async fn send(&self, _: &[u8]) -> webrtc_util::Result<usize> {
        unsupported()
    }
    async fn send_to(&self, b: &[u8], to: SocketAddr) -> webrtc_util::Result<usize> {
        Ok(self.turn.send_to(b, to).await?)
    }
    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(SocketAddr::new(IpAddr::V4(self.turn.public_ip().unwrap_or(Ipv4Addr::UNSPECIFIED)), self.turn.cfg.port))
    }
    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }
    async fn close(&self) -> webrtc_util::Result<()> {
        Ok(())
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

/// One allocation's relayed side: sends out of hbbs's socket, receives what `dispatch` routes
/// to it, with the peer filter, peer cap and bandwidth cap applied.
struct RelayConn {
    id: u64,
    client: IpAddr,
    turn: Arc<Turn>,
    tx: Tx,
    rx: Rx,
    send: Mutex<Bucket>,
    recv: Mutex<Bucket>,
    closed: AtomicBool,
}

impl RelayConn {
    fn release(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.turn.live.fetch_sub(1, Ordering::SeqCst);
            self.turn.peers.lock().unwrap().retain(|_, p| p.0 != self.id);
            let mut per_ip = self.turn.per_ip.lock().unwrap();
            if let Some(n) = per_ip.get_mut(&self.client) {
                *n -= 1;
                if *n == 0 {
                    per_ip.remove(&self.client);
                }
            }
        }
    }
}

impl Drop for RelayConn {
    fn drop(&mut self) {
        self.release();
    }
}

#[async_trait]
impl Conn for RelayConn {
    async fn connect(&self, _: SocketAddr) -> webrtc_util::Result<()> {
        unsupported()
    }
    async fn recv(&self, _: &mut [u8]) -> webrtc_util::Result<usize> {
        unsupported()
    }
    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        loop {
            let Some((b, from)) = self.rx.lock().await.recv().await else {
                return Err(webrtc_util::Error::Other("closed".into()));
            };
            if !self.turn.allowed(from) {
                continue;
            }
            if !self.recv.lock().unwrap().take(b.len()) {
                crate::metrics::TURN_BANDWIDTH_DROPPED[1].inc();
                continue;
            }
            crate::metrics::TURN_BYTES[1].add(b.len() as u64);
            let n = b.len().min(buf.len());
            buf[..n].copy_from_slice(&b[..n]);
            return Ok((n, from));
        }
    }
    async fn send(&self, _: &[u8]) -> webrtc_util::Result<usize> {
        unsupported()
    }
    async fn send_to(&self, b: &[u8], to: SocketAddr) -> webrtc_util::Result<usize> {
        let to = v4(to);
        if self.closed.load(Ordering::SeqCst) || !self.turn.allowed(to) {
            return Ok(b.len()); // dropped like any lost datagram
        }
        {
            let mut peers = self.turn.peers.lock().unwrap();
            match peers.get_mut(&to) {
                Some(p) if p.0 == self.id || p.2.elapsed() >= PEER_TTL => *p = (self.id, self.tx.clone(), Instant::now()),
                Some(_) => {} // another allocation's live peer keeps it
                None => {
                    peers.retain(|_, p| p.0 != self.id || p.2.elapsed() < PEER_TTL);
                    if peers.values().filter(|p| p.0 == self.id).count() >= MAX_PEERS {
                        return Ok(b.len());
                    }
                    peers.insert(to, (self.id, self.tx.clone(), Instant::now()));
                }
            }
        }
        if !self.send.lock().unwrap().take(b.len()) {
            crate::metrics::TURN_BANDWIDTH_DROPPED[0].inc();
            return Ok(b.len());
        }
        crate::metrics::TURN_BYTES[0].add(b.len() as u64);
        Ok(self.turn.send_to(b, to).await?)
    }
    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(SocketAddr::new(IpAddr::V4(self.turn.public_ip().unwrap_or(Ipv4Addr::UNSPECIFIED)), self.turn.cfg.port))
    }
    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }
    async fn close(&self) -> webrtc_util::Result<()> {
        self.release();
        Ok(())
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

struct Relays(Arc<Turn>);

#[async_trait]
impl RelayAddressGenerator for Relays {
    fn validate(&self) -> Result<(), turn::Error> {
        Ok(())
    }

    async fn allocate_conn(
        &self,
        use_ipv4: bool,
        _requested_port: u16,
    ) -> Result<(Arc<dyn Conn + Send + Sync>, SocketAddr), turn::Error> {
        let t = &self.0;
        let Some(ip) = t.public_ip().filter(|_| use_ipv4) else {
            return Err(turn::Error::Other("IPv4 relays only".into()));
        };
        if t.live.fetch_add(1, Ordering::SeqCst) >= t.cfg.max_allocations {
            crate::metrics::TURN_ALLOCATIONS_REFUSED.inc();
            t.live.fetch_sub(1, Ordering::SeqCst);
            log::warn!("TURN allocation refused: {} allocations open", t.cfg.max_allocations);
            return Err(turn::Error::Other("allocation limit".into()));
        }
        let client = *t.handling.lock().unwrap();
        {
            let mut per_ip = t.per_ip.lock().unwrap();
            let n = per_ip.entry(client).or_insert(0);
            if *n >= t.cfg.max_allocations_per_ip {
                crate::metrics::TURN_ALLOCATIONS_REFUSED.inc();
                t.live.fetch_sub(1, Ordering::SeqCst);
                log::warn!("TURN allocation refused: {} allocations open for {client}", t.cfg.max_allocations_per_ip);
                return Err(turn::Error::Other("allocation limit per client address".into()));
            }
            *n += 1;
        }
        crate::metrics::TURN_ALLOCATIONS.inc();
        let (tx, rx) = mpsc::channel(QUEUE);
        let conn = RelayConn {
            id: t.next_id.fetch_add(1, Ordering::SeqCst),
            client,
            turn: t.clone(),
            tx,
            rx: tokio::sync::Mutex::new(rx),
            send: Bucket::new(t.cfg.bandwidth),
            recv: Bucket::new(t.cfg.bandwidth),
            closed: Default::default(),
        };
        Ok((Arc::new(conn), SocketAddr::new(IpAddr::V4(ip), t.cfg.port)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_filtered() {
        for a in [
            "10.0.0.5", "172.16.1.1", "192.168.1.1", "127.0.0.1", "169.254.169.254", "100.64.0.1",
            "0.0.0.0", "255.255.255.255", "224.0.0.1", "240.0.0.1", "::1", "fe80::1", "fd00::1",
            "::ffff:10.0.0.1", "::ffff:127.0.0.1", "::ffff:169.254.169.254", "64:ff9b::a00:1", "2002:a00:1::",
            "::a00:1", "198.18.0.1",
        ] {
            assert!(forbidden_peer(a.parse().unwrap()), "{a}");
        }
        for a in ["8.8.8.8", "92.5.231.71", "2a01:4f8::1", "::ffff:8.8.8.8", "100.128.0.1"] {
            assert!(!forbidden_peer(a.parse().unwrap()), "{a}");
        }
    }

    #[test]
    fn rest_credentials() {
        let auth = RestAuth::new("0123456789abcdef".into());
        let a: SocketAddr = "203.0.113.7:4000".parse().unwrap();
        let b: SocketAddr = "203.0.113.8:4000".parse().unwrap();
        let (u, p) = credential("0123456789abcdef", "s1", 1000);
        assert_eq!(auth.check(&u, a, 1000).unwrap(), p);
        auth.record_first_use(&u, a, 1000);
        auth.record_first_use(&u, b, 1001); // the first address stays
        assert_ne!(credential("fedcba9876543210", "s1", 1000).1, p);
        // after expiry: the first client keeps refreshing, nobody else gets in
        assert!(auth.check(&u, a, 1000 + CREDENTIAL_TTL + 10).is_ok());
        assert!(auth.check(&u, b, 1000 + CREDENTIAL_TTL + 10).is_err());
        assert!(auth.check(&u, a, 1000 + CREDENTIAL_TTL + SESSION_MAX + 1).is_err());
        // a second socket inside the validity window is accepted (same session)
        assert!(auth.check(&u, b, 1001).is_ok());
        assert!(auth.check("nonsense", a, 1000).is_err());
        assert!(auth.check(&format!("{}:x", 1000 + 86400), a, 1000).is_err());
    }

    #[test]
    fn first_use_is_bounded() {
        let auth = RestAuth::new("0123456789abcdef".into());
        let a: SocketAddr = "203.0.113.7:4000".parse().unwrap();
        for i in 0..FIRST_USE_MAX as u64 {
            auth.record_first_use(&format!("{}:{i}", 1000 + CREDENTIAL_TTL), a, 1000);
        }
        auth.record_first_use("1300:new", a, 1000);
        assert_eq!(auth.first_use.lock().unwrap().len(), FIRST_USE_MAX, "full of live sessions: refused");
        // Past their sessions the old entries make room.
        let later = 1000 + CREDENTIAL_TTL + SESSION_MAX + 1;
        auth.record_first_use(&format!("{}:new", later + 100), a, later);
        assert_eq!(auth.first_use.lock().unwrap().len(), 1);
        auth.record_first_use("10:expired", a, later); // an expired credential claims nothing
        assert_eq!(auth.first_use.lock().unwrap().len(), 1);
    }

    #[test]
    fn url_and_framing() {
        let url = turn_url("tether-desk.duckdns.org", 21116, "0123456789abcdef", "123456789");
        let userinfo = &url["turn://".len()..url.rfind('@').unwrap()];
        assert!(url.ends_with("@tether-desk.duckdns.org:21116"), "{url}");
        assert_eq!(userinfo.matches(':').count(), 1, "{url}");
        assert!(!userinfo.contains(['+', '/', '=']), "{url}");
        // Allocate request header; a rendezvous protobuf whose first byte looks like ChannelData.
        let mut alloc = vec![0x00, 0x03, 0x00, 0x00, 0x21, 0x12, 0xA4, 0x42];
        alloc.extend([0u8; 12]);
        assert_eq!(stun_method(&alloc), Some(3));
        assert_eq!(stun_method(&[0x0a, 0x02, 0x08, 0x01]), None);
        assert!(is_channel_data(&[0x40, 0x00, 0x00, 0x02, 1, 2, 0, 0]));
        assert!(!is_channel_data(&[0x42, 0x10, 0x0a, 0x0e, 1, 2]));
        assert!(stun_attr(&alloc, 0x0008).is_none());
        let mut signed = alloc.clone();
        signed.extend([0x00, 0x19, 0x00, 0x04, 17, 0, 0, 0, 0x00, 0x08, 0x00, 0x14]);
        signed.extend([0u8; 20]);
        assert_eq!(stun_attr(&signed, 0x0008).map(|(at, v)| (at, v.len())), Some((28, 20)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn peers_per_allocation_are_limited() {
        // Allowed peers: MAX_PEERS, which keep working. Peers never relayed to take no place.
        for (allow_private, answered) in [(true, MAX_PEERS), (false, 60)] {
            let (t, client, relay, hbbs_loop) = session(allow_private).await;
            let mut ok = 0;
            for i in 1..=60 {
                ok += relay.send_to(b"x", format!("127.0.1.{i}:9").parse().unwrap()).await.is_ok() as usize;
            }
            assert_eq!(ok, answered);
            relay.send_to(b"x", "127.0.1.1:9".parse().unwrap()).await.expect("an accepted peer was dropped");
            relay.close().await.unwrap();
            client.close().await.unwrap();
            t.close().await;
            hbbs_loop.abort();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn permissions_and_channels_of_an_allocation_are_limited() {
        use turn::allocation::{channel_bind::ChannelBind, permission::Permission, Allocation};
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr = sock.local_addr().unwrap();
        let a = Allocation::new(sock.clone(), sock, addr, Default::default(), Default::default(), Default::default(), None);
        let peer = |i: u32| SocketAddr::new(IpAddr::V4(Ipv4Addr::from(0x0a00_0000 + i)), 1);
        let (mut permissions, mut channels) = (0, 0);
        for i in 0..1000 {
            permissions += a.add_permission(Permission::new(peer(i))).await as usize;
        }
        for i in 0..1000 {
            let one_ip = SocketAddr::new(peer(0).ip(), 1000 + i);
            channels += a.add_channel_bind(ChannelBind::new(turn::proto::channum::ChannelNumber(0x4000 + i), one_ip), Duration::from_secs(60)).await.is_ok() as usize;
        }
        assert_eq!((permissions, channels), (MAX_PEERS, MAX_PEERS));
        assert!(a.add_permission(Permission::new(peer(3))).await, "a refresh at the limit");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_offers_in_one_second_have_their_own_credentials() {
        let t = lab_turn().await;
        t.set_socket(&UdpSocket::bind("127.0.0.1:0").await.unwrap());
        assert_ne!(t.url("123456789"), t.url("123456789"));
        t.close().await;
    }

    /// A TURN server with a client that has an allocation.
    async fn session(allow_private: bool) -> (Arc<Turn>, turn::client::Client, impl Conn, tokio::task::JoinHandle<()>) {
        let hbbs = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = hbbs.local_addr().unwrap().port();
        let t = Turn::start(TurnConfig {
            host: "127.0.0.1".into(),
            port,
            public_ip: Some(Ipv4Addr::LOCALHOST),
            max_allocations: 2,
            max_allocations_per_ip: 16,
            bandwidth: 1 << 20,
            allow_private,
        })
        .await
        .unwrap();
        t.set_socket(&hbbs);
        // hbbs's loop: TURN first, the rest would be rendezvous.
        let t2 = t.clone();
        let hbbs_loop = tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            loop {
                let (n, from) = hbbs.recv_from(&mut buf).await.unwrap();
                t2.dispatch(&buf[..n], from);
            }
        });
        let url = t.url("t");
        let userinfo = url["turn://".len()..].rsplit_once('@').unwrap().0;
        let (user, pass) = userinfo.split_once(':').unwrap();
        let (user, pass) = (percent_decode(user), percent_decode(pass));
        let username = user.clone();
        let client = turn::client::Client::new(turn::client::ClientConfig {
            stun_serv_addr: format!("127.0.0.1:{port}"),
            turn_serv_addr: format!("127.0.0.1:{port}"),
            username: user,
            password: pass,
            realm: REALM.to_owned(),
            software: String::new(),
            rto_in_ms: 0,
            conn: Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap()),
            vnet: None,
        })
        .await
        .unwrap();
        client.listen().await.unwrap();
        let relay = client.allocate().await.unwrap();
        assert_eq!(relay.local_addr().unwrap().port(), port);
        assert_eq!(t.live.load(Ordering::SeqCst), 1);
        // The client's MESSAGE-INTEGRITY verified in dispatch (same check as the TURN crate's).
        assert!(t.auth.first_use.lock().unwrap().contains_key(&username));
        (t, client, relay, hbbs_loop)
    }

    async fn roundtrip(allow_private: bool) -> bool {
        let (t, client, relay, hbbs_loop) = session(allow_private).await;
        let port = t.cfg.port;
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        relay.send_to(b"hi", peer.local_addr().unwrap()).await.unwrap();
        let mut buf = [0u8; 64];
        let got = tokio::time::timeout(Duration::from_millis(500), peer.recv_from(&mut buf)).await;
        let ok = matches!(got, Ok(Ok((2, from))) if from.port() == port);
        if ok {
            for _ in 0..3 {
                peer.send_to(b"back", ("127.0.0.1", port)).await.unwrap();
            }
            let (n, _) = tokio::time::timeout(Duration::from_secs(1), relay.recv_from(&mut buf)).await.unwrap().unwrap();
            assert_eq!(&buf[..n], b"back");
        }
        relay.close().await.unwrap();
        client.close().await.unwrap();
        t.close().await;
        hbbs_loop.abort();
        ok
    }

    fn percent_decode(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    async fn lab_turn() -> Arc<Turn> {
        lab_turn_max(4).await
    }

    async fn lab_turn_max(max_allocations: usize) -> Arc<Turn> {
        Turn::start(TurnConfig {
            host: "127.0.0.1".into(),
            port: 3478,
            public_ip: Some(Ipv4Addr::LOCALHOST),
            max_allocations,
            max_allocations_per_ip: 3,
            bandwidth: 1 << 20,
            allow_private: true, // documentation-range test peers
        })
        .await
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn peer_datagrams_by_exact_address_never_rendezvous() {
        let t = lab_turn().await;
        let (conn, _) = Relays(t.clone()).allocate_conn(true, 0).await.unwrap();
        let peer: SocketAddr = "198.51.100.20:5000".parse().unwrap();
        conn.send_to(b"x", peer).await.unwrap();
        let dtls = [0x17, 0xfe, 0xfd, 0, 1, 2, 3];
        assert!(t.dispatch(&dtls, peer), "the peer's datagram goes to its allocation");
        // Not sent to for PEER_TTL: no longer this allocation's peer.
        t.peers.lock().unwrap().get_mut(&peer).unwrap().2 -= PEER_TTL;
        assert!(!t.dispatch(&dtls, peer), "expired peer still routed to TURN");
        conn.send_to(b"x", peer).await.unwrap();
        assert!(t.dispatch(&dtls, peer));
        // Another socket behind the same NAT (e.g. a host's rendezvous socket) stays with hbbs.
        assert!(!t.dispatch(&dtls, "198.51.100.20:5001".parse().unwrap()), "same IP, other port taken by TURN");
        // A rendezvous message is hbbs's even from the peer's exact address.
        let mut m = hbb_common::rendezvous_proto::RendezvousMessage::new();
        m.set_register_peer(hbb_common::rendezvous_proto::RegisterPeer { id: "123456789".into(), ..Default::default() });
        let rp = hbb_common::protobuf::Message::write_to_bytes(&m).unwrap();
        assert!(!t.dispatch(&rp, peer), "RegisterPeer swallowed by TURN");
        conn.close().await.unwrap();
        t.close().await;
    }

    /// An Allocate request with USERNAME and a MESSAGE-INTEGRITY attribute that is not valid.
    fn bogus_signed_allocate(n: u32) -> Vec<u8> {
        signed_allocate(n, &format!("{}:x", now_secs() + 100), None)
    }

    /// An Allocate request with USERNAME and MESSAGE-INTEGRITY, valid under `secret` if given.
    fn signed_allocate(n: u32, user: &str, secret: Option<&str>) -> Vec<u8> {
        let mut b = vec![0x00, 0x03, 0x00, 0x00, 0x21, 0x12, 0xA4, 0x42];
        b.extend(n.to_be_bytes());
        b.extend([0u8; 8]);
        b.extend([0x00, 0x06]);
        b.extend((user.len() as u16).to_be_bytes());
        b.extend(user.as_bytes());
        while b.len() % 4 != 0 {
            b.push(0);
        }
        let len = (b.len() - 20 + 24) as u16;
        b[2..4].copy_from_slice(&len.to_be_bytes());
        let mac = secret.map_or(vec![0u8; 20], |s| {
            let key = generate_auth_key(user, REALM, &password(s, user));
            let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key);
            ring::hmac::sign(&key, &b).as_ref().to_vec()
        });
        b.extend([0x00, 0x08, 0x00, 0x14]);
        b.extend(mac);
        b
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn invalid_integrity_counts_as_unauthenticated() {
        let t = lab_turn().await;
        let mut passed = 0;
        for i in 0..200u32 {
            let from = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 30)), 10_000 + i as u16);
            passed += t.admit(&bogus_signed_allocate(i), from) as usize;
        }
        // Only what this address's share of the unauthenticated budget let through.
        assert!(passed <= 2 * UNAUTH_PER_SOURCE as usize, "{passed} requests with a bogus MESSAGE-INTEGRITY passed the cap");
        assert!(t.clients.lock().unwrap().is_empty(), "an unauthenticated request made a known client");
        t.close().await;
    }

    /// One sender without credentials (an IPv6 one with its whole /64) does not keep another
    /// client's first Allocate out; the table of senders stays bounded.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_flood_from_one_source_leaves_room_for_others() {
        let t = lab_turn().await;
        for net in ["203.0.113.5", "2001:db8:1:2::"] {
            let flood = |i: u32| match net.parse().unwrap() {
                IpAddr::V6(a) => IpAddr::V6((u128::from(a) + i as u128).into()),
                v4 => v4,
            };
            let passed = (0..5_000).filter(|i| t.admit(&bogus_signed_allocate(*i), SocketAddr::new(flood(*i), 4000))).count();
            assert!(passed <= 4 * UNAUTH_PER_SOURCE as usize, "{passed} from {net}");
        }
        for other in ["198.51.100.45:4000", "[2001:db8:1:3::1]:4000"] {
            assert!(t.admit(&bogus_signed_allocate(1), other.parse().unwrap()), "{other} was kept out");
        }
        for i in 0..UNAUTH_SOURCES_MAX as u32 + 100 {
            t.source_has_room(IpAddr::V4(i.into()));
        }
        assert!(t.unauth_by_source.lock().unwrap().1.len() <= UNAUTH_SOURCES_MAX);
        t.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn expired_credential_is_unauthenticated_except_for_its_session() {
        let t = lab_turn().await;
        let a: SocketAddr = "198.51.100.40:4000".parse().unwrap();
        let b: SocketAddr = "198.51.100.41:4000".parse().unwrap();
        let now = now_secs();
        t.unauth.lock().unwrap().tokens = -1e12; // the unauthenticated budget is used up
        let (user, _) = credential(&t.secret, "s", now);
        assert!(!t.admit(&signed_allocate(1, &user, None), a));
        assert!(t.admit(&signed_allocate(2, &user, Some(&t.secret)), a), "a current credential is not capped");
        assert!(t.clients.lock().unwrap().contains_key(&a));
        // A credential past its expiry still verifies, but opens nothing: capped like no credential.
        let old = format!("{}:old", now - 10);
        assert!(!t.admit(&signed_allocate(3, &old, Some(&t.secret)), b), "an expired credential passed the cap");
        assert!(!t.clients.lock().unwrap().contains_key(&b));
        // ... except from the address whose session it opened, which keeps refreshing under a flood.
        t.auth.first_use.lock().unwrap().insert(old.clone(), (a, now - 10));
        assert!(t.admit(&signed_allocate(4, &old, Some(&t.secret)), a));
        assert!(!t.admit(&signed_allocate(5, &old, Some(&t.secret)), b));
        t.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn known_clients_are_authenticated_and_the_table_prunes_at_its_limit() {
        let t = lab_turn().await;
        let a: SocketAddr = "198.51.100.50:4000".parse().unwrap();
        let mut send = vec![0x00, 0x16, 0x00, 0x00, 0x21, 0x12, 0xA4, 0x42];
        send.extend([0u8; 12]);
        let channel_data = [0x40, 0x00, 0x00, 0x02, 1, 2, 0, 0];
        // Neither a Send indication nor ChannelData makes its sender a client or reaches the server.
        assert!(!t.dispatch(&send, a) && !t.dispatch(&channel_data, a));
        assert!(t.clients.lock().unwrap().is_empty());
        t.client(a); // what an authenticated request does
        assert!(t.dispatch(&send, a) && t.dispatch(&channel_data, a));
        // Exactly full of clients heard of just now: a new one still gets in, for the oldest.
        let oldest: SocketAddr = "198.51.100.51:4000".parse().unwrap();
        {
            let mut c = t.clients.lock().unwrap();
            c.clear();
            c.insert(oldest, Instant::now() - Duration::from_secs(60));
            for i in 1..MAX_CLIENTS {
                c.insert(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(0x0b00_0000 + i as u32)), 1), Instant::now());
            }
        }
        t.client(a);
        let c = t.clients.lock().unwrap();
        assert_eq!(c.len(), MAX_CLIENTS);
        assert!(c.contains_key(&a), "a new client was left out of the full table");
        assert!(!c.contains_key(&oldest));
        drop(c);
        t.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn allocations_per_client_ip_are_limited() {
        let t = lab_turn_max(64).await;
        let relays = Relays(t.clone());
        let (a, b): (IpAddr, IpAddr) = ("198.51.100.60".parse().unwrap(), "198.51.100.61".parse().unwrap());
        *t.handling.lock().unwrap() = a;
        let mut conns = Vec::new();
        for _ in 0..t.cfg.max_allocations_per_ip {
            conns.push(relays.allocate_conn(true, 0).await.unwrap().0);
        }
        assert!(relays.allocate_conn(true, 0).await.is_err(), "one client IP took more than its share");
        assert_eq!(t.live.load(Ordering::SeqCst), t.cfg.max_allocations_per_ip);
        // Another client IP is not affected, and an allocation that ends makes room again.
        *t.handling.lock().unwrap() = b;
        let other = relays.allocate_conn(true, 0).await.unwrap().0;
        *t.handling.lock().unwrap() = a;
        conns.pop().unwrap().close().await.unwrap();
        conns.push(relays.allocate_conn(true, 0).await.unwrap().0);
        drop((conns, other));
        assert!(t.per_ip.lock().unwrap().is_empty());
        t.close().await;
    }

    #[test]
    fn unverified_request_does_not_claim_a_credential() {
        let auth = RestAuth::new("0123456789abcdef".into());
        let a: SocketAddr = "203.0.113.7:4000".parse().unwrap();
        let (u, _) = credential("0123456789abcdef", "s1", 1000);
        // The password lookup happens before MESSAGE-INTEGRITY is checked: it must not record `a`.
        assert!(auth.check(&u, a, 1000).is_ok());
        assert!(auth.check(&u, a, 1000 + CREDENTIAL_TTL + 10).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn relays_on_the_shared_port_only_where_allowed() {
        assert!(roundtrip(true).await, "lab mode relays to 127.0.0.1");
        assert!(!roundtrip(false).await, "a loopback peer must be refused");
    }
}
