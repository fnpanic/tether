//! The service as a whole: its real front and workers against real relays (tether-api, its path in
//! `TETHER_API`) on this machine, with several people, over HTTP as a browser behind the web server.
#![cfg(feature = "service")]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use tether_trust::team::{ManageRole, TeamDoc, TeamMember, Upload};
use tether_trust::{envelope, generate_key, key_to_b64, reqauth, SigningKey};

const SITE: &str = "https://manage.test";

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn new_dir(what: &str) -> PathBuf {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("tether-manage-it-{}-{what}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("{e}: {} {}", self.status, String::from_utf8_lossy(&self.body)))
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
    }
}

fn http(addr: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
    let mut s = TcpStream::connect(addr).unwrap();
    let mut head = format!("{method} {path} HTTP/1.0\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        head += &format!("{k}: {v}\r\n");
    }
    s.write_all((head + "\r\n").as_bytes()).unwrap();
    let _ = s.write_all(body);
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("a response");
    let head = String::from_utf8_lossy(&raw[..at]).into_owned();
    Reply { status: head.split(' ').nth(1).unwrap().parse().unwrap(), head, body: raw[at + 4..].to_vec() }
}

/// A program of the test, ended with it, its folder removed.
struct Running {
    child: Child,
    addr: String,
    dir: PathBuf,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn running(mut cmd: Command, dir: PathBuf) -> Running {
    let log = std::fs::File::create(dir.join("stderr")).unwrap();
    let mut child = cmd.stdout(Stdio::piped()).stderr(log).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let addr = line.trim().strip_prefix("listening on ").unwrap_or_else(|| panic!("{line:?} {}", std::fs::read_to_string(dir.join("stderr")).unwrap())).to_owned();
    Running { child, addr, dir }
}

/// Relays that share an admin key, and the team document's serial.
struct Relays {
    admin: SigningKey,
    all: Vec<Running>,
    serial: u64,
}

impl Relays {
    /// `None` (nothing is tested) without `TETHER_API`, but on the build server that is a fault.
    fn start(n: usize) -> Option<Relays> {
        Relays::start_on(n, |_| {})
    }

    /// `prepare`: puts something into a relay's data folder before it starts.
    fn start_on(n: usize, prepare: impl Fn(&Path)) -> Option<Relays> {
        let Some(bin) = std::env::var_os("TETHER_API") else {
            assert!(std::env::var_os("CI").is_none(), "TETHER_API is not set");
            eprintln!("NOT TESTED: set TETHER_API to a tether-api program");
            return None;
        };
        let admin = generate_key();
        let one = || {
            let dir = new_dir("relay");
            prepare(&dir);
            let mut c = Command::new(&bin);
            c.args(["--data", dir.to_str().unwrap(), "--listen", "127.0.0.1:0"]).env("ADMIN_PUB_KEY", key_to_b64(&admin.verifying_key())).env("RELAY_HOST", "127.0.0.1");
            running(c, dir)
        };
        let all = (0..n).map(|_| one()).collect();
        Some(Relays { admin, all, serial: 0 })
    }

    fn urls(&self) -> Vec<String> {
        self.all.iter().map(|r| format!("http://{}", r.addr)).collect()
    }

    fn put(&self, path: &str, body: &[u8]) {
        for r in &self.all {
            let sig = reqauth::sign_request_for(&self.admin, &format!("http://{}", r.addr), "PUT", path, body, now());
            let got = http(&r.addr, "PUT", path, &[("Host", "t"), (reqauth::HEADER, &sig)], body);
            assert_eq!(got.status, 204, "{}", String::from_utf8_lossy(&got.body));
        }
    }

    /// What a key holder does on the Team page: these keys have these roles, nobody else any.
    fn publish(&mut self, people: &[(&str, &str, &[ManageRole])]) {
        self.serial += 1;
        let members = people.iter().map(|(name, key, roles)| TeamMember { name: name.to_string(), key: key.to_string(), write: false, audit: false, sbom: false, agent: false, customers: vec![], service: false, manage: roles.to_vec() }).collect();
        let doc = TeamDoc { serial: self.serial, oidc: None, roles: BTreeMap::new(), deny: vec![], oidc_only: false, members };
        let up = Upload { team: envelope::sign(&serde_json::to_vec(&doc).unwrap(), &self.admin), config: None };
        self.put("/api/admin/team", &serde_json::to_vec(&up).unwrap());
    }
}

fn program(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_tether-manage"));
    c.env("STATE_DIRECTORY", dir.join("state")).env("RUNTIME_DIRECTORY", dir.join("run"));
    c
}

struct Service(Running);

impl Service {
    fn start(relays: &Relays, env: &[(&str, &str)], prepare: impl FnOnce(&Path)) -> Service {
        let dir = new_dir("service");
        prepare(&dir.join("state"));
        let mut c = program(&dir);
        c.arg("run").env("PUBLIC_URL", SITE).env("RELAYS", relays.urls().join(",")).env("ADMIN_PUB_KEY", key_to_b64(&relays.admin.verifying_key())).env("LISTEN", "127.0.0.1:0").envs(env.iter().copied());
        Service(running(c, dir))
    }

    fn cli(&self, args: &[&str]) -> Output {
        program(&self.0.dir).args(args).output().unwrap()
    }

    fn text(&self, args: &[&str]) -> String {
        let o = self.cli(args);
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    }

    fn post(&self, path: &str, more: &[(&str, &str)], body: &Value) -> Reply {
        let mut h = vec![("Host", "manage.test"), ("Origin", SITE), ("Content-Type", "application/json")];
        for m in more {
            h.retain(|(k, _)| k != &m.0);
            h.push(*m);
        }
        http(&self.0.addr, "POST", path, &h, body.to_string().as_bytes())
    }

    fn get(&self, path: &str, more: &[(&str, &str)]) -> Reply {
        http(&self.0.addr, "GET", path, &[&[("Host", "manage.test")], more].concat(), b"")
    }

    /// The files of the service's log, oldest first.
    fn days(&self) -> Vec<PathBuf> {
        let mut all = Vec::new();
        files(&self.0.dir.join("state/audit"), &mut all);
        all.retain(|p| p.extension().is_some_and(|x| x == "jsonl"));
        all.sort();
        all
    }

    /// Its records, in the order they were written.
    fn log(&self) -> Vec<Value> {
        self.days().iter().flat_map(|p| std::fs::read_to_string(p).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect::<Vec<Value>>()).collect()
    }

    /// The first record that fits, once it is written.
    fn logged(&self, fits: impl Fn(&Value) -> bool) -> Value {
        let t = Instant::now();
        loop {
            if let Some(r) = self.log().into_iter().find(&fits) {
                return r;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "{:#?}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn workers(&self) -> BTreeSet<u32> {
        let me = self.0.child.id();
        let parent = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit(") ").next()?.split(' ').nth(1)?.parse::<u32>().ok());
        std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).filter(|p| parent(*p) == Some(me)).collect()
    }
}

/// Somebody with an account: enrolled over the one-time link, as the page does it.
struct Person {
    name: &'static str,
    ip: &'static str,
    password: String,
    token: String,
    secret: String,
    key: String,
    fingerprint: String,
    step: u64,
    codes: Vec<String>,
}

fn totp(secret: &str, step: u64) -> String {
    let bits: Vec<u8> = secret.bytes().flat_map(|c| (0..5).rev().map(move |i| (b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".iter().position(|x| *x == c).unwrap() as u8) >> i & 1)).collect();
    let raw: Vec<u8> = bits.chunks_exact(8).map(|b| b.iter().fold(0, |n, x| n << 1 | x)).collect();
    let mac = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &raw), &step.to_be_bytes());
    let at = (mac.as_ref()[19] & 15) as usize;
    let n = u32::from_be_bytes(mac.as_ref()[at..at + 4].try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", n % 1_000_000)
}

impl Person {
    fn enrol(s: &Service, name: &'static str, ip: &'static str) -> Person {
        let out = s.text(&["user", "add", name]);
        let token = out.lines().next().unwrap().strip_prefix(&format!("{SITE}/enrol#")).unwrap().to_owned();
        let b = s.post("/api/enrol/begin", &[("X-Forwarded-For", ip)], &json!({"token": token})).json();
        assert_eq!(b["name"], name);
        let mut p = Person { name, ip, password: format!("the password of {name}"), token, secret: b["secret"].as_str().unwrap().to_owned(), key: String::new(), fingerprint: String::new(), step: now() / 30 - 2, codes: vec![] };
        assert!(b["otpauth"].as_str().unwrap().contains(&format!("secret={}", p.secret)));
        let body = json!({"token": p.token, "password": p.password, "code": p.code()});
        let r = s.post("/api/enrol/finish", &[("X-Forwarded-For", ip)], &body);
        assert_eq!(r.status, 200, "{}", r.json());
        (p.key, p.fingerprint) = (r.json()["key"].as_str().unwrap().into(), r.json()["fingerprint"].as_str().unwrap().into());
        assert_eq!(p.fingerprint, tether_trust::team::fingerprint(&tether_trust::key_from_b64(&p.key).unwrap()));
        // The link works once.
        assert_eq!(s.post("/api/enrol/finish", &[("X-Forwarded-For", ip)], &body).status, 410);
        assert_eq!(s.post("/api/enrol/begin", &[("X-Forwarded-For", ip)], &json!({"token": p.token})).status, 410);
        p
    }

    /// A code not used yet, waiting for one if need be.
    fn code(&mut self) -> String {
        while self.step + 1 > now() / 30 + 1 {
            std::thread::sleep(Duration::from_millis(200));
        }
        self.step = (self.step + 1).max(now() / 30 - 1);
        self.codes.push(totp(&self.secret, self.step));
        self.codes.last().unwrap().clone()
    }

    fn sign_in(&mut self, s: &Service) -> Reply {
        let code = self.code();
        self.sign_in_with(s, &code)
    }

    fn sign_in_with(&self, s: &Service, code: &str) -> Reply {
        s.post("/api/signin", &[("X-Forwarded-For", self.ip)], &json!({"name": self.name, "password": self.password, "code": code}))
    }

    fn open<'a>(&mut self, s: &'a Service) -> Browser<'a> {
        let r = self.sign_in(s);
        assert_eq!(r.status, 200, "{}", r.json());
        assert_eq!(r.json()["person"]["key"], self.fingerprint.as_str());
        let set = r.header("Set-Cookie").unwrap();
        assert!(set.starts_with("__Host-tether-manage=") && set.ends_with("; Path=/; Secure; HttpOnly; SameSite=Strict"), "{set}");
        Browser { s, cookie: set.split(';').next().unwrap().to_owned(), ip: self.ip }
    }
}

struct Browser<'a> {
    s: &'a Service,
    cookie: String,
    ip: &'static str,
}

impl Browser<'_> {
    fn tab(&self, tab: &str, cmd: &str, args: Value) -> Reply {
        self.s.post(&format!("/api/cmd/{cmd}"), &[("Cookie", &self.cookie), ("X-Forwarded-For", self.ip), ("X-Tether-Tab", tab), ("X-Tether-Active", "1")], &args)
    }
    fn cmd(&self, cmd: &str, args: Value) -> Reply {
        self.tab("t1", cmd, args)
    }
    fn ok(&self, cmd: &str, args: Value) -> Value {
        let r = self.cmd(cmd, args);
        assert_eq!(r.status, 200, "{cmd}: {}", r.json());
        r.json()
    }
    fn refused(&self, cmd: &str, args: Value, status: u16) -> Value {
        let r = self.cmd(cmd, args);
        assert_eq!(r.status, status, "{cmd}: {}", String::from_utf8_lossy(&r.body));
        r.json()
    }
    fn me(&self) -> Value {
        self.s.get("/api/me", &[("Cookie", &self.cookie)]).json()
    }
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for p in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
        if p.is_dir() { files(&p, out) } else { out.push(p) }
    }
}

/// Whole lines of `day`'s log, chained, up to `size` bytes: `day` as `date -d` takes it.
fn filler(state: &Path, day: &str, size: usize) -> PathBuf {
    use sha2::Digest;
    let name = String::from_utf8(Command::new("date").args(["-u", "-d", day, "+%F"]).output().unwrap().stdout).unwrap();
    std::fs::create_dir_all(state.join("audit")).unwrap();
    let (mut text, mut prev) = (String::new(), "0".repeat(64));
    while text.len() < size {
        let line = format!("{{\"ts\":{},\"event\":\"filler\",\"detail\":\"{}\",\"prev\":\"{prev}\"}}", now(), "x".repeat(800));
        prev = sha2::Sha256::digest(line.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        text += &(line + "\n");
    }
    let file = state.join("audit").join(format!("{}.jsonl", name.trim()));
    std::fs::write(&file, text).unwrap();
    file
}

const TICKET: &str = "/api/admin/diag-ticket";

#[test]
fn two_people_work_side_by_side() {
    use ManageRole::*;
    let Some(mut relays) = Relays::start(2) else { return };
    let s = Service::start(&relays, &[], |_| {});

    // ---- what is not the service's own page gets nothing ----
    assert_eq!((s.get("/healthz", &[("Host", "127.0.0.1")]).status, s.get("/healthz", &[]).body), (200, b"ok".to_vec()));
    let me = s.get("/api/me", &[]);
    assert_eq!((me.status, me.json()), (200, json!({"signed_in": false, "version": env!("CARGO_PKG_VERSION"), "methods": ["local"]})));
    for (h, want) in [("Content-Security-Policy", "frame-ancestors 'none'"), ("Strict-Transport-Security", "max-age"), ("X-Content-Type-Options", "nosniff"), ("Referrer-Policy", "no-referrer"), ("Cache-Control", "no-store")] {
        assert!(me.header(h).is_some_and(|v| v.contains(want)), "{h}");
    }
    assert_eq!(s.get("/api/me", &[("Host", "other.test")]).status, 421);
    let sign_in = json!({"name": "anna", "password": "x", "code": "1"});
    for (h, v, status) in [("Origin", "https://other.test", 403), ("Origin", "null", 403), ("Host", "other.test", 421), ("Content-Type", "application/x-www-form-urlencoded", 415), ("Sec-Fetch-Site", "cross-site", 403)] {
        assert_eq!(s.post("/api/signin", &[(h, v)], &sign_in).status, status, "{h}: {v}");
    }
    assert_eq!(http(&s.0.addr, "POST", "/api/signin", &[("Host", "manage.test"), ("Content-Type", "application/json")], b"{}").status, 403, "no Origin");
    assert_eq!(s.get("/api/cmd/state", &[]).status, 404);
    assert_eq!(s.post("/api/cmd/state", &[], &json!({})).json()["ended"], true);
    assert_eq!(s.post("/api/signin", &[], &json!({"name": "x".repeat(2000)})).status, 413);

    // ---- accounts: nothing works before a key holder has approved the key ----
    let mut anna = Person::enrol(&s, "anna", "192.0.2.1");
    let mut ben = Person::enrol(&s, "ben", "192.0.2.2");
    assert!(!s.cli(&["user", "add", "anna"]).status.success());
    let used = anna.codes[0].clone();
    let same = anna.sign_in_with(&s, &used);
    let nobody = s.post("/api/signin", &[("X-Forwarded-For", "192.0.2.9")], &json!({"name": "nobody", "password": "x", "code": "123456"}));
    let wrong = s.post("/api/signin", &[("X-Forwarded-For", "192.0.2.9")], &json!({"name": "ben", "password": "wrong", "code": totp(&ben.secret, now() / 30)}));
    assert_eq!((same.status, nobody.status, wrong.status), (401, 401, 401));
    assert!(same.body == nobody.body && wrong.body == nobody.body, "the answer tells nothing");
    let r = anna.sign_in(&s);
    assert_eq!((r.status, r.json()["pending"].clone(), r.json()["key"].clone()), (403, json!(true), json!(anna.fingerprint)));
    assert!(r.header("Set-Cookie").is_none());

    let signed_in = || {
        let mut all = Vec::new();
        files(&s.0.dir.join("state/people"), &mut all);
        all.iter().filter(|p| p.ends_with("last-sign-in")).count()
    };
    assert_eq!(signed_in(), 0, "wrong passwords and an account without approval are no sign-in");

    // ---- approved: each their own person ----
    relays.publish(&[("Anna Berger", &anna.key, &[PolicyEditor]), ("Ben Kurz", &ben.key, &[KeyHolder])]);
    let a = anna.open(&s);
    let anna_worker = s.workers();
    assert_eq!(anna_worker.len(), 1, "one worker, those of refused sign-ins are gone");
    let b = ben.open(&s);
    assert_eq!((s.workers().len(), signed_in()), (2, 2));
    let me = a.me();
    assert_eq!((me["person"].clone(), me["renew_at"].clone(), me["idle_s"].clone()), (json!({"name": "Anna Berger", "roles": ["policy-editor"], "source": "local", "key": anna.fingerprint}), Value::Null, json!(900)));
    assert!(me["ends_at"].as_u64().unwrap() > now() + 9 * 3600 && (9 * 3600..=10 * 3600).contains(&me["ends_in"].as_u64().unwrap()));
    assert_eq!(b.me()["person"]["name"], "Ben Kurz");
    let state = a.ok("state", json!({}));
    assert_eq!((state["exists"].clone(), state["unlocked"].clone(), state["data_dir"].clone(), state["servers"].clone()), (json!(false), json!(false), Value::Null, json!(relays.urls())));
    assert_eq!(state["signin"]["manage"], json!(["policy-editor"]));

    // ---- drafts apart, proposals under the right names ----
    for (who, serial) in [(&a, 111), (&b, 222)] {
        let d = who.ok("policy_draft", json!({"live": null}));
        let mut bundle = d[0].clone();
        bundle["serial"] = json!(serial);
        who.ok("policy_save_draft", json!({"bundle": bundle, "base": d[1]}));
    }
    assert_eq!((a.ok("policy_draft", json!({}))[0]["serial"].clone(), b.ok("policy_draft", json!({}))[0]["serial"].clone()), (json!(111), json!(222)));
    let doc = a.ok("policy_draft", json!({}));
    a.ok("proposal_put", json!({"kind": "policy", "doc": doc[0], "note": "my secret note", "base": ""}));
    let list = b.ok("proposals_list", json!({"kind": "policy"}));
    assert_eq!((list["proposals"][0]["author"]["name"].clone(), list["proposals"].as_array().unwrap().len()), (json!("Anna Berger"), 1));

    // Refused by every relay, which the command itself only lists: the log says so too.
    relays.publish(&[("Anna Berger", &anna.key, &[PolicyEditor]), ("Ben Kurz", &ben.key, &[PolicyEditor])]);
    b.ok("proposal_put", json!({"kind": "policy", "doc": doc[0], "note": "", "base": ""}));
    let his = a.ok("proposals_list", json!({"kind": "policy"}))["proposals"].as_array().unwrap().iter().find(|p| p["author"]["name"] == "Ben Kurz").unwrap()["ids"].clone();
    assert!(a.ok("proposal_delete", json!({"kind": "policy", "ids": his})).as_array().unwrap().iter().all(|r| r["ok"] == false));

    // ---- two tabs of one person ----
    let bundle = a.tab("t2", "policy_draft", json!({})).json()[0].clone();
    let late = a.tab("t1", "policy_save_draft", json!({"bundle": bundle, "base": ""}));
    assert_eq!((late.status, late.json()["code"].clone()), (409, json!("tab")));
    assert_eq!(a.tab("t2", "policy_save_draft", json!({"bundle": bundle, "base": ""})).status, 200);
    assert_eq!(a.s.post("/api/cmd/policy_draft", &[("Cookie", &a.cookie)], &json!({})).status, 400, "no tab named");

    // ---- commands not offered ----
    for (cmd, args) in [("policy_publish", json!({})), ("keys_unlock", json!({"passphrase": "x"})), ("text_save", json!({"path": "/tmp/x", "text": "x"})), ("service_log", json!({})), ("confirm", json!({})), ("admin", json!({"method": "GET", "path": "/api/admin/x/../status"})), ("admin", json!({"method": "PUT", "path": "/api/admin/policy"}))] {
        a.refused(cmd, args, 404);
    }

    // ---- each role: what the relays let it do ----
    let ticket = || ("admin", json!({"method": "POST", "path": TICKET, "body": {"note": "n"}}));
    let propose = |kind: &'static str| ("proposal_put", json!({"kind": kind, "doc": if kind == "policy" { doc[0].clone() } else { json!({"channel": "stable", "version": "1.0.0", "files": [{"name": "Tether.exe", "sha256": "a".repeat(64)}]}) }, "note": "", "base": ""}));
    for (role, may, may_not) in [
        (Auditor, vec![("devices_all", json!({})), ("audit_all", json!({"since": 0, "limit": 10})), ("session_report", json!({"since": 0, "until": now()})), ("policy_history", json!({}))], vec![ticket(), propose("policy"), ("team_load", json!({}))]),
        (Operator, vec![ticket(), ("diag_list", json!({"archived": false}))], vec![propose("policy"), propose("release")]),
        (Publisher, vec![propose("release"), ("proposals_list", json!({"kind": "release"}))], vec![ticket(), propose("policy")]),
        (PolicyEditor, vec![propose("policy"), ("team_load", json!({}))], vec![ticket(), propose("release")]),
        (KeyHolder, vec![("team_load", json!({})), ("proposals_list", json!({"kind": "team"}))], vec![ticket(), propose("policy")]),
    ] {
        relays.publish(&[("Anna Berger", &anna.key, &[PolicyEditor]), ("Ben Kurz", &ben.key, &[role])]);
        for (cmd, args) in may {
            b.ok(cmd, args);
        }
        for (cmd, args) in may_not {
            let e = b.refused(cmd, args, 400);
            assert!(e["error"].as_str().unwrap().contains("HTTP 403"), "{role:?} {cmd}: {e}");
        }
    }

    // ---- the log: who, from where; its head on every relay; the check of a copy ----
    let seen = b.ok("team_activity", json!({"filter": {"since": now() - 600, "limit": 5000}, "deep": false}));
    let of = |event: &str, relay: &str| seen["records"].as_array().unwrap().iter().filter(|r| r["event"] == event && r["relay"] == relay).cloned().collect::<Vec<_>>();
    let own = seen["relays"].as_array().unwrap().iter().find(|r| r["server"] == "This service").unwrap().clone();
    assert_eq!((own["ok"].clone(), own["warnings"].clone()), (json!(true), json!([])), "{own}");
    let (logs, lines) = (s.days(), s.log());
    let written = |event: &str| lines.iter().filter(|r| r["event"] == event).collect::<Vec<_>>();
    assert_eq!(of("proposal-put", "This service").len(), written("proposal-put").len());
    let put = written("proposal-put");
    let first = put.iter().find(|r| r["actor"]["name"] == "Anna Berger").unwrap();
    assert_eq!(first["actor"]["upn"], "anna", "the account beside the name the relays give");
    assert_eq!((first["ip"].clone(), first["detail"].clone(), first.get("result")), (json!("192.0.2.1"), json!({"kind": "policy"}), None), "recorded before it was sent");
    assert!(put.iter().any(|r| r["actor"]["name"] == "Anna Berger" && r["result"] == 200) && put.iter().any(|r| r["actor"]["name"] == "Ben Kurz" && r["result"] == 403));
    let deleted: Vec<_> = written("proposal-delete").iter().filter_map(|r| r.get("result")).cloned().collect();
    assert_eq!(deleted, [json!(403)]);
    let why: Vec<Value> = written("sign-in-refused").iter().map(|r| r["detail"].clone()).collect();
    assert_eq!(why, [json!({"account": "anna", "why": "code used before"}), json!({"account": null, "why": "password or code"}), json!({"account": "ben", "why": "password or code"})]);
    for relay in relays.urls() {
        assert!(!of("service-log", &relay).is_empty(), "no head on {relay}");
        assert!(of("proposal-put", &relay).iter().any(|r| r["actor"]["name"] == "Anna Berger"));
    }
    let mut csv = String::from("time (UTC),relay,person,oid,event,target,detail,result,self-reported,ip\r\n");
    for r in of("service-log", &relays.urls()[0]) {
        csv += &format!("2126-01-01T00:00:00.000Z,{},{},,service-log,,\"{}\",204,yes,\r\n", relays.urls()[0], r["actor"]["name"].as_str().unwrap(), r["detail"].to_string().replace('"', "\"\""));
    }
    let copy = new_dir("copy");
    for p in &logs {
        std::fs::copy(p, copy.join(p.file_name().unwrap())).unwrap();
    }
    std::fs::write(copy.join("heads.csv"), csv).unwrap();
    let key = s.text(&["log-key"]);
    let check = || s.cli(&["audit-check", copy.to_str().unwrap(), "--key", key.trim(), "--heads", copy.join("heads.csv").to_str().unwrap()]);
    let good = check();
    assert!(good.status.success(), "{}", String::from_utf8_lossy(&good.stderr));
    let day = std::fs::read_dir(&copy).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "jsonl")).unwrap();
    std::fs::write(&day, std::fs::read_to_string(&day).unwrap().replacen("\"account\":\"anna\"", "\"account\":\"hans\"", 1)).unwrap();
    assert!(!check().status.success());
    std::fs::remove_dir_all(&copy).unwrap();

    // ---- memory, once ----
    let measured: Vec<String> = s.workers().iter().map(|p| std::fs::read_to_string(format!("/proc/{p}/status")).unwrap().lines().filter(|l| ["VmHWM", "VmRSS", "RssAnon", "VmData", "Threads"].iter().any(|k| l.starts_with(k))).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(", ")).collect();
    println!("memory per worker: {measured:#?}");

    // ---- a worker shut in: Anna's draft is a link to Ben's ----
    let mut drafts = Vec::new();
    files(&s.0.dir.join("state/people"), &mut drafts);
    let draft = |serial: &str| drafts.iter().find(|p| p.ends_with("policy/draft.json") && std::fs::read_to_string(p).unwrap().contains(serial)).unwrap().clone();
    let (hers, his) = (draft("111"), draft("222"));
    let kept = s.0.dir.join("kept");
    std::fs::rename(&hers, &kept).unwrap();
    std::os::unix::fs::symlink(&his, &hers).unwrap();
    let isolation = of("service-start", "This service")[0]["detail"]["isolation"].clone();
    println!("isolation: {isolation}");
    let e = a.refused("policy_draft", json!({}), 400);
    assert!(e["error"].as_str().unwrap().contains("Permission denied"), "{e}");
    std::fs::rename(&kept, &hers).unwrap();
    assert_eq!(a.ok("policy_draft", json!({}))[0]["serial"], 111);

    // ---- a killed worker ends its person's session only ----
    let front = std::fs::read(format!("/proc/{}/cmdline", s.0.child.id())).unwrap();
    assert!(front.ends_with(b"\0run\0"));
    for p in s.workers() {
        let line = std::fs::read(format!("/proc/{p}/cmdline")).unwrap();
        assert_eq!(line, b"/proc/self/exe\0worker\0");
        assert!(std::fs::read(format!("/proc/{p}/environ")).is_err(), "its memory is closed to others of the same user");
        assert!(std::fs::read_to_string(format!("/proc/{p}/status")).unwrap().contains("Seccomp:\t2\n"), "it can copy itself");
        let limits = std::fs::read_to_string(format!("/proc/{p}/limits")).unwrap();
        assert!(limits.lines().any(|l| l.starts_with("Max processes") && l.split_whitespace().nth(3) == Some("2000")), "{limits}");
    }
    Command::new("kill").args(["-9", &anna_worker.first().unwrap().to_string()]).status().unwrap();
    let t = Instant::now();
    while a.cmd("state", json!({})).status != 401 {
        assert!(t.elapsed() < Duration::from_secs(5));
    }
    assert_eq!((a.me()["signed_in"].clone(), b.me()["signed_in"].clone()), (json!(false), json!(true)));
    b.ok("state", json!({}));
    assert_eq!(anna.open(&s).ok("policy_draft", json!({}))[0]["serial"], 111, "her draft is still there");

    // ---- a removed entry: over with the next request, not only at the next check ----
    relays.publish(&[("Anna Berger", &anna.key, &[PolicyEditor])]);
    let _ = b.cmd("policy_history", json!({}));
    let r = b.cmd("policy_history", json!({}));
    assert_eq!((r.status, r.json()["ended"].clone()), (401, json!(true)));
    assert!(r.json()["error"].as_str().unwrap().contains("no longer accepted"), "{}", r.json());

    // ---- reset and removal by the administrator; sign-out ----
    let a = anna.open(&s);
    // Who connects to the command line's socket and says nothing keeps nobody waiting.
    let silent: Vec<_> = (0..12).map(|_| std::os::unix::net::UnixStream::connect(s.0.dir.join("run/admin.sock")).unwrap()).collect();
    let t = Instant::now();
    s.text(&["user", "reset", "anna"]);
    assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    drop(silent);
    assert_eq!(a.cmd("state", json!({})).status, 401);
    assert!(s.text(&["user", "list"]).contains("anna\t"));
    s.text(&["user", "remove", "ben"]);
    assert!(!s.text(&["user", "list"]).contains("ben"));
    let out = s.post("/api/signout", &[("Cookie", &a.cookie)], &json!({}));
    assert_eq!((out.status, out.json()), (200, json!({})));

    // ---- no secret anywhere in clear ----
    let mut all = Vec::new();
    files(&s.0.dir, &mut all);
    for p in all.iter().filter(|p| !p.ends_with("admin.sock")) {
        let text = String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned();
        for who in [&anna, &ben] {
            for secret in [&who.password, &who.token, &who.secret, &who.codes[1], &a.cookie.split_once('=').unwrap().1.to_owned(), &"my secret note".to_owned()] {
                // Six digits also occur by chance, in hashes and times: only as a value of its own.
                let hit = if secret.len() == 6 { text.contains(&format!("\"{secret}\"")) } else { text.contains(secret.as_str()) };
                assert!(!hit, "{}: {secret}", p.display());
            }
        }
        use std::os::unix::fs::PermissionsExt;
        if p.starts_with(s.0.dir.join("state")) {
            assert_eq!(std::fs::metadata(p).unwrap().permissions().mode() & 0o077, 0, "{}", p.display());
        }
    }
}

/// The log at its size limit: sign-ins and changes are refused before anything reaches a relay,
/// reading goes on, and every page is told.
#[test]
fn a_full_log_refuses_changes_and_not_reading() {
    let Some(mut relays) = Relays::start(1) else { return };
    // Today's file, 20 kB below the limit of 1 MB.
    let s = Service::start(&relays, &[("AUDIT_MB", "1")], |state| drop(filler(state, "today", (1 << 20) - 20_000)));
    let mut carla = Person::enrol(&s, "carla", "192.0.2.3");
    let mut dora = Person::enrol(&s, "dora", "192.0.2.4");
    relays.publish(&[("Carla", &carla.key, &[ManageRole::Operator]), ("Dora", &dora.key, &[ManageRole::Operator])]);
    let c = carla.open(&s);
    assert_eq!(c.me()["warning"], Value::Null, "or this kernel has no Landlock");
    let bundle = c.ok("policy_draft", json!({"live": null}))[0].clone();
    let save = || c.cmd("policy_save_draft", json!({"bundle": bundle, "base": ""}));
    assert_eq!(save().status, 200);
    let ticket = || c.cmd("admin", json!({"method": "POST", "path": TICKET, "body": {"note": "n"}}));
    // What still fits, once everything so far is written.
    let room = || {
        std::thread::sleep(Duration::from_millis(100));
        (1 << 20) - s.days().iter().map(|p| std::fs::metadata(p).unwrap().len() as i64).sum::<i64>()
    };
    let mut made = 0;
    while room() > 2000 {
        assert_eq!(ticket().status, 200);
        made += 1;
        assert!(made < 100);
    }
    // Two records each, both with the name: until not even a saved draft fits, and nothing has failed yet.
    let pad = |n: i64| {
        let before = room();
        s.cli(&["user", "remove", &"x".repeat(n as usize)]);
        before - room()
    };
    let (short, mut left) = (pad(1) - 2, room());
    while left > 150 {
        let after = |n: &i64| left - short - 2 * n;
        let n = (1..=128).find(|n| (0..=150).contains(&after(n))).or_else(|| (1..=128).rev().find(|n| after(n) >= short + 2));
        pad(n.unwrap());
        left = room();
    }
    assert_eq!(c.me()["warning"], Value::Null, "nobody knows yet");
    std::thread::sleep(Duration::from_secs(12));
    let r = save();
    assert_eq!((r.status, r.json()["code"].clone()), (503, json!("audit")), "a saved draft that is not logged");
    let refused = ticket();
    assert_eq!((refused.status, refused.json()["code"].clone()), (503, json!("audit")));
    assert!(made > 3);
    assert_eq!(c.ok("diag_list", json!({"archived": false}))["tickets"].as_array().unwrap().len(), made, "the refused one reached no relay");
    assert!(c.me()["warning"].as_str().unwrap().contains("cannot be written"));
    c.ok("team_activity", json!({"filter": {}, "deep": false}));
    let r = dora.sign_in(&s);
    assert_eq!((r.status, r.json()["code"].clone(), r.header("Set-Cookie")), (503, json!("audit"), None));
    assert!(!s.cli(&["user", "add", "emil"]).status.success());

    // A second one on the same folder does not start.
    let mut second = program(&s.0.dir);
    second.arg("run").env("PUBLIC_URL", SITE).env("RELAYS", "https://a.example").env("ADMIN_PUB_KEY", B64.encode(relays.admin.verifying_key().as_bytes())).env("LISTEN", "127.0.0.1:0");
    let o = second.output().unwrap();
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("Another service"));
}

/// The monthly report through the service: more records than one answer of a relay holds, and a note
/// a technician posted; every role may read it.
#[test]
fn the_monthly_report_is_complete() {
    let Some(mut relays) = Relays::start(2) else { return };
    let (day, sessions) = ((now() / 86_400 - 1) * 86_400, 4_000);
    let mut log = String::new();
    for i in 0..sessions {
        let who = [("connect", "0".to_owned(), ""), ("login", (u64::MAX - i).to_string(), r#","peer_id":"987654321","peer_name":"Anna Berger","conn_type":"remote""#), ("disconnect", (u64::MAX - i).to_string(), "")];
        for (n, (action, session, more)) in who.into_iter().enumerate() {
            log += &format!("{{\"ts\":{},\"kind\":\"conn\",\"action\":\"{action}\",\"id\":\"123456789\",\"uuid\":\"dXVpZC1vZi1hLWNvbXB1dGVyLTEyMzQ1Njc4OQ==\",\"conn_id\":{i},\"session_id\":\"{session}\"{more},\"nonce\":\"3f0c3c1e-0000-4000-8000-{i:010}-{n}\",\"src\":\"192.0.2.1\"}}\n", day + i * 86_400 / sessions + n as u64);
        }
    }
    let name = String::from_utf8(Command::new("date").args(["-u", "-d", &format!("@{day}"), "+%F"]).output().unwrap().stdout).unwrap();
    std::fs::create_dir_all(relays.all[0].dir.join("audit")).unwrap();
    std::fs::write(relays.all[0].dir.join(format!("audit/{}.jsonl", name.trim())), log).unwrap();

    let s = Service::start(&relays, &[], |_| {});
    let mut flo = Person::enrol(&s, "flo", "192.0.2.6");
    let tech = generate_key();
    relays.publish(&[("Flo", &flo.key, &[ManageRole::Auditor]), ("Anna Berger", &key_to_b64(&tech.verifying_key()), &[])]);
    let (addr, path) = (&relays.all[1].addr, "/api/team/session-note");
    let body = json!({"tether_id": "123456789", "session": u64::MAX.to_string(), "reference": "INC-1", "text": "ä".repeat(500)}).to_string();
    let sig = reqauth::sign_request_for_kid(&tech, &format!("http://{addr}"), "POST", path, body.as_bytes(), now());
    let r = http(addr, "POST", path, &[("Host", "t"), (reqauth::HEADER, &sig)], body.as_bytes());
    assert_eq!(r.status, 204, "{}", String::from_utf8_lossy(&r.body));

    let f = flo.open(&s);
    let out = f.ok("session_report", json!({"since": day, "until": now()}));
    let read = |n: usize| out["relays"][n]["records"].as_str().unwrap().lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["nonce"].to_string()).collect::<BTreeSet<_>>().len();
    assert_eq!((read(0), read(1)), (sessions as usize * 2, 0));
    let expected: Vec<Value> = relays.urls().iter().map(|u| json!([u, []])).collect();
    assert_eq!(out["relays"].as_array().unwrap().iter().map(|r| json!([r["server"], r["gaps"]])).collect::<Vec<_>>(), expected);
    let notes = f.ok("team_activity", json!({"filter": {"since": day, "event": "session-note", "lines": true}, "deep": true}));
    let of = notes["relays"].as_array().unwrap();
    let note: Value = serde_json::from_str(of[1]["records"].as_str().unwrap()).unwrap();
    assert_eq!((&of[0]["records"], &note["actor"]["name"], &note["detail"]["session"]), (&json!(""), &json!("Anna Berger"), &json!(u64::MAX.to_string())));
    assert!(of.iter().all(|r| r["ok"] == true && r["cut"] == false && r["more"] == false && r["warnings"] == json!([])), "{of:?}");
    s.logged(|r| r["event"] == "session-audit-read" && r["actor"]["upn"] == "flo");
    // A relay that no longer keeps the beginning says so.
    let old = f.ok("session_report", json!({"since": day - 200 * 86_400, "until": now()}));
    assert!(old["relays"].as_array().unwrap().iter().all(|r| r["gaps"].to_string().contains("no longer keeps")), "{}", old["relays"][0]["gaps"]);
}

/// Three relays with more session records and more notes than fit: each gives its newest up to its
/// share, the answers stay below what the front takes from a worker, and the worker has the memory.
#[test]
fn a_full_report_fits_into_a_worker() {
    use sha2::Digest;
    let day = (now() / 86_400 - 1) * 86_400;
    let (logins, notes) = (14_000u64, 4_000u64);
    let (mut log, mut team, mut prev) = (String::new(), String::new(), "0".repeat(64));
    for i in 0..logins {
        let ts = day + i * 80_000 / logins;
        let of = format!("\"id\":\"123456789\",\"uuid\":\"dXVpZC1vZi1hLWNvbXB1dGVyLTEyMzQ1Njc4OQ==\",\"conn_id\":{i},\"session_id\":\"{}\"", u64::MAX - i);
        log += &format!("{{\"ts\":{ts},\"kind\":\"conn\",\"action\":\"login\",{of},\"peer_id\":\"987654321\",\"peer_name\":\"{}\",\"nonce\":\"3f0c3c1e-0000-4000-8000-{i:010}-1\"}}\n", "x".repeat(128));
        log += &format!("{{\"ts\":{ts},\"kind\":\"conn\",\"action\":\"disconnect\",{of},\"nonce\":\"3f0c3c1e-0000-4000-8000-{i:010}-2\"}}\n");
    }
    for i in 0..notes {
        let line = json!({"ts": day + i * 80_000 / notes, "event": "session-note", "actor": {"key_fingerprint": "ab", "name": "Anna"}, "target": {"tether_id": "123456789"}, "detail": {"session": i.to_string(), "text": "\u{1F600}".repeat(500)}, "result": 204, "prev": prev}).to_string();
        prev = sha2::Sha256::digest(line.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        team += &(line + "\n");
    }
    let name = String::from_utf8(Command::new("date").args(["-u", "-d", &format!("@{day}"), "+%F"]).output().unwrap().stdout).unwrap();
    let Some(mut relays) = Relays::start_on(3, |dir| {
        for (folder, text) in [("audit", &log), ("team-audit", &team)] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join(format!("{}.jsonl", name.trim())), text).unwrap();
        }
    }) else { return };
    let s = Service::start(&relays, &[], |_| {});
    let mut flo = Person::enrol(&s, "flo", "192.0.2.6");
    relays.publish(&[("Flo", &flo.key, &[ManageRole::Auditor])]);
    let f = flo.open(&s);
    let sizes = |out: &Value| out["relays"].as_array().unwrap().iter().filter_map(|r| r["records"].as_str()).filter(|r| !r.is_empty()).map(|r| json!(r).to_string().len()).collect::<Vec<_>>();
    let share = 8 << 20;
    let full = |sizes: Vec<usize>| assert!(sizes.len() == 3 && sizes.iter().all(|n| *n <= share + 2 && *n > share - 4096), "{sizes:?}");
    for _ in 0..2 {
        let out = f.ok("session_report", json!({"since": day, "until": now()}));
        full(sizes(&out));
        assert!(out["relays"].as_array().unwrap().iter().all(|r| r["gaps"].to_string().contains("the oldest are missing")), "{}", out["relays"][0]["gaps"]);
        let out = f.ok("team_activity", json!({"filter": {"since": day, "event": "session-note", "lines": true}, "deep": true}));
        full(sizes(&out));
        assert!(out["relays"].as_array().unwrap().iter().all(|r| r["more"] == true && r["missing"] == json!([])), "{:?}", out["relays"][0]["missing"]);
    }
}

/// One person cannot push older days out of the log, and neither can wrong passwords.
#[test]
fn nobody_floods_the_log() {
    let Some(mut relays) = Relays::start(1) else { return };
    let mut old = PathBuf::new();
    let mut s = Service::start(&relays, &[("AUDIT_MB", "1")], |state| old = filler(state, "yesterday", 800_000));
    let mut flo = Person::enrol(&s, "flo", "192.0.2.6");
    relays.publish(&[("Flo", &flo.key, &[ManageRole::PolicyEditor])]);
    let f = flo.open(&s);
    // What there cannot be is refused before it is recorded, and does not count.
    for (cmd, args) in [("proposal_delete", json!({"kind": "x".repeat(5000), "ids": {}})), ("audit_export", json!({"what": "x", "rows": 1})), ("admin", json!({"method": "POST", "path": TICKET, "body": "x"})), ("diag_zip", json!({}))] {
        f.refused(cmd, args, 400);
    }
    let got: Vec<u16> = (0..600).map(|_| f.cmd("proposal_delete", json!({"kind": "policy", "ids": {}})).status).collect();
    assert!(got[..300].iter().all(|c| *c == 200) && got[300..].iter().all(|c| *c == 429), "{got:?}");
    f.ok("policy_draft", json!({"live": null}));
    s.logged(|r| r["event"] == "command-refused" && r["result"] == 429 && r["actor"]["upn"] == "flo");

    for i in 0..22 {
        let r = s.post("/api/signin", &[("X-Forwarded-For", "192.0.2.77")], &json!({"name": format!("n{i}"), "password": "x", "code": "123456"}));
        assert_eq!(r.status, if i < 20 { 401 } else { 429 });
    }
    // The end of the hour, or of the service.
    Command::new("kill").arg(s.0.child.id().to_string()).status().unwrap();
    assert!(s.0.child.wait().unwrap().success());
    let refused: Vec<Value> = s.log().into_iter().filter(|r| r["event"] == "sign-in-refused").collect();
    assert_eq!((refused.len(), refused[20]["detail"].clone(), refused[20]["ip"].clone()), (21, json!({"why": "more from this address", "tries": 1}), json!("192.0.2.77")));
    assert!(old.exists(), "the day before is gone");
}

/// Out of threads for a moment, the front refuses what needs one, still ends workers, and goes on after.
#[test]
fn without_threads_for_a_moment_the_front_goes_on() {
    let Some(mut relays) = Relays::start(1) else { return };
    let s = Service::start(&relays, &[], |_| {});
    let mut hal = Person::enrol(&s, "hal", "192.0.2.9");
    relays.publish(&[("Hal", &hal.key, &[ManageRole::Auditor])]);
    let h = hal.open(&s);
    let threads = |n: libc::rlim_t| {
        // SAFETY: valid structs.
        unsafe {
            let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            assert_eq!(libc::prlimit(s.0.child.id() as i32, libc::RLIMIT_NPROC, std::ptr::null(), &mut l), 0);
            l.rlim_cur = n.min(l.rlim_max);
            assert_eq!(libc::prlimit(s.0.child.id() as i32, libc::RLIMIT_NPROC, &l, std::ptr::null_mut()), 0);
        }
    };
    // Its head of the sign-in is sent.
    std::thread::sleep(Duration::from_secs(1));
    threads(1);
    // SAFETY: a plain system call. The kernel does not hold root to this limit.
    if unsafe { libc::geteuid() } != 0 {
        assert!(!s.cli(&["user", "list"]).status.success());
    }
    assert_eq!(s.post("/api/signout", &[("Cookie", &h.cookie)], &json!({})).status, 200);
    let t = Instant::now();
    while !s.workers().is_empty() {
        assert!(t.elapsed() < Duration::from_secs(10), "the worker of an ended session goes on");
        std::thread::sleep(Duration::from_millis(100));
    }
    threads(libc::RLIM_INFINITY);
    assert!(s.text(&["user", "list"]).contains("hal\t"));
}

/// A relay that takes the connection and never answers does not put off the end of a removed person's session.
#[test]
fn a_silent_relay_keeps_nobody_signed_in() {
    let Some(mut relays) = Relays::start(1) else { return };
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let both = format!("{},http://{}", relays.urls()[0], silent.local_addr().unwrap());
    let s = Service::start(&relays, &[("RELAYS", &both), ("TEST_TIMES", "600,600,600,12,600")], |_| {});
    let mut gus = Person::enrol(&s, "gus", "192.0.2.8");
    relays.publish(&[("Gus", &gus.key, &[ManageRole::Auditor])]);
    let g = gus.open(&s);
    // In the middle of the time between two questions, both of which the silent relay leaves open.
    std::thread::sleep(Duration::from_secs(14));
    assert_eq!(g.me()["signed_in"], true);
    relays.publish(&[]);
    let t = Instant::now();
    while g.me()["signed_in"] == true {
        assert!(t.elapsed() < Duration::from_secs(16), "still signed in");
        std::thread::sleep(Duration::from_millis(500));
    }
    assert!(g.me()["why"].as_str().unwrap().contains("no longer accepted"));
}

/// A person's tabs share one worker, which keeps one opened support file; and a change that only some
/// relays took is logged as that.
#[test]
fn a_tab_downloads_the_support_file_it_opened() {
    let Some(mut relays) = Relays::start(2) else { return };
    let s = Service::start(&relays, &[], |_| {});
    let mut ben = Person::enrol(&s, "ben", "192.0.2.5");
    relays.publish(&[("Ben", &ben.key, &[ManageRole::Operator])]);
    let b = ben.open(&s);
    let upload = |text: &str| {
        let ticket = b.ok("admin", json!({"method": "POST", "path": TICKET, "body": {"note": text}}))["ticket"].as_str().unwrap().to_owned();
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.start_file("diagnostics.json", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(json!({"customer": text}).to_string().as_bytes()).unwrap();
        let zip = z.finish().unwrap().into_inner();
        assert_eq!(http(&relays.all[0].addr, "POST", &format!("/api/diag/{ticket}"), &[("Host", "t"), ("Content-Type", "application/zip")], &zip).status, 204);
        (ticket, zip)
    };
    let ((one, zip_one), (two, zip_two)) = (upload("one"), upload("two"));
    assert_eq!(b.tab("t1", "diag_zip", json!({})).status, 400, "nothing opened yet");
    assert_eq!(b.tab("t1", "diag_open", json!({"ticket": one, "relay": null})).status, 200);
    let got = b.tab("t1", "diag_zip", json!({}));
    assert!(got.status == 200 && got.body == zip_one);
    assert_eq!(got.header("Content-Disposition"), Some(format!("attachment; filename=\"diagnostics-{one}.zip\"").as_str()));
    assert_eq!(b.tab("t2", "diag_open", json!({"ticket": two, "relay": null})).status, 200);
    let late = b.tab("t1", "diag_zip", json!({}));
    assert_eq!(late.status, 409, "not the other customer's");
    assert!(late.json()["error"].as_str().unwrap().contains("another tab"));
    // One that cannot be opened leaves the other as it is.
    assert_eq!(b.tab("t1", "diag_open", json!({"ticket": "x"})).status, 400);
    let got = b.tab("t2", "diag_zip", json!({}));
    assert!(got.status == 200 && got.body == zip_two);
    s.logged(|r| r["event"] == "diag-download" && r["detail"]["ticket"] == two.as_str() && r["result"] == 200);
    assert_eq!(s.log().iter().filter(|r| r["event"] == "diag-download").count(), 2);

    let gone = relays.urls()[1].clone();
    relays.all[1].child.kill().unwrap();
    relays.all[1].child.wait().unwrap();
    b.ok("diag_delete", json!({"ticket": one}));
    let r = s.logged(|r| r["event"] == "diag-delete" && r.get("result").is_some());
    assert_eq!((r["result"].clone(), r["detail"].clone()), (json!(207), json!({"ticket": one, "failed": [gone]})));

    // A new ticket on one relay only: an error on the page, but there, and in the log as that.
    let e = b.refused("admin", json!({"method": "POST", "path": TICKET, "body": {"note": "half"}}), 400);
    assert!(e["error"].as_str().unwrap().starts_with("Saved on some relays"), "{e}");
    let r = s.logged(|r| r["event"] == "diag-ticket" && r["result"] == 207);
    let ticket = r["detail"]["ticket"].as_str().unwrap();
    assert_eq!(r["detail"], json!({"ticket": ticket, "failed": [gone]}));
    assert!(s.log().iter().any(|r| r["event"] == "diag-ticket" && r.get("result").is_none() && r["detail"]["ticket"] == ticket), "recorded before it was sent");
    assert!(b.ok("diag_list", json!({"archived": false})).to_string().contains(ticket));
}

/// Without use, at most so long, asked again, no relay: each limit, shortened. Heads go to the relays
/// while somebody is signed in.
#[test]
fn sessions_and_heads_keep_their_times() {
    let Some(mut relays) = Relays::start(2) else { return };
    // idle, longest, head, check, unconfirmed
    let s = Service::start(&relays, &[("TEST_TIMES", "6,40,2,1,4")], |state| {
        // Folders of sign-ins that never got in: one from long ago, one new.
        for (name, day) in [("0ld", "100 days ago"), ("new", "now")] {
            std::fs::create_dir_all(state.join("people").join(name)).unwrap();
            Command::new("touch").args(["-d", day]).arg(state.join("people").join(name)).status().unwrap();
        }
    });
    s.logged(|r| r["event"] == "folder-removed" && r["detail"]["folder"] == "0ld" && r["result"] == 200);
    assert!(s.0.dir.join("state/people/new").exists() && !s.0.dir.join("state/people/0ld").exists());
    let mut people = [("anna", "192.0.2.11"), ("ben", "192.0.2.12"), ("cora", "192.0.2.13"), ("dora", "192.0.2.14")].map(|(n, ip)| Person::enrol(&s, n, ip));
    let keys = people.each_ref().map(|p| (p.name, p.key.clone()));
    let team = |n: usize| keys[..n].iter().map(|(name, key)| (*name, key.as_str(), &[ManageRole::Auditor][..])).collect::<Vec<_>>();
    relays.publish(&team(4));
    let [anna, ben, cora, dora] = &mut people;
    let call = |b: &Browser, active: &str| s.post("/api/cmd/state", &[("Cookie", &b.cookie), ("X-Forwarded-For", b.ip), ("X-Tether-Active", active)], &json!({}));
    // Asks twice a second, with `also` in between, until `b` is signed out: after how many seconds, and why.
    let over = |b: &Browser, also: &dyn Fn()| {
        let t = Instant::now();
        while b.me()["signed_in"] == true {
            assert!(t.elapsed() < Duration::from_secs(60));
            also();
            std::thread::sleep(Duration::from_millis(500));
        }
        let r = call(b, "1").json();
        assert_eq!((&r["ended"], &b.me()["why"]), (&json!(true), &r["error"]));
        (t.elapsed().as_secs(), r["error"].as_str().unwrap().to_owned())
    };
    // The service goes by the time of day, which a virtual machine sets forward by up to three seconds now and then.
    let begun = now();
    let b = ben.open(&s);
    assert_eq!(b.me()["idle_s"], 6);
    let bens = s.workers();

    // A page that only asks, and one somebody uses.
    let (a, t) = (anna.open(&s), now());
    let (_, why) = over(&a, &|| {
        call(&a, "0");
        assert_eq!(call(&b, "1").status, 200);
    });
    let after = now() - t;
    assert!((5..=11).contains(&after) && why.contains("15 minutes without use"), "{after} s: {why}");
    let t = Instant::now();
    while s.workers() != bens {
        assert!(t.elapsed() < Duration::from_secs(5), "the worker of an ended session goes on");
        assert_eq!(call(&b, "1").status, 200);
        std::thread::sleep(Duration::from_millis(200));
    }

    // A removed entry, without any request to a relay in that person's name.
    let c = cora.open(&s);
    relays.publish(&team(2));
    let (after, why) = over(&c, &|| drop(call(&b, "1")));
    assert!(after <= 4 && why.contains("no longer accepted"), "{after} s: {why}");

    // Nobody signs in or out now: the heads come by themselves.
    let heads = || {
        let mut f = Vec::new();
        files(&relays.all[0].dir.join("team-audit"), &mut f);
        f.iter().filter_map(|p| std::fs::read_to_string(p).ok()).map(|t| t.matches("\"service-log\"").count()).sum::<usize>()
    };
    for _ in 0..4 {
        call(&b, "1");
        std::thread::sleep(Duration::from_millis(500));
    }
    let (before, t) = (heads(), Instant::now());
    while heads() == before {
        assert!(t.elapsed() < Duration::from_secs(8), "no head");
        let r = call(&b, "1");
        assert_eq!(r.status, 200, "{} s: {}", now() - begun, String::from_utf8_lossy(&r.body));
        std::thread::sleep(Duration::from_millis(500));
    }

    let (_, why) = over(&b, &|| drop(call(&b, "1")));
    let after = now() - begun;
    assert!((39..=45).contains(&after) && why.contains("at most 10 hours"), "{after} s: {why}");

    // No relay answers: it goes on for a while, then nobody confirms the person any longer.
    relays.publish(&team(4));
    let d = dora.open(&s);
    for r in &mut relays.all {
        r.child.kill().unwrap();
        r.child.wait().unwrap();
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(d.me()["signed_in"], true);
    let (after, why) = over(&d, &|| drop(call(&d, "1")));
    assert!(after <= 6 && why.contains("for ten minutes"), "{after} s: {why}");
}

/// The 21st person is told so, and the log does not show a session that never was.
#[test]
fn a_sign_in_without_a_place_is_not_logged_as_one() {
    let Some(mut relays) = Relays::start(1) else { return };
    let s = Service::start(&relays, &[], |_| {});
    let mut people: Vec<Person> = (0..21).map(|i| Person::enrol(&s, format!("p{i}").leak(), format!("192.0.2.{}", 100 + i).leak())).collect();
    let team: Vec<(&str, &str, &[ManageRole])> = people.iter().map(|p| (p.name, p.key.as_str(), &[ManageRole::Auditor][..])).collect();
    relays.publish(&team);
    let mut last = people.pop().unwrap();
    let all: Vec<Browser> = people.iter_mut().map(|p| p.open(&s)).collect();
    let r = last.sign_in(&s);
    assert_eq!((r.status, r.json()["code"].clone(), r.header("Set-Cookie")), (503, json!("busy"), None));
    s.logged(|r| r["event"] == "sign-in" && r["detail"]["account"] == "p20" && r["result"] == 503);
    assert!(!s.log().iter().any(|r| r["detail"]["account"] == "p20" && r["result"] == 200 && r["event"] == "sign-in"));
    assert_eq!(all[0].me()["signed_in"], true);
}
