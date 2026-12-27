//! The service itself: pages, sign-in, sessions, the command list and the log, on plain HTTP behind
//! a web server that does TLS. What people work with happens in their workers (worker.rs); here is
//! no key but the log's, and a password only on its way to a worker.
//!
//! Every change is in the log before it is sent and again with its result, and is refused when the
//! log cannot be written; reading goes on, with a warning on every page. The log's head goes to the
//! relays, signed, at sign-in, at sign-out and every hour while somebody is signed in.

use std::collections::{BTreeSet, HashMap};
use std::io::{Cursor, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use tether_trust::SigningKey;
use tiny_http::{Header, Request, Server};
use zeroize::{Zeroize, Zeroizing};

use crate::accounts::{self, fingerprint, hex, random, Accounts};
use crate::api::now;
use crate::service::{self, Logged, TIMES};
use crate::teamaudit::{Actor, Folded, Log, Rec, Target};
use crate::worker::{self, Failed, Start, Worker};
use crate::{err, R};

/// The page files (`npm run build:service`), by path: build.rs.
mod pages {
    include!(concat!(env!("OUT_DIR"), "/pages.rs"));
}

// shortcut: a client that reads its answer drop by drop holds a thread, and one that stops altogether for up to three minutes; give the whole answer a deadline if that ever keeps others waiting.
const THREADS: usize = 16;
const WORKERS: usize = 20;
/// Commands of one person at once, also over a new sign-in: the others keep threads.
const CALLS: usize = 8;
/// A body with a command; without a session tiny_http has read at most SMALL before a thread takes it.
const BODY: usize = 1 << 20;
const SMALL: usize = 1024;
/// The longest command: a relay's whole log, page by page.
const ANSWER: Duration = Duration::from_secs(300);
const TRIES_NAME: u32 = 5;
const TRIES_ADDRESS: u32 = 20;
/// In an hour: commands of one person that are recorded one by one, and refused sign-ins of one
/// address. Beyond, the first are refused and both only counted: nobody pushes older days out of the log.
const RECORDS: u32 = 300;
const REFUSALS: u32 = 20;
/// Connections to the socket of the command line at once, besides root's.
const OTHERS: usize = 64;
/// Tickets a person may delete in ten minutes: slows down a stolen browser session.
const DELETES: usize = 20;
/// Days after which the folder of somebody who no longer signs in is removed.
const UNUSED_DAYS: u64 = 90;
const DIAG_MAX: usize = 2 << 20;
/// What a record says of a command, at most: teamaudit.rs takes a line over 16 KiB for damaged.
const DETAIL: usize = 8 << 10;
const COOKIE: &str = "__Host-tether-manage";
/// A saved draft is a record of its own when the log was last known to be writable longer ago than this.
const WRITABLE: u64 = 10;
/// Reads of whole logs: one at a time in the whole service.
const HEAVY: [&str; 4] = ["audit_all", "session_report", "team_activity", "team_activity_accept"];

const LOG_DOWN: &str = "The service's own log cannot be written, so sign-ins and changes are refused until the server's administrator has repaired that. Reading still works.";
const NO_LANDLOCK: &str = "This server's kernel does not offer Landlock: the people signed in here are kept apart in memory, but not in their files. Use a newer kernel.";
const OLD_LANDLOCK: &str = "This server's kernel is older than Linux 6.2: the people signed in here cannot read or change each other's files, but the service cannot rule out that a harmful support file empties them or its log. Use a newer kernel.";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- configuration ----

struct Settings {
    /// `https://host[:port]`, compared with `Origin` as a whole; and its `host[:port]`.
    origin: String,
    host: String,
    listen: SocketAddr,
    relays: String,
    admin_keys: String,
    /// Web servers in front, besides this machine's own.
    proxies: Vec<IpAddr>,
    days: u64,
    megabytes: u64,
    state: PathBuf,
}

impl Settings {
    fn read(var: impl Fn(&str) -> Option<String>) -> R<Settings> {
        let var = |k: &str| var(k).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let need = |k: &str| var(k).ok_or_else(|| format!("{k} is not set. There is no default; see /etc/tether/manage.env."));
        let list = |v: String| v.split(',').map(|s| s.trim().trim_end_matches('/').to_owned()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        let public = need("PUBLIC_URL")?;
        let url = url::Url::parse(&public).ok().filter(|u| u.scheme() == "https" && u.path() == "/" && u.query().is_none() && u.fragment().is_none() && u.username().is_empty() && u.password().is_none());
        let url = url.ok_or("PUBLIC_URL is the address people open, like https://manage.example.org, without a path.")?;
        let origin = url.origin().ascii_serialization();
        let relays = list(need("RELAYS")?);
        for r in &relays {
            // Tests: relays on this machine.
            if !(cfg!(debug_assertions) && r.starts_with("http://127.0.0.1:")) {
                crate::server_ok(r).map_err(|e| format!("RELAYS: {e}"))?;
            }
        }
        if relays.is_empty() {
            return Err("RELAYS names no relay.".into());
        }
        let admin_keys = list(need("ADMIN_PUB_KEY")?);
        for k in &admin_keys {
            tether_trust::key_from_b64(k).map_err(|e| format!("ADMIN_PUB_KEY: {e}"))?;
        }
        if admin_keys.is_empty() {
            return Err("ADMIN_PUB_KEY names no key.".into());
        }
        let proxies = list(var("TRUSTED_PROXY").unwrap_or_default()).iter().map(|p| p.parse().map_err(|_| format!("TRUSTED_PROXY: {p} is not an IP address"))).collect::<R<Vec<IpAddr>>>()?;
        let listen: SocketAddr = var("LISTEN").unwrap_or_else(|| "127.0.0.1:21130".into()).parse().map_err(|_| "LISTEN is an address and port, like 127.0.0.1:21130".to_owned())?;
        if !listen.ip().is_loopback() && proxies.is_empty() {
            return Err("LISTEN is not an address of this machine only. The service speaks plain HTTP: name the web server in front of it in TRUSTED_PROXY.".into());
        }
        let number = |k: &str, default: u64| var(k).map_or(Ok(default), |v| v.parse().ok().filter(|n| *n > 0).ok_or(format!("{k} is a number above 0")));
        Ok(Settings {
            host: origin["https://".len()..].to_owned(),
            origin,
            listen,
            relays: relays.join(","),
            admin_keys: admin_keys.join(","),
            proxies,
            days: number("AUDIT_DAYS", 90)?,
            megabytes: number("AUDIT_MB", 512)?,
            state: service::state_dir(),
        })
    }
}

// ---- state ----

/// Somebody's browser, signed in. Its worker goes with the last one of the person.
struct Session {
    worker: Arc<Worker>,
    person: Arc<Person>,
    /// The account's name, and its public key.
    account: String,
    key: String,
    /// As the log names the person, from the sign-in on: nothing the worker says later changes it.
    actor: Actor,
    ip: String,
    since: u64,
    active: u64,
}

/// What outlasts a session: per account, in memory.
#[derive(Default)]
struct Person {
    folder: String,
    /// Commands under way.
    calls: AtomicUsize,
    /// When the hour began, and the commands recorded in it.
    recorded: Mutex<(u64, u32)>,
    /// The browser tab that last loaded the policy draft. Held while the draft is loaded or saved.
    // shortcut: forgotten at a restart, the first tab that saves then has it; keep it beside the draft if that ever loses work.
    draft: Mutex<Option<String>>,
    deletes: Mutex<Vec<u64>>,
    /// The browser tab that last opened a support file, and its ticket: the worker keeps one file.
    /// Held while one is opened or downloaded.
    opened: Mutex<Option<(String, String)>>,
}

type Reply = tiny_http::Response<Cursor<Vec<u8>>>;
/// The session's cookie as it is kept: its hash.
type Token = String;

struct Front {
    set: Settings,
    log: Log,
    key: SigningKey,
    accounts: Accounts,
    /// What the command line proves itself with; workers cannot read it.
    admin: String,
    /// What Landlock does not do here, for every page.
    isolation: Option<&'static str>,
    sessions: Mutex<HashMap<Token, Session>>,
    /// Ended ones, for an hour: when and why, for the page that asks next.
    ended: Mutex<HashMap<Token, (u64, String)>>,
    people: Mutex<HashMap<String, Arc<Person>>>,
    /// Tries per name and per address: when the minute began, how many.
    tries: Mutex<HashMap<String, (u64, u32)>>,
    /// Refused sign-ins per address: when the hour began, how many.
    refused: Mutex<HashMap<String, (u64, u32)>>,
    /// Password calculations: one at a time, a few waiting.
    password: Mutex<()>,
    waiting: AtomicUsize,
    heavy: Mutex<()>,
    folded: Mutex<Folded>,
    /// The log's failures when a record was last written: more now means it is not writable.
    failures: AtomicU64,
    /// When that was.
    written: AtomicU64,
}

// ---- answers ----

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).unwrap_or_else(|_| Header::from_bytes("X-Invalid", "").expect("a header"))
}

fn reply(code: u16, kind: &str, body: impl Into<Vec<u8>>) -> Reply {
    let mut r = tiny_http::Response::from_data(body.into()).with_status_code(code);
    for (k, v) in [
        ("Content-Type", kind),
        ("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"),
        ("Strict-Transport-Security", "max-age=31536000"),
        ("X-Content-Type-Options", "nosniff"),
        ("X-Frame-Options", "DENY"),
        ("Referrer-Policy", "no-referrer"),
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("Cache-Control", "no-store"),
    ] {
        r = r.with_header(header(k, v));
    }
    r
}

fn say(code: u16, v: &Value) -> Reply {
    reply(code, "application/json", v.to_string())
}

fn no(code: u16, why: impl std::fmt::Display) -> Reply {
    say(code, &json!({"error": why.to_string()}))
}

fn no_code(code: u16, why: &str, what: &str) -> Reply {
    say(code, &json!({"error": why, "code": what}))
}

fn over(why: &str) -> Reply {
    say(401, &json!({"error": why, "ended": true}))
}

fn get<'a>(rq: &'a Request, name: &str) -> Option<&'a str> {
    // The last one: what the web server in front added comes after what a browser sent.
    rq.headers().iter().rev().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().trim())
}

/// The result of a command as the log keeps it: the relay's status when it names one.
fn status_in(e: &str) -> u16 {
    e.split("HTTP ").nth(1).and_then(|s| s.get(..3)).and_then(|s| s.parse().ok()).unwrap_or(500)
}

/// A change's answer names each relay: the result as a whole (207: only some took it), and the
/// of `relays` that did not. Whatever else a worker names is left out.
fn outcome(answer: &str, relays: &str) -> (u16, Vec<String>) {
    #[derive(serde::Deserialize)]
    struct Relay {
        server: String,
        ok: bool,
        error: Option<String>,
    }
    let Ok(all) = serde_json::from_str::<Vec<Relay>>(answer) else { return (200, vec![]) };
    let failed: Vec<&Relay> = all.iter().filter(|r| !r.ok).collect();
    let code = match failed.first() {
        None if all.is_empty() => 404,
        None => 200,
        Some(_) if failed.len() < all.len() => 207,
        Some(r) => status_in(r.error.as_deref().unwrap_or("")),
    };
    (code, relays.split(',').filter(|r| failed.iter().any(|f| f.server == *r)).map(str::to_owned).collect())
}

/// The same of a command that failed as a whole; a ticket can be on some relays all the same.
fn failed(e: &str, relays: &str) -> (u16, Vec<String>) {
    let Some(rest) = e.strip_prefix(crate::PARTLY) else { return (status_in(e), vec![]) };
    (207, relays.split(',').filter(|r| rest.contains(&format!("{r}: "))).map(str::to_owned).collect())
}

fn body(rq: &mut Request, max: usize) -> Result<Zeroizing<Vec<u8>>, Reply> {
    let Some(n) = rq.body_length() else { return Err(no(411, "The request names no length.")) };
    if n > max {
        return Err(no(413, "This is too large."));
    }
    let (mut b, begun) = (Zeroizing::new(vec![0; n]), Instant::now());
    let mut at = 0;
    while at < n {
        match rq.as_reader().read(&mut b[at..]) {
            Ok(r) if r > 0 && begun.elapsed() < Duration::from_secs(30) => at += r,
            _ => return Err(no(400, "The request did not arrive whole.")),
        }
    }
    Ok(b)
}

/// Which command is asked for, as the log sees it; `None`: not offered.
fn offered(cmd: &str, args: &Value) -> Option<(Logged, &'static str)> {
    if cmd == "admin" {
        let asked = (args["method"].as_str()?, args["path"].as_str()?);
        return match service::ADMIN.iter().position(|a| *a == asked)? {
            0 => Some((Logged::Change, "diag-ticket")),
            _ => Some((Logged::No, "")),
        };
    }
    service::COMMANDS.iter().chain([&service::DIAG_ZIP]).find(|c| c.0 == cmd).map(|c| (c.1, c.2))
}

/// What the log keeps of a command's arguments: which thing, never notes or documents. `None`: there
/// is no such thing, so the command is refused before anything is recorded.
fn detail(cmd: &str, args: &Value, relays: &str) -> Option<Value> {
    let text = |k: &str, ok: &dyn Fn(&str) -> bool| args[k].as_str().filter(|s| ok(s)).map(|s| json!({k: s}));
    match cmd {
        "proposal_put" | "proposal_delete" => text("kind", &|s| crate::proposals::KINDS.contains(&s)),
        "diag_open" | "diag_close" | "diag_delete" => text("ticket", &crate::diag::valid_ticket),
        "team_activity_accept" => text("server", &|s| s == service::SOURCE || relays.split(',').any(|r| r == s)),
        "audit_export" => {
            let mut d = text("what", &|s| ["team-activity", "sessions", "devices"].contains(&s))?;
            d["rows"] = args["rows"].as_u64()?.into();
            Some(d)
        }
        _ => Some(Value::Null),
    }
}

/// `detail`, unless it is so long that it could push older days out of the log.
fn short(detail: Value) -> Value {
    if detail.to_string().len() > DETAIL { json!({"left_out": "too long"}) } else { detail }
}

/// An address as the limits count it: an IPv6 network has a whole /64 of them.
fn network(ip: &str) -> String {
    match ip.parse() {
        Ok(IpAddr::V6(a)) => std::net::Ipv6Addr::from(u128::from(a) & (!0 << 64)).to_string(),
        _ => ip.to_owned(),
    }
}

/// One of a person's commands under way, until it is dropped.
struct Call<'a>(&'a AtomicUsize);

impl Drop for Call<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

// ---- sign-in, sessions, commands ----

impl Front {
    fn handle(&self, rq: &mut Request) -> Reply {
        let peer = rq.remote_addr().map(|a| a.ip().to_canonical());
        if !peer.is_some_and(|p| p.is_loopback() || p == self.set.listen.ip().to_canonical() || self.set.proxies.contains(&p)) {
            return no(403, "Only the web server in front of it may ask this service.");
        }
        let (method, path) = (rq.method().to_string(), rq.url().split('?').next().unwrap_or("").to_owned());
        if (method.as_str(), path.as_str()) == ("GET", "/healthz") {
            return reply(200, "text/plain", "ok");
        }
        if !get(rq, "Host").is_some_and(|h| h.eq_ignore_ascii_case(&self.set.host)) {
            return no(421, "This service has another address.");
        }
        let ip = get(rq, "X-Forwarded-For").and_then(|x| x.rsplit(',').next()?.trim().parse::<IpAddr>().ok()).or(peer).map(|ip| ip.to_canonical().to_string()).unwrap_or_default();
        match method.as_str() {
            "GET" if path == "/api/me" => self.me(rq),
            "GET" => self.page(&path),
            "POST" if path.starts_with("/api/") => {
                if let Some(refused) = self.foreign(rq) {
                    return refused;
                }
                match &path["/api/".len()..] {
                    "signin" => self.with(rq, |f, v| f.sign_in(v, &ip)),
                    "signout" => self.sign_out(rq),
                    "enrol/begin" => self.with(rq, |f, v| f.enrol_begin(v, &ip)),
                    "enrol/finish" => self.with(rq, |f, v| f.enrol_finish(v, &ip)),
                    p => match p.strip_prefix("cmd/") {
                        Some(cmd) => {
                            let cmd = cmd.to_owned();
                            self.command(rq, &cmd, &ip)
                        }
                        None => no(404, "Not found."),
                    },
                }
            }
            _ => no(405, "Not offered."),
        }
    }

    /// A request another website may have made, or a form.
    fn foreign(&self, rq: &Request) -> Option<Reply> {
        if get(rq, "Origin") != Some(&self.set.origin) || get(rq, "Sec-Fetch-Site").is_some_and(|s| s != "same-origin") {
            return Some(no(403, "This request does not come from the pages of this service."));
        }
        let json = get(rq, "Content-Type").and_then(|t| t.split(';').next()).is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
        (!json).then(|| no(415, "Only application/json."))
    }

    fn page(&self, path: &str) -> Reply {
        let path = if matches!(path, "/" | "/enrol") { "/index.html" } else { path };
        let kind = match path.rsplit('.').next().unwrap_or("") {
            "html" => "text/html; charset=utf-8",
            "js" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "ico" => "image/x-icon",
            "woff2" => "font/woff2",
            "txt" => "text/plain; charset=utf-8",
            _ => "application/octet-stream",
        };
        match pages::PAGES.iter().find(|p| p.0 == path) {
            Some((_, b)) => reply(200, kind, *b),
            None if path == "/index.html" => reply(503, "text/plain", "This build has no pages (npm run build:service)."),
            None => no(404, "Not found."),
        }
    }

    /// Small requests of people not signed in; what came is wiped after.
    fn with(&self, rq: &mut Request, f: impl FnOnce(&Front, &mut Value) -> Reply) -> Reply {
        let b = match body(rq, SMALL) {
            Ok(b) => b,
            Err(r) => return r,
        };
        let Ok(mut v) = serde_json::from_slice::<Value>(&b) else { return no(400, "Not a valid request.") };
        let r = f(self, &mut v);
        for s in v.as_object_mut().into_iter().flat_map(|o| o.values_mut()) {
            if let Value::String(s) = s {
                s.zeroize();
            }
        }
        r
    }

    // ---- the log ----

    fn rec(&self, event: &'static str, actor: Option<&Actor>, ip: &str, detail: Value) -> Rec {
        Rec::new(event, actor.cloned(), Some(ip.to_owned()).filter(|i| !i.is_empty()), Target::default(), short(detail))
    }

    /// Whether `r` is in the log now, on the disk.
    fn record(&self, r: Rec) -> bool {
        let ok = self.log.record(r);
        if ok {
            self.failures.store(self.log.failures(), Ordering::SeqCst);
            self.written.store(now(), Ordering::SeqCst);
        }
        ok
    }

    fn log_down(&self) -> bool {
        self.log.failures() != self.failures.load(Ordering::SeqCst)
    }

    fn fold(&self, event: &'static str, actor: &Actor, ip: &str) -> Option<Rec> {
        lock(&self.folded).read(event, actor.clone(), Some(ip.to_owned()), now())
    }

    /// The log's head, signed, to every relay in the name of `w`'s person; kept there it shows a
    /// later change of what is before it. `last`: nobody works with `w` any longer, so it is ended
    /// then, also one that is stuck or does not want to; a command under way gets a moment.
    fn send_head(&self, w: Arc<Worker>, last: bool) {
        let (log, key, stays) = (self.log.clone(), self.key.clone(), Arc::downgrade(&w));
        let started = std::thread::Builder::new().spawn(move || {
            if w.over().is_none() {
                log.flush(Duration::from_secs(10));
                let head = service::sign_head(&key, &log.head());
                if let Err(Failed::Said(e)) = w.call("service_log", &head, Duration::from_secs(60)) {
                    eprintln!("warning: the head of the log is on no relay: {}", e["err"].as_str().unwrap_or(""));
                }
            }
            if last {
                let t = Instant::now();
                while Arc::strong_count(&w) > 1 && t.elapsed() < Duration::from_secs(30) {
                    std::thread::sleep(Duration::from_millis(200));
                }
                w.kill();
            }
        });
        if let Err(e) = started {
            eprintln!("error: no thread for the head of the log: {e}");
            if let Some(w) = stays.upgrade().filter(|_| last) {
                w.kill();
            }
        }
    }

    // ---- tries ----

    /// Counts a try of `who`; when the minute has had `max`, the refusal. The first refused one is recorded.
    fn tried(&self, who: String, max: u32, ip: &str) -> Option<Reply> {
        let t = now();
        let mut tries = lock(&self.tries);
        let e = tries.entry(who).or_insert((t, 0));
        if t >= e.0 + 60 {
            *e = (t, 0);
        }
        e.1 = e.1.saturating_add(1);
        let (n, wait) = (e.1, e.0 + 60 - t);
        drop(tries);
        if n == max + 1 {
            self.refused_sign_in(ip, json!({"why": "too many tries"}), 429);
        }
        (n > max).then(|| say(429, &json!({"error": format!("Too many tries. Wait {wait} seconds."), "retry_s": wait})))
    }

    fn tried_from(&self, ip: &str) -> Option<Reply> {
        self.tried(format!("from {}", network(ip)), TRIES_ADDRESS, ip)
    }

    /// Recorded one by one up to REFUSALS; the others of the hour are one record at its end (`counted`).
    fn refused_sign_in(&self, ip: &str, detail: Value, code: u16) {
        let n = {
            let mut all = lock(&self.refused);
            let e = all.entry(network(ip)).or_insert((now(), 0));
            e.1 = e.1.saturating_add(1);
            e.1
        };
        if n <= REFUSALS {
            self.log.submit(self.rec("sign-in-refused", None, ip, detail).answered(code));
        }
    }

    fn counted(&self, t: u64, all: bool) {
        lock(&self.refused).retain(|ip, (at, n)| {
            let over = all || t >= *at + 3600;
            if over && *n > REFUSALS {
                self.log.submit(self.rec("sign-in-refused", None, ip, json!({"why": "more from this address", "tries": *n - REFUSALS})).answered(429));
            }
            !over
        });
    }

    /// `f` while no other password is calculated (64 MiB each).
    fn calculate<T>(&self, f: impl FnOnce() -> T) -> Result<T, Reply> {
        let r = if self.waiting.fetch_add(1, Ordering::SeqCst) < 4 {
            let _one = lock(&self.password);
            Ok(f())
        } else {
            Err(say(429, &json!({"error": "Several people are signing in. Try again.", "retry_s": 2})))
        };
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        r
    }

    fn start(&self, what: &str) -> Start {
        Start { what: what.into(), audit: self.log.dir.clone(), days: self.set.days, relays: self.set.relays.clone(), admin_keys: self.set.admin_keys.clone(), ..Default::default() }
    }

    // ---- sign-in ----

    fn sign_in(&self, v: &mut Value, ip: &str) -> Reply {
        const WRONG: &str = "The name, the password or the code is not right. Each code works once.";
        const LATER: &str = "The sign-in failed inside the service. Try again, or tell the server's administrator.";
        let text = |k: &str| v[k].as_str().map(str::to_owned);
        let (Some(name), Some(mut password), Some(code)) = (text("name"), text("password"), text("code")) else { return no(400, "Not a valid request.") };
        let name = name.trim().to_lowercase();
        // The same key for every name nobody can have: the counters stay small.
        let who = format!("account {}", if accounts::name_ok(&name) { &name } else { "?" });
        if let Some(wait) = self.tried_from(ip).or_else(|| self.tried(who, TRIES_NAME, ip)) {
            return wait;
        }
        let failed = |e: String| {
            eprintln!("error: sign-in: {e}");
            no(500, LATER)
        };
        let account = match self.accounts.get(&name) {
            Ok(a) => a,
            Err(e) => return failed(e),
        };
        // Unknown names, and accounts not set up, cost the same and get the same answer.
        let real = account.as_ref().and_then(|a| Some((a.sealed.clone()?, a.key.clone()?, crate::proposals::sha256_hex(format!("local:{}", a.id).as_bytes()))));
        let mut start = self.start("open");
        (start.password, start.code) = (std::mem::take(&mut password), code);
        start.sealed = match &real {
            Some((sealed, _, folder)) => {
                let dir = self.set.state.join("people").join(folder);
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    return failed(format!("{}: {e}", dir.display()));
                }
                start.dir = Some(dir);
                sealed.clone()
            }
            None => accounts::nobody(),
        };
        let (w, hello) = match self.calculate(|| Worker::start(start)) {
            Ok(Ok(w)) => w,
            Ok(Err(e)) => return failed(e),
            Err(r) => return r,
        };
        let step = hello["step"].as_u64();
        let fresh = match (&real, step) {
            (Some((_, key, _)), Some(step)) => self.accounts.use_code(&name, key, step),
            _ => Ok(false),
        };
        let (Some((_, key, folder)), true) = (real, match fresh {
            Ok(f) => f,
            Err(e) => return failed(e),
        }) else {
            // A name nobody has may be a password typed into the wrong field: not recorded.
            let who = if account.is_some() { json!(name) } else { Value::Null };
            let why = if step.is_some() { "code used before" } else { "password or code" };
            self.refused_sign_in(ip, json!({"account": who, "why": why}), 401);
            return no(401, WRONG);
        };
        let id = tether_trust::key_from_b64(&key).map(|k| tether_trust::team::key_id(&k)).unwrap_or_default();
        let mut actor = Actor { key_fingerprint: id, name: name.clone(), oid: None, upn: None };
        let d = || json!({"account": name});
        // Before anything reaches a relay.
        if !self.record(self.rec("sign-in", Some(&actor), ip, d())) {
            return no_code(503, LOG_DOWN, "audit");
        }
        if let Err(e) = w.call("confirm", &Value::Null, Duration::from_secs(60)) {
            let (code, r) = match e {
                Failed::Said(e) if e["pending"] == true => (403, say(403, &json!({"error": "No key holder has approved this account yet. Tell a key holder the fingerprint of your key by phone or in person; they add it on the Team page of Tether Manage and publish.", "pending": true, "key": fingerprint(&key)}))),
                Failed::Said(e) if e["refused"] == true => (403, no(403, format!("The relays do not accept this account. {}", e["err"].as_str().unwrap_or("")))),
                Failed::Said(e) => (503, no(503, format!("No relay could be asked who you are. {}", e["err"].as_str().unwrap_or("")))),
                Failed::Silent => (503, no(503, LATER)),
            };
            self.log.submit(self.rec("sign-in", Some(&actor), ip, d()).answered(code));
            return r;
        }
        // The account as well: a relay may call two people the same.
        (actor.name, actor.upn) = (w.person()["name"].as_str().unwrap_or(&name).chars().take(64).collect(), Some(name.clone()));
        let last = self.set.state.join("people").join(&folder).join("last-sign-in");
        let person = lock(&self.people).entry(folder.clone()).or_insert_with(|| Arc::new(Person { folder, ..Default::default() })).clone();
        let token = hex(&random::<32>());
        let refused = |code| self.log.submit(self.rec("sign-in", Some(&actor), ip, d()).answered(code));
        let mut sessions = lock(&self.sessions);
        // Removed or reset meanwhile: that ended the sessions there were, not this one.
        if !self.accounts.get(&name).is_ok_and(|a| a.is_some_and(|a| a.key.as_ref() == Some(&key))) {
            refused(401);
            return no(401, WRONG);
        }
        let live: Vec<&Session> = sessions.values().filter(|s| s.worker.over().is_none()).collect();
        // One worker per person, however many browsers.
        let worker = live.iter().find(|s| s.key == key).map(|s| s.worker.clone());
        if worker.is_none() && live.iter().map(|s| &s.key).collect::<BTreeSet<_>>().len() >= WORKERS {
            refused(503);
            return no_code(503, "Too many people are signed in at once. Try again later.", "busy");
        }
        let worker = worker.unwrap_or_else(|| Arc::new(w));
        let s = Session { worker: worker.clone(), person, account: name.clone(), key, actor: actor.clone(), ip: ip.to_owned(), since: now(), active: now() };
        let answer = self.signed_in(&s);
        sessions.insert(cookie_hash(&token), s);
        drop(sessions);
        // Nobody has the cookie yet.
        if !self.record(self.rec("sign-in", Some(&actor), ip, d()).answered(200)) {
            lock(&self.sessions).remove(&cookie_hash(&token));
            return no_code(503, LOG_DOWN, "audit");
        }
        if let Err(e) = std::fs::write(&last, now().to_string()) {
            eprintln!("error: {}: {e}", last.display());
        }
        self.send_head(worker, false);
        say(200, &answer).with_header(header("Set-Cookie", &format!("{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict")))
    }

    fn enrol_begin(&self, v: &mut Value, ip: &str) -> Reply {
        if let Some(wait) = self.tried_from(ip) {
            return wait;
        }
        match self.accounts.begin(v["token"].as_str().unwrap_or("")) {
            Ok(v) => say(200, &v),
            Err((code, why)) => no(code, why),
        }
    }

    fn enrol_finish(&self, v: &mut Value, ip: &str) -> Reply {
        if let Some(wait) = self.tried_from(ip) {
            return wait;
        }
        let text = |k: &str| v[k].as_str().unwrap_or("").to_owned();
        let (token, mut password, code) = (text("token"), text("password"), text("code"));
        let done = self.calculate(|| {
            self.accounts.finish(&token, &password, &code, |name, secret| {
                // Every check has passed: only now the account changes.
                if !self.record(self.rec("account-enrolled", None, ip, json!({"account": name}))) {
                    return Err(LOG_DOWN.into());
                }
                let (_, v) = Worker::start(Start { password: password.clone(), secret: secret.to_vec(), ..self.start("seal") })?;
                Ok((v["sealed"].clone(), v["key"].as_str().ok_or("the worker sealed nothing")?.to_owned()))
            })
        });
        password.zeroize();
        match done {
            Err(r) => r,
            Ok(Ok((name, key))) => {
                self.record(self.rec("account-enrolled", None, ip, json!({"account": name, "key": fingerprint(&key)})).answered(200));
                say(200, &json!({"name": name, "key": key, "fingerprint": fingerprint(&key)}))
            }
            Ok(Err(_)) if self.log_down() => no_code(503, LOG_DOWN, "audit"),
            Ok(Err((code, why))) => no(code, why),
        }
    }

    // ---- sessions ----

    fn token(&self, rq: &Request) -> Option<Token> {
        get(rq, "Cookie")?.split(';').find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('=')).map(cookie_hash)
    }

    /// Ends the sessions `which` names a reason for: recorded, and the head sent once more. With the
    /// person's last one its worker ends.
    fn end(&self, all: &mut HashMap<Token, Session>, event: &'static str, which: impl Fn(&Token, &Session) -> Option<String>) {
        let mut gone = Vec::new();
        all.retain(|token, s| {
            let Some(why) = which(token, s) else { return true };
            self.log.submit(self.rec(event, Some(&s.actor), &s.ip, json!({"account": s.account, "why": why})));
            lock(&self.ended).insert(token.clone(), (now(), why));
            if !gone.iter().any(|w| Arc::ptr_eq(w, &s.worker)) {
                gone.push(s.worker.clone());
            }
            false
        });
        for w in gone {
            let last = !all.values().any(|s| Arc::ptr_eq(&s.worker, &w));
            self.send_head(w, last);
        }
    }

    /// Why `s` is over now, if it is.
    fn due(s: &Session, t: u64) -> Option<String> {
        s.worker.over().or_else(|| (t >= s.active + TIMES.idle).then(|| "You were signed out after 15 minutes without use.".to_owned())).or_else(|| (t >= s.since + TIMES.longest).then(|| "You were signed out: a sign-in lasts at most 10 hours.".to_owned()))
    }

    /// Runs `f` on the live session of the request.
    fn session<T>(&self, rq: &Request, f: impl FnOnce(&mut Session) -> T) -> Result<T, String> {
        let token = self.token(rq).ok_or("You are not signed in.")?;
        let mut all = lock(&self.sessions);
        let t = now();
        self.end(&mut all, "session-end", |k, s| Self::due(s, t).filter(|_| *k == token));
        let Some(s) = all.get_mut(&token) else {
            return Err(lock(&self.ended).get(&token).map_or_else(|| "You are signed out: the service was restarted, or your session ended long ago.".to_owned(), |(_, why)| why.clone()));
        };
        if get(rq, "X-Tether-Active") == Some("1") {
            s.active = t;
        }
        Ok(f(s))
    }

    fn signed_in(&self, s: &Session) -> Value {
        let p = s.worker.person();
        let warning = if self.log_down() { Some(LOG_DOWN) } else { self.isolation };
        json!({
            "signed_in": true, "version": env!("CARGO_PKG_VERSION"), "methods": ["local"],
            "person": {"name": p["name"], "roles": p["manage"], "source": "local", "key": fingerprint(&s.key)},
            "idle_s": TIMES.idle, "ends_at": s.since + TIMES.longest, "ends_in": (s.since + TIMES.longest).saturating_sub(now()), "renew_at": null, "warning": warning,
        })
    }

    fn me(&self, rq: &Request) -> Reply {
        let v = self.session(rq, |s| self.signed_in(s)).unwrap_or_else(|why| {
            let mut v = json!({"signed_in": false, "version": env!("CARGO_PKG_VERSION"), "methods": ["local"]});
            if self.token(rq).is_some() {
                v["why"] = why.into();
            }
            v
        });
        say(200, &v)
    }

    fn sign_out(&self, rq: &Request) -> Reply {
        if let Some(token) = self.token(rq) {
            self.end(&mut lock(&self.sessions), "sign-out", |k, _| (*k == token).then(|| "You are signed out.".to_owned()));
        }
        say(200, &json!({})).with_header(header("Set-Cookie", &format!("{COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0")))
    }

    // ---- commands ----

    fn command(&self, rq: &mut Request, cmd: &str, ip: &str) -> Reply {
        let (worker, person, actor) = match self.session(rq, |s| (s.worker.clone(), s.person.clone(), s.actor.clone())) {
            Ok(s) => s,
            Err(why) => return over(&why),
        };
        let mut args = match body(rq, BODY) {
            Ok(b) if b.is_empty() => json!({}),
            Ok(b) => match serde_json::from_slice(&b) {
                Ok(v @ Value::Object(_)) => v,
                _ => return no(400, "Not a valid request."),
            },
            Err(r) => return r,
        };
        let Some((logged, event)) = offered(cmd, &args) else {
            if let Some(r) = self.fold("command-refused", &actor, ip) {
                self.log.submit(r);
            }
            return no(404, "This is not offered in the browser. Use Tether Manage on a PC.");
        };
        let Some(mut about) = detail(cmd, &args, &self.set.relays) else { return no(400, "Not a valid request.") };
        if event == "diag-ticket" {
            // Its code is chosen here, so that the log names it whatever the relays answer.
            let Some(b) = args.get_mut("body").and_then(Value::as_object_mut) else { return no(400, "Not a valid request.") };
            about = json!({"ticket": crate::diag::new_ticket()});
            b.insert("ticket".into(), about["ticket"].clone());
        }
        let before = person.calls.fetch_add(1, Ordering::SeqCst);
        let _call = Call(&person.calls);
        if before >= CALLS {
            return no_code(503, "Busy with your other requests. Trying again.", "busy");
        }
        self.run(&worker, &person, &actor, cmd, &args, about, (logged, event), get(rq, "X-Tether-Tab"), ip)
    }

    #[allow(clippy::too_many_arguments)]
    fn run(&self, worker: &Worker, person: &Person, actor: &Actor, cmd: &str, args: &Value, mut about: Value, (logged, event): (Logged, &'static str), tab: Option<&str>, ip: &str) -> Reply {
        let _alone = match HEAVY.contains(&cmd).then(|| self.heavy.try_lock()) {
            Some(Err(TryLockError::WouldBlock)) => return no_code(503, "Somebody is reading the logs. Trying again.", "busy"),
            Some(Err(TryLockError::Poisoned(e))) => Some(e.into_inner()),
            Some(Ok(g)) => Some(g),
            None => None,
        };
        let mut draft = None;
        if matches!(cmd, "policy_draft" | "policy_save_draft") {
            let Some(tab) = tab.filter(|t| (1..=64).contains(&t.len())) else { return no(400, "The request names no browser tab.") };
            let d = lock(&person.draft);
            if cmd == "policy_save_draft" && d.as_deref().is_some_and(|other| other != tab) {
                return no_code(409, "Changed in another tab. Load it again.", "tab");
            }
            draft = Some((d, tab));
        }
        let mut opened = None;
        if matches!(cmd, "diag_open" | "diag_zip") {
            let Some(tab) = tab.filter(|t| (1..=64).contains(&t.len())) else { return no(400, "The request names no browser tab.") };
            let o = match person.opened.try_lock() {
                Ok(o) => o,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => return no_code(503, "Another support file is being opened. Trying again.", "busy"),
            };
            if cmd == "diag_zip" {
                match &*o {
                    Some((by, ticket)) if by == tab => about = json!({"ticket": ticket}),
                    Some(_) => return no(409, "Another support file was opened since, in another tab. Open this one again."),
                    None => return no(400, "Open a diagnostics upload first."),
                }
            }
            opened = Some((o, tab));
        }
        if cmd == "diag_delete" {
            let mut d = lock(&person.deletes);
            let t = now();
            d.retain(|at| t < at + 600);
            if d.len() >= DELETES {
                return no(429, format!("At most {DELETES} tickets can be deleted in ten minutes. Wait a while, or use Tether Manage on a PC."));
            }
            d.push(t);
        }
        // Counted once nothing else refuses it.
        if matches!(logged, Logged::Change | Logged::Each) {
            let t = now();
            let mut r = lock(&person.recorded);
            if t >= r.0 + 3600 {
                *r = (t, 0);
            }
            if r.1 >= RECORDS {
                let wait = (r.0 + 3600 - t).div_ceil(60);
                if let Some(r) = lock(&self.folded).answered("command-refused", Some(429), actor.clone(), Some(ip.to_owned()), t) {
                    self.log.submit(r);
                }
                return no(429, format!("One person can make at most {RECORDS} changes, exports and opened support files in an hour. Wait {wait} minutes, or use Tether Manage on a PC."));
            }
            r.1 += 1;
        }
        // Before it is sent.
        let first = match logged {
            Logged::Change => Some(self.rec(event, Some(actor), ip, about.clone())),
            Logged::Draft => self.fold(event, actor, ip).or_else(|| (self.log_down() || now() > self.written.load(Ordering::SeqCst) + WRITABLE).then(|| self.rec(event, Some(actor), ip, Value::Null))),
            Logged::Folded => {
                if let Some(r) = self.fold(event, actor, ip) {
                    self.log.submit(r);
                }
                None
            }
            Logged::Each | Logged::No => None,
        };
        if first.is_some_and(|r| !self.record(r)) {
            return no_code(503, LOG_DOWN, "audit");
        }
        let got = worker.call(cmd, args, ANSWER);
        let ticket = about["ticket"].as_str().unwrap_or("").to_owned();
        if matches!(logged, Logged::Change | Logged::Each) {
            let code = match &got {
                Ok(v) => outcome(v, &self.set.relays),
                Err(Failed::Said(e)) => failed(e["err"].as_str().unwrap_or(""), &self.set.relays),
                Err(Failed::Silent) => (504, vec![]),
            };
            let (code, missing) = code;
            if !missing.is_empty() {
                about["failed"] = json!(missing);
            }
            self.log.submit(self.rec(event, Some(actor), ip, about).answered(code));
        }
        match got {
            Ok(v) if cmd == "diag_zip" => {
                let zip = serde_json::from_str::<Value>(&v).ok().and_then(|v| B64.decode(v["zip"].as_str()?).ok()).unwrap_or_default();
                if zip.len() > DIAG_MAX {
                    return no(400, "This upload is larger than 2 MiB.");
                }
                reply(200, "application/zip", zip).with_header(header("Content-Disposition", &format!("attachment; filename=\"diagnostics-{ticket}.zip\"")))
            }
            Ok(v) => {
                if let Some((mut d, tab)) = draft {
                    *d = Some(tab.to_owned());
                }
                if let Some((mut o, tab)) = opened {
                    *o = Some((tab.to_owned(), ticket));
                }
                reply(200, "application/json", v)
            }
            Err(Failed::Said(e)) => no(400, e["err"].as_str().unwrap_or("")),
            Err(Failed::Silent) => {
                // It may still be opened, unseen.
                if let Some((mut o, _)) = opened {
                    *o = None;
                }
                // The next request finds the session over and says so.
                match worker.over() {
                    Some(why) => no_code(502, &why, "worker"),
                    None => no_code(504, "This took too long.", "worker"),
                }
            }
        }
    }

    // ---- the command line (accounts.rs) ----

    /// One line, whole within five seconds, and its answer.
    fn hear(&self, mut s: &UnixStream) {
        let (begun, limit) = (Instant::now(), Duration::from_secs(5));
        let (mut line, mut b) = (Vec::new(), [0; 512]);
        while !line.ends_with(b"\n") {
            let left = limit.saturating_sub(begun.elapsed());
            if left.is_zero() || line.len() > 4096 || s.set_read_timeout(Some(left)).is_err() {
                return;
            }
            match s.read(&mut b) {
                Ok(n) if n > 0 => line.extend_from_slice(&b[..n]),
                _ => return,
            }
        }
        let _ = s.set_write_timeout(Some(limit));
        let _ = writeln!(s, "{}", self.administer(&String::from_utf8_lossy(&line)));
    }

    fn administer(&self, line: &str) -> Value {
        let v: Value = serde_json::from_str(line).unwrap_or_default();
        if v["key"].as_str() != Some(&self.admin) {
            return json!({"error": "not allowed"});
        }
        let name = v["name"].as_str().unwrap_or("");
        let (event, act): (&'static str, Box<dyn Fn() -> R<String>>) = match v["do"].as_str().unwrap_or("") {
            "list" => return json!({"text": self.accounts.list()}),
            "add" => ("account-added", Box::new(|| self.link(name, false))),
            "reset" => ("account-reset", Box::new(|| self.link(name, true))),
            "remove" => ("account-removed", Box::new(|| self.accounts.remove(name).map(|_| format!("{name} can no longer sign in. Have a key holder remove the key from the team document too.")))),
            _ => return json!({"error": "not a command"}),
        };
        let d = || json!({"account": crate::teamaudit::text(name)});
        if !self.record(self.rec(event, None, "", d())) {
            return json!({"error": LOG_DOWN});
        }
        let done = act();
        if done.is_ok() && event != "account-added" {
            self.end(&mut lock(&self.sessions), "session-end", |_, s| (s.account == name).then(|| "You are signed out: the server's administrator changed this account.".to_owned()));
        }
        self.record(self.rec(event, None, "", d()).answered(if done.is_ok() { 200 } else { 400 }));
        match done {
            Ok(text) => json!({"text": text}),
            Err(e) => json!({"error": e}),
        }
    }

    fn link(&self, name: &str, reset: bool) -> R<String> {
        let old = self.accounts.get(name)?.and_then(|a| a.key);
        let token = self.accounts.link(name, reset)?;
        let old = old.map(|k| format!("\nThe old key {} no longer works here. Have a key holder remove it from the team document.", fingerprint(&k))).unwrap_or_default();
        Ok(format!("{}/enrol#{token}\nGive this link to {name} in person or over a safe channel. It works once, for 24 hours.{old}", self.set.origin))
    }

    // ---- every few seconds ----

    fn tidy(&self, t: u64) {
        self.end(&mut lock(&self.sessions), "session-end", |_, s| Self::due(s, t));
        lock(&self.ended).retain(|_, (at, _)| t < *at + 3600);
        lock(&self.tries).retain(|_, (at, _)| t < *at + 60);
        self.counted(t, false);
        for r in lock(&self.folded).due(t, false) {
            self.log.submit(r);
        }
    }

    fn remove_unused(&self, t: u64) {
        for e in std::fs::read_dir(self.set.state.join("people")).into_iter().flatten().flatten() {
            // Without that file nobody ever got in: the folder's own time.
            let made = || Some(e.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs());
            let last = std::fs::read_to_string(e.path().join("last-sign-in")).ok().and_then(|s| s.trim().parse::<u64>().ok()).or_else(made);
            let Some(last) = last.filter(|l| t > l + UNUSED_DAYS * 86_400) else { continue };
            let folder = e.file_name().to_string_lossy().into_owned();
            if lock(&self.sessions).values().any(|s| s.person.folder == folder) {
                continue;
            }
            let ok = std::fs::remove_dir_all(e.path()).map_err(|e| eprintln!("error: people/{folder}: {e}")).is_ok();
            self.log.submit(self.rec("folder-removed", None, "", json!({"folder": &folder[..folder.len().min(16)], "last_sign_in": last})).answered(if ok { 200 } else { 500 }));
        }
    }
}

/// The service's own user is not enough for a place of its own: a worker runs as that one, too.
fn is_root(s: &UnixStream) -> bool {
    let mut who = libc::ucred { pid: 0, uid: libc::uid_t::MAX, gid: 0 };
    let mut n = std::mem::size_of_val(&who) as libc::socklen_t;
    // SAFETY: an open socket, and pointers to a struct of that size and to its size.
    let r = unsafe { libc::getsockopt(std::os::fd::AsRawFd::as_raw_fd(s), libc::SOL_SOCKET, libc::SO_PEERCRED, std::ptr::from_mut(&mut who).cast(), &mut n) };
    r == 0 && who.uid == 0
}

fn cookie_hash(token: &str) -> Token {
    crate::proposals::sha256_hex(token.as_bytes())
}

// ---- start and stop ----

pub fn run() -> R<()> {
    let set = Settings::read(|k| std::env::var(k).ok())?;
    worker::not_dumpable()?;
    // Everything the service writes is its own user's alone. Stop signals wait for `sigwait` below.
    // SAFETY: before any other thread; the set is initialised by sigemptyset.
    let stop = unsafe {
        libc::umask(0o077);
        let mut s: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut s);
        libc::sigaddset(&mut s, libc::SIGTERM);
        libc::sigaddset(&mut s, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &s, std::ptr::null_mut());
        s
    };
    let run_dir = accounts::run_dir();
    for d in [set.state.join("people"), set.state.join("accounts"), run_dir.clone()] {
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    // Two of them on one folder would break the log's chain.
    let only = std::fs::File::create(set.state.join("lock")).map_err(err)?;
    // SAFETY: a file that stays open as long as the service runs.
    if unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&only), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(format!("Another service already runs with {}.", set.state.display()));
    }
    let log_key = set.state.join("log.key");
    if !log_key.exists() {
        crate::private::write(&log_key, B64.encode(tether_trust::generate_key().to_bytes()).as_bytes())?;
    }
    let key = service::read_log_key(&set.state)?;
    let server = Server::http(set.listen).map_err(|e| format!("LISTEN {}: {e}", set.listen))?;
    let log = Log::start(set.state.join("audit"), set.days, set.megabytes << 20, true).map_err(|e| format!("The service does not run without its log: {}: {e}", set.state.join("audit").display()))?;
    let admin = hex(&random::<32>());
    crate::private::write(&run_dir.join("admin.key"), admin.as_bytes())?;
    let socket = run_dir.join("admin.sock");
    let _ = std::fs::remove_file(&socket);
    let commands = UnixListener::bind(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;

    let mut f = Front {
        accounts: Accounts::new(set.state.join("accounts")),
        set,
        log,
        key,
        admin,
        isolation: None,
        sessions: Mutex::default(),
        ended: Mutex::default(),
        people: Mutex::default(),
        tries: Mutex::default(),
        refused: Mutex::default(),
        password: Mutex::default(),
        waiting: AtomicUsize::new(0),
        heavy: Mutex::default(),
        folded: Mutex::default(),
        failures: AtomicU64::new(0),
        written: AtomicU64::new(0),
    };
    let isolation = Worker::start(f.start("probe"))?.1["isolation"].as_str().unwrap_or("none").to_owned();
    f.isolation = match isolation.as_str() {
        "full" | "partial" => None,
        "weak" => Some(OLD_LANDLOCK),
        _ => Some(NO_LANDLOCK),
    };
    if let Some(w) = f.isolation {
        eprintln!("warning: {w}");
    }
    if !f.record(f.rec("service-start", None, "", json!({"version": env!("CARGO_PKG_VERSION"), "isolation": isolation}))) {
        eprintln!("error: {LOG_DOWN}");
    }
    println!("listening on {}", server.server_addr());
    let f: &'static Front = Box::leak(Box::new(f));
    let server: &'static Server = Box::leak(Box::new(server));
    for _ in 0..THREADS {
        std::thread::spawn(move || {
            while let Ok(mut rq) = server.recv() {
                // A fault in one request ends that request.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.handle(&mut rq))).unwrap_or_else(|_| no(500, "This failed inside the service."));
                let _ = rq.respond(r);
            }
        });
    }
    std::thread::spawn(move || {
        static BUSY: AtomicUsize = AtomicUsize::new(0);
        for s in commands.incoming().flatten() {
            let other = !is_root(&s);
            if other && BUSY.fetch_add(1, Ordering::SeqCst) >= OTHERS {
                BUSY.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let place = other.then(|| Call(&BUSY));
            // Without a thread this connection closes, and the next one tries again.
            let started = std::thread::Builder::new().spawn(move || {
                let _place = place;
                f.hear(&s);
            });
            if let Err(e) = started {
                eprintln!("error: no thread for the command line: {e}");
            }
        }
    });
    std::thread::spawn(move || {
        let (mut head, mut day) = (Instant::now(), None::<Instant>);
        loop {
            f.tidy(now());
            if day.is_none_or(|d| d.elapsed() > Duration::from_secs(86_400)) {
                day = Some(Instant::now());
                f.remove_unused(now());
            }
            if head.elapsed().as_secs() >= TIMES.head {
                head = Instant::now();
                let w = lock(&f.sessions).values().find(|s| s.worker.over().is_none()).map(|s| s.worker.clone());
                if let Some(w) = w {
                    f.send_head(w, false);
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    let mut got = 0;
    // SAFETY: `stop` is the set blocked above.
    unsafe { libc::sigwait(&stop, &mut got) };
    for r in lock(&f.folded).due(now(), true) {
        f.log.submit(r);
    }
    f.counted(now(), true);
    f.record(f.rec("service-stop", None, "", Value::Null));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_assumed_that_is_not_configured() {
        let key = tether_trust::key_to_b64(&tether_trust::generate_key().verifying_key());
        let good = [("PUBLIC_URL", "https://Manage.example.org/"), ("RELAYS", "https://a.example, https://b.example/"), ("ADMIN_PUB_KEY", key.as_str())];
        let read = |change: &[(&str, &str)]| {
            let all: HashMap<&str, &str> = good.iter().chain(change).copied().collect();
            Settings::read(|k| all.get(k).map(|v| v.to_string()))
        };
        let s = read(&[]).unwrap();
        assert_eq!((s.origin.as_str(), s.host.as_str(), s.relays.as_str(), s.listen.to_string().as_str()), ("https://manage.example.org", "manage.example.org", "https://a.example,https://b.example", "127.0.0.1:21130"));
        assert_eq!((s.days, s.megabytes), (90, 512));
        assert!(read(&[("LISTEN", "0.0.0.0:21130"), ("TRUSTED_PROXY", "10.0.0.2")]).is_ok());
        for bad in [
            ("PUBLIC_URL", ""), ("RELAYS", ""), ("RELAYS", " , "), ("ADMIN_PUB_KEY", ""), ("ADMIN_PUB_KEY", "x"),
            ("PUBLIC_URL", "http://manage.example.org"), ("PUBLIC_URL", "https://relay.example.org/manage"),
            ("RELAYS", "http://a.example"), ("RELAYS", "https://a.example,https://b.example/x"),
            ("LISTEN", "0.0.0.0:21130"), ("LISTEN", "21130"), ("TRUSTED_PROXY", "proxy"), ("AUDIT_DAYS", "0"), ("AUDIT_MB", "x"),
        ] {
            assert!(read(&[bad]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_the_table_is_offered_and_admin_only_as_two_whole_requests() {
        for (cmd, how, event) in service::COMMANDS.iter().filter(|c| c.0 != "admin") {
            assert_eq!(offered(cmd, &json!({})), Some((*how, *event)));
            assert_eq!(event.is_empty(), *how == Logged::No, "{cmd}");
        }
        for cmd in ["policy_publish", "keys_unlock", "diag_save", "text_save", "confirm", "service_log", "admin", ""] {
            assert_eq!(offered(cmd, &json!({})), None, "{cmd}");
        }
        let admin = |m: &str, p: &str| offered("admin", &json!({"method": m, "path": p}));
        assert_eq!(admin("POST", "/api/admin/diag-ticket"), Some((Logged::Change, "diag-ticket")));
        assert_eq!(admin("GET", "/api/admin/releases"), Some((Logged::No, "")));
        for (m, p) in [("GET", "/api/admin/diag-ticket"), ("POST", "/api/admin/x/../diag-ticket"), ("GET", "/api/admin/releases?x"), ("GET", "/api/admin/%72eleases"), ("DELETE", "/api/admin/releases")] {
            assert_eq!(admin(m, p), None, "{m} {p}");
        }
    }

    #[test]
    fn the_log_names_the_thing_and_never_its_text() {
        let relays = "https://a.example,https://b.example";
        let detail = |cmd: &str, args: Value| detail(cmd, &args, relays);
        assert_eq!(detail("proposal_put", json!({"kind": "policy", "note": "secret note", "doc": {"serial": 1}, "ticket": "K7Q2M9XD"})), Some(json!({"kind": "policy"})));
        assert_eq!(detail("admin", json!({"method": "POST", "body": {"note": "n"}, "what": "x"})), Some(Value::Null));
        assert_eq!(detail("audit_export", json!({"what": "sessions", "rows": 3})), Some(json!({"what": "sessions", "rows": 3})));
        for server in ["https://b.example", service::SOURCE] {
            assert_eq!(detail("team_activity_accept", json!({"server": server})), Some(json!({"server": server})));
        }
        // What there cannot be is refused, not recorded.
        for (cmd, args) in [("proposal_delete", json!({"kind": "x"})), ("diag_open", json!({"ticket": "\u{1}".repeat(128)})), ("diag_delete", json!({})), ("audit_export", json!({"what": "x", "rows": 1})), ("audit_export", json!({"what": "sessions"})), ("team_activity_accept", json!({"server": "https://c.example"}))] {
            assert_eq!(detail(cmd, args), None, "{cmd}");
        }
        assert_eq!((status_in("The server refused the request. (HTTP 403: no)"), status_in("offline")), (403, 500));
    }

    #[test]
    fn a_change_the_relays_refused_is_not_logged_as_done() {
        let relays = |r: &[Option<&str>]| outcome(&json!(r.iter().enumerate().map(|(i, e)| json!({"server": format!("r{i}"), "ok": e.is_none(), "error": e, "detail": null})).collect::<Vec<_>>()).to_string(), "r0,r1");
        assert_eq!(relays(&[None, None]), (200, vec![]));
        assert_eq!(relays(&[None, Some("The server failed. (HTTP 500: x)")]), (207, vec!["r1".into()]));
        assert_eq!(relays(&[Some("no (HTTP 403: x)"), Some("offline")]), (403, vec!["r0".into(), "r1".into()]));
        assert_eq!(relays(&[Some("offline")]).0, 500);
        assert_eq!(relays(&[]).0, 404, "it named nothing any relay has");
        // A ticket that only some relays took is an error on the page, and there all the same.
        let two = "https://a.example,https://b.example";
        assert_eq!(failed(&format!("{}https://b.example: offline; try later", crate::PARTLY), two), (207, vec!["https://b.example".to_owned()]));
        assert_eq!(failed("https://a.example: no (HTTP 403: x)", two), (403, vec![]));
        // Commands that answer with something else, or nothing, failed as a whole or not at all.
        assert_eq!((outcome("null", two).0, outcome(r#"{"ticket":"AAAAAAAA"}"#, two).0), (200, 200));
    }

    /// A worker that was taken over answers as it likes.
    #[test]
    fn a_worker_cannot_fill_the_log() {
        let two = "https://a.example,https://b.example";
        let no = |server: &str| json!({"server": server, "ok": false});
        let answer = json!([no(&"x".repeat(1 << 20)), no("https://b.example"), no("https://b.example"), no("the relays")]);
        assert_eq!(outcome(&answer.to_string(), two), (500, vec!["https://b.example".to_owned()]));
        assert_eq!(short(json!({"failed": ["x".repeat(DETAIL)]})), json!({"left_out": "too long"}));
        assert_eq!(short(json!({"kind": "team"})), json!({"kind": "team"}));
        assert_eq!(short(Value::Null), Value::Null);
    }

    /// Else a client that does not read its answer holds a thread for good.
    #[test]
    fn a_write_to_a_client_has_a_time_limit() {
        use std::os::fd::FromRawFd;
        let server = Server::http("127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(server.server_addr().to_ip().unwrap()).unwrap();
        client.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let rq = server.recv().unwrap();
        // tiny_http does not hand out the request's socket: the one among ours with this peer.
        let limits: Vec<_> = std::fs::read_dir("/proc/self/fd").unwrap().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).filter_map(|fd| {
            // SAFETY: borrowed for two reading calls, never closed here.
            let s = std::mem::ManuallyDrop::new(unsafe { std::net::TcpStream::from_raw_fd(fd) });
            (s.peer_addr().ok().as_ref() == rq.remote_addr()).then(|| s.write_timeout().unwrap())
        }).collect();
        assert!(!limits.is_empty() && limits.iter().all(|t| *t == Some(Duration::from_secs(30))), "{limits:?}");
    }
}
