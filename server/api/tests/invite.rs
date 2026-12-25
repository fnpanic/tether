//! Invitation links end to end (docs/api.md "Invitations"): made by a team member, taken once by a
//! TetherQS that proves its Tether ID against a stub hbbs. Same harness as tests/session.rs.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tether_trust::invite::{self, Claim};
use tether_trust::{envelope, generate_key, key_to_b64, reqauth, SigningKey};

static SEQ: AtomicU32 = AtomicU32::new(0);
const ID: &str = "123456789";
const OTHER_ID: &str = "987654321";
const DEVICE: &str = "3f2a9c4e-ab2c-4d5e-9f7a-0123456789ab";

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

struct Srv {
    child: Child,
    addr: String,
    dir: PathBuf,
    hbbs: String,
    admin: SigningKey,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_file(self.dir.with_extension("err"));
    }
}

struct Reply {
    status: u16,
    body: Vec<u8>,
    head: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.text()))
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// A stub hbbs health port that knows these IDs' keys.
fn hbbs(known: &[(&str, &SigningKey)]) -> String {
    let known: Vec<_> = known.iter().map(|(id, k)| (format!("/peer-pk/{id}"), key_to_b64(&k.verifying_key()))).collect();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut buf = [0u8; 1024];
            let n = c.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let (st, body) = known.iter().find(|(p, _)| p == path).map_or(("404 Not Found", "not found\n".into()), |(_, k)| ("200 OK", format!("{k}\n")));
            let _ = write!(c, "HTTP/1.1 {st}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

fn spawn(dir: PathBuf, admin: SigningKey, hbbs: String) -> Srv {
    let err = std::fs::OpenOptions::new().create(true).append(true).open(dir.with_extension("err")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tether-api"))
        .args(["--data", dir.to_str().unwrap(), "--listen", "127.0.0.1:0"])
        .env("ADMIN_PUB_KEY", key_to_b64(&admin.verifying_key()))
        .env("HBBS_PEER_URL", &hbbs)
        .env("RELAY_HOST", "127.0.0.1")
        .stdout(Stdio::piped())
        .stderr(err)
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let addr = line.trim().strip_prefix("listening on ").expect("listen line").to_owned();
    Srv { child, addr, dir, hbbs, admin }
}

/// A relay with TetherQS `version` for Windows and these technicians.
fn relay(hbbs: String, version: &str, team: &[(&str, &SigningKey)]) -> Srv {
    let dir = std::env::temp_dir().join(format!("tether-api-invite-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    let rel = dir.join("download/stable/customer/windows-x86_64");
    std::fs::create_dir_all(&rel).unwrap();
    std::fs::write(rel.join("TetherQS.exe"), b"MZ").unwrap();
    std::fs::write(rel.join("latest.json"), json!({"version": version, "platforms": {"windows-x86_64": {"url": "https://r/download/stable/customer/windows-x86_64/TetherQS.exe", "signature": ""}}}).to_string()).unwrap();
    let s = spawn(dir, generate_key(), hbbs);
    assert_eq!(s.team(team).status, 204);
    s
}

/// The relay stopped, `invites.json` changed by `edit`, and started again.
fn restart(mut s: Srv, edit: impl Fn(&mut Value)) -> Srv {
    let _ = s.child.kill();
    let _ = s.child.wait();
    let f = s.dir.join("invites.json");
    let mut v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    edit(&mut v);
    std::fs::write(&f, v.to_string()).unwrap();
    let (dir, admin, hbbs) = (s.dir.clone(), s.admin.clone(), s.hbbs.clone());
    std::mem::forget(s); // its Drop would remove the folder
    spawn(dir, admin, hbbs)
}

impl Srv {
    fn req(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
        let mut s = TcpStream::connect(&self.addr).unwrap();
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
        for (k, v) in headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        s.write_all(head.as_bytes()).unwrap();
        let _ = s.write_all(body);
        let mut raw = Vec::new();
        let _ = s.read_to_end(&mut raw);
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("response head");
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        Reply { status, body: raw[split + 4..].to_vec(), head }
    }

    fn signed(&self, key: &SigningKey, method: &str, path: &str, body: &[u8]) -> Reply {
        let sig = reqauth::sign_request(key, method, path, body, now());
        self.req(method, path, &[(reqauth::HEADER, &sig)], body)
    }

    fn team(&self, members: &[(&str, &SigningKey)]) -> Reply {
        let m: Vec<Value> = members.iter().map(|(n, k)| json!({"name": n, "key": key_to_b64(&k.verifying_key()), "write": false, "audit": false})).collect();
        self.signed(&self.admin, "PUT", "/api/admin/team", json!({ "members": m }).to_string().as_bytes())
    }

    fn create(&self, key: &SigningKey, code: &str, minutes: u64) -> Reply {
        self.signed(key, "POST", "/api/team/invites", json!({"hash": invite::hash(code), "minutes": minutes, "device": DEVICE}).to_string().as_bytes())
    }

    /// A new invitation of `key`: its code and id.
    fn invite(&self, key: &SigningKey) -> (String, String) {
        let c = invite::new_code();
        let r = self.create(key, &c, 60);
        assert_eq!(r.status, 200, "{}", r.text());
        (c, r.json()["id"].as_str().unwrap().to_owned())
    }

    fn list(&self, key: &SigningKey) -> Vec<Value> {
        let r = self.signed(key, "GET", "/api/team/invites", b"");
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()["invites"].as_array().unwrap().clone()
    }

    fn state(&self, code: &str) -> (u16, String) {
        let r = self.req("POST", "/api/invite/state", &[], json!({ "code": code }).to_string().as_bytes());
        (r.status, if r.status == 200 { r.json()["state"].as_str().unwrap().to_owned() } else { r.text() })
    }

    /// What the TetherQS of `id` with identity key `key` sends.
    fn claim(&self, code: &str, id: &str, key: &SigningKey) -> Reply {
        let c = Claim { hash: &invite::hash(&invite::parse(code).unwrap()), tether_id: id, name: "ANNA-PC", os: "Windows 11", version: "0.7.1" };
        let body = json!({"code": code, "tether_id": id, "name": c.name, "os": c.os, "version": c.version, "proof": c.sign(&key.to_bytes())});
        self.req("POST", "/api/invite/claim", &[("X-Forwarded-For", "203.0.113.7")], body.to_string().as_bytes())
    }
}

const INVALID: &str = "invitation not valid";

#[test]
fn taken_once_and_the_technician_sees_by_whom() {
    let (anna, ben, pc, thief) = (generate_key(), generate_key(), generate_key(), generate_key());
    let s = relay(hbbs(&[(ID, &pc), (OTHER_ID, &thief)]), "0.7.1", &[("Anna", &anna), ("Ben", &ben)]);
    let (code, id) = s.invite(&anna);
    // Opening the page uses nothing up, however often.
    for _ in 0..3 {
        assert_eq!(s.state(&invite::shown(&code)), (200, "open".into()));
    }
    let l = s.list(&anna);
    assert_eq!((l.len(), l[0]["id"].clone(), l[0]["claim"].clone(), l[0]["opened_again"].clone()), (1, json!(id), Value::Null, json!(0)));
    assert!(s.list(&ben).is_empty(), "each technician sees their own");

    // Not the key hbbs has for the ID, or an ID it does not know: refused, and still open.
    let r = s.claim(&code, ID, &thief);
    assert_eq!((r.status, r.text()), (401, "tether proof does not match".into()));
    let r = s.claim(&code, "555555555", &pc);
    assert_eq!((r.status, r.text()), (409, "tether id unknown to this relay".into()));

    // As typed: hyphens and lower case.
    let r = s.claim(&invite::shown(&code).to_lowercase(), ID, &pc);
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["by"], "Anna");
    assert!((3500..=3600).contains(&r.json()["left"].as_u64().unwrap()));
    let c = s.list(&anna)[0]["claim"].clone();
    assert_eq!((c["tether_id"].clone(), c["name"].clone(), c["os"].clone()), (json!(ID), json!("ANNA-PC"), json!("Windows 11")));
    assert_eq!(c["fingerprint"], json!(invite::fingerprint(&pc.verifying_key())));

    // The same computer again (its answer was lost); another one, or its ID without its key, not.
    assert_eq!(s.claim(&code, ID, &pc).status, 200);
    for (i, k) in [(OTHER_ID, &thief), (ID, &thief)] {
        let r = s.claim(&code, i, k);
        assert_eq!((r.status, r.text()), (409, "invitation already used".into()));
    }
    assert_eq!(s.state(&code), (200, "used".into()));
    let l = s.list(&anna);
    assert_eq!((l[0]["refused"].clone(), l[0]["opened_again"].clone()), (json!(2), json!(1)));
    assert_eq!(l[0]["claim"]["tether_id"], ID, "the refused ones change nothing");
    // Survives a restart, still used.
    let s = restart(s, |_| ());
    assert_eq!(s.claim(&code, OTHER_ID, &thief).status, 409);
}

#[test]
fn two_computers_at_the_same_moment() {
    let (anna, a, b) = (generate_key(), generate_key(), generate_key());
    let s = relay(hbbs(&[(ID, &a), (OTHER_ID, &b)]), "0.7.1", &[("Anna", &anna)]);
    for _ in 0..5 {
        let (code, _) = s.invite(&anna);
        let mut st = std::thread::scope(|t| {
            let x = t.spawn(|| s.claim(&code, ID, &a).status);
            let y = t.spawn(|| s.claim(&code, OTHER_ID, &b).status);
            [x.join().unwrap(), y.join().unwrap()]
        });
        st.sort();
        assert_eq!(st, [200, 409]);
    }
}

#[test]
fn unknown_expired_and_withdrawn_look_the_same() {
    let (anna, ben, pc) = (generate_key(), generate_key(), generate_key());
    let s = relay(hbbs(&[(ID, &pc)]), "0.7.1", &[("Anna", &anna), ("Ben", &ben)]);
    let (gone, id) = s.invite(&anna);
    let (old, _) = s.invite(&anna);
    let path = format!("/api/team/invites/{id}");
    assert_eq!(s.signed(&ben, "DELETE", &path, b"").status, 404, "not Ben's");
    assert_eq!(s.signed(&anna, "DELETE", &path, b"").status, 204);
    assert_eq!(s.signed(&anna, "DELETE", &path, b"").status, 404);
    let s = restart(s, |v| v[0]["expires"] = json!(now() - 1));
    for c in [&gone, &old, &invite::new_code()] {
        assert_eq!(s.state(c), (404, INVALID.into()));
        let r = s.claim(c, ID, &pc);
        assert_eq!((r.status, r.text()), (404, INVALID.into()));
    }
    // The technician still sees that it expired.
    let l = s.list(&anna);
    assert!(l.len() == 1 && l[0]["claim"].is_null() && l[0]["expires"].as_u64().unwrap() < now());
}

#[test]
fn only_technicians_of_the_team_create_them() {
    let (anna, eve, pc) = (generate_key(), generate_key(), generate_key());
    let s = relay(hbbs(&[(ID, &pc)]), "0.7.1", &[("Anna", &anna)]);
    let r = s.create(&eve, &invite::new_code(), 60);
    assert_eq!((r.status, r.text()), (401, "not a team member".into()));
    assert_eq!(s.req("POST", "/api/team/invites", &[], b"{}").status, 401);
    assert_eq!(s.req("GET", "/api/team/invites", &[], b"").status, 401);

    // The same request again (its answer was lost) is the same invitation, not a second one.
    let c = invite::new_code();
    assert_eq!(s.create(&anna, &c, 60).json(), s.create(&anna, &c, 60).json());
    assert_eq!(s.list(&anna).len(), 1);
    for minutes in [0, 4, 1441] {
        assert_eq!(s.create(&anna, &invite::new_code(), minutes).status, 400, "{minutes}");
    }
    for bad in [json!({"hash": c, "minutes": 60, "device": ""}), json!({"hash": invite::hash(&c).to_uppercase(), "minutes": 60, "device": ""}), json!({"hash": invite::hash(&c), "minutes": 60, "device": "", "password": "x"})] {
        assert_eq!(s.signed(&anna, "POST", "/api/team/invites", bad.to_string().as_bytes()).status, 400, "{bad}");
    }

    // Taken off the team: the open invitation ends with the membership, also for the customer.
    assert_eq!(s.team(&[("Eve", &eve)]).status, 204);
    assert_eq!(s.state(&c), (404, INVALID.into()));

    // A service entry of the signed team document is a program, not a technician.
    let doc = |service: bool| {
        let d = json!({"serial": 1 + service as u64, "members": [{"name": "Bot", "key": key_to_b64(&anna.verifying_key()), "sbom": true, "agent": true, "customers": ["*"], "service": service}]});
        json!({"team": envelope::sign(d.to_string().as_bytes(), &s.admin)}).to_string()
    };
    assert_eq!(s.signed(&s.admin, "PUT", "/api/admin/team", doc(false).as_bytes()).status, 204);
    let (c, _) = s.invite(&anna);
    assert_eq!(s.signed(&s.admin, "PUT", "/api/admin/team", doc(true).as_bytes()).status, 204);
    assert_eq!(s.create(&anna, &invite::new_code(), 60).status, 403);
    assert_eq!(s.state(&c).0, 404);
}

/// Without a rule the technician decides (the relay takes it); locked off, also for one group only,
/// is refused here, whatever the app does, and ends the open ones.
#[test]
fn a_policy_that_says_off_is_refused() {
    let (anna, pc) = (generate_key(), generate_key());
    let s = relay(hbbs(&[(ID, &pc)]), "0.7.1", &[("Anna", &anna)]);
    let publish = |serial: u64, profile: Value, group: Value| {
        let p = json!({"serial": serial, "issued_at": 1, "profiles": {"technician": profile}, "groups": {"desk": {"profile": "technician", "overrides": group}}, "assignments": {DEVICE: "desk"}});
        let r = s.signed(&s.admin, "PUT", "/api/admin/policy", serde_json::to_string(&envelope::sign(p.to_string().as_bytes(), &s.admin)).unwrap().as_bytes());
        assert_eq!(r.status, 204, "{}", r.text());
    };
    let rule = |state: &str| json!({"connect.invitations": {"state": state}});
    let (code, _) = s.invite(&anna);
    for (serial, profile, group, ok) in [
        (1, rule("locked"), json!({}), true),
        (2, rule("on"), json!({}), true),
        (3, rule("off"), rule("locked"), true),
        (4, json!({}), rule("off"), false),
        (5, rule("off"), json!({}), false),
        (6, rule("hidden"), json!({}), false),
    ] {
        publish(serial, profile, group);
        let r = s.create(&anna, &invite::new_code(), 60);
        assert_eq!(r.status, if ok { 200 } else { 403 }, "policy {serial}");
        assert!(ok || r.text() == "invitations are switched off by policy");
        assert_eq!(s.state(&code).0, if ok { 200 } else { 404 }, "policy {serial}");
    }
}

#[test]
fn bounded_and_rate_limited() {
    let (anna, ben, pc) = (generate_key(), generate_key(), generate_key());
    let s = relay(hbbs(&[(ID, &pc)]), "0.7.1", &[("Anna", &anna), ("Ben", &ben)]);
    let codes: Vec<String> = (0..20).map(|_| s.invite(&anna).0).collect();
    let r = s.create(&anna, &invite::new_code(), 60);
    assert_eq!((r.status, r.text()), (409, "too many open invitations".into()));
    s.invite(&ben);
    // A used one no longer counts.
    assert_eq!(s.claim(&codes[0], ID, &pc).status, 200);
    s.invite(&anna);

    // 500 in all: the oldest finished one makes room; without one nothing more is taken.
    let fill = |v: &mut Value, finished: bool| {
        let one = v[1].clone();
        *v = (0..500u64)
            .map(|i| {
                let mut x = one.clone();
                x["id"] = json!(format!("i{i}"));
                x["hash"] = json!(format!("{i:064x}"));
                x["owner"]["kid"] = json!(tether_trust::team::key_id(&ben.verifying_key()));
                x["expires"] = json!(if finished && i < 2 { now() - 10 - i } else { now() + 600 });
                x
            })
            .collect::<Vec<_>>()
            .into();
    };
    let s = restart(s, |v| fill(v, true));
    s.invite(&anna);
    let ids: Vec<Value> = s.list(&ben).iter().map(|i| i["id"].clone()).collect();
    assert!(ids.len() == 499 && ids[0] == "i0" && ids[1] == "i2", "i1 expired first");
    assert!(std::fs::metadata(s.dir.join("invites.json")).unwrap().len() < 512 << 10);
    let s = restart(s, |v| fill(v, false));
    assert_eq!(s.create(&anna, &invite::new_code(), 60).status, 503);

    // Guessing: 30 requests a minute and address, page and TetherQS together.
    let try_once = |ip: &str| s.req("POST", "/api/invite/state", &[("X-Forwarded-For", ip)], json!({"code": invite::new_code()}).to_string().as_bytes()).status;
    for _ in 0..30 {
        assert_eq!(try_once("198.51.100.9"), 404);
    }
    assert_eq!(try_once("198.51.100.9"), 429);
    assert_eq!(try_once("198.51.100.10"), 404, "per address");
}

/// Each invitation lives on the relay that made it; the other one says so like for any unknown code
/// (TetherQS then asks the next).
#[test]
fn two_relays_without_a_shared_disk() {
    let (anna, pc) = (generate_key(), generate_key());
    let h = hbbs(&[(ID, &pc)]);
    let (a, b) = (relay(h.clone(), "0.7.1", &[("Anna", &anna)]), relay(h, "0.7.1", &[("Anna", &anna)]));
    let (code, _) = b.invite(&anna);
    assert_eq!(a.claim(&code, ID, &pc).status, 404);
    assert_eq!(b.claim(&code, ID, &pc).status, 200);
    assert!(a.list(&anna).is_empty());
    assert_eq!(b.list(&anna)[0]["claim"]["tether_id"], ID);
}

/// The code and its hash are in no log and no audit record; the code is not even in the store.
#[test]
fn the_code_is_kept_nowhere() {
    let (anna, pc, thief) = (generate_key(), generate_key(), generate_key());
    let s = relay(hbbs(&[(ID, &pc), (OTHER_ID, &thief)]), "0.7.1", &[("Anna", &anna)]);
    let (code, id) = s.invite(&anna);
    s.state(&code);
    // A body that is no claim: the answer does not quote it.
    let r = s.req("POST", "/api/invite/claim", &[], json!({ "code": code, "extra": code }).to_string().as_bytes());
    assert_eq!((r.status, r.text()), (400, "bad request".into()));
    assert_eq!(s.req("POST", &format!("/api/invite/{code}"), &[], b"{}").status, 404);
    s.claim(&code, ID, &thief);
    s.claim(&code, ID, &pc);
    s.claim(&code, OTHER_ID, &thief);
    s.claim(&code, OTHER_ID, &thief);
    let r = s.signed(&s.admin, "GET", "/api/admin/team-audit?limit=5000", b"").text();
    for (event, n) in [("invite-create", 1), ("invite-used", 1), ("invite-refused", 1)] {
        assert_eq!(r.matches(&format!("\"{event}\"")).count(), n, "{event}: {r}");
    }
    assert!(r.contains(&id) && r.contains(OTHER_ID));
    let read = |f: PathBuf| std::fs::read_to_string(f).unwrap();
    let (journal, store) = (read(s.dir.with_extension("err")), read(s.dir.join("invites.json")));
    let metrics = s.req("GET", "/metrics", &[], b"").text();
    let page = s.req("GET", "/q/i", &[], b"").text();
    for (what, text) in [("audit log", &r), ("journal", &journal), ("store", &store), ("metrics", &metrics), ("page", &page)] {
        assert!(!text.contains(&code) && !text.contains(&invite::shown(&code)), "{what}");
        assert!(what == "store" || !text.contains(&invite::hash(&code)), "{what}: hash");
    }
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(s.dir.join("invites.json")).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn the_page_offers_only_a_tetherqs_that_takes_codes() {
    let anna = generate_key();
    let s = relay(hbbs(&[]), "0.7.1", &[("Anna", &anna)]);
    let p = s.req("GET", "/q/i", &[], b"");
    assert_eq!(p.status, 200);
    let head = p.head.to_ascii_lowercase();
    for h in ["cache-control: no-store", "referrer-policy: no-referrer", "x-content-type-options: nosniff", "default-src 'none'", "frame-ancestors 'none'"] {
        assert!(head.contains(h), "{h}: {head}");
    }
    let html = p.text();
    assert!(html.contains("data-win=\"/download/stable/customer/windows-x86_64/TetherQS.exe\" data-mac=\"\""));
    assert!(!html.contains("{{"), "a placeholder is left");
    // A nonce per answer.
    assert_ne!(html, s.req("GET", "/q/i", &[], b"").text());

    let s = relay(hbbs(&[]), "0.7.0", &[("Anna", &anna)]);
    assert!(s.req("GET", "/q/i", &[], b"").text().contains("data-win=\"\""));
    assert_eq!(s.create(&anna, &invite::new_code(), 60).status, 409, "the customer could do nothing with it");
}

/// The relay of `scripts/test-invitations.sh`, for the apps' own `whole_way` tests: they leave
/// their throwaway keys in `TETHER_E2E_DIR` and get the address there.
#[test]
#[ignore = "run by scripts/test-invitations.sh"]
fn relay_for_the_apps() {
    let dir = PathBuf::from(std::env::var("TETHER_E2E_DIR").unwrap());
    let wait = |name: &str| {
        for _ in 0..1200 {
            if let Ok(s) = std::fs::read_to_string(dir.join(name)) {
                return s;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        panic!("{name} did not come");
    };
    let key = |b64: &str| {
        use base64::Engine;
        SigningKey::from_bytes(&base64::engine::general_purpose::STANDARD.decode(b64).unwrap().try_into().unwrap())
    };
    let (tech, peer) = (wait("tech"), wait("peer"));
    let (id, pc) = peer.split_once(' ').unwrap();
    let s = relay(hbbs(&[(id, &key(pc))]), "0.7.1", &[("Anna", &key(&tech))]);
    std::fs::write(dir.join("relay.tmp"), format!("http://{}", s.addr)).unwrap();
    std::fs::rename(dir.join("relay.tmp"), dir.join("relay")).unwrap();
    wait("done");
}
