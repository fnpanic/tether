//! Tether: Prometheus metrics of hbbs and hbbr (text exposition format 0.0.4), served on
//! `METRICS_ADDR`:`METRICS_PORT` (default 127.0.0.1, hbbs 21123, hbbr 21124; port 0 = off).
//! Labels come from fixed sets only (no peer IDs, IPs or keys); the one exception is the relay
//! name, which comes from hbbs's own `-r` list (bounded by MAX_RELAYS). docs/monitoring.md.
#![allow(dead_code)] // one module for both binaries; each uses its half

use std::fmt::Write as _;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

pub struct Counter(AtomicU64);

impl Counter {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }
    pub fn inc(&self) {
        self.0.fetch_add(1, Relaxed);
    }
    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Relaxed);
    }
    pub fn get(&self) -> u64 {
        self.0.load(Relaxed)
    }
}

pub struct Gauge(AtomicI64);

impl Gauge {
    pub const fn new() -> Self {
        Self(AtomicI64::new(0))
    }
    pub fn inc(&self) {
        self.0.fetch_add(1, Relaxed);
    }
    pub fn dec(&self) {
        self.0.fetch_sub(1, Relaxed);
    }
    pub fn set(&self, v: i64) {
        self.0.store(v, Relaxed);
    }
    pub fn get(&self) -> i64 {
        self.0.load(Relaxed)
    }
}

/// Decrements a gauge when dropped (open connections, sessions).
pub struct Open(&'static Gauge);

impl Open {
    pub fn new(g: &'static Gauge) -> Self {
        g.inc();
        Self(g)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.dec();
    }
}

// ---- hbbs ----

pub const TRANSPORTS: [&str; 3] = ["udp", "tcp", "ws"];
pub fn transport(ws: bool) -> usize {
    if ws { 2 } else { 1 }
}
/// RegisterPeer messages by transport (TRANSPORTS).
pub static REGISTER_PEER: [Counter; 3] = [Counter::new(), Counter::new(), Counter::new()];
/// Open TCP / WebSocket connections to hbbs's rendezvous ports (index transport()).
pub static CONNECTIONS: [Gauge; 3] = [Gauge::new(), Gauge::new(), Gauge::new()];
/// RegisterPk answers by register_pk_response::Result value (0..=8; 1 is unused), 9 = KEY_REFUSED.
pub static REGISTER_PK: [Counter; 10] = [
    Counter::new(), Counter::new(), Counter::new(), Counter::new(), Counter::new(),
    Counter::new(), Counter::new(), Counter::new(), Counter::new(), Counter::new(),
];
const REGISTER_PK_RESULTS: [&str; 10] = [
    "ok", "1", "uuid_mismatch", "id_exists", "too_frequent", "invalid_id_format", "not_support", "server_error", "not_deployed", "key_refused",
];
const KEY_REFUSED: i32 = 1001;
pub fn register_pk(result: i32) {
    if let Some(c) = REGISTER_PK.get(if result == KEY_REFUSED { 9 } else { result as usize }) {
        c.inc();
    }
}

/// Known IDs asked for by another device (host_keys.rs), by RegisterPk.on_refusal of the app.
pub const HOST_KEY_CLIENTS: [&str; 3] = ["old", "quick", "tether"];
const HOST_KEY_RESULTS: [&str; 4] = ["reset", "unproven", "refused", "other_machine"];
static HOST_KEY_CHANGES: [[Counter; 3]; 4] = [
    [Counter::new(), Counter::new(), Counter::new()],
    [Counter::new(), Counter::new(), Counter::new()],
    [Counter::new(), Counter::new(), Counter::new()],
    [Counter::new(), Counter::new(), Counter::new()],
];
pub fn host_key_change(result: &str, client: &str) {
    let r = HOST_KEY_RESULTS.iter().position(|r| *r == result);
    let c = HOST_KEY_CLIENTS.iter().position(|c| *c == client);
    if let (Some(r), Some(c)) = (r, c) {
        HOST_KEY_CHANGES[r][c].inc();
    }
}

pub const PUNCH_OK: usize = 0;
pub const PUNCH_LAN: usize = 1;
pub const PUNCH_OFFLINE: usize = 2;
pub const PUNCH_NOT_EXIST: usize = 3;
pub const PUNCH_KEY_MISMATCH: usize = 4;
const PUNCH_RESULTS: [&str; 5] = ["ok", "lan", "offline", "id_not_exist", "key_mismatch"];
/// PunchHoleRequest outcomes.
pub static PUNCH: [Counter; 5] = [Counter::new(), Counter::new(), Counter::new(), Counter::new(), Counter::new()];
/// RegisterPk refused by the per-IP brute-force guard: [too many requests, too many IDs].
pub static IP_BLOCKED: [Counter; 2] = [Counter::new(), Counter::new()];

/// 1 while hbbs hands out backup relays because no primary is healthy.
pub static FAILOVER: Gauge = Gauge::new();
/// Failover transitions: [to backup, back to primary].
pub static FAILOVER_TRANSITIONS: [Counter; 2] = [Counter::new(), Counter::new()];
pub static RELAY_CHECKS: Counter = Counter::new();

pub const MAX_RELAYS: usize = 16;

#[derive(Default, Clone)]
struct Relay {
    name: String,
    backup: bool,
    healthy: bool,
    sessions: usize,
    assigned: u64,
}

static RELAYS: Mutex<Vec<Relay>> = Mutex::new(Vec::new());

fn relay_slot<'a>(v: &'a mut Vec<Relay>, name: &str) -> Option<&'a mut Relay> {
    if let Some(i) = v.iter().position(|r| r.name == name) {
        return v.get_mut(i);
    }
    if v.len() >= MAX_RELAYS {
        return None;
    }
    v.push(Relay { name: name.to_owned(), ..Default::default() });
    v.last_mut()
}

/// Result of one health round: every configured relay (address, backup) and the healthy ones
/// (address, open sessions, backup).
pub fn relay_check(all: &[(String, bool)], healthy: &[(String, usize, bool)]) {
    RELAY_CHECKS.inc();
    let mut v = RELAYS.lock().unwrap_or_else(|e| e.into_inner());
    for (name, backup) in all {
        if let Some(r) = relay_slot(&mut v, name) {
            let h = healthy.iter().find(|h| &h.0 == name);
            r.backup = *backup;
            r.healthy = h.is_some();
            r.sessions = h.map_or(0, |h| h.1);
        }
    }
}

/// A relay handed out to a pair of peers ("" = none available).
pub fn relay_assigned(name: &str) {
    let mut v = RELAYS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = relay_slot(&mut v, if name.is_empty() { "none" } else { name }) {
        r.assigned += 1;
    }
}

pub fn failover(using_backup: bool) {
    if (FAILOVER.get() == 1) != using_backup {
        FAILOVER_TRANSITIONS[if using_backup { 0 } else { 1 }].inc();
    }
    FAILOVER.set(using_backup as i64);
}

pub static TURN_ALLOCATIONS: Counter = Counter::new();
pub static TURN_ALLOCATIONS_REFUSED: Counter = Counter::new();
/// TURN control requests (Allocate, Refresh, CreatePermission, ChannelBind, Send, ChannelData).
pub static TURN_REQUESTS: Counter = Counter::new();
/// Unauthenticated TURN requests dropped by the rate limit.
pub static TURN_UNAUTH_DROPPED: Counter = Counter::new();
pub static TURN_QUEUE_DROPPED: Counter = Counter::new();
/// Datagrams dropped by an allocation's bandwidth cap: [to peer, from peer].
pub static TURN_BANDWIDTH_DROPPED: [Counter; 2] = [Counter::new(), Counter::new()];
/// Relayed bytes: [to peer, from peer].
pub static TURN_BYTES: [Counter; 2] = [Counter::new(), Counter::new()];

/// Values hbbs reads at scrape time.
pub struct HbbsNow {
    pub peers_online: usize,
    pub peers_in_memory: usize,
    pub tcp_signalling: usize,
    pub turn_enabled: bool,
    pub turn_open: usize,
    pub turn_max: usize,
}

/// Tether release push (docs/update-design.md): G read from tether-api's `release-generation`.
pub static RELEASE_GENERATION: Gauge = Gauge::new();
/// ReleaseHint frames sent: [0] after a change of G, [1] right after a host registered.
pub static RELEASE_HINTS: [Counter; 2] = [Counter::new(), Counter::new()];
/// Registered WebSocket hosts that got the current G (reset when G changes).
pub static RELEASE_HINT_PEERS: Gauge = Gauge::new();

pub fn render_hbbs(now: &HbbsNow) -> String {
    let mut o = String::new();
    header(&mut o, "hbbs_release_generation", "gauge", "Release generation G pushed to hosts (tether-api release-generation; 0 = none).");
    sample(&mut o, "hbbs_release_generation", "", RELEASE_GENERATION.get() as f64);
    header(&mut o, "hbbs_release_hints_sent_total", "counter", "ReleaseHint frames sent to registered WebSocket hosts (reason change: G changed; register: after a registration).");
    sample(&mut o, "hbbs_release_hints_sent_total", "reason=\"change\"", RELEASE_HINTS[0].get() as f64);
    sample(&mut o, "hbbs_release_hints_sent_total", "reason=\"register\"", RELEASE_HINTS[1].get() as f64);
    header(&mut o, "hbbs_release_hint_peers_notified", "gauge", "Registered WebSocket hosts that got the current release generation.");
    sample(&mut o, "hbbs_release_hint_peers_notified", "", RELEASE_HINT_PEERS.get() as f64);
    header(&mut o, "hbbs_peers_online", "gauge", "Hosts registered within the last 30 s (REG_TIMEOUT).");
    sample(&mut o, "hbbs_peers_online", "", now.peers_online as f64);
    header(&mut o, "hbbs_peers_signalling", "gauge", "Online hosts by signalling path: tcp = over a TCP or WebSocket connection, udp = the rest.");
    sample(&mut o, "hbbs_peers_signalling", "transport=\"tcp_ws\"", now.tcp_signalling as f64);
    sample(&mut o, "hbbs_peers_signalling", "transport=\"udp\"", now.peers_online.saturating_sub(now.tcp_signalling) as f64);
    header(&mut o, "hbbs_peers_in_memory", "gauge", "Peers held in memory (online or not).");
    sample(&mut o, "hbbs_peers_in_memory", "", now.peers_in_memory as f64);
    header(&mut o, "hbbs_connections", "gauge", "Open connections to the rendezvous ports.");
    for i in 1..3 {
        sample(&mut o, "hbbs_connections", &format!("transport=\"{}\"", TRANSPORTS[i]), CONNECTIONS[i].get() as f64);
    }
    header(&mut o, "hbbs_register_peer_total", "counter", "RegisterPeer messages received.");
    for (i, t) in TRANSPORTS.iter().enumerate() {
        sample(&mut o, "hbbs_register_peer_total", &format!("transport=\"{t}\""), REGISTER_PEER[i].get() as f64);
    }
    header(&mut o, "hbbs_register_pk_total", "counter", "RegisterPk answers by result.");
    for (i, r) in REGISTER_PK_RESULTS.iter().enumerate() {
        if i != 1 {
            sample(&mut o, "hbbs_register_pk_total", &format!("result=\"{r}\""), REGISTER_PK[i].get() as f64);
        }
    }
    header(&mut o, "hbbs_host_key_changes_total", "counter", "Devices that asked for a known ID with another key or machine (reset = allowed by an administrator, unproven = accepted while counting).");
    for (r, counts) in HOST_KEY_RESULTS.iter().zip(&HOST_KEY_CHANGES) {
        for (c, n) in HOST_KEY_CLIENTS.iter().zip(counts) {
            sample(&mut o, "hbbs_host_key_changes_total", &format!("result=\"{r}\",client=\"{c}\""), n.get() as f64);
        }
    }
    header(&mut o, "hbbs_punch_hole_total", "counter", "PunchHoleRequest outcomes (ok = punch hole sent, lan = local address fetch).");
    for (i, r) in PUNCH_RESULTS.iter().enumerate() {
        sample(&mut o, "hbbs_punch_hole_total", &format!("result=\"{r}\""), PUNCH[i].get() as f64);
    }
    header(&mut o, "hbbs_ip_blocked_total", "counter", "RegisterPk refused by the per-IP brute-force guard.");
    sample(&mut o, "hbbs_ip_blocked_total", "reason=\"rate\"", IP_BLOCKED[0].get() as f64);
    sample(&mut o, "hbbs_ip_blocked_total", "reason=\"ids\"", IP_BLOCKED[1].get() as f64);

    header(&mut o, "hbbs_relay_failover", "gauge", "1 while no primary relay is healthy and backups are handed out.");
    sample(&mut o, "hbbs_relay_failover", "", FAILOVER.get() as f64);
    header(&mut o, "hbbs_relay_failover_transitions_total", "counter", "Switches between primary and backup relays.");
    sample(&mut o, "hbbs_relay_failover_transitions_total", "to=\"backup\"", FAILOVER_TRANSITIONS[0].get() as f64);
    sample(&mut o, "hbbs_relay_failover_transitions_total", "to=\"primary\"", FAILOVER_TRANSITIONS[1].get() as f64);
    header(&mut o, "hbbs_relay_checks_total", "counter", "Relay health rounds (every 3 s with more than one relay).");
    sample(&mut o, "hbbs_relay_checks_total", "", RELAY_CHECKS.get() as f64);
    let relays = RELAYS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    header(&mut o, "hbbs_relay_healthy", "gauge", "1 if the relay passed the last health check.");
    for r in relays.iter().filter(|r| r.name != "none") {
        let l = relay_labels(r);
        sample(&mut o, "hbbs_relay_healthy", &l, r.healthy as u8 as f64);
    }
    header(&mut o, "hbbs_relay_sessions", "gauge", "Open sessions the relay reported in the last health check.");
    for r in relays.iter().filter(|r| r.name != "none") {
        sample(&mut o, "hbbs_relay_sessions", &relay_labels(r), r.sessions as f64);
    }
    header(&mut o, "hbbs_relay_assigned_total", "counter", "Relay handed out to a pair of peers (relay=\"none\": none available).");
    for r in relays.iter() {
        sample(&mut o, "hbbs_relay_assigned_total", &relay_labels(r), r.assigned as f64);
    }

    header(&mut o, "hbbs_turn_enabled", "gauge", "1 if hbbs runs the TURN server.");
    sample(&mut o, "hbbs_turn_enabled", "", now.turn_enabled as u8 as f64);
    header(&mut o, "hbbs_turn_allocations", "gauge", "Open TURN allocations.");
    sample(&mut o, "hbbs_turn_allocations", "", now.turn_open as f64);
    header(&mut o, "hbbs_turn_allocations_max", "gauge", "TURN_MAX_ALLOCATIONS.");
    sample(&mut o, "hbbs_turn_allocations_max", "", now.turn_max as f64);
    header(&mut o, "hbbs_turn_allocations_total", "counter", "TURN allocations made.");
    sample(&mut o, "hbbs_turn_allocations_total", "", TURN_ALLOCATIONS.get() as f64);
    header(&mut o, "hbbs_turn_allocations_refused_total", "counter", "TURN allocations refused at TURN_MAX_ALLOCATIONS or the limit per client IP.");
    sample(&mut o, "hbbs_turn_allocations_refused_total", "", TURN_ALLOCATIONS_REFUSED.get() as f64);
    header(&mut o, "hbbs_turn_requests_total", "counter", "TURN control datagrams (requests and channel data) taken.");
    sample(&mut o, "hbbs_turn_requests_total", "", TURN_REQUESTS.get() as f64);
    header(&mut o, "hbbs_turn_dropped_total", "counter", "TURN datagrams dropped: unauthenticated over the rate limit, control queue full, bandwidth cap.");
    sample(&mut o, "hbbs_turn_dropped_total", "reason=\"unauth_rate\"", TURN_UNAUTH_DROPPED.get() as f64);
    sample(&mut o, "hbbs_turn_dropped_total", "reason=\"queue_full\"", TURN_QUEUE_DROPPED.get() as f64);
    sample(&mut o, "hbbs_turn_dropped_total", "reason=\"bandwidth_to_peer\"", TURN_BANDWIDTH_DROPPED[0].get() as f64);
    sample(&mut o, "hbbs_turn_dropped_total", "reason=\"bandwidth_from_peer\"", TURN_BANDWIDTH_DROPPED[1].get() as f64);
    header(&mut o, "hbbs_turn_bytes_total", "counter", "Bytes relayed by TURN allocations.");
    sample(&mut o, "hbbs_turn_bytes_total", "direction=\"to_peer\"", TURN_BYTES[0].get() as f64);
    sample(&mut o, "hbbs_turn_bytes_total", "direction=\"from_peer\"", TURN_BYTES[1].get() as f64);
    common(&mut o);
    o
}

fn relay_labels(r: &Relay) -> String {
    let name: String = r.name.chars().filter(|c| !matches!(c, '"' | '\\' | '\n')).take(128).collect();
    format!("relay=\"{name}\",role=\"{}\"", if r.backup { "backup" } else { "primary" })
}

// ---- hbbr ----

/// Relay requests waiting for their peer.
pub static PAIR_WAITING: Gauge = Gauge::new();
/// Waiting relay requests whose peer never came (30 s).
pub static PAIR_TIMEOUTS: Counter = Counter::new();
/// New relay requests refused while draining.
pub static PAIR_REFUSED_DRAINING: Counter = Counter::new();
/// Pairs made by transport: [tcp (both raw), ws (either side WebSocket)].
pub static PAIRED: [Counter; 2] = [Counter::new(), Counter::new()];
/// Open sessions by transport, as PAIRED.
pub static RELAY_SESSIONS: [Gauge; 2] = [Gauge::new(), Gauge::new()];
/// Bytes relayed (each byte is received from one side and sent to the other once).
pub static RELAY_BYTES: Counter = Counter::new();
/// Sessions slowed to LIMIT_SPEED after exceeding the downgrade threshold.
pub static DOWNGRADES: Counter = Counter::new();
/// Connections or sessions closed because the IP is on the blocklist.
pub static BLOCKED: Counter = Counter::new();
/// Connections closed by a limit (LIMITS; relay_stream.rs).
pub static LIMITED: [Counter; 2] = [Counter::new(), Counter::new()];
const LIMITS: [&str; 2] = ["address", "stalled"];

pub fn render_hbbr(draining: bool) -> String {
    let mut o = String::new();
    header(&mut o, "hbbr_sessions", "gauge", "Paired sessions being relayed.");
    sample(&mut o, "hbbr_sessions", "transport=\"tcp\"", RELAY_SESSIONS[0].get() as f64);
    sample(&mut o, "hbbr_sessions", "transport=\"ws\"", RELAY_SESSIONS[1].get() as f64);
    header(&mut o, "hbbr_pairs_total", "counter", "Relay requests paired with their peer.");
    sample(&mut o, "hbbr_pairs_total", "transport=\"tcp\"", PAIRED[0].get() as f64);
    sample(&mut o, "hbbr_pairs_total", "transport=\"ws\"", PAIRED[1].get() as f64);
    header(&mut o, "hbbr_pair_waiting", "gauge", "Relay requests waiting for their peer.");
    sample(&mut o, "hbbr_pair_waiting", "", PAIR_WAITING.get() as f64);
    header(&mut o, "hbbr_pair_timeouts_total", "counter", "Relay requests whose peer did not come within 30 s.");
    sample(&mut o, "hbbr_pair_timeouts_total", "", PAIR_TIMEOUTS.get() as f64);
    header(&mut o, "hbbr_pair_refused_draining_total", "counter", "New relay requests refused while draining.");
    sample(&mut o, "hbbr_pair_refused_draining_total", "", PAIR_REFUSED_DRAINING.get() as f64);
    header(&mut o, "hbbr_relayed_bytes_total", "counter", "Bytes relayed between the two sides of all sessions.");
    sample(&mut o, "hbbr_relayed_bytes_total", "", RELAY_BYTES.get() as f64);
    header(&mut o, "hbbr_downgrades_total", "counter", "Sessions slowed to LIMIT_SPEED by the bandwidth limiter.");
    sample(&mut o, "hbbr_downgrades_total", "", DOWNGRADES.get() as f64);
    header(&mut o, "hbbr_blocked_total", "counter", "Connections or sessions closed for a blocklisted IP.");
    sample(&mut o, "hbbr_blocked_total", "", BLOCKED.get() as f64);
    header(&mut o, "hbbr_limited_total", "counter", "Connections closed by a limit: too many from one address, receiver stalled.");
    for (n, limit) in LIMITED.iter().zip(LIMITS) {
        sample(&mut o, "hbbr_limited_total", &format!("limit=\"{limit}\""), n.get() as f64);
    }
    header(&mut o, "hbbr_draining", "gauge", "1 while hbbr drains (stopping, takes no new sessions).");
    sample(&mut o, "hbbr_draining", "", draining as u8 as f64);
    common(&mut o);
    o
}

// ---- shared ----

fn header(o: &mut String, name: &str, typ: &str, help: &str) {
    let _ = writeln!(o, "# HELP {name} {help}\n# TYPE {name} {typ}");
}

fn sample(o: &mut String, name: &str, labels: &str, v: f64) {
    if labels.is_empty() {
        let _ = writeln!(o, "{name} {v}");
    } else {
        let _ = writeln!(o, "{name}{{{labels}}} {v}");
    }
}

fn common(o: &mut String) {
    header(o, "tether_build_info", "gauge", "Build version.");
    sample(o, "tether_build_info", &format!("version=\"{}\"", crate::common::BUILD), 1.);
    process(o);
}

/// Clock ticks per second of /proc/self/stat (USER_HZ), read once; 100 if sysconf fails.
fn clk_tck() -> f64 {
    static HZ: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    #[cfg(unix)]
    let ticks = || unsafe { hbb_common::libc::sysconf(hbb_common::libc::_SC_CLK_TCK) } as i64;
    #[cfg(not(unix))]
    let ticks = || -1i64;
    *HZ.get_or_init(|| hz_or_default(ticks()))
}

fn hz_or_default(ticks: i64) -> f64 {
    if ticks > 0 { ticks as f64 } else { 100. }
}

/// process_* metrics from /proc/self, named like the Prometheus client libraries do.
pub fn process(o: &mut String) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |k: &str| {
        status.lines().find_map(|l| l.strip_prefix(k)?.split_whitespace().next()?.parse::<f64>().ok())
    };
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // Fields after "(comm) ": index 0 is field 3 (state); utime = 14, stime = 15, starttime = 22.
    let f: Vec<f64> = stat.rsplit_once(") ").map_or(vec![], |(_, r)| r.split(' ').map(|x| x.parse().unwrap_or(0.)).collect());
    let at = |n: usize| f.get(n - 3).copied().unwrap_or(0.);
    let btime = std::fs::read_to_string("/proc/stat")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("btime ")?.trim().parse::<f64>().ok())
        .unwrap_or(0.);
    let fds = std::fs::read_dir("/proc/self/fd").map_or(0, |d| d.count());
    let max_fds = std::fs::read_to_string("/proc/self/limits")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("Max open files")?.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or(0.);
    for (name, typ, help, v) in [
        ("process_cpu_seconds_total", "counter", "User and system CPU time spent in seconds.", (at(14) + at(15)) / clk_tck()),
        ("process_resident_memory_bytes", "gauge", "Resident memory size in bytes.", field("VmRSS:").unwrap_or(0.) * 1024.),
        ("process_virtual_memory_bytes", "gauge", "Virtual memory size in bytes.", field("VmSize:").unwrap_or(0.) * 1024.),
        ("process_threads", "gauge", "Number of OS threads.", field("Threads:").unwrap_or(0.)),
        ("process_open_fds", "gauge", "Number of open file descriptors.", fds as f64),
        ("process_max_fds", "gauge", "Maximum number of open file descriptors.", max_fds),
        ("process_start_time_seconds", "gauge", "Start time of the process since unix epoch in seconds.", btime + at(22) / clk_tck()),
    ] {
        header(o, name, typ, help);
        sample(o, name, "", v);
    }
}

/// Serves `GET /metrics` with `render()` on METRICS_ADDR:METRICS_PORT (default 127.0.0.1 and
/// `default_port`; port 0 = off). Never bind it to a public address: docs/monitoring.md.
pub async fn serve<F, Fut>(default_port: u16, render: F)
where
    F: Fn() -> Fut + Send + Sync + Clone + 'static,
    Fut: std::future::Future<Output = String> + Send,
{
    use hbb_common::tokio::io::{AsyncReadExt, AsyncWriteExt};
    let port: u16 = std::env::var("METRICS_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(default_port);
    if port == 0 {
        return;
    }
    let addr = std::env::var("METRICS_ADDR").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "127.0.0.1".into());
    let listener = match hbb_common::tokio::net::TcpListener::bind((addr.trim(), port)).await {
        Ok(l) => l,
        Err(err) => {
            hbb_common::log::error!("metrics endpoint on {addr}:{port} failed: {err}");
            return;
        }
    };
    hbb_common::log::info!("Metrics endpoint on http://{addr}:{port}/metrics");
    while let Ok((mut stream, _)) = listener.accept().await {
        let render = render.clone();
        hbb_common::tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            let n = match hbb_common::timeout(2_000, stream.read(&mut buf)).await {
                Ok(Ok(n)) => n,
                _ => return,
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let (code, body) = if path.split('?').next() == Some("/metrics") {
                ("200 OK", render().await)
            } else {
                ("404 Not Found", "not found\n".to_owned())
            };
            let res = format!(
                "HTTP/1.1 {code}\r\nContent-Type: text/plain; version=0.0.4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(res.as_bytes()).await.ok();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_ticks_from_sysconf_or_100() {
        assert_eq!(hz_or_default(250), 250.);
        assert_eq!(hz_or_default(-1), 100.); // sysconf error
        assert_eq!(hz_or_default(0), 100.);
        assert!(clk_tck() > 0.);
    }

    fn value(text: &str, series: &str) -> f64 {
        text.lines()
            .find_map(|l| l.strip_prefix(series)?.strip_prefix(' ')?.parse().ok())
            .unwrap_or_else(|| panic!("{series} missing in\n{text}"))
    }

    fn now() -> HbbsNow {
        HbbsNow { peers_online: 5, peers_in_memory: 9, tcp_signalling: 2, turn_enabled: true, turn_open: 1, turn_max: 64 }
    }

    // Statics are shared by the tests of this module: each test uses its own series.
    #[test]
    fn hbbs_counters_move_and_render() {
        let before = render_hbbs(&now());
        PUNCH[PUNCH_OFFLINE].inc();
        register_pk(4);
        register_pk(KEY_REFUSED);
        host_key_change("unproven", "old");
        register_pk(99); // out of range: ignored
        REGISTER_PEER[transport(true)].inc();
        TURN_BYTES[1].add(1500);
        let after = render_hbbs(&now());
        for s in [
            "hbbs_punch_hole_total{result=\"offline\"}",
            "hbbs_register_pk_total{result=\"too_frequent\"}",
            "hbbs_register_pk_total{result=\"key_refused\"}",
            "hbbs_register_peer_total{transport=\"ws\"}",
        ] {
            assert_eq!(value(&after, s), value(&before, s) + 1., "{s}");
        }
        // Other tests of the crate count here too.
        assert!(value(&after, "hbbs_host_key_changes_total{result=\"unproven\",client=\"old\"}") >= 1.);
        assert_eq!(value(&after, "hbbs_turn_bytes_total{direction=\"from_peer\"}"), value(&before, "hbbs_turn_bytes_total{direction=\"from_peer\"}") + 1500.);
        assert_eq!(value(&after, "hbbs_peers_signalling{transport=\"udp\"}"), 3.);
        assert_eq!(value(&after, "hbbs_turn_allocations_max"), 64.);
        assert!(value(&after, "process_resident_memory_bytes") > 0.);
        assert!(value(&after, "process_open_fds") > 0.);
        assert!(value(&after, "process_start_time_seconds") > 1.6e9);
        // Every sample line belongs to a declared metric.
        for l in after.lines().filter(|l| !l.starts_with('#')) {
            let name = l.split(['{', ' ']).next().unwrap();
            assert!(after.contains(&format!("# TYPE {name} ")), "undeclared {name}");
        }
    }

    #[test]
    fn relays_health_assignment_and_failover() {
        let all = vec![("a.example".to_owned(), false), ("b.example".to_owned(), true)];
        relay_check(&all, &[("a.example".into(), 3, false), ("b.example".into(), 0, true)]);
        relay_assigned("a.example");
        relay_assigned("a.example");
        relay_assigned("");
        let t = render_hbbs(&now());
        assert_eq!(value(&t, "hbbs_relay_healthy{relay=\"a.example\",role=\"primary\"}"), 1.);
        assert_eq!(value(&t, "hbbs_relay_sessions{relay=\"a.example\",role=\"primary\"}"), 3.);
        assert_eq!(value(&t, "hbbs_relay_assigned_total{relay=\"a.example\",role=\"primary\"}"), 2.);
        assert_eq!(value(&t, "hbbs_relay_assigned_total{relay=\"none\",role=\"primary\"}"), 1.);
        relay_check(&all, &[("b.example".into(), 0, true)]);
        failover(true);
        failover(true); // no new transition
        let t = render_hbbs(&now());
        assert_eq!(value(&t, "hbbs_relay_healthy{relay=\"a.example\",role=\"primary\"}"), 0.);
        assert_eq!(value(&t, "hbbs_relay_failover"), 1.);
        assert_eq!(value(&t, "hbbs_relay_failover_transitions_total{to=\"backup\"}"), 1.);
        failover(false);
        let t = render_hbbs(&now());
        assert_eq!(value(&t, "hbbs_relay_failover_transitions_total{to=\"primary\"}"), 1.);
        // The label set stays bounded whatever names come in.
        for i in 0..100 {
            relay_assigned(&format!("r{i}"));
        }
        assert!(RELAYS.lock().unwrap().len() <= MAX_RELAYS);
    }

    #[test]
    fn hbbr_render() {
        {
            let _s = Open::new(&RELAY_SESSIONS[1]);
            PAIRED[1].inc();
            RELAY_BYTES.add(10);
            let t = render_hbbr(true);
            assert_eq!(value(&t, "hbbr_sessions{transport=\"ws\"}"), 1.);
            assert_eq!(value(&t, "hbbr_pairs_total{transport=\"ws\"}"), 1.);
            assert_eq!(value(&t, "hbbr_relayed_bytes_total"), 10.);
            assert_eq!(value(&t, "hbbr_draining"), 1.);
        }
        assert_eq!(value(&render_hbbr(false), "hbbr_sessions{transport=\"ws\"}"), 0.);
    }

    #[test]
    fn serves_metrics_on_localhost_only() {
        hbb_common::tokio::runtime::Runtime::new().unwrap().block_on(async {
            use hbb_common::tokio::io::{AsyncReadExt, AsyncWriteExt};
            // Free port, then serve on it (METRICS_PORT is read by serve; this test owns it).
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            std::env::set_var("METRICS_PORT", port.to_string());
            hbb_common::tokio::spawn(serve(1, || async { render_hbbr(false) }));
            let mut got = String::new();
            for _ in 0..50 {
                hbb_common::tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                if let Ok(mut s) = hbb_common::tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                    s.write_all(b"GET /metrics HTTP/1.1\r\n\r\n").await.unwrap();
                    s.read_to_string(&mut got).await.ok();
                    break;
                }
            }
            assert!(got.starts_with("HTTP/1.1 200 OK"), "{got}");
            assert!(got.contains("# TYPE hbbr_sessions gauge"));
        });
    }
}
