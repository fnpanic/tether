//! Tether server load generator (docs/scaling.md). One process, several modes; every mode prints a
//! JSON line per report interval and a final summary line.
//!
//!   tether-load mode=hosts url=ws://127.0.0.1:21118|tcp://127.0.0.1:21116|udp://127.0.0.1:21116
//!               n=10000 rate=500 seconds=120 ips=250 key=<hbbs pub key> [probe=10] [viewer=ws://...]
//!     n hosts register like the Tether client (RegisterPk; over WebSocket a ping every second and
//!     the empty-frame heartbeat echoed; over TCP/UDP RegisterPeer every 12 s), from `ips` loopback
//!     source addresses (127.1.x.y, i.e. hosts behind NATs). `probe` viewers per second ask hbbs
//!     for a random registered host (PunchHoleRequest over `viewer`, default `url`); the host gets
//!     PunchHole and answers RelayResponse through hbbs, as a real host does.
//!     Reports registration latency and refusals, ping RTT (the client drops a WebSocket after 3 s
//!     of silence), PunchHole and RelayResponse latency.
//!   tether-load mode=relay url=ws://127.0.0.1:21119 pairs=500 kbps=1000 up_kbps=50 fps=30
//!               seconds=60 rate=100 key=<key>
//!     pairs host/viewer pairs at hbbr (RequestRelay with a shared uuid), host->viewer `kbps` in
//!     `fps` frames, viewer->host `up_kbps`; reports throughput, frame latency and stalls.
//!   tether-load mode=api addr=127.0.0.1:21120 devices=10000 period=900 seconds=120 ips=200 conns=32
//!     each device once per `period` s: GET /api/server-keys, GET /api/policy (If-None-Match),
//!     POST /api/heartbeat, X-Forwarded-For from `ips` addresses (tether-api trusts it from
//!     loopback, as from Caddy); `burst=1` puts every device's cycle into the first `period` s.
//!   tether-load mode=get addr=127.0.0.1:8080 path=/download/x.exe conns=50 seconds=60 [kbps=0]
//!     `conns` clients download `path` over and over (kbps > 0: each reads at most that fast).
use hbb_common::{
    bytes::{Bytes, BytesMut},
    bytes_codec::BytesCodec,
    futures_util::{SinkExt, StreamExt},
    protobuf::Message as _,
    rendezvous_proto::*,
    tokio::{
        self,
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpSocket, TcpStream, UdpSocket},
        sync::Mutex,
        time::{interval, sleep, timeout, Duration, Instant},
    },
    tokio_util::codec::Framed,
};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        Arc, OnceLock,
    },
};
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<TcpStream>;
type Error = Box<dyn std::error::Error + Send + Sync>;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

// ------------------------------------------------------------------ histogram

/// Latency histogram, 0.1 ms buckets to 10 ms, 1 ms to 100 ms, 10 ms to 1 s, 100 ms to 60 s.
struct Hist(Vec<AtomicU64>);

impl Hist {
    const N: usize = 100 + 90 + 90 + 590;
    fn new() -> Self {
        Hist((0..Self::N).map(|_| AtomicU64::new(0)).collect())
    }
    fn idx(us: u64) -> usize {
        match us {
            0..=9_999 => (us / 100) as usize,
            10_000..=99_999 => 100 + ((us - 10_000) / 1_000) as usize,
            100_000..=999_999 => 190 + ((us - 100_000) / 10_000) as usize,
            _ => (280 + ((us - 1_000_000) / 100_000) as usize).min(Self::N - 1),
        }
    }
    fn upper_ms(i: usize) -> f64 {
        match i {
            0..=99 => (i + 1) as f64 * 0.1,
            100..=189 => 10.0 + (i - 99) as f64,
            190..=279 => 100.0 + (i - 189) as f64 * 10.0,
            _ => 1000.0 + (i - 279) as f64 * 100.0,
        }
    }
    fn add(&self, d: Duration) {
        self.0[Self::idx(d.as_micros() as u64)].fetch_add(1, Relaxed);
    }
    /// (count, p50, p99, max) in ms, and resets the histogram.
    fn take(&self) -> serde_json::Value {
        let v: Vec<u64> = self.0.iter().map(|a| a.swap(0, Relaxed)).collect();
        let n: u64 = v.iter().sum();
        let q = |p: f64| {
            let want = ((n as f64) * p).ceil().max(1.0) as u64;
            let mut acc = 0;
            for (i, c) in v.iter().enumerate() {
                acc += c;
                if acc >= want {
                    return Self::upper_ms(i);
                }
            }
            0.0
        };
        let max = v.iter().rposition(|c| *c > 0).map_or(0.0, Self::upper_ms);
        serde_json::json!({"n": n, "p50": q(0.5), "p99": q(0.99), "max": max})
    }
}

fn t0() -> Instant {
    static T0: OnceLock<Instant> = OnceLock::new();
    *T0.get_or_init(Instant::now)
}

fn now_us() -> u64 {
    t0().elapsed().as_micros() as u64
}

/// Loopback source address number `i` (127.1.0.1, 127.1.0.2, ...): Linux answers on all of 127/8.
fn src_ip(base: u8, i: usize) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(127, base, (i / 250) as u8, (i % 250 + 1) as u8))
}

async fn tcp_from(src: IpAddr, dst: &str) -> Result<TcpStream, Error> {
    let dst: SocketAddr = tokio::net::lookup_host(dst).await?.find(|a| a.is_ipv4()).ok_or("no IPv4 address")?;
    let s = TcpSocket::new_v4()?;
    s.bind(SocketAddr::new(src, 0))?;
    let t = timeout(Duration::from_secs(10), s.connect(dst)).await??;
    t.set_nodelay(true)?;
    Ok(t)
}

async fn ws_from(src: IpAddr, url: &str) -> Result<Ws, Error> {
    let rest = url.strip_prefix("ws://").ok_or("ws:// only")?;
    let host = rest.split('/').next().unwrap_or(rest);
    let tcp = tcp_from(src, host).await?;
    let (ws, _) = timeout(Duration::from_secs(10), tokio_tungstenite::client_async(url, tcp)).await??;
    Ok(ws)
}

fn bin(msg: &RendezvousMessage) -> Vec<u8> {
    msg.write_to_bytes().unwrap_or_default()
}

fn parse(b: &[u8]) -> Option<rendezvous_message::Union> {
    RendezvousMessage::parse_from_bytes(b).ok()?.union
}

fn register_pk(id: &str, i: usize) -> Vec<u8> {
    let mut pk = [0u8; 32];
    pk[..8].copy_from_slice(&(i as u64).to_le_bytes());
    let mut m = RendezvousMessage::new();
    m.set_register_pk(RegisterPk {
        id: id.to_owned(),
        uuid: format!("uuid-{id}").into_bytes().into(),
        pk: pk.to_vec().into(),
        ..Default::default()
    });
    bin(&m)
}

fn register_peer(id: &str) -> Vec<u8> {
    let mut m = RendezvousMessage::new();
    m.set_register_peer(RegisterPeer { id: id.to_owned(), serial: 0, ..Default::default() });
    bin(&m)
}

// ------------------------------------------------------------------ hosts

#[derive(Default)]
struct HostStats {
    registered: AtomicUsize,
    connected: AtomicUsize,
    connects: AtomicU64,
    connect_fail: AtomicU64,
    too_frequent: AtomicU64,
    other_refusal: AtomicU64,
    silent_drops: AtomicU64,
    closed: AtomicU64,
    punch_ok: AtomicU64,
    punch_fail: AtomicU64,
    rr_ok: AtomicU64,
    rr_timeout: AtomicU64,
}

struct HostCtx {
    url: String,
    viewer: String,
    key: String,
    ips: usize,
    s: HostStats,
    reg: Hist,
    rtt: Hist,
    punch: Hist,
    rr: Hist,
    /// Registered host ids (index = host number).
    up: Vec<std::sync::atomic::AtomicBool>,
    /// Probe start per host id.
    pending: Mutex<HashMap<String, Instant>>,
    /// PunchHoleResponse failures by kind.
    fails: std::sync::Mutex<HashMap<String, u64>>,
}

fn host_id(i: usize) -> String {
    format!("lt{i:07}")
}

/// Answers a PunchHole like the client: RelayResponse to hbbs on a new connection.
async fn answer_punch(ctx: Arc<HostCtx>, src: IpAddr, id: String, ph: PunchHole) {
    if let Some(t) = ctx.pending.lock().await.get(&id) {
        ctx.punch.add(t.elapsed());
        ctx.s.punch_ok.fetch_add(1, Relaxed);
    }
    let mut rr = RelayResponse {
        socket_addr: ph.socket_addr,
        uuid: format!("u-{id}"),
        relay_server: ph.relay_server,
        ..Default::default()
    };
    rr.set_id(id);
    let mut m = RendezvousMessage::new();
    m.set_relay_response(rr);
    let url = if ctx.url.starts_with("ws://") { ctx.url.clone() } else { ctx.viewer.clone() };
    if let Ok(mut ws) = ws_from(src, &url).await {
        ws.send(Message::Binary(bin(&m))).await.ok();
        sleep(Duration::from_millis(200)).await;
        ws.close(None).await.ok();
    }
}

async fn host_ws(ctx: Arc<HostCtx>, i: usize) {
    let id = host_id(i);
    let src = src_ip(1, i % ctx.ips);
    loop {
        ctx.s.connects.fetch_add(1, Relaxed);
        let t = Instant::now();
        let Ok(mut ws) = ws_from(src, &ctx.url).await else {
            ctx.s.connect_fail.fetch_add(1, Relaxed);
            sleep(Duration::from_secs(2)).await;
            continue;
        };
        ctx.s.connected.fetch_add(1, Relaxed);
        let mut registered = false;
        let mut tick = interval(Duration::from_secs(1));
        let mut last_reg = Instant::now();
        let mut last_rx = Instant::now();
        let mut ping_sent: Option<Instant> = None;
        let mut ok = ws.send(Message::Binary(register_pk(&id, i))).await.is_ok();
        while ok {
            tokio::select! {
                _ = tick.tick() => {
                    // Client: ping every second, silent for 3 s = dead; RegisterPk again every 15 s
                    // until the server confirmed it.
                    if last_rx.elapsed() > Duration::from_secs(3) {
                        ctx.s.silent_drops.fetch_add(1, Relaxed);
                        break;
                    }
                    if ping_sent.is_none() {
                        ping_sent = Some(Instant::now());
                    }
                    ok = ws.send(Message::Ping(Vec::new())).await.is_ok();
                    if !registered && last_reg.elapsed() >= Duration::from_secs(15) {
                        last_reg = Instant::now();
                        ok &= ws.send(Message::Binary(register_pk(&id, i))).await.is_ok();
                    }
                }
                m = ws.next() => {
                    last_rx = Instant::now();
                    match m {
                        Some(Ok(Message::Pong(_))) => {
                            if let Some(p) = ping_sent.take() { ctx.rtt.add(p.elapsed()); }
                        }
                        Some(Ok(Message::Binary(b))) if b.is_empty() => {
                            ok = ws.send(Message::Binary(Vec::new())).await.is_ok();
                        }
                        Some(Ok(Message::Binary(b))) => match parse(&b) {
                            Some(rendezvous_message::Union::RegisterPkResponse(r)) => {
                                match r.result.enum_value() {
                                    Ok(register_pk_response::Result::OK) => {
                                        if !registered {
                                            registered = true;
                                            ctx.reg.add(t.elapsed());
                                            ctx.s.registered.fetch_add(1, Relaxed);
                                            ctx.up[i].store(true, Relaxed);
                                        }
                                    }
                                    Ok(register_pk_response::Result::TOO_FREQUENT) => { ctx.s.too_frequent.fetch_add(1, Relaxed); }
                                    _ => { ctx.s.other_refusal.fetch_add(1, Relaxed); }
                                }
                            }
                            Some(rendezvous_message::Union::PunchHole(ph)) => {
                                tokio::spawn(answer_punch(ctx.clone(), src, id.clone(), ph));
                            }
                            _ => {}
                        },
                        Some(Ok(_)) => {}
                        _ => { ctx.s.closed.fetch_add(1, Relaxed); break; }
                    }
                }
            }
        }
        ctx.s.connected.fetch_sub(1, Relaxed);
        if registered {
            ctx.s.registered.fetch_sub(1, Relaxed);
            ctx.up[i].store(false, Relaxed);
        }
        sleep(Duration::from_millis(200)).await;
    }
}

/// TCP host: framed like the client, kept fresh by RegisterPeer every 12 s (hbbs closes a TCP
/// connection after 30 s of silence).
async fn host_tcp(ctx: Arc<HostCtx>, i: usize) {
    let id = host_id(i);
    let src = src_ip(1, i % ctx.ips);
    let dst = ctx.url.trim_start_matches("tcp://").to_owned();
    loop {
        ctx.s.connects.fetch_add(1, Relaxed);
        let t = Instant::now();
        let Ok(tcp) = tcp_from(src, &dst).await else {
            ctx.s.connect_fail.fetch_add(1, Relaxed);
            sleep(Duration::from_secs(2)).await;
            continue;
        };
        ctx.s.connected.fetch_add(1, Relaxed);
        let mut f = Framed::new(tcp, BytesCodec::new());
        let mut registered = false;
        let mut tick = interval(Duration::from_secs(12));
        let mut ok = f.send(Bytes::from(register_pk(&id, i))).await.is_ok();
        tick.tick().await;
        while ok {
            tokio::select! {
                _ = tick.tick() => {
                    let m = if registered { register_peer(&id) } else { register_pk(&id, i) };
                    ok = f.send(Bytes::from(m)).await.is_ok();
                }
                m = f.next() => match m {
                    Some(Ok(b)) => match parse(&b) {
                        Some(rendezvous_message::Union::RegisterPkResponse(r)) => match r.result.enum_value() {
                            Ok(register_pk_response::Result::OK) if !registered => {
                                registered = true;
                                ctx.reg.add(t.elapsed());
                                ctx.s.registered.fetch_add(1, Relaxed);
                                ctx.up[i].store(true, Relaxed);
                            }
                            Ok(register_pk_response::Result::OK) => {}
                            Ok(register_pk_response::Result::TOO_FREQUENT) => { ctx.s.too_frequent.fetch_add(1, Relaxed); }
                            _ => { ctx.s.other_refusal.fetch_add(1, Relaxed); }
                        },
                        Some(rendezvous_message::Union::PunchHole(ph)) => {
                            tokio::spawn(answer_punch(ctx.clone(), src, id.clone(), ph));
                        }
                        _ => {}
                    },
                    _ => { ctx.s.closed.fetch_add(1, Relaxed); break; }
                }
            }
        }
        ctx.s.connected.fetch_sub(1, Relaxed);
        if registered {
            ctx.s.registered.fetch_sub(1, Relaxed);
            ctx.up[i].store(false, Relaxed);
        }
        sleep(Duration::from_millis(200)).await;
    }
}

/// UDP host like the stock client: RegisterPk, then RegisterPeer every 12 s.
async fn host_udp(ctx: Arc<HostCtx>, i: usize) {
    let id = host_id(i);
    let src = src_ip(1, i % ctx.ips);
    let dst: SocketAddr = ctx.url.trim_start_matches("udp://").parse().expect("udp://ip:port");
    let Ok(sock) = UdpSocket::bind(SocketAddr::new(src, 0)).await else {
        ctx.s.connect_fail.fetch_add(1, Relaxed);
        return;
    };
    ctx.s.connected.fetch_add(1, Relaxed);
    let t = Instant::now();
    let mut registered = false;
    let mut tick = interval(Duration::from_secs(12));
    let mut buf = vec![0u8; 4096];
    let mut sent_pk = Instant::now() - Duration::from_secs(60);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if !registered && sent_pk.elapsed() >= Duration::from_secs(5) {
                    sent_pk = Instant::now();
                    sock.send_to(&register_pk(&id, i), dst).await.ok();
                }
                sock.send_to(&register_peer(&id), dst).await.ok();
            }
            r = sock.recv_from(&mut buf) => {
                let Ok((n, _)) = r else { continue };
                match parse(&buf[..n]) {
                    Some(rendezvous_message::Union::RegisterPkResponse(r)) => match r.result.enum_value() {
                        Ok(register_pk_response::Result::OK) if !registered => {
                            registered = true;
                            ctx.reg.add(t.elapsed());
                            ctx.s.registered.fetch_add(1, Relaxed);
                            ctx.up[i].store(true, Relaxed);
                        }
                        Ok(register_pk_response::Result::TOO_FREQUENT) => { ctx.s.too_frequent.fetch_add(1, Relaxed); }
                        Ok(register_pk_response::Result::OK) => {}
                        _ => { ctx.s.other_refusal.fetch_add(1, Relaxed); }
                    },
                    Some(rendezvous_message::Union::RegisterPeerResponse(r)) if r.request_pk && registered => {
                        sock.send_to(&register_pk(&id, i), dst).await.ok();
                    }
                    Some(rendezvous_message::Union::PunchHole(ph)) => {
                        tokio::spawn(answer_punch(ctx.clone(), src, id.clone(), ph));
                    }
                    _ => {}
                }
            }
        }
    }
}

/// One viewer request for host `i`: PunchHoleRequest, wait for the RelayResponse.
async fn probe(ctx: Arc<HostCtx>, n: usize, i: usize) {
    let id = host_id(i);
    let src = src_ip(2, n % 250);
    let Ok(mut ws) = ws_from(src, &ctx.viewer).await else {
        ctx.s.punch_fail.fetch_add(1, Relaxed);
        return;
    };
    let mut m = RendezvousMessage::new();
    m.set_punch_hole_request(PunchHoleRequest {
        id: id.clone(),
        nat_type: NatType::SYMMETRIC.into(),
        licence_key: ctx.key.clone(),
        ..Default::default()
    });
    let t = Instant::now();
    ctx.pending.lock().await.insert(id.clone(), t);
    if ws.send(Message::Binary(bin(&m))).await.is_err() {
        ctx.s.punch_fail.fetch_add(1, Relaxed);
        return;
    }
    let r = timeout(Duration::from_secs(10), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Binary(b) = m {
                match parse(&b) {
                    Some(rendezvous_message::Union::RelayResponse(_)) => return true,
                    Some(rendezvous_message::Union::PunchHoleResponse(r)) => {
                        *ctx.fails.lock().unwrap().entry(format!("{:?}", r.failure.enum_value())).or_default() += 1;
                        return false;
                    }
                    _ => {}
                }
            }
        }
        false
    })
    .await;
    match r {
        Ok(true) => {
            ctx.rr.add(t.elapsed());
            ctx.s.rr_ok.fetch_add(1, Relaxed);
        }
        Ok(false) => {
            ctx.s.punch_fail.fetch_add(1, Relaxed);
        }
        Err(_) => {
            ctx.s.rr_timeout.fetch_add(1, Relaxed);
        }
    }
    ctx.pending.lock().await.remove(&id);
    ws.close(None).await.ok();
}

async fn hosts(a: &Args) {
    let n = a.num("n", 1000);
    let ctx = Arc::new(HostCtx {
        url: a.get("url", "ws://127.0.0.1:21118"),
        viewer: a.get("viewer", &a.get("url", "ws://127.0.0.1:21118")),
        key: a.get("key", ""),
        ips: a.num("ips", 250).max(1),
        s: HostStats::default(),
        reg: Hist::new(),
        rtt: Hist::new(),
        punch: Hist::new(),
        rr: Hist::new(),
        up: (0..n).map(|_| Default::default()).collect(),
        pending: Mutex::new(HashMap::new()),
        fails: Default::default(),
    });
    let rate = a.num("rate", 500).max(1) as u64;
    let probes = a.num("probe", 0) as u64;
    let seconds = a.num("seconds", 60) as u64;
    let report = a.num("report", 5) as u64;
    let end = Instant::now() + Duration::from_secs(seconds);
    let c = ctx.clone();
    tokio::spawn(async move {
        for i in 0..n {
            let c = c.clone();
            if c.url.starts_with("udp://") {
                tokio::spawn(host_udp(c, i));
            } else if c.url.starts_with("tcp://") {
                tokio::spawn(host_tcp(c, i));
            } else {
                tokio::spawn(host_ws(c, i));
            }
            // Tokio sleeps in whole milliseconds: above 1000/s start a batch per millisecond.
            if rate <= 1000 || (i + 1) as u64 % (rate / 1000) == 0 {
                sleep(Duration::from_micros(1_000_000 / rate.min(1000))).await;
            }
        }
    });
    if probes > 0 {
        let c = ctx.clone();
        tokio::spawn(async move {
            let mut k = 0usize;
            let mut tick = interval(Duration::from_micros(1_000_000 / probes));
            loop {
                tick.tick().await;
                let up: Vec<usize> = (0..20)
                    .map(|_| hbb_common::rand::random::<usize>() % c.up.len())
                    .filter(|i| c.up[*i].load(Relaxed))
                    .take(1)
                    .collect();
                if let Some(i) = up.first() {
                    tokio::spawn(probe(c.clone(), k, *i));
                    k += 1;
                }
            }
        });
    }
    let mut tick = interval(Duration::from_secs(report));
    tick.tick().await;
    loop {
        tick.tick().await;
        let s = &ctx.s;
        println!(
            "{}",
            serde_json::json!({
                "t": t0().elapsed().as_secs(), "registered": s.registered.load(Relaxed),
                "connected": s.connected.load(Relaxed), "connects": s.connects.load(Relaxed),
                "connect_fail": s.connect_fail.load(Relaxed), "too_frequent": s.too_frequent.load(Relaxed),
                "other_refusal": s.other_refusal.load(Relaxed), "silent_drops": s.silent_drops.load(Relaxed),
                "closed": s.closed.load(Relaxed), "punch_ok": s.punch_ok.load(Relaxed),
                "punch_fail": s.punch_fail.load(Relaxed), "rr_ok": s.rr_ok.load(Relaxed),
                "rr_timeout": s.rr_timeout.load(Relaxed), "punch_failures": ctx.fails.lock().unwrap().clone(),
                "reg_ms": ctx.reg.take(), "ping_rtt_ms": ctx.rtt.take(),
                "punchhole_ms": ctx.punch.take(), "relay_response_ms": ctx.rr.take(),
            })
        );
        if Instant::now() >= end {
            break;
        }
    }
}

// ------------------------------------------------------------------ relay

#[derive(Default)]
struct RelayStats {
    paired: AtomicUsize,
    pair_fail: AtomicU64,
    down_bytes: AtomicU64,
    up_bytes: AtomicU64,
    stalls: AtomicU64,
    closed: AtomicU64,
}

struct RelayCtx {
    url: String,
    key: String,
    s: RelayStats,
    down: Hist,
    up: Hist,
}

async fn relay_conn(ctx: &RelayCtx, src: IpAddr, uuid: &str) -> Option<Ws> {
    let mut ws = match ws_from(src, &ctx.url).await {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("relay connect from {src}: {e}");
            return None;
        }
    };
    let mut m = RendezvousMessage::new();
    m.set_request_relay(RequestRelay { uuid: uuid.to_owned(), licence_key: ctx.key.clone(), ..Default::default() });
    ws.send(Message::Binary(bin(&m))).await.ok()?;
    Some(ws)
}

/// Sends `bytes_per_frame` every `frame` and receives the other side's frames until `end`.
async fn pump(ctx: Arc<RelayCtx>, ws: Ws, bytes_per_frame: usize, frame: Duration, end: Instant, down: bool) {
    let (mut tx, mut rx) = ws.split();
    let c = ctx.clone();
    let sender = tokio::spawn(async move {
        let mut tick = interval(frame);
        while Instant::now() < end {
            tick.tick().await;
            let mut f = vec![0u8; bytes_per_frame.max(16)];
            f[..8].copy_from_slice(&now_us().to_le_bytes());
            if tx.send(Message::Binary(f)).await.is_err() {
                break;
            }
        }
        tx.close().await.ok();
        drop(c);
    });
    let mut last = Instant::now();
    let mut got = false;
    loop {
        match timeout(Duration::from_secs(5), rx.next()).await {
            Ok(Some(Ok(Message::Binary(f)))) if f.len() >= 16 => {
                let sent = u64::from_le_bytes(f[..8].try_into().unwrap());
                let lat = Duration::from_micros(now_us().saturating_sub(sent));
                // A gap of over 1 s between frames that should come every `frame` is a stall.
                if got && last.elapsed() > Duration::from_secs(1) {
                    ctx.s.stalls.fetch_add(1, Relaxed);
                }
                got = true;
                last = Instant::now();
                if down {
                    // This side is the viewer: frames from the host.
                    ctx.down.add(lat);
                    ctx.s.down_bytes.fetch_add(f.len() as u64, Relaxed);
                } else {
                    ctx.up.add(lat);
                    ctx.s.up_bytes.fetch_add(f.len() as u64, Relaxed);
                }
            }
            Ok(Some(Ok(_))) => {}
            Err(_) if Instant::now() < end => {
                ctx.s.stalls.fetch_add(1, Relaxed);
            }
            _ => break,
        }
        if Instant::now() >= end + Duration::from_secs(1) {
            break;
        }
    }
    ctx.s.closed.fetch_add(1, Relaxed);
    sender.abort();
}

async fn relay(a: &Args) {
    let pairs = a.num("pairs", 100);
    let kbps = a.num("kbps", 1000) as f64;
    let up_kbps = a.num("up_kbps", 50) as f64;
    let fps = a.num("fps", 30).max(1) as f64;
    let seconds = a.num("seconds", 60) as u64;
    let rate = a.num("rate", 100).max(1) as u64;
    let ctx = Arc::new(RelayCtx {
        url: a.get("url", "ws://127.0.0.1:21119"),
        key: a.get("key", ""),
        s: RelayStats::default(),
        down: Hist::new(),
        up: Hist::new(),
    });
    let frame = Duration::from_secs_f64(1.0 / fps);
    let down_b = (kbps * 1000.0 / 8.0 / fps) as usize;
    let up_b = (up_kbps * 1000.0 / 8.0 / fps) as usize;
    let ramp = pairs as u64 * 1000 / rate;
    let end = Instant::now() + Duration::from_millis(ramp) + Duration::from_secs(seconds);
    for i in 0..pairs {
        let c = ctx.clone();
        tokio::spawn(async move {
            let uuid = format!("lt-{i}-{}", hbb_common::rand::random::<u32>());
            let host = relay_conn(&c, src_ip(3, i % 250), &uuid).await;
            sleep(Duration::from_millis(50)).await;
            let viewer = relay_conn(&c, src_ip(4, i % 250), &uuid).await;
            let (Some(h), Some(v)) = (host, viewer) else {
                c.s.pair_fail.fetch_add(1, Relaxed);
                return;
            };
            c.s.paired.fetch_add(1, Relaxed);
            let c2 = c.clone();
            let hv = tokio::spawn(pump(c2, h, down_b, frame, end, false));
            pump(c.clone(), v, up_b, frame, end, true).await;
            hv.await.ok();
            c.s.paired.fetch_sub(1, Relaxed);
        });
        sleep(Duration::from_micros(1_000_000 / rate)).await;
    }
    let report = a.num("report", 5) as u64;
    let mut tick = interval(Duration::from_secs(report));
    tick.tick().await;
    let mut last = (0u64, 0u64, Instant::now());
    loop {
        tick.tick().await;
        let (d, u) = (ctx.s.down_bytes.load(Relaxed), ctx.s.up_bytes.load(Relaxed));
        let dt = last.2.elapsed().as_secs_f64();
        println!(
            "{}",
            serde_json::json!({
                "t": t0().elapsed().as_secs(), "paired": ctx.s.paired.load(Relaxed),
                "pair_fail": ctx.s.pair_fail.load(Relaxed), "stalls": ctx.s.stalls.load(Relaxed),
                "closed": ctx.s.closed.load(Relaxed),
                "down_mbit_s": ((d - last.0) as f64 * 8.0 / dt / 1e6 * 10.0).round() / 10.0,
                "up_mbit_s": ((u - last.1) as f64 * 8.0 / dt / 1e6 * 10.0).round() / 10.0,
                "down_latency_ms": ctx.down.take(), "up_latency_ms": ctx.up.take(),
            })
        );
        last = (d, u, Instant::now());
        if Instant::now() >= end + Duration::from_secs(2) {
            break;
        }
    }
}

// ------------------------------------------------------------------ HTTP (tether-api, downloads)

/// Minimal HTTP/1.1 keep-alive client: (status, body bytes read).
struct Http {
    s: TcpStream,
    buf: BytesMut,
}

impl Http {
    async fn connect(addr: &str) -> Result<Http, Error> {
        let s = TcpStream::connect(addr).await?;
        s.set_nodelay(true)?;
        Ok(Http { s, buf: BytesMut::with_capacity(16 << 10) })
    }

    /// Sends one request and reads the whole response; `kbps` > 0 limits the reading speed.
    async fn req(&mut self, head: &str, body: &[u8], kbps: u64) -> Result<(u16, u64), Error> {
        let mut out = head.as_bytes().to_vec();
        out.extend_from_slice(body);
        self.s.write_all(&out).await?;
        let (status, len, chunked, hlen) = loop {
            if let Some(p) = find(&self.buf, b"\r\n\r\n") {
                let h = std::str::from_utf8(&self.buf[..p]).unwrap_or("").to_ascii_lowercase();
                let status = h.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                let len = h
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<u64>().unwrap_or(0)))
                    .unwrap_or(0);
                break (status, len, h.contains("transfer-encoding: chunked"), p + 4);
            }
            if self.s.read_buf(&mut self.buf).await? == 0 {
                return Err("closed".into());
            }
        };
        let _ = self.buf.split_to(hlen);
        if chunked {
            return Err("chunked responses are not supported".into());
        }
        let mut left = len;
        let t = Instant::now();
        let mut got = 0u64;
        while left > 0 {
            if self.buf.is_empty() {
                if self.s.read_buf(&mut self.buf).await? == 0 {
                    return Err("closed".into());
                }
            }
            let n = (self.buf.len() as u64).min(left);
            let _ = self.buf.split_to(n as usize);
            left -= n;
            got += n;
            if kbps > 0 {
                let due = Duration::from_secs_f64(got as f64 * 8.0 / (kbps as f64 * 1000.0));
                if let Some(w) = due.checked_sub(t.elapsed()) {
                    sleep(w).await;
                }
            }
            self.buf.reserve(16 << 10);
        }
        Ok((status, len))
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

#[derive(Default)]
struct ApiStats {
    by_status: std::sync::Mutex<HashMap<String, u64>>,
    errors: AtomicU64,
    bytes: AtomicU64,
}

impl ApiStats {
    fn count(&self, k: String) {
        *self.by_status.lock().unwrap().entry(k).or_default() += 1;
    }
}

async fn api(a: &Args) {
    let addr = a.get("addr", "127.0.0.1:21120");
    let devices = a.num("devices", 10_000);
    let period = a.num("period", 900) as f64;
    let seconds = a.num("seconds", 120) as u64;
    let ips = a.num("ips", 200).max(1);
    let conns = a.num("conns", 32).max(1);
    let burst = a.num("burst", 0) == 1;
    let host = a.get("host", "localhost");
    let stats = Arc::new(ApiStats::default());
    let lat = Arc::new(Hist::new());
    let (tx, rx) = async_channel(10_000);
    // Scheduler: device d starts its cycle at phase(d) + k * period.
    let sched = tokio::spawn(async move {
        let start = Instant::now();
        let mut q: Vec<(f64, usize)> = (0..devices)
            .map(|d| {
                let p = if burst { hbb_common::rand::random::<f64>() * period.min(seconds as f64) } else { hbb_common::rand::random::<f64>() * period };
                (p, d)
            })
            .collect();
        q.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
        let mut round = 0.0;
        loop {
            for (p, d) in &q {
                let at = Duration::from_secs_f64(round + p);
                if at > Duration::from_secs(seconds) {
                    return;
                }
                if let Some(w) = at.checked_sub(start.elapsed()) {
                    sleep(w).await;
                }
                if tx.send(*d).await.is_err() {
                    return;
                }
            }
            round += period;
            if burst {
                return;
            }
        }
    });
    for _ in 0..conns {
        let (rx, stats, lat, addr, host) = (rx.clone(), stats.clone(), lat.clone(), addr.clone(), host.clone());
        tokio::spawn(async move {
            let mut c: Option<Http> = None;
            while let Ok(d) = rx.recv().await {
                let ip = src_ip(9, d % ips).to_string().replacen("127.9", "10.9", 1);
                let hb = format!(
                    r#"{{"uuid":"{d:08}-0000-4000-8000-000000000000","id":"{:09}","profile":"customer","version":"0.5.21","os":"windows 11","serial":1}}"#,
                    100_000_000 + d
                );
                let reqs = [
                    (format!("GET /api/server-keys HTTP/1.1\r\nHost: {host}\r\nX-Forwarded-For: {ip}\r\nIf-None-Match: \"0\"\r\n\r\n"), Vec::new()),
                    (format!("GET /api/policy HTTP/1.1\r\nHost: {host}\r\nX-Forwarded-For: {ip}\r\nIf-None-Match: \"1\"\r\n\r\n"), Vec::new()),
                    (
                        format!("POST /api/heartbeat HTTP/1.1\r\nHost: {host}\r\nX-Forwarded-For: {ip}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", hb.len()),
                        hb.into_bytes(),
                    ),
                ];
                for (i, (h, b)) in reqs.iter().enumerate() {
                    let t = Instant::now();
                    if c.is_none() {
                        c = Http::connect(&addr).await.ok();
                    }
                    let r = match c.as_mut() {
                        Some(h2) => timeout(Duration::from_secs(30), h2.req(h, b, 0)).await.map_err(|_| "timeout".into()).and_then(|r| r),
                        None => Err("connect".into()),
                    };
                    match r {
                        Ok((st, n)) => {
                            lat.add(t.elapsed());
                            stats.bytes.fetch_add(n, Relaxed);
                            stats.count(format!("{}:{st}", ["server-keys", "policy", "heartbeat"][i]));
                        }
                        Err(e) => {
                            let _: Error = e;
                            stats.errors.fetch_add(1, Relaxed);
                            c = None;
                        }
                    }
                }
            }
        });
    }
    let mut tick = interval(Duration::from_secs(a.num("report", 5) as u64));
    tick.tick().await;
    loop {
        tick.tick().await;
        let st = std::mem::take(&mut *stats.by_status.lock().unwrap());
        println!(
            "{}",
            serde_json::json!({"t": t0().elapsed().as_secs(), "status": st, "errors": stats.errors.swap(0, Relaxed), "latency_ms": lat.take()})
        );
        if sched.is_finished() && rx.is_empty() {
            sleep(Duration::from_secs(2)).await;
            let st = std::mem::take(&mut *stats.by_status.lock().unwrap());
            println!("{}", serde_json::json!({"t": t0().elapsed().as_secs(), "final": true, "status": st, "errors": stats.errors.load(Relaxed), "latency_ms": lat.take()}));
            break;
        }
    }
}

async fn get(a: &Args) {
    let addr = a.get("addr", "127.0.0.1:8080");
    let path = a.get("path", "/");
    let host = a.get("host", "localhost");
    let conns = a.num("conns", 10);
    let kbps = a.num("kbps", 0) as u64;
    let seconds = a.num("seconds", 30) as u64;
    let end = Instant::now() + Duration::from_secs(seconds);
    let stats = Arc::new(ApiStats::default());
    let lat = Arc::new(Hist::new());
    for _ in 0..conns {
        let (stats, lat, addr, path, host) = (stats.clone(), lat.clone(), addr.clone(), path.clone(), host.clone());
        tokio::spawn(async move {
            let mut c: Option<Http> = None;
            while Instant::now() < end {
                if c.is_none() {
                    c = Http::connect(&addr).await.ok();
                }
                let Some(h) = c.as_mut() else {
                    stats.errors.fetch_add(1, Relaxed);
                    sleep(Duration::from_millis(200)).await;
                    continue;
                };
                let t = Instant::now();
                match h.req(&format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n"), &[], kbps).await {
                    Ok((st, n)) => {
                        lat.add(t.elapsed());
                        stats.bytes.fetch_add(n, Relaxed);
                        stats.count(st.to_string());
                    }
                    Err(_) => {
                        stats.errors.fetch_add(1, Relaxed);
                        c = None;
                    }
                }
            }
        });
    }
    let mut tick = interval(Duration::from_secs(a.num("report", 5) as u64));
    tick.tick().await;
    let mut last = (0u64, Instant::now());
    loop {
        tick.tick().await;
        let b = stats.bytes.load(Relaxed);
        let st = std::mem::take(&mut *stats.by_status.lock().unwrap());
        println!(
            "{}",
            serde_json::json!({"t": t0().elapsed().as_secs(), "status": st, "errors": stats.errors.load(Relaxed),
                "mbit_s": ((b - last.0) as f64 * 8.0 / last.1.elapsed().as_secs_f64() / 1e6).round(), "latency_ms": lat.take()})
        );
        last = (b, Instant::now());
        if Instant::now() >= end {
            break;
        }
    }
}

/// Multi-consumer queue on top of tokio's mpsc (hbb_common has no async-channel).
fn async_channel(cap: usize) -> (tokio::sync::mpsc::Sender<usize>, Rx) {
    let (tx, rx) = tokio::sync::mpsc::channel(cap);
    (tx, Rx(Arc::new(Mutex::new(rx))))
}

#[derive(Clone)]
struct Rx(Arc<Mutex<tokio::sync::mpsc::Receiver<usize>>>);

impl Rx {
    async fn recv(&self) -> Result<usize, ()> {
        self.0.lock().await.recv().await.ok_or(())
    }
    fn is_empty(&self) -> bool {
        self.0.try_lock().map_or(false, |r| r.is_empty())
    }
}

// ------------------------------------------------------------------ main

struct Args(HashMap<String, String>);

impl Args {
    fn get(&self, k: &str, d: &str) -> String {
        self.0.get(k).cloned().unwrap_or_else(|| d.to_owned())
    }
    fn num(&self, k: &str, d: usize) -> usize {
        self.0.get(k).and_then(|v| v.parse().ok()).unwrap_or(d)
    }
}

fn main() {
    let a = Args(std::env::args().skip(1).filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned()))).collect());
    let threads = a.num("threads", 4);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(threads).enable_all().build().unwrap();
    t0();
    rt.block_on(async {
        match a.get("mode", "hosts").as_str() {
            "hosts" => hosts(&a).await,
            "relay" => relay(&a).await,
            "api" => api(&a).await,
            "get" => get(&a).await,
            m => eprintln!("unknown mode {m}"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::Hist;
    use std::time::Duration;

    #[test]
    fn histogram_percentiles() {
        let h = Hist::new();
        for ms in 1..=100u64 {
            h.add(Duration::from_millis(ms));
        }
        let v = h.take();
        assert_eq!(v["n"], 100);
        // Upper bucket bounds: [50, 51) ms and [99, 100) ms.
        assert_eq!(v["p50"].as_f64().unwrap(), 51.0);
        assert_eq!(v["p99"].as_f64().unwrap(), 100.0);
        assert_eq!(v["max"].as_f64().unwrap(), 110.0);
        assert_eq!(h.take()["n"], 0);
        assert_eq!(Hist::idx(5_000_000_000), Hist::N - 1);
    }
}
