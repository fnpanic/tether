//! Tether: which `RegisterPk` may put another key behind a known ID (docs/encryption.md, W8).
//!
//! A known ID changes its key only for the device an administrator allowed: a signed reset that
//! names the ID and the device code (`hbb_common::device_code`: the key and its machine). With
//! `HOST_KEYS=count` (default) the change that was always accepted, another key with the same
//! machine uuid from the same IP, still is, and is counted; `HOST_KEYS=enforce` refuses it.
//! Resets come from Tether Manage through tether-api, which keeps them in KEY_RESETS_FILE; each is
//! verified here with ADMIN_PUB_KEY, so tether-api cannot give an ID away.

use crate::peer::Peer;
use crate::rendezvous_server::norm_ip;
use hbb_common::{device_code, log, rendezvous_proto::RegisterPk};
use once_cell::sync::Lazy;
use serde_derive::{Deserialize, Serialize};
use sodiumoxide::crypto::sign;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::SystemTime;

const RESETS_FILE: &str = "/var/lib/tether-api/key-resets.json";
/// Key changes remembered for `/host-keys`, one per ID and device. shortcut: somebody who
/// registers many IDs and changes their keys pushes older ones out; the log and the metric keep them.
const SEEN_MAX: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum KeyChange {
    /// Nobody holds the ID.
    First,
    /// The registered key on the registered machine.
    Same,
    /// The device an administrator allowed.
    Reset,
    /// The registered key on another machine: a copy, or somebody who read the public key.
    OtherMachine,
    /// Another key, same machine uuid and IP: accepted while counting.
    Unproven,
    Refused,
}

/// `reset`: the device code allowed for this ID. A datagram's sender address proves nothing, so
/// over UDP a registered key stays.
pub(crate) fn key_change(peer: &Peer, rk: &RegisterPk, ip: &str, udp: bool, reset: Option<&str>) -> KeyChange {
    let same_uuid = peer.uuid == rk.uuid;
    if peer.uuid.is_empty() {
        KeyChange::First
    } else if same_uuid && peer.pk == rk.pk {
        KeyChange::Same
    } else if !udp && reset.map_or(false, |r| r == device_code(&rk.uuid, &rk.pk)) {
        KeyChange::Reset
    } else if peer.pk == rk.pk {
        KeyChange::OtherMachine
    } else if same_uuid && norm_ip(&peer.info.ip) == ip && (!udp || peer.pk.is_empty()) {
        KeyChange::Unproven
    } else {
        KeyChange::Refused
    }
}

/// `HOST_KEYS`: true = enforce.
pub(crate) fn parse_mode(v: &str) -> Result<bool, String> {
    match v.trim() {
        "" | "count" => Ok(false),
        "enforce" => Ok(true),
        v => Err(format!("{v:?} is neither count nor enforce")),
    }
}

// ---- resets ----

static ADMIN_KEYS: Lazy<Vec<sign::PublicKey>> = Lazy::new(|| parse_admin_keys(&std::env::var("ADMIN_PUB_KEY").unwrap_or_default()));
/// ID -> (allowed device code, when it was signed).
type Resets = HashMap<String, (String, u64)>;
static RESETS: Lazy<Mutex<Resets>> = Lazy::new(Default::default);

fn parse_admin_keys(v: &str) -> Vec<sign::PublicKey> {
    v.split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .filter_map(|k| {
            let key = base64::decode(k).ok().and_then(|b| sign::PublicKey::from_slice(&b));
            if key.is_none() {
                log::error!("ADMIN_PUB_KEY: ignoring {:.8}, not a base64 Ed25519 public key", k);
            }
            key
        })
        .collect()
}

#[derive(Deserialize)]
struct Envelope {
    payload: String,
    sig: String,
    key: String,
}

/// crates/tether-trust/src/hostkey.rs
#[derive(Deserialize)]
struct Reset {
    kind: String,
    id: String,
    device: String,
    at: u64,
}

fn open_reset(v: serde_json::Value, admin: &[sign::PublicKey]) -> Result<Reset, String> {
    let e: Envelope = serde_json::from_value(v).map_err(|e| e.to_string())?;
    let b64 = |s: &str| base64::decode(s).map_err(|e| e.to_string());
    let (key, payload) = (b64(&e.key)?, b64(&e.payload)?);
    let key = admin.iter().find(|k| k.as_ref() == &key[..]).ok_or("signed by an untrusted key")?;
    let sig = sign::Signature::from_bytes(&b64(&e.sig)?).map_err(|_| "bad signature")?;
    if !sign::verify_detached(&sig, &payload, key) {
        return Err("signature does not match".into());
    }
    let r: Reset = serde_json::from_slice(&payload).map_err(|e| e.to_string())?;
    let code = r.device.len() == 64 && r.device.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if r.kind != "host-key-reset" || !crate::common::lookup_id_ok(&r.id) || !code {
        return Err("not a host key reset".into());
    }
    Ok(r)
}

/// The valid resets in the file, the newest per ID. A missing file means none; an error when it
/// cannot be read or is not a list.
fn read_resets(path: &str, admin: &[sign::PublicKey]) -> Result<Resets, String> {
    let raw = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e.to_string()),
    };
    let list: Vec<serde_json::Value> = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let mut out = Resets::new();
    for v in list {
        match open_reset(v, admin) {
            Ok(r) => {
                if out.get(&r.id).map_or(true, |o| o.1 < r.at) {
                    out.insert(r.id, (r.device, r.at));
                }
            }
            Err(e) => log::warn!("{path}: one reset ignored: {e}"),
        }
    }
    Ok(out)
}

/// KEY_RESETS_FILE, read when it changed; a broken one leaves the last good set in force.
pub(crate) struct ResetFile {
    path: String,
    read: Option<Option<SystemTime>>,
}

impl ResetFile {
    pub(crate) fn from_env() -> Self {
        Self::new(std::env::var("KEY_RESETS_FILE").unwrap_or_else(|_| RESETS_FILE.to_owned()))
    }

    fn new(path: String) -> Self {
        Self { path, read: None }
    }

    pub(crate) fn refresh(&mut self) {
        self.refresh_with(&ADMIN_KEYS)
    }

    fn refresh_with(&mut self, admin: &[sign::PublicKey]) {
        let changed = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if self.read == Some(changed) {
            return;
        }
        match read_resets(&self.path, admin) {
            Ok(r) => {
                if !r.is_empty() {
                    log::info!("{} allowed host keys in {}", r.len(), self.path);
                }
                *lock(&RESETS) = r;
            }
            Err(e) => log::error!("{}: {e}; the allowed host keys stay as they were", self.path),
        }
        self.read = Some(changed);
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The device code allowed for `id`.
pub(crate) fn allowed_device(id: &str) -> Option<String> {
    lock(&RESETS).get(id).map(|r| r.0.clone())
}

// ---- what was seen ----

#[derive(Clone, Serialize)]
struct Seen {
    /// Device code of the one asking.
    device: String,
    /// Device code of the one registered.
    held: String,
    result: &'static str,
    client: &'static str,
    same_uuid: bool,
    /// The registered device was online.
    online: bool,
    ip: String,
    first: u64,
    last: u64,
    count: u64,
}

static SEEN: Lazy<Mutex<HashMap<(String, String), Seen>>> = Lazy::new(Default::default);

/// Who asks, and what the ID's record was when it did.
#[derive(Clone)]
pub(crate) struct Asked {
    pub id: String,
    pub device: String,
    pub held: String,
    pub client: u32,
    pub same_uuid: bool,
    pub online: bool,
    pub ip: String,
}

/// One entry per ID and device: a device that keeps asking is counted and logged once.
/// Never for UDP (the sender's address may be forged).
pub(crate) fn note_change(a: Asked, result: &'static str) {
    if !crate::common::lookup_id_ok(&a.id) {
        return;
    }
    let now = crate::common::now();
    let client = crate::metrics::HOST_KEY_CLIENTS[(a.client as usize).min(2)];
    let mut seen = lock(&SEEN);
    if result == "reset" {
        seen.retain(|(id, _), s| *id != a.id || s.result != "refused");
    }
    let key = (a.id, a.device);
    let old = seen.get(&key);
    if old.map_or(true, |o| o.result != result) {
        crate::metrics::host_key_change(result, client);
        log::warn!(
            "host key change id={} result={result} client={client} same_uuid={} online={} ip={} held={:.16} asks={:.16}",
            key.0, a.same_uuid, a.online, a.ip, a.held, key.1
        );
    }
    let (first, count) = old.map_or((now, 0), |o| (o.first, o.count));
    if old.is_none() && seen.len() >= SEEN_MAX {
        if let Some(k) = seen.iter().min_by_key(|(_, s)| s.last).map(|(k, _)| k.clone()) {
            seen.remove(&k);
        }
    }
    let s = Seen { device: key.1.clone(), held: a.held, result, client, same_uuid: a.same_uuid, online: a.online, ip: a.ip, first, last: now, count: count + 1 };
    seen.insert(key, s);
}

/// `GET /host-keys` on the health port, for tether-api (docs/api.md).
pub(crate) fn report(enforce: bool) -> String {
    #[derive(Serialize)]
    struct Row<'a> {
        id: &'a str,
        #[serde(flatten)]
        seen: &'a Seen,
    }
    let seen = lock(&SEEN).clone();
    let mut changes: Vec<Row> = seen.iter().map(|((id, _), seen)| Row { id, seen }).collect();
    changes.sort_by(|a, b| b.seen.last.cmp(&a.seen.last));
    serde_json::json!({
        "mode": mode_name(enforce),
        "admin_key": !ADMIN_KEYS.is_empty(),
        "changes": changes,
    })
    .to_string()
}

fn mode_name(enforce: bool) -> &'static str {
    if enforce { "enforce" } else { "count" }
}

/// Logged at start.
pub(crate) fn log_mode(enforce: bool) {
    log::info!("HOST_KEYS={}", mode_name(enforce));
    if enforce && ADMIN_KEYS.is_empty() {
        log::error!("HOST_KEYS=enforce without a valid ADMIN_PUB_KEY: changed host keys are refused and none can be allowed");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hbb_common::bytes::Bytes;

    /// The tests that read or set RESETS and SEEN run one at a time.
    pub(crate) static LOCK: Mutex<()> = Mutex::new(());

    pub(crate) fn allow(id: &str, device: String) {
        lock(&RESETS).insert(id.to_owned(), (device, 1));
    }

    pub(crate) fn forget(id: &str) {
        lock(&RESETS).remove(id);
    }

    pub(crate) fn seen(id: &str) -> Vec<(String, String, u64)> {
        lock(&SEEN).iter().filter(|(k, _)| k.0 == id).map(|(_, s)| (s.result.to_owned(), s.client.to_owned(), s.count)).collect()
    }

    fn rk(uuid: &'static str, pk: &'static str) -> RegisterPk {
        RegisterPk { id: "123456789".into(), uuid: Bytes::from_static(uuid.as_bytes()), pk: Bytes::from_static(pk.as_bytes()), ..Default::default() }
    }

    #[test]
    fn what_may_change_a_key() {
        let ip = "198.51.100.7";
        let held = Peer { uuid: "u1".into(), pk: "k1".into(), info: crate::peer::PeerInfo { ip: format!("::ffff:{ip}") }, ..Default::default() };
        let ask = |uuid, pk, from: &str, udp, reset: Option<&str>| key_change(&held, &rk(uuid, pk), from, udp, reset);
        use KeyChange::*;
        assert_eq!(key_change(&Peer::default(), &rk("u1", "k1"), ip, true, None), First);
        for udp in [false, true] {
            assert_eq!(ask("u1", "k1", ip, udp, None), Same);
            assert_eq!(ask("u1", "k1", "203.0.113.1", udp, None), Same);
            assert_eq!(ask("u2", "k1", ip, udp, None), OtherMachine);
            assert_eq!(ask("u2", "k2", ip, udp, None), Refused);
            assert_eq!(ask("u1", "k2", "203.0.113.1", udp, None), Refused);
        }
        assert_eq!(ask("u1", "k2", ip, false, None), Unproven);
        assert_eq!(ask("u1", "k2", ip, true, None), Refused);
        let new = device_code(b"u2", b"k2");
        assert_eq!(ask("u2", "k2", "203.0.113.1", false, Some(&new)), Reset);
        assert_eq!(ask("u2", "k2", "203.0.113.1", true, Some(&new)), Refused);
        // Allowed for one device: neither the same key elsewhere nor another key there.
        assert_eq!(ask("u3", "k2", ip, false, Some(&new)), Refused);
        assert_eq!(ask("u2", "k3", ip, false, Some(&new)), Refused);
    }

    #[test]
    fn mode_is_count_or_enforce() {
        assert_eq!((parse_mode(""), parse_mode("count"), parse_mode(" enforce ")), (Ok(false), Ok(false), Ok(true)));
        assert!(parse_mode("on").is_err());
    }

    /// Signed with the test key `[7; 32]`; the same document is opened in crates/tether-trust.
    const ADMIN: &str = "6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=";
    const SIGNED: &str = r#"{"payload":"eyJraW5kIjoiaG9zdC1rZXktcmVzZXQiLCJpZCI6IjEyMzQ1Njc4OSIsImRldmljZSI6ImM2Y2E3OGQ1MzBlZWQ1Y2JiMDVlZGI3YzZlNjM4MzcxOWUyNzdhOTllNWI1MWEwMzg0MDJmMjMwZTI3YzhiOWYiLCJhdCI6MTgwMDAwMDAwMH0=","sig":"883Y2yFlTFH0zm7kR1IvCGEGwF1EUtFIyb7E8fcGrYInq8HVrLqTJgc7X6vukLlmwYfZzIRcqc0r9pifYRKnCA==","key":"6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw="}"#;
    const CODE: &str = "c6ca78d530eed5cbb05edb7c6e6383719e277a99e5b51a038402f230e27c8b9f";

    #[test]
    fn resets_are_verified_and_a_broken_file_keeps_the_last_ones() {
        let _g = lock(&LOCK);
        let admin = parse_admin_keys(&format!("nonsense, {ADMIN}"));
        assert_eq!(admin.len(), 1);
        let (pk, sk) = sign::keypair_from_seed(&sign::Seed([7; 32]));
        assert_eq!(pk, admin[0]);
        let signed = |payload: String, sk: &sign::SecretKey| {
            let key = base64::encode(&sk[32..]);
            serde_json::json!({"payload": base64::encode(&payload), "sig": base64::encode(sign::sign_detached(payload.as_bytes(), sk)), "key": key}).to_string()
        };
        let doc = |kind: &str, id: &str, device: &str, at: u64| format!(r#"{{"kind":"{kind}","id":"{id}","device":"{device}","at":{at}}}"#);
        let (c1, c2) = ("1".repeat(64), "2".repeat(64));
        let (_, other) = sign::keypair_from_seed(&sign::Seed([8; 32]));
        let ok = signed(doc("host-key-reset", "newest-1", &c2, 9), &sk);
        let mut changed: serde_json::Value = serde_json::from_str(&ok).unwrap();
        changed["payload"] = base64::encode(doc("host-key-reset", "changed-1", &c1, 9)).into();
        let list = [
            SIGNED.to_owned(),
            ok.clone(),
            signed(doc("host-key-reset", "newest-1", &c1, 8), &sk),
            signed(doc("host-key-reset", "foreign-1", &c1, 1), &other),
            signed(doc("policy", "badkind-1", &c1, 1), &sk),
            signed(doc("host-key-reset", "bad id", &c1, 1), &sk),
            signed(doc("host-key-reset", "badcode-1", &c1.replace('1', "A"), 1), &sk),
            // Another payload under a good signature.
            changed.to_string(),
            "{}".to_owned(),
        ];
        let path = std::env::temp_dir().join(format!("hbbs-resets-{}.json", std::process::id()));
        std::fs::write(&path, format!("[{}]", list.join(","))).unwrap();
        let mut f = ResetFile::new(path.to_str().unwrap().to_owned());
        f.refresh_with(&admin);
        assert_eq!(allowed_device("123456789").as_deref(), Some(CODE));
        assert_eq!(allowed_device("newest-1"), Some(c2));
        assert_eq!(lock(&RESETS).len(), 2, "{:?}", lock(&RESETS));
        // Another modification time each time, whatever the file system's resolution.
        let write = |s: &str, t: u64| {
            std::fs::write(&path, s).unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(t)).unwrap();
        };
        write("[{", 1_000_000);
        f.refresh_with(&admin);
        assert_eq!(lock(&RESETS).len(), 2, "a broken file dropped the resets");
        write("[]", 2_000_000);
        f.refresh_with(&admin);
        assert!(lock(&RESETS).is_empty());
        std::fs::remove_file(&path).unwrap();
        f.refresh_with(&admin);
        assert!(lock(&RESETS).is_empty());
        // Without an admin key nothing is allowed.
        std::fs::write(&path, format!("[{SIGNED}]")).unwrap();
        assert!(read_resets(path.to_str().unwrap(), &[]).unwrap().is_empty());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn seen_changes_are_bounded_and_say_who_asked() {
        let _g = lock(&LOCK);
        lock(&SEEN).clear();
        let asked = |id: &str, n: usize, client| Asked { id: id.into(), device: format!("{n:064x}"), held: "0".repeat(64), client, same_uuid: true, online: false, ip: "198.51.100.7".into() };
        for (client, name) in [(0, "old"), (1, "quick"), (2, "tether"), (77, "tether")] {
            note_change(asked("client-1", client as usize, client), "refused");
            assert!(seen("client-1").iter().any(|s| s.1 == name));
        }
        note_change(asked("client-1", 0, 0), "refused");
        assert_eq!(seen("client-1").iter().map(|s| s.2).max(), Some(2), "asked twice, one entry");
        note_change(asked("client-1", 1, 1), "reset");
        assert_eq!(seen("client-1"), [("reset".to_owned(), "quick".to_owned(), 1)], "refused ones are settled by a reset");
        note_change(asked("bad", 1, 0), "refused");
        note_change(asked("bad id 1", 1, 0), "refused");
        assert_eq!(lock(&SEEN).len(), 1);
        for i in 0..SEEN_MAX + 5 {
            note_change(asked("many-1", i, 0), "unproven");
        }
        assert_eq!(lock(&SEEN).len(), SEEN_MAX);
        let r: serde_json::Value = serde_json::from_str(&report(true)).unwrap();
        assert_eq!((r["mode"].as_str(), r["admin_key"].as_bool()), (Some("enforce"), Some(false)));
        assert_eq!(r["changes"].as_array().unwrap().len(), SEEN_MAX);
        let mut keys: Vec<&String> = r["changes"][0].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["client", "count", "device", "first", "held", "id", "ip", "last", "online", "result", "same_uuid"]);
        lock(&SEEN).clear();
    }
}
