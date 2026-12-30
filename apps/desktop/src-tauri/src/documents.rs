//! The documents the administrator signs, as every relay hands them out: the policy, the server key
//! list (docs/key-rotation.md) and the access list (`access.rs`). Every relay is asked, the highest
//! serial wins, an older one never comes back. Cached in the config dir: `policy.json` with the highest
//! accepted serial in `policy-serial`, `server-keys.json`, `access.json`.
//! Shared: TetherQS includes this file with `#[path]`. Each `policy.rs` supplies the request
//! (`signed_doc`) and applies what is found.

use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use hbb_common::{config::Config, log};
use tether_trust::{
    access, envelope,
    policy::{Bundle, MAX_DOC},
    relays, serverkeys, write_atomic, VerifyingKey,
};

/// Comma-separated base64 Ed25519 keys; release builds refuse to compile without (build.rs).
const ADMIN_KEYS: Option<&str> = option_env!("TETHER_ADMIN_PUB_KEY");

/// The compiled-in admin keys (policy, server key list, access list, release index).
pub fn trusted_keys() -> Vec<VerifyingKey> {
    ADMIN_KEYS
        .unwrap_or("")
        .split(',')
        .filter(|k| !k.trim().is_empty())
        .filter_map(|k| tether_trust::key_from_b64(k).map_err(|e| log::error!("admin key: {e}")).ok())
        .collect()
}

pub(crate) fn open(raw: &[u8], keys: &[VerifyingKey]) -> Result<Bundle, String> {
    Bundle::from_json(&envelope::open_json(raw, keys)?)
}

/// The stored policy, unless it is older than the last accepted one.
pub(crate) fn cached(dir: &Path, keys: &[VerifyingKey]) -> Option<Bundle> {
    let raw = std::fs::read(dir.join("policy.json")).ok()?;
    open(&raw, keys).map_err(|e| log::warn!("cached policy ignored: {e}")).ok().filter(|b| b.serial >= last_serial(dir))
}

/// The highest policy serial ever stored: with `policy.json` missing or replaced, an older signed
/// policy still does not come back.
fn last_serial(dir: &Path) -> u64 {
    std::fs::read_to_string(dir.join("policy-serial")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// Serial of the applied server key list (heartbeat `server_keys_serial`; 0 = none).
pub(crate) static SERVER_KEYS_SERIAL: AtomicU64 = AtomicU64::new(0);

/// The cached server key list → the core's presented and trusted server keys. Without a list the
/// core uses the compiled-in key only. Re-run on every check so expiries take effect.
pub(crate) fn apply_server_keys(keys: &[VerifyingKey]) {
    let list = serverkeys::load(&Config::path("server-keys.json"), keys);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let active = list.as_ref().map(|l| l.active(now)).unwrap_or_default();
    SERVER_KEYS_SERIAL.store(list.map_or(0, |l| l.serial), Ordering::Relaxed);
    let mut cur = hbb_common::config::POLICY_SERVER_KEYS.write().unwrap();
    if *cur != active {
        log::info!("server keys: {active:?}");
        *cur = active;
    }
}

/// A fetched policy. `Ok(None)`: the `applied` one. A newer one counts although it cannot be stored
/// (a full disk): until this process ends, and it is stored as soon as that works again.
fn accept(dir: &Path, raw: &[u8], keys: &[VerifyingKey], applied: Option<u64>) -> Result<Option<Bundle>, String> {
    let bundle = open(raw, keys)?;
    let stored = last_serial(dir);
    let last = stored.max(applied.unwrap_or(0));
    if bundle.serial < last {
        return Err(format!("policy serial {} is older than the last accepted {last}", bundle.serial));
    }
    let new = applied != Some(bundle.serial);
    if new || bundle.serial > stored {
        // The serial only after the policy: above the cached one it would drop that at the next start.
        let kept = write_atomic(&dir.join("policy.json"), raw).and_then(|_| write_atomic(&dir.join("policy-serial"), bundle.serial.to_string().as_bytes()));
        if let Err(e) = kept {
            log::warn!("policy {} used, but not stored: {e}", bundle.serial);
        }
    }
    Ok(new.then_some(bundle))
}

/// What a check found.
pub(crate) enum New {
    /// A newer policy, stored if possible.
    Policy(Bundle),
    /// This relay had a usable answer about the policy; a newer one was handed over before.
    Answered,
    /// A newer server key list, stored.
    ServerKeys,
    /// A relay's access list, which `access::offer` still has to judge.
    Access(Vec<u8>),
}

/// Asks every relay for the server key list, the policy and the access list: the highest serial
/// wins, whichever relay has it. Each document is handed to `new` at once. An error only when no
/// relay had a usable answer about the policy.
/// `get(relay, path, serial, limit)`: `Ok(None)` is the one with `serial` (304), or none (404).
pub(crate) fn check(
    dir: &Path,
    relays: &[String],
    keys: &[VerifyingKey],
    (list_serial, mut serial, access_serial): (Option<u64>, Option<u64>, Option<u64>),
    get: impl Fn(&str, &str, Option<u64>, usize) -> Result<Option<Vec<u8>>, String> + Sync,
    mut new: impl FnMut(&str, New),
) -> Result<(), String> {
    // One that could not be stored is wanted again.
    let asked = serial.filter(|s| *s <= last_serial(dir));
    let (mut answered, mut errors) = (false, Vec::new());
    relays::ask_all(
        relays,
        |relay| match get(relay, "/api/server-keys", list_serial, 16 * 1024) {
            // Not twice through every route to a relay that is gone.
            Err(e) if e.starts_with("offline:") => (Err(e.clone()), Err(e), Ok(None)),
            list => (list, get(relay, "/api/policy", asked, MAX_DOC), get(relay, "/api/access", access_serial, access::MAX_DOC)),
        },
        |relay, (list, policy, access)| {
            match list.and_then(|raw| raw.map_or(Ok(None), |raw| serverkeys::accept(&dir.join("server-keys.json"), &raw, keys))) {
                Ok(Some(l)) => {
                    log::info!("server key list {} of {relay} applied", l.serial);
                    new(relay, New::ServerKeys);
                }
                Ok(None) => {}
                Err(e) => log::info!("server key list of {relay}: {e}"),
            }
            match policy.and_then(|raw| raw.map_or(Ok(None), |raw| accept(dir, &raw, keys, serial))) {
                Ok(bundle) => {
                    answered = true;
                    if let Some(b) = bundle {
                        log::info!("policy {} of {relay} applied", b.serial);
                        serial = Some(b.serial);
                        new(relay, New::Policy(b));
                    }
                    new(relay, New::Answered);
                }
                Err(e) => {
                    log::info!("policy of {relay}: {e}");
                    errors.push(e);
                }
            }
            // After the policy: the group in it decides how strict this computer is.
            match access {
                Ok(raw) => raw.into_iter().for_each(|raw| new(relay, New::Access(raw))),
                Err(e) => log::info!("access list of {relay}: {e}"),
            }
        },
    );
    if answered {
        return Ok(());
    }
    // What a relay said tells more than that another one was not reached.
    let i = errors.iter().position(|e| !e.starts_with("offline:")).unwrap_or(0);
    Err(errors.into_iter().nth(i).unwrap_or_else(|| "offline: no server compiled into this build".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::tests::with_relays;
    use tether_trust::{generate_key, key_to_b64, SigningKey};

    fn policy(serial: u64, admin: &SigningKey) -> Vec<u8> {
        serde_json::to_vec(&envelope::sign(format!(r#"{{"serial":{serial},"issued_at":0,"profiles":{{}}}}"#).as_bytes(), admin)).unwrap()
    }

    /// A stand-in relay: `[policy, server key list, access list]`, each with its serial, or a status
    /// for all (0: none, it hangs up). It answers 304 to its own serial, and keeps the requests.
    fn stand_in(answer: Result<[(u64, Vec<u8>); 3], u16>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read as _, Write as _};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let seen = std::sync::Arc::<std::sync::Mutex<Vec<String>>>::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let (mut s, mut head) = (s.unwrap(), Vec::new());
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let (code, body) = match &answer {
                    Err(code) => (*code, &[][..]),
                    Ok(docs) => {
                        let (serial, doc) = &docs[if head.contains("/api/server-keys") { 1 } else if head.contains("/api/access") { 2 } else { 0 }];
                        if head.contains(&format!("if-none-match: \"{serial}\"")) { (304, &[][..]) } else { (200, &doc[..]) }
                    }
                };
                log.lock().unwrap().push(head);
                if code != 0 {
                    let _ = s.write_all(format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                    let _ = s.write_all(body);
                }
            }
        });
        (url, seen)
    }

    /// Relays that serve an older one, always answer 304, fail or are gone do not hide the newest one.
    #[test]
    fn the_newest_document_of_all_relays_wins() {
        let dir = std::env::temp_dir().join(format!("{}-relays-{}", crate::APP_NAME, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let admin = generate_key();
        let keys = [admin.verifying_key()];
        let server_key = key_to_b64(&generate_key().verifying_key());
        let list = |serial: u64| serde_json::to_vec(&envelope::sign(format!(r#"{{"serial":{serial},"issued_at":0,"keys":[{{"key":"{server_key}"}}]}}"#).as_bytes(), &admin)).unwrap();
        let who = |serial: u64| access::Draft { serial, issued_at: 0, org: "Example IT".into(), staff: vec![], rules: vec![] }.sign(&admin).unwrap();
        let docs = |p: u64, l: u64| Ok([(p, policy(p, &admin)), (l, list(l)), (l + 1, who(l + 1))]);
        let (stuck, _) = stand_in(Err(304));
        let (old, _) = stand_in(docs(3, 1));
        let (new, seen) = stand_in(docs(7, 5));
        let (broken, _) = stand_in(Err(500));
        let (gone, asked) = stand_in(Err(0));
        let relays = [stuck.clone(), old.clone(), broken.clone(), gone.clone(), new.clone()];
        let run = |relays: &[String], serials| {
            let (mut got, mut lists, mut answered) = (Vec::new(), Vec::new(), Vec::new());
            let r = with_relays(relays, |get| {
                check(&dir, relays, &keys, serials, get, |relay, doc| match doc {
                    New::Policy(b) => got.push(b.serial),
                    New::Answered => answered.push(relay.to_owned()),
                    New::ServerKeys => {}
                    New::Access(raw) => lists.push(access::accept(&dir.join("access.json"), &raw, &keys, "technician", None).map(|a| a.is_some())),
                })
            });
            (r, got, lists, answered)
        };
        let first = run(&relays, (None, Some(2), None));
        let applied = access::load(&dir.join("access.json"), &keys, "technician", None).list.map(|l| l.serial);
        let list = serverkeys::load(&dir.join("server-keys.json"), &keys).map(|l| l.serial);
        let gone_asked = asked.lock().unwrap().iter().filter(|h| !h.contains("/api/server-keys")).count();
        seen.lock().unwrap().clear();
        let again = run(&relays, (Some(5), Some(7), Some(6)));
        let only_old = run(&[old], (Some(5), Some(7), Some(6)));
        let floor = last_serial(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(first.0, Ok(()));
        assert_eq!(first.1.last(), Some(&7), "{:?}", first.1);
        assert!(first.3.contains(&stuck) && first.3.contains(&new) && !first.3.contains(&broken) && !first.3.contains(&gone), "{:?}", first.3);
        assert_eq!((applied, list, floor), (Some(6), Some(5), 7), "{:?}", first.2);
        assert_eq!((again.0, again.1), (Ok(()), vec![]));
        assert!(again.2.iter().chain(&only_old.2).all(Result::is_err), "an older access list does not come back");
        let seen = seen.lock().unwrap();
        assert!(seen.len() == 3 && seen.iter().all(|h| h.contains("if-none-match: ")), "{seen:?}");
        assert!(only_old.0.unwrap_err().contains("older") && only_old.1.is_empty() && only_old.3.is_empty());
        assert_eq!(gone_asked, 0, "no second request to a relay without an answer");
    }

    #[test]
    fn accepts_newer_rejects_older_and_untrusted() {
        let dir = std::env::temp_dir().join(format!("{}-policy-{}", crate::APP_NAME, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (admin, other) = (generate_key(), generate_key());
        let keys = [admin.verifying_key()];
        let take = |serial, applied| accept(&dir, &policy(serial, &admin), &keys, applied).map(|b| b.map(|b| b.serial));
        assert_eq!(take(5, None), Ok(Some(5)));
        assert_eq!(take(5, Some(5)), Ok(None));
        assert!(take(4, Some(5)).unwrap_err().contains("older"));
        assert!(accept(&dir, &policy(9, &other), &keys, Some(5)).is_err());
        // The cache is gone and nothing applied: an older one stays out, the last accepted one comes back.
        std::fs::remove_file(dir.join("policy.json")).unwrap();
        assert!(cached(&dir, &keys).is_none());
        assert!(take(4, None).unwrap_err().contains("older"));
        assert_eq!(take(5, None), Ok(Some(5)));
        assert_eq!(cached(&dir, &keys).map(|b| b.serial), Some(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The disk is full, or another program holds the file.
    #[test]
    fn a_newer_policy_counts_although_it_cannot_be_stored() {
        let dir = std::env::temp_dir().join(format!("{}-policy-full-{}", crate::APP_NAME, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let admin = generate_key();
        let keys = [admin.verifying_key()];
        let relays = ["relay".to_owned()];
        // One check against a relay with serial 6; whether it had to send the document.
        let run = |applied: u64| {
            let (mut got, sent) = (None, std::sync::atomic::AtomicBool::new(false));
            let get = |_: &str, path: &str, serial: Option<u64>, _: usize| {
                let send = path == "/api/policy" && serial != Some(6);
                sent.fetch_or(send, Ordering::Relaxed);
                Ok(send.then(|| policy(6, &admin)))
            };
            let r = check(&dir, &relays, &keys, (None, Some(applied), None), get, |_, doc| {
                if let New::Policy(b) = doc {
                    got = Some(b.serial);
                }
            });
            (r, got, sent.into_inner())
        };
        assert!(accept(&dir, &policy(5, &admin), &keys, None).unwrap().is_some());
        // A folder where the new file is written first.
        let blocked = dir.join(format!("policy.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&blocked).unwrap();
        assert_eq!(run(5), (Ok(()), Some(6), true));
        assert_eq!(last_serial(&dir), 5, "not above the stored one");
        assert_eq!(cached(&dir, &keys).map(|b| b.serial), Some(5), "a restart has the old one until the next check");
        assert!(accept(&dir, &policy(5, &admin), &keys, Some(6)).unwrap_err().contains("older"));
        assert_eq!(run(6), (Ok(()), None, true), "applied already, but still wanted");

        std::fs::remove_dir(&blocked).unwrap();
        assert_eq!(run(6), (Ok(()), None, true), "nothing new, but stored now");
        assert_eq!((last_serial(&dir), cached(&dir, &keys).map(|b| b.serial)), (6, Some(6)));
        assert_eq!(run(6), (Ok(()), None, false));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
