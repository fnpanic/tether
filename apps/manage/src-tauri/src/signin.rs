//! Staff sign-in for Tether Manage (design 12.4): the desktop's sign-in module
//! (`apps/desktop/src-tauri/src/oidc.rs`, included in main.rs with `#[path]` as `oidc`) does the
//! OpenID Connect flow; this file is what it calls as `crate::policy` and `crate::team`. Manage
//! signs in with a session key of its own, made per run and kept only in memory: the relay binds
//! the person's session to it, and Manage signs admin requests with it (`kid`) when its vault is
//! locked. A session never signs a document: that stays with the vault (`App::admin_key`).

use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use tether_trust::{reqauth, SigningKey, VerifyingKey};

type R<T> = Result<T, String>;

/// Manage's data folder (set once at start).
#[cfg(feature = "desktop")]
pub static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
/// The admin public key of this PC's vault, remembered at unlock (`admin-key.pub`): the relays'
/// sign-in settings are verified with it and the compiled-in keys.
pub static VAULT_PUB: Mutex<Option<VerifyingKey>> = Mutex::new(None);
/// The key this run's sign-in session is bound to; a worker of the service for a local account was
/// given that account's ([`GIVEN`]).
#[cfg(feature = "desktop")]
pub static SESSION_KEY: LazyLock<SigningKey> = LazyLock::new(tether_trust::generate_key);
#[cfg(feature = "service")]
pub static SESSION_KEY: LazyLock<SigningKey> = LazyLock::new(|| GIVEN.get().cloned().unwrap_or_else(tether_trust::generate_key));
#[cfg(feature = "service")]
pub static GIVEN: std::sync::OnceLock<SigningKey> = std::sync::OnceLock::new();
/// Who the relays say that key is (worker.rs), for a local account of the service.
#[cfg(feature = "service")]
pub static PERSON: Mutex<Option<serde_json::Value>> = Mutex::new(None);

const ADMIN_PUB_FILE: &str = "admin-key.pub";

#[cfg(feature = "desktop")]
fn dir() -> PathBuf {
    DIR.get().cloned().unwrap_or_default()
}
#[cfg(feature = "service")]
fn dir() -> PathBuf {
    crate::service::config().dir.clone()
}

/// Who is signed in: the relays' answer to the sign-in (`name`, `manage`, …). Every "is somebody
/// signed in" of Manage asks this.
pub fn person() -> Option<serde_json::Value> {
    #[cfg(feature = "service")]
    if let Some(p) = PERSON.lock().unwrap().clone() {
        return Some(p);
    }
    crate::oidc::me()
}

/// Remembers the vault's admin public key (at create, unlock, import).
pub fn remember_admin(k: VerifyingKey) {
    *VAULT_PUB.lock().unwrap() = Some(k);
    let _ = policy::write_atomic(&dir().join(ADMIN_PUB_FILE), tether_trust::key_to_b64(&k).as_bytes());
}

/// The Tether Manage roles of the live sign-in (`manage` of the relay's session answer), kebab-case.
pub fn roles() -> Vec<String> {
    person().and_then(|m| m.get("manage").cloned()).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// Roles a relay stated for this session at most [`FRESH_FOR`] ago, with the person they were for.
type Fresh = (std::time::Instant, Option<serde_json::Value>, Vec<String>);
static FRESH: Mutex<Option<Fresh>> = Mutex::new(None);
/// One signing action (a release signs and uploads several files) asks the relays once.
const FRESH_FOR: Duration = Duration::from_secs(30);

#[cfg(test)]
thread_local! {
    /// Tests: signed in with these roles (this thread only).
    pub static TEST_ROLES: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// While signed in, the roles that decide whether the vault signs: asked from the relays now
/// (`GET /api/team/me` with the session key), not those of the last renewal, which may be up to an
/// hour old (a key holder demoted since must not sign). `None`: not signed in.
pub fn signing_roles() -> Option<Vec<String>> {
    #[cfg(test)]
    if let Some(r) = TEST_ROLES.with(|t| t.borrow().clone()) {
        return Some(r);
    }
    let me = Some(person()?);
    let mut f = FRESH.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, r)) = f.as_ref().filter(|(t, who, _)| t.elapsed() < FRESH_FOR && *who == me) {
        return Some(r.clone());
    }
    // Blocking requests on a thread of their own (this may run on the async runtime).
    let r = std::thread::spawn(|| roles_at(&policy::relay_bases().into_iter().map(|(_, b)| b).collect::<Vec<_>>())).join().unwrap_or_default();
    *f = Some((std::time::Instant::now(), me, r.clone()));
    Some(r)
}

/// The Tether Manage roles the first relay that answers `GET /api/team/me` states for this
/// session; none when no relay confirms the session (signing is then refused).
fn roles_at(relays: &[String]) -> Vec<String> {
    for relay in relays {
        if let Ok((200, b)) = me_at(relay) {
            return serde_json::from_slice::<serde_json::Value>(&b).ok().and_then(|v| serde_json::from_value(v["manage"].clone()).ok()).unwrap_or_default();
        }
    }
    Vec::new()
}

/// What `relay` answers this run's key to `GET /api/team/me`.
pub fn me_at(relay: &str) -> R<(u16, Vec<u8>)> {
    signed(relay, "GET", "/api/team/me", b"")
}

fn client(relay: &str) -> R<reqwest::blocking::Client> {
    let mut b = reqwest::blocking::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(30)).user_agent(concat!("tether-manage/", env!("CARGO_PKG_VERSION")));
    if let Some(p) = crate::api::route(relay) {
        b = b.proxy(reqwest::Proxy::all(p).map_err(|e| e.to_string())?);
    }
    b.build().map_err(|e| e.to_string())
}

fn answer(r: reqwest::Result<reqwest::blocking::Response>) -> R<(u16, Vec<u8>)> {
    let r = r.map_err(|e| format!("offline: {}", e.without_url()))?;
    let code = r.status().as_u16();
    Ok((code, tether_trust::read_limited(r, 64 << 10)?))
}

/// A request to `relay` (a base URL) signed with the session key and `kid`.
fn signed(relay: &str, method: &str, path: &str, body: &[u8]) -> R<(u16, Vec<u8>)> {
    let sig = reqauth::sign_request_for_kid(&SESSION_KEY, relay, method, path, body, crate::api::now());
    let m = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
    let mut rq = client(relay)?.request(m, format!("{}{path}", relay.trim_end_matches('/'))).header(reqauth::HEADER, sig);
    if method == "GET" {
        // Asked while somebody waits, and again and again.
        rq = rq.timeout(crate::api::QUICK);
    }
    if !body.is_empty() {
        rq = rq.header("Content-Type", "application/json").body(body.to_vec());
    }
    answer(rq.send())
}

pub mod policy {
    use super::*;

    /// The service: only the key of its configuration, never one built in or found in the data folder.
    #[cfg(feature = "service")]
    pub fn admin_keys() -> Vec<VerifyingKey> {
        crate::service::config().admin_keys.split(',').filter_map(|k| tether_trust::key_from_b64(k.trim()).ok()).collect()
    }

    /// The compiled-in admin keys and this PC's vault key (remembered at unlock).
    #[cfg(feature = "desktop")]
    pub fn admin_keys() -> Vec<VerifyingKey> {
        let mut v: Vec<VerifyingKey> = crate::TRUSTED_ADMIN_KEYS.unwrap_or("").split(',').filter_map(|k| tether_trust::key_from_b64(k.trim()).ok()).collect();
        let vault = *VAULT_PUB.lock().unwrap();
        let remembered = std::fs::read_to_string(dir().join(ADMIN_PUB_FILE)).ok().and_then(|k| tether_trust::key_from_b64(k.trim()).ok());
        for k in vault.into_iter().chain(remembered) {
            if !v.contains(&k) {
                v.push(k);
            }
        }
        v
    }

    /// Every relay of the settings (base URLs), as the desktop's module names relays.
    pub fn relay_bases() -> Vec<(String, String)> {
        crate::servers_in(&dir()).into_iter().map(|s| (s.clone(), s)).collect()
    }

    /// The system proxy for the sign-in provider (oidc.rs tries it first, then the direct way).
    // shortcut: asked for Microsoft's address whatever the provider is; pass the provider's own
    // when a proxy file (PAC) sends another provider elsewhere.
    pub fn proxy_url() -> Option<String> {
        crate::api::route("https://login.microsoftonline.com/")
    }

    pub fn write_atomic(path: &PathBuf, data: &[u8]) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = crate::tmp_path(path);
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, path)
    }
}

pub mod team {
    use super::*;

    pub fn data_path(name: &str) -> PathBuf {
        dir().join(name)
    }

    pub fn config_get(relay: &str) -> R<(u16, Vec<u8>)> {
        answer(client(relay)?.get(format!("{}/api/team/config", relay.trim_end_matches('/'))).send())
    }

    /// `POST /api/team/session`: the access token and the session key, signed by it with `kid`.
    pub fn session_post(relay: &str, access_token: &str) -> R<(u16, Vec<u8>)> {
        let body = serde_json::json!({"access_token": access_token, "key": tether_trust::key_to_b64(&SESSION_KEY.verifying_key())}).to_string();
        signed(relay, "POST", "/api/team/session", body.as_bytes())
    }

    pub fn session_delete(relay: &str) -> R<(u16, Vec<u8>)> {
        signed(relay, "DELETE", "/api/team/session", b"")
    }

    /// A relay's refusal as one line.
    pub fn error_text(code: u16, body: &str) -> String {
        let b: String = body.trim().chars().filter(|c| !c.is_control()).take(300).collect();
        match code {
            401 => format!("The server did not accept this sign-in ({b})."),
            403 => format!("The server refused: {b}"),
            404 => "This server does not offer sign-in (update it).".into(),
            _ => format!("The server answered {code}: {b}"),
        }
    }

    /// The desktop posts its own `token-used` record; a Tether Manage session cannot post team
    /// events, and the relay that refused the token records `sign-in-refused` (`token-used`) itself.
    pub fn audit_event_everywhere(_: serde_json::Value) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// A relay stand-in that answers one request and hands back its head and body.
    fn one_shot() -> (String, std::thread::JoinHandle<(String, Vec<u8>)>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let h = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s);
            let (mut head, mut len) = (String::new(), 0);
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            r.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
            (head, body)
        });
        (base, h)
    }

    #[test]
    fn the_session_is_posted_signed_by_the_runs_key_with_kid() {
        let (base, h) = one_shot();
        assert_eq!(team::session_post(&base, "tok").unwrap(), (200, b"{}".to_vec()));
        let (head, body) = h.join().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v, serde_json::json!({"access_token": "tok", "key": tether_trust::key_to_b64(&SESSION_KEY.verifying_key())}));
        let sig = head.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case(reqauth::HEADER)).map(|(_, v)| v.trim().to_owned())).unwrap();
        assert_eq!(reqauth::header_kid(&sig), Some(tether_trust::team::key_id(&SESSION_KEY.verifying_key()).as_str()));
        let hosts = [reqauth::host_of(&base)];
        let relay = reqauth::Relay { hosts: &hosts, v1: false };
        reqauth::verify_request_for(&sig, &SESSION_KEY.verifying_key(), relay, "POST", "/api/team/session", &reqauth::body_digest(&body), crate::api::now(), |_| true).unwrap();
    }

    /// The roles signing goes by are what a relay states now for this session (`GET /api/team/me`
    /// with the session key): the first relay that confirms it; none when no relay does.
    #[test]
    fn signing_asks_the_relays_for_the_roles_now() {
        let (gone, _) = crate::api::tests::fake_relay(|_, _, _| (401, b"session expired".to_vec()));
        let (demoted, seen) = crate::api::tests::fake_relay(|_, p, _| if p == "/api/team/me" { (200, br#"{"name":"Kim","manage":["auditor"]}"#.to_vec()) } else { (404, Vec::new()) });
        assert_eq!(roles_at(&[gone.clone(), demoted]), ["auditor"]);
        assert_eq!(reqauth::header_kid(&seen.lock().unwrap()[0].2), Some(tether_trust::team::key_id(&SESSION_KEY.verifying_key()).as_str()));
        assert!(roles_at(&[gone]).is_empty(), "no relay confirms the session: no role, nothing signed");
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn settings_are_verified_with_the_vault_key_too() {
        let d = std::env::temp_dir().join(format!("tm-signin-{}", std::process::id()));
        let _ = DIR.set(d.clone());
        let k = tether_trust::generate_key().verifying_key();
        remember_admin(k);
        *VAULT_PUB.lock().unwrap() = None;
        // Remembered across runs (the file), not only while unlocked.
        assert!(policy::admin_keys().contains(&k));
        assert_eq!(std::fs::read_to_string(DIR.get().unwrap().join(ADMIN_PUB_FILE)).unwrap(), tether_trust::key_to_b64(&k));
        let _ = std::fs::remove_dir_all(d);
    }
}
