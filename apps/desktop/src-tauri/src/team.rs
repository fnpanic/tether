//! Team access (docs/advanced.md#team-sync): this app's own Ed25519 key signs requests to
//! `/api/team/*` once an admin has added its public key to the team roster in Tether Manage.
//! The private key never leaves this file and this process; the webview only sees the public half.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use hbb_common::config::Config;
use librustdesk::ui::access::TetherStaff;
use serde_json::Value;
use tether_trust::{access, reqauth, SigningKey};

type R<T> = Result<T, String>;

const DEVICES_MAX: usize = 4 * 1024 * 1024;
const TAGS_MAX: usize = 1024 * 1024;
const AUDIT_MAX: usize = 2 * 1024 * 1024;
/// The status summary: an entry is at most 2 KiB on the relay and a relay holds 20 000 devices by
/// default (about 20 MiB measured at that size), so 48 MiB leaves room; larger is refused.
const STATUS_MAX: usize = 48 << 20;
// A full default fleet must fit: 16 MiB was below the 20.3 MB measured at 20 000 devices.
const _: () = assert!(STATUS_MAX >= 2048 * 20_000);
/// One report (≤ 64 KiB) plus 90 days of history.
const REPORT_MAX: usize = 1 << 20;
/// A software list (SBOM): the relay keeps at most 512 KiB by default; more than 1 MiB is not shown.
const SBOM_MAX: usize = 1 << 20;
/// A software search answer: at most 2000 hosts of uuid (64), name (128 bytes, up to 256 escaped) and
/// version (64, up to 128 escaped), 966 KB at the relay's worst case (docs/api.md); twice that is kept.
const SOFTWARE_MAX: usize = 2 << 20;
/// The relay refuses larger tag documents (docs/api.md, team endpoints).
pub const TAGS_PUT_MAX: usize = 512 * 1024;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Load the key from `path`, creating it on first use (owner-only on macOS/Linux; the config
/// folder is per user on Windows).
pub fn key_at(path: &std::path::Path) -> R<SigningKey> {
    match read_key(path)? {
        Some(k) => Ok(k),
        None => store_new(path, tether_trust::generate_key()),
    }
}

const DAMAGED: &str = "The team key file is damaged.";

/// The stored key; None only when there is no file. Unreadable or damaged is an error, never
/// "absent": a new key would replace the enrolled one.
fn read_key(path: &std::path::Path) -> R<Option<SigningKey>> {
    match std::fs::read_to_string(path) {
        Ok(s) => unhex(&s).map(|b| Some(SigningKey::from_bytes(&b))).ok_or_else(|| DAMAGED.to_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("The team key file cannot be read: {e}")),
    }
}

/// Stores `k` unless a key is there already, and returns the key now in the file. Complete or
/// absent at every moment: written to a temp file (owner-only from the start), then linked into
/// place, which never replaces a file another process put there meanwhile.
fn store_new(path: &std::path::Path, k: SigningKey) -> R<SigningKey> {
    use std::io::{ErrorKind, Write as _};
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // One temp file per call: two threads of this process may create the key at once (sign-in
    // posts to every relay in parallel), and must not write into each other's file.
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let placed = o
        .open(&tmp)
        .and_then(|mut f| f.write_all(hex(&k.to_bytes()).as_bytes()).and_then(|_| f.sync_all()))
        .and_then(|_| match std::fs::hard_link(&tmp, path) {
            // shortcut: a volume without hard links gets a plain rename, which could replace a key
            // stored in the same instant; use a no-replace rename (renameat2, MoveFileEx) if that
            // ever happens in the field.
            Err(e) if e.kind() != ErrorKind::AlreadyExists && !path.exists() => std::fs::rename(&tmp, path),
            r => r,
        });
    let _ = std::fs::remove_file(&tmp);
    match placed {
        Ok(()) => Ok(k),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => read_key(path)?.ok_or_else(|| DAMAGED.to_owned()),
        Err(e) => Err(format!("The team key could not be stored: {e}")),
    }
}

fn key() -> R<SigningKey> {
    key_at(&data_path("team-key"))
}

/// This app's proof for one connection to a computer that asks for it
/// (`librustdesk::ui::access::Sign`), with the access list for a computer that is behind. Only
/// with a list and a key; none is created here.
pub fn prove(binding: &[u8; 32]) -> Option<TetherStaff> {
    let raw = tether_trust::read_limited(std::fs::File::open(data_path("access.json")).ok()?, access::MAX_DOC).ok()?;
    access::AccessList::open(&raw, &crate::policy::admin_keys()).ok()?;
    prove_with(&read_key(&data_path("team-key")).map_err(|e| hbb_common::log::warn!("{e}")).ok()??, raw, binding)
}

fn prove_with(key: &SigningKey, list: Vec<u8>, binding: &[u8; 32]) -> Option<TetherStaff> {
    Some(TetherStaff {
        key: key.verifying_key().to_bytes().to_vec().into(),
        sig: access::prove(key, binding).to_vec().into(),
        // A larger one would not fit into a message before the login; the computer gets it from a relay.
        access: if list.len() <= access::MAX_ATTACHED { list } else { Vec::new() }.into(),
        ..Default::default()
    })
}

/// A file in Tether's config folder (a test's own folder in tests).
pub(crate) fn data_path(name: &str) -> std::path::PathBuf {
    #[cfg(test)]
    if let Some(d) = TEST_DIR.lock().unwrap().as_ref() {
        return d.join(name);
    }
    Config::path(name)
}
#[cfg(test)]
pub(crate) static TEST_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// `{key, fingerprint, access}`: what the technician gives the admin, and reads out to compare, and
/// where the organisation lets this key connect to (null without an access list).
pub fn identity() -> R<Value> {
    let k = key()?.verifying_key();
    Ok(serde_json::json!({ "key": tether_trust::key_to_b64(&k), "fingerprint": tether_trust::team::fingerprint(&k), "access": crate::access::area(&k) }))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Readable answer for the UI; `offline:`-prefixed when no relay was reached.
/// Only a real "no" forgets a relay's health list: membership gone (401, 403), no health
/// support (404) or reporting switched off. Anything else may pass, and the hosts must not
/// flip to "no agent" (and back, with a burst of notifications) because of it.
fn status_drops_cache(code: u16, body: &[u8]) -> bool {
    matches!(code, 401 | 403 | 404) || (code == 503 && body.starts_with(b"status reporting is off"))
}

fn status_error(code: u16, body: &str) -> String {
    match code {
        // Requests are signed for one relay (v2). A relay from before that, or one that does not
        // know its own name, refuses every member: say so instead of "not in the team".
        401 if body.contains("unsupported signature version") => "This server must be updated before team features work with this version of Tether.".into(),
        401 if body.contains("RELAY_HOST") || body.contains("signed for another relay") => "The server is not set up for this version of Tether yet (RELAY_HOST).".into(),
        401 if body.starts_with("session expired") => "expired: Your sign-in has ended. Sign in again.".into(),
        401 => "not-member: This app is not in your organisation's team. Send its key to your administrator.".into(),
        403 => "Your team membership does not allow this.".into(),
        404 => "unsupported: The server does not offer team access yet.".into(),
        413 => "The shared tags are too large for the server (512 KB).".into(),
        409 => format!("Refused by the server: {}", body.chars().take(200).collect::<String>()),
        503 if body.starts_with("status reporting is off") => "off: Health reporting is switched off on this server.".into(),
        429 => "Too many requests; try again in a minute.".into(),
        _ => format!("The server answered {code}: {}", body.chars().take(200).collect::<String>()),
    }
}

/// [`status_error`] without the prefix the webview tells states apart by.
pub(crate) fn error_text(code: u16, body: &str) -> String {
    let e = status_error(code, body);
    match e.split_once(": ") {
        Some((tag, rest)) if ["not-member", "unsupported", "off", "expired"].contains(&tag) => rest.to_owned(),
        _ => e,
    }
}

/// One signed request to the first reachable relay, or to the first reachable of `hosts`.
/// `path` includes the query string (it is part of the signature). Answers status, ETag, body.
fn call_via(hosts: Option<&[String]>, method: &str, path: &str, body: Option<&[u8]>, headers: &[(&str, String)], limit: usize) -> R<(u16, Option<String>, Vec<u8>)> {
    call_for(hosts, method, path, body, headers, limit, "ETag")
}

/// [`call_via`] answering the header `want` instead of the ETag.
fn call_for(hosts: Option<&[String]>, method: &str, path: &str, body: Option<&[u8]>, headers: &[(&str, String)], limit: usize, want: &str) -> R<(u16, Option<String>, Vec<u8>)> {
    call_signed(false, hosts, method, path, body, headers, limit, want)
}

/// [`call_for`]; `kid`: always name the key (else only to relays known to take it, [`crate::oidc::sends_kid`]).
#[allow(clippy::too_many_arguments)]
fn call_signed(kid: bool, hosts: Option<&[String]>, method: &str, path: &str, body: Option<&[u8]>, headers: &[(&str, String)], limit: usize, want: &str) -> R<(u16, Option<String>, Vec<u8>)> {
    let k = key()?;
    let body = body.unwrap_or_default().to_vec();
    let build = |c: &reqwest::blocking::Client, base: &str| {
        // A fresh signature (and nonce) per attempt: the relay rejects a replayed one, and each
        // is made for the relay it goes to.
        let sig = if kid || crate::oidc::sends_kid(base) { reqauth::sign_request_for_kid(&k, base, method, path, &body, now()) } else { reqauth::sign_request_for(&k, base, method, path, &body, now()) };
        let url = format!("{base}{path}");
        let rq = c.request(reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET), url);
        let rq = if body.is_empty() { rq } else { rq.header("Content-Type", "application/json").body(body.clone()) };
        headers.iter().fold(rq.header(reqauth::HEADER, sig), |rq, (n, v)| rq.header(*n, v))
    };
    let r = match hosts {
        Some(h) => crate::policy::api_via(h, &build),
        None => crate::policy::api(&build),
    }?;
    let at = r.url().to_string();
    let a = answer(r, limit, want)?;
    // The relay went back to a version without `kid`: once more without it, to the same relay.
    if !kid && a.0 == 401 && a.2.starts_with(b"malformed signature header") && crate::oidc::forget_kid(&at) {
        let host = reqauth::host_of(&at);
        if let Some((relay, _)) = crate::policy::relay_bases().into_iter().find(|(_, base)| reqauth::host_of(base) == host) {
            return answer(crate::policy::api_via(&[relay], &build)?, limit, want);
        }
    }
    Ok(a)
}

/// Status, the header `want` (the ETag) and body of `r`, at most `limit` bytes after decoding. The relay API clients
/// (`policy::api_via`) keep reqwest's `gzip` feature on: every request says `Accept-Encoding: gzip`
/// and a gzip answer (the health summary) is decoded while it is read, so `limit` bounds the
/// decoded size; a relay that ignores the header answers plain and is read the same way.
fn answer(r: reqwest::blocking::Response, limit: usize, want: &str) -> R<(u16, Option<String>, Vec<u8>)> {
    let code = r.status().as_u16();
    let etag = r.headers().get(want).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let raw = tether_trust::read_limited(r, limit)?;
    Ok((code, etag, raw))
}

/// A signed request to one relay (`invites.rs`, `note.rs`).
pub(crate) fn relay_call(relay: &str, method: &str, path: &str, body: Option<&[u8]>, limit: usize) -> R<(u16, Vec<u8>)> {
    call_via(Some(&[relay.to_owned()]), method, path, body, &[], limit).map(|(c, _, b)| (c, b))
}

fn call(method: &str, path: &str, body: Option<&[u8]>, headers: &[(&str, String)], limit: usize) -> R<(u16, Vec<u8>)> {
    call_via(None, method, path, body, headers, limit).map(|(c, _, b)| (c, b))
}

fn json_ok(code: u16, raw: &[u8]) -> R<Value> {
    if code != 200 {
        return Err(status_error(code, &String::from_utf8_lossy(raw)));
    }
    serde_json::from_slice(raw).map_err(|e| format!("bad answer from the server: {e}"))
}

/// The last `GET /api/team/me` answer of this run (the session's or the roster entry's permissions).
pub(crate) static ME: Mutex<Option<Value>> = Mutex::new(None);

fn fetch_me() -> R<Value> {
    let (c, b) = call("GET", "/api/team/me", None, &[], 4096)?;
    json_ok(c, &b)
}

pub fn me() -> R<Value> {
    let r = fetch_me();
    *ME.lock().unwrap() = r.as_ref().ok().cloned();
    r
}

/// Asks the relay once (`GET /api/team/me`) when nothing is known yet (simple mode, before the
/// Hosts page or the Team dialog loaded it, or after the last answer failed), so [`allows`] and
/// [`audit_event`] do not take "unknown" for "no team access". Blocking. Without team access the
/// answer fails and everything stays allowed, as before.
pub fn learn_me() {
    learn_me_with(me);
}

fn learn_me_with(fetch: impl FnOnce() -> R<Value>) {
    if crate::oidc::me().is_none() && ME.lock().unwrap().is_none() {
        *ME.lock().unwrap() = fetch().ok();
    }
}

/// Whether this app's team permissions allow `perm` (`agent`, `sbom`, `write`, `audit`): the
/// signed-in person's, else the roster entry's last answer; a permission an older relay does not
/// name (`agent`, `sbom`) is allowed, as the relay's defaults (docs/api.md). Without team access: allowed.
pub fn allows(perm: &str) -> bool {
    let me = crate::oidc::me().or_else(|| ME.lock().unwrap().clone());
    me.and_then(|m| m.get(perm).and_then(Value::as_bool)).unwrap_or(true)
}

/// Whether the relay takes session notes (1.0): only when it says so, unlike [`allows`].
/// Blocking: asks once more when no answer so far says so, as the relay's update or the signed team document can
/// be newer than that answer. A failure changes nothing.
pub fn ask_notes() -> bool {
    ask_notes_with(fetch_me)
}

fn ask_notes_with(fetch: impl FnOnce() -> R<Value>) -> bool {
    let said = || [crate::oidc::me(), ME.lock().unwrap().clone()].iter().flatten().any(|m| m["notes"] == true);
    if !said() {
        if let Ok(m) = fetch() {
            *ME.lock().unwrap() = Some(m);
        }
    }
    said()
}

/// `{signed_in, agent, sbom, write, audit}` for a session window.
pub fn permissions() -> Value {
    serde_json::json!({ "signed_in": crate::oidc::signed_in(), "agent": allows("agent"), "sbom": allows("sbom"), "write": allows("write"), "audit": allows("audit") })
}

/// `GET /api/team/config` of one relay (public, not signed by this app): status and body.
pub(crate) fn config_get(relay: &str) -> R<(u16, Vec<u8>)> {
    let r = crate::policy::api_via(&[relay.to_owned()], |c, base| c.get(format!("{base}/api/team/config")))?;
    let code = r.status().as_u16();
    Ok((code, tether_trust::read_limited(r, 64 << 10)?))
}

/// `POST /api/team/session` on `relay`: the access token and this app's public key, signed by it with `kid`.
pub(crate) fn session_post(relay: &str, access_token: &str) -> R<(u16, Vec<u8>)> {
    let body = serde_json::json!({ "access_token": access_token, "key": tether_trust::key_to_b64(&key()?.verifying_key()) }).to_string();
    call_signed(true, Some(&[relay.to_owned()]), "POST", "/api/team/session", Some(body.as_bytes()), &[], 4096, "ETag").map(|(c, _, b)| (c, b))
}

/// `DELETE /api/team/session` on `relay` (with `kid`): ends this key's session there.
pub(crate) fn session_delete(relay: &str) -> R<(u16, Vec<u8>)> {
    call_signed(true, Some(&[relay.to_owned()]), "DELETE", "/api/team/session", None, &[], 4096, "ETag").map(|(c, _, b)| (c, b))
}

/// A self-reported audit event (`POST /api/team/audit-event`, docs/api.md), sent in the background
/// to the first reachable relay, only when this app is known to be a member (a non-member's
/// request would count as a failed signature at the relay). Failures are not shown.
pub fn audit_event(ev: Value) {
    if !crate::oidc::signed_in() && ME.lock().unwrap().is_none() {
        return;
    }
    std::thread::spawn(move || {
        let _ = call("POST", "/api/team/audit-event", Some(ev.to_string().as_bytes()), &[], 4096);
    });
}

/// [`audit_event`] to every reachable relay, in the background, also when this app is in no team: a
/// sign-in token used with another key must reach every relay's record, the one that took it included.
pub(crate) fn audit_event_everywhere(ev: Value) {
    let relays: Vec<String> = crate::policy::relay_bases().into_iter().map(|(h, _)| h).collect();
    std::thread::spawn(move || {
        for r in relays {
            let _ = call_via(Some(&[r]), "POST", "/api/team/audit-event", Some(ev.to_string().as_bytes()), &[], 4096);
        }
    });
}

/// `export` (`what`: `hosts`, `failing`, `sbom`; `rows`; a host's `uuid` for `sbom`).
pub fn audit_export(what: &str, rows: u64, uuid: Option<&str>) -> R<()> {
    if !["hosts", "failing", "sbom"].contains(&what) || rows > 10_000_000 || uuid.is_some_and(|u| !tether_trust::status::valid_uuid(u)) {
        return Err("invalid export event".into());
    }
    let mut ev = serde_json::json!({ "event": "export", "what": what, "rows": rows });
    if let Some(u) = uuid {
        ev["uuid"] = u.into();
    }
    audit_event(ev);
    Ok(())
}

/// `session-start` with the host's Tether ID.
pub fn audit_session_start(tether_id: &str) {
    if tether_trust::status::valid_tether_id(tether_id) {
        audit_event(serde_json::json!({ "event": "session-start", "tether_id": tether_id }));
    }
}

/// `agent-request` (`install` | `remove`) with the host's answer state as the outcome.
pub fn audit_agent_request(tether_id: &str, action: &str, outcome: &str) {
    let outcome: String = outcome.chars().filter(|c| c.is_ascii_lowercase() || *c == '-').take(32).collect();
    if tether_trust::status::valid_tether_id(tether_id) && ["install", "remove"].contains(&action) {
        let mut ev = serde_json::json!({ "event": "agent-request", "tether_id": tether_id, "action": action });
        if !outcome.is_empty() {
            ev["outcome"] = outcome.into();
        }
        audit_event(ev);
    }
}

pub fn devices() -> R<Value> {
    let (c, b) = call("GET", "/api/team/devices", None, &[], DEVICES_MAX)?;
    json_ok(c, &b)
}

/// `{relay, only, rev, doc}` (`only`: no other relay is configured) from the first relay in the configured order that can be reached (each relay
/// keeps its own document). `tags_put` writes to the relay named here.
pub fn tags_get() -> R<Value> {
    let mut last = "offline: no server compiled into this build".to_owned();
    let relays = crate::policy::tag_relays();
    let only = relays.len() == 1;
    for relay in relays {
        match call_via(Some(std::slice::from_ref(&relay)), "GET", "/api/team/tags", None, &[], TAGS_MAX) {
            Ok((c, _, b)) => {
                let v = json_ok(c, &b)?;
                return Ok(serde_json::json!({ "relay": relay, "only": only, "rev": v["rev"], "doc": v["doc"] }));
            }
            Err(e) if e.starts_with("offline:") => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// `{ok:true, rev}` when stored, `{ok:false, conflict:{rev, doc, …}}` when someone else saved
/// first (the webview merges and retries).
pub fn tags_put(relay: &str, rev: u64, doc: &str) -> R<Value> {
    if !crate::policy::tag_relays().iter().any(|r| r == relay) {
        return Err("unknown server".into());
    }
    if doc.len() > TAGS_PUT_MAX {
        return Err(status_error(413, ""));
    }
    if !matches!(serde_json::from_str::<Value>(doc), Ok(Value::Object(_))) {
        return Err("invalid tag document".into());
    }
    let (c, _, b) = call_via(Some(&[relay.to_owned()]), "PUT", "/api/team/tags", Some(doc.as_bytes()), &[("If-Match", rev.to_string())], TAGS_MAX)?;
    match c {
        409 => Ok(serde_json::json!({ "ok": false, "conflict": json_ok(200, &b)? })),
        _ => {
            let v = json_ok(c, &b)?;
            Ok(serde_json::json!({ "ok": true, "rev": v.get("rev").cloned().unwrap_or(Value::Null) }))
        }
    }
}

pub fn audit(device: &str, since: u64) -> R<Value> {
    crate::security::check_peer_id(device)?;
    let path = format!("/api/team/audit?device={device}&since={since}&limit=200");
    // Every relay: a host posts to another one while the first does not answer.
    let relays: Vec<String> = crate::policy::relay_bases().into_iter().map(|(h, _)| h).collect();
    let answers: Vec<_> = std::thread::scope(|s| {
        let hs: Vec<_> = relays.iter().map(|r| s.spawn(|| call_via(Some(std::slice::from_ref(r)), "GET", &path, None, &[], AUDIT_MAX).and_then(|(c, _, b)| json_ok(c, &b)))).collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("failed".into()))).collect()
    });
    merge_audit(relays.into_iter().zip(answers).collect())
}

/// `{rows, missing}`: the records of the relays that answered, newest first, each once (by its
/// nonce), and the relays whose records could not be read. Err only when none could.
fn merge_audit(answers: Vec<(String, R<Value>)>) -> R<Value> {
    let (mut out, mut seen, mut err, mut missing, mut answered) = (Vec::new(), std::collections::HashSet::new(), None, Vec::new(), false);
    for (relay, a) in answers {
        match a {
            Ok(v) => {
                answered = true;
                out.extend(v.as_array().into_iter().flatten().filter(|r| r["nonce"].as_str().map_or(true, |n| seen.insert(n.to_owned()))).cloned());
            }
            Err(e) => {
                hbb_common::log::warn!("session log of {relay} not read: {e}");
                missing.push(relay);
                err.get_or_insert(e);
            }
        }
    }
    if !answered {
        return Err(err.unwrap_or_else(|| "offline: no server compiled into this build".into()));
    }
    out.sort_by_key(|r| std::cmp::Reverse(r["ts"].as_u64()));
    Ok(serde_json::json!({ "rows": out, "missing": missing }))
}

/// Each relay's last health summary answer (`{built, hosts}`) and its ETag ("" = none sent).
/// `Arc`: a 304 and the copy kept here share one value.
static STATUS_CACHE: Mutex<BTreeMap<String, (String, Arc<Value>)>> = Mutex::new(BTreeMap::new());

/// Health is kept per relay (docs/api.md): every relay is asked.
/// `[{"relay","hosts":[…]} | {"relay","error"} | {"relay","hosts","error"}]`; the last form is a relay
/// that could not be reached, with its last answer. Err only when every relay failed.
pub fn status() -> R<Value> {
    let relays: Vec<String> = crate::policy::relay_bases().into_iter().map(|(h, _)| h).collect();
    status_with(&relays, &STATUS_CACHE, |relay, inm| call_via(Some(&[relay.to_owned()]), "GET", "/api/team/status", None, inm, STATUS_MAX))
}

/// [`status`] with the relays, the cache and the signed request given (tests: a stand-in answer).
fn status_with(relays: &[String], cache: &Mutex<BTreeMap<String, (String, Arc<Value>)>>, call: impl Fn(&str, &[(&str, String)]) -> R<(u16, Option<String>, Vec<u8>)>) -> R<Value> {
    let mut out = Vec::new();
    let mut first_err = None;
    let mut all_failed = true;
    for relay in relays.iter().cloned() {
        let cached = cache.lock().unwrap().get(&relay).cloned();
        let inm: Vec<(&str, String)> = cached.iter().filter(|(e, _)| !e.is_empty()).map(|(e, _)| ("If-None-Match", e.clone())).collect();
        let hosts = |v: &Value| v.get("hosts").cloned().unwrap_or_else(|| Value::Array(vec![]));
        let entry = match call(&relay, &inm) {
            Ok((304, _, _)) if cached.is_some() => Ok(cached.as_ref().unwrap().1.clone()),
            Ok((c, etag, raw)) => {
                let v = json_ok(c, &raw).map(Arc::new);
                let mut cache = cache.lock().unwrap();
                match &v {
                    Ok(v) => {
                        cache.insert(relay.clone(), (etag.unwrap_or_default(), v.clone()));
                    }
                    // The relay answered no (off, membership gone): its old data is not shown any more.
                    Err(_) if status_drops_cache(c, &raw) => {
                        cache.remove(&relay);
                    }
                    // A passing failure (5xx, 429, 408, a garbled answer): handled as not reached below.
                    Err(_) => {}
                }
                v
            }
            Err(e) => Err(e),
        };
        // Not reached, or a passing failure (cache kept above): its last answer stays in the list,
        // with the error beside it.
        if let (Err(e), Some((_, v))) = (&entry, &cached) {
            if cache.lock().unwrap().contains_key(&relay) {
                first_err.get_or_insert_with(|| e.clone());
                out.push(serde_json::json!({ "relay": relay, "hosts": hosts(v), "error": e }));
                all_failed = false;
                continue;
            }
        }
        out.push(match entry {
            Ok(v) => {
                all_failed = false;
                serde_json::json!({ "relay": relay, "hosts": hosts(&v) })
            }
            Err(e) => {
                first_err.get_or_insert_with(|| e.clone());
                serde_json::json!({ "relay": relay, "error": e })
            }
        });
    }
    match first_err {
        Some(e) if all_failed => Err(e),
        _ if out.is_empty() => Err("offline: no server compiled into this build".into()),
        _ => Ok(Value::Array(out)),
    }
}

/// The webview names the relay and the host: signed requests go only to this build's own relays.
fn own_relay_host(relay: &str, uuid: &str) -> R<()> {
    if !tether_trust::status::valid_uuid(uuid) {
        return Err("invalid host id".into());
    }
    if !crate::policy::relay_bases().iter().any(|(h, _)| h == relay) {
        return Err("unknown server".into());
    }
    Ok(())
}

/// One host's last report and history from `relay` (one of this build's relays).
pub fn status_host(relay: &str, uuid: &str) -> R<Value> {
    own_relay_host(relay, uuid)?;
    let (c, _, b) = call_via(Some(&[relay.to_owned()]), "GET", &format!("/api/team/status/{uuid}"), None, &[], REPORT_MAX)?;
    json_ok(c, &b)
}

/// The software list a device sent, as the relay holds it (the text, unchanged: the webview reads it
/// and exports it byte for byte). The relay stores any JSON object, so nothing here parses it.
pub fn status_sbom(relay: &str, uuid: &str) -> R<String> {
    own_relay_host(relay, uuid)?;
    let (c, _, b) = call_via(Some(&[relay.to_owned()]), "GET", &format!("/api/team/status/{uuid}/sbom"), None, &[], SBOM_MAX).map_err(over_limit)?;
    sbom_text(c, b)
}

/// `tether_trust::read_limited` has no typed error: its text for an answer over the limit is matched here, and a test
/// pins it against the real function.
fn over_limit(e: String) -> String {
    if e.starts_with("the answer is larger than") {
        "too-large: The software list is too large to show.".into()
    } else {
        e
    }
}

/// 404 is "no document" (none stored, or the feature is off on that relay), not "no team access".
fn sbom_text(code: u16, raw: Vec<u8>) -> R<String> {
    match code {
        200 => String::from_utf8(raw).map_err(|_| "bad answer from the server: the software list is not text".into()),
        404 => Err("none: No software list on the server.".into()),
        _ => Err(status_error(code, &String::from_utf8_lossy(&raw))),
    }
}

/// Which hosts of `relay` have a program whose name or publisher contains `q` (any case), with a
/// version starting with `v` (empty: any), in their last uploaded software list (spec 10.4). The
/// webview asks every relay itself and keeps answers 60 s; the relay audits each search.
pub fn status_software(relay: &str, q: &str, v: &str) -> R<Value> {
    // The relay's own rule (docs/api.md): q 2 to 64 characters, v at most 32, no control characters.
    let n = |s: &str| s.chars().count();
    if !(2..=64).contains(&n(q)) || n(v) > 32 || q.chars().chain(v.chars()).any(char::is_control) {
        return Err("invalid search".into());
    }
    if !crate::policy::relay_bases().iter().any(|(h, _)| h == relay) {
        return Err("unknown server".into());
    }
    let (c, retry, b) = call_for(Some(&[relay.to_owned()]), "GET", &software_path(q, v), None, &[], SOFTWARE_MAX, "Retry-After")?;
    software_answer(c, retry.as_deref(), &b)
}

fn software_path(q: &str, v: &str) -> String {
    let enc = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    if v.is_empty() { format!("/api/team/status/software?q={}", enc(q)) } else { format!("/api/team/status/software?q={}&v={}", enc(q), enc(v)) }
}

/// The relay's answer as the webview may use it: unknown fields dropped, at most 2000 hosts with a
/// valid uuid, names and versions plain text cut to the sidecar's bounds (128, 64). Refusals carry a
/// prefix the webview tells apart: `unsupported:` (an older relay), `forbidden:`, `busy:<s>:` (the
/// relay runs another search), `limit:<s>:` (this member's searches a minute), `reportoff:` and
/// `overloaded:` (503 busy) and `unavailable:<s>:` (its other 503s); any other 429 is the general error.
fn software_answer(code: u16, retry: Option<&str>, raw: &[u8]) -> R<Value> {
    #[derive(serde::Deserialize)]
    struct Hit {
        uuid: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        version: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Found {
        sbom: bool,
        #[serde(default)]
        built: Option<u64>,
        #[serde(default)]
        hosts: Vec<Hit>,
        #[serde(default)]
        more: u64,
        #[serde(default)]
        pending: u64,
        // A relay whose time budget ended before it read every list.
        #[serde(default)]
        partial: bool,
    }
    match code {
        200 => {}
        404 => return Err("unsupported: This server does not offer software search.".into()),
        403 => return Err("forbidden: Your team membership does not allow software search.".into()),
        429 | 503 => {
            let s = retry.and_then(|r| r.trim().parse::<u64>().ok()).map(|s| format!(":{}", s.min(3600))).unwrap_or_default();
            let body = String::from_utf8_lossy(raw);
            return Err(match (code, body.trim()) {
                (429, "busy") => format!("busy{s}: The server is busy with another search."),
                (429, "too many searches") => format!("limit{s}: Too many software searches."),
                // The relay's worker limit (main.rs): not "preparing its status data".
                (503, "busy") => "overloaded: The server is overloaded; try again shortly.".into(),
                (503, b) if b.starts_with("status reporting is off") => "reportoff: Health reporting is switched off on this server.".into(),
                (503, b) => format!("unavailable{s}: The server is not ready: {}", b.chars().take(200).collect::<String>()),
                // The relay's general 429s (too many requests, too many failed requests): their own sentence.
                _ => status_error(code, &body),
            });
        }
        _ => return Err(status_error(code, &String::from_utf8_lossy(raw))),
    }
    let f: Found = serde_json::from_slice(raw).map_err(|e| format!("bad answer from the server: {e}"))?;
    if !f.sbom {
        return Ok(serde_json::json!({ "sbom": false, "hosts": [] }));
    }
    let text = |s: Option<String>, max: usize| s.unwrap_or_default().chars().filter(|c| !c.is_control()).take(max).collect::<String>();
    let hosts: Vec<Value> = f.hosts.into_iter().filter(|h| tether_trust::status::valid_uuid(&h.uuid)).take(2000).map(|h| serde_json::json!({ "uuid": h.uuid, "name": text(h.name, 128), "version": text(h.version, 64) })).collect();
    Ok(serde_json::json!({ "sbom": true, "built": f.built, "hosts": hosts, "more": f.more, "pending": f.pending, "partial": f.partial }))
}

/// Changes one health device on every relay of this build: pins (and so links) are kept per relay,
/// and the host list shows the newest summary of any of them. A relay that does not know the device
/// (404) is skipped. Err names each relay that refused or could not be reached.
fn status_change(method: &str, uuid: &str, suffix: &str, body: Option<&[u8]>) -> R<()> {
    if !tether_trust::status::valid_uuid(uuid) {
        return Err("invalid host id".into());
    }
    let (mut done, mut errs) = (false, Vec::new());
    for (relay, _) in crate::policy::relay_bases() {
        match call_via(Some(std::slice::from_ref(&relay)), method, &format!("/api/team/status/{uuid}{suffix}"), body, &[], 4096) {
            Ok((c, _, _)) if (200..300).contains(&c) => done = true,
            Ok((404, _, _)) => {}
            Ok((c, _, b)) => errs.push(format!("{relay}: {}", status_error(c, &String::from_utf8_lossy(&b)))),
            Err(e) => errs.push(format!("{relay}: {e}")),
        }
    }
    match (done, errs.is_empty()) {
        (_, false) => Err(errs.join(" · ")),
        (false, true) => Err("No server knows this agent any more.".into()),
        (true, true) => Ok(()),
    }
}

/// Confirms an agent's claim to `tether_id` (a member with write; the relay checks the claim).
pub fn status_link(uuid: &str, tether_id: &str) -> R<()> {
    if !tether_trust::status::valid_uuid(uuid) {
        return Err("invalid host id".into());
    }
    if !tether_trust::status::valid_tether_id(tether_id) || tether_id.starts_with("m:") {
        return Err("invalid Tether ID".into());
    }
    let body = serde_json::json!({ "tether_id": tether_id }).to_string();
    status_change("POST", uuid, "/link", Some(body.as_bytes()))
}

/// Removes an agent's link or claim.
pub fn status_unlink(uuid: &str) -> R<()> {
    status_change("DELETE", uuid, "/link", None)
}

/// After an Unlink: lets the agent claim a Tether ID again (still only a claim).
pub fn status_allow_claim(uuid: &str) -> R<()> {
    status_change("POST", uuid, "/allow-claim", None)
}

/// Removes an agent from health monitoring: pin, link or claim, and its stored reports.
pub fn status_remove(uuid: &str) -> R<()> {
    status_change("DELETE", uuid, "", None)
}

/// The cached summary entries linked to a Tether ID, one per device (its newest over all relays,
/// with `relay`); no request. Two or more: a link conflict, for which no device's health is shown.
pub fn status_find(tether_id: &str) -> Vec<Value> {
    find_in(&STATUS_CACHE.lock().unwrap(), tether_id)
}

fn find_in(cache: &BTreeMap<String, (String, Arc<Value>)>, tether_id: &str) -> Vec<Value> {
    let seen = |x: &Value| x.get("last_seen").and_then(Value::as_u64).unwrap_or(0);
    let mut by: BTreeMap<String, Value> = BTreeMap::new();
    for (relay, (_, v)) in cache {
        for h in v.get("hosts").and_then(Value::as_array).into_iter().flatten() {
            if h.get("tether_id").and_then(Value::as_str) != Some(tether_id) {
                continue;
            }
            let uuid = h.get("uuid").and_then(Value::as_str).unwrap_or_default().to_owned();
            // On a tie the first relay in name order, as the host list (health.ts mergeStatus).
            if by.get(&uuid).is_none_or(|b| seen(h) > seen(b)) {
                let mut h = h.clone();
                h["relay"] = Value::from(relay.as_str());
                by.insert(uuid, h);
            }
        }
    }
    by.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_created_once_and_reloaded() {
        let p = std::env::temp_dir().join(format!("tether-team-key-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let a = key_at(&p).unwrap();
        let b = key_at(&p).unwrap();
        assert_eq!(a.to_bytes(), b.to_bytes());
        std::fs::write(&p, "nonsense").unwrap();
        assert!(key_at(&p).is_err(), "a damaged key is reported, never silently replaced");
        // Unreadable as text (any read error but "not found"): reported, and the file stays.
        std::fs::write(&p, [0xff, 0xfe, 0x00]).unwrap();
        assert!(key_at(&p).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), [0xff, 0xfe, 0x00]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::remove_file(&p);
            key_at(&p).unwrap();
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_file(&p);
        // A key stored meanwhile (another process) is used, not replaced; no temp file stays.
        let (k1, k2) = (tether_trust::generate_key(), tether_trust::generate_key());
        assert_eq!(store_new(&p, k1.clone()).unwrap().to_bytes(), k1.to_bytes());
        assert_eq!(store_new(&p, k2).unwrap().to_bytes(), k1.to_bytes());
        assert_eq!(key_at(&p).unwrap().to_bytes(), k1.to_bytes());
        let temps = || std::fs::read_dir(p.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&*p.file_name().unwrap().to_string_lossy()) && e.file_name().to_string_lossy().ends_with(".tmp")).count();
        assert_eq!(temps(), 0);
        // Created by several threads at once (sign-in posts to every relay in parallel): one key for all.
        let _ = std::fs::remove_file(&p);
        let keys: Vec<_> = std::thread::scope(|s| (0..8).map(|_| s.spawn(|| key_at(&p).unwrap().to_bytes())).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect());
        assert!(keys.iter().all(|k| *k == keys[0]) && key_at(&p).unwrap().to_bytes() == keys[0]);
        assert_eq!(temps(), 0);
        // A damaged file in the way is reported and left alone.
        std::fs::write(&p, "nonsense").unwrap();
        assert!(store_new(&p, tether_trust::generate_key()).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "nonsense");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn hex_round_trip() {
        let b = [7u8; 32];
        assert_eq!(unhex(&hex(&b)), Some(b));
        assert_eq!(unhex("zz"), None);
    }

    #[test]
    fn errors_are_classified() {
        assert!(status_error(401, "").starts_with("not-member:"));
        assert!(status_error(401, "signature does not match").starts_with("not-member:"));
        assert!(status_error(401, "unsupported signature version").contains("must be updated"));
        for body in ["this relay does not know its own host name (RELAY_HOST), so it cannot accept v2 signatures", "request signed for another relay"] {
            assert!(status_error(401, body).contains("not set up"), "{body}");
        }
        assert!(status_error(404, "").starts_with("unsupported:"));
        assert!(status_error(500, &"x".repeat(1000)).len() < 260);
    }

    #[test]
    fn link_inputs_are_checked_before_any_request() {
        for uuid in ["bad uuid!", "short", "../../api/admin/status"] {
            assert_eq!(status_link(uuid, "123456789").unwrap_err(), "invalid host id");
            assert_eq!(status_unlink(uuid).unwrap_err(), "invalid host id");
            assert_eq!(status_remove(uuid).unwrap_err(), "invalid host id");
            assert_eq!(status_allow_claim(uuid).unwrap_err(), "invalid host id");
        }
        for id in ["", "a b", "m:dev-0001", &"1".repeat(33)] {
            assert_eq!(status_link("dev-0001", id).unwrap_err(), "invalid Tether ID", "{id:?}");
        }
    }

    #[test]
    fn the_session_log_merges_the_relays() {
        let r = |ts: u64, nonce: &str| serde_json::json!({"ts": ts, "nonce": nonce});
        let a = Ok(Value::Array(vec![r(9, "c"), r(5, "a")]));
        let b = Ok(Value::Array(vec![r(7, "b"), r(6, "a")]));
        let m = merge_audit(vec![("r1".into(), a), ("r2".into(), Err("offline: x".into())), ("r3".into(), b)]).unwrap();
        assert_eq!(m, serde_json::json!({"rows": [r(9, "c"), r(7, "b"), r(5, "a")], "missing": ["r2"]}));
        assert_eq!(merge_audit(vec![("r1".into(), Err("offline: x".into())), ("r2".into(), Err("y".into()))]).unwrap_err(), "offline: x");
    }

    fn cache_of(entries: &[(&str, Value)]) -> BTreeMap<String, (String, Arc<Value>)> {
        entries.iter().map(|(r, v)| (r.to_string(), (String::new(), Arc::new(v.clone())))).collect()
    }

    #[test]
    fn a_session_finds_every_device_linked_to_its_peer() {
        let h = |uuid: &str, id: &str, seen: u64| serde_json::json!({"uuid": uuid, "tether_id": id, "last_seen": seen});
        // One device on two relays: its newest entry, with the relay it came from.
        let c = cache_of(&[("a", serde_json::json!({"hosts": [h("u1", "111", 5), h("u9", "999", 1)]})), ("b", serde_json::json!({"hosts": [h("u1", "111", 7)]}))]);
        let found = find_in(&c, "111");
        assert_eq!((found.len(), &found[0]["relay"], &found[0]["last_seen"]), (1, &Value::from("b"), &Value::from(7)));
        // Two devices linked to one ID on different relays: both (a conflict, no health shown).
        let c = cache_of(&[("a", serde_json::json!({"hosts": [h("u1", "111", 5)]})), ("b", serde_json::json!({"hosts": [h("u2", "111", 9)]}))]);
        assert_eq!(find_in(&c, "111").iter().map(|x| x["uuid"].as_str().unwrap()).collect::<Vec<_>>(), ["u1", "u2"]);
        assert!(find_in(&c, "222").is_empty());
    }

    #[test]
    fn the_summary_cache_reuses_its_etag_and_is_dropped_only_on_a_real_no() {
        let relays = vec!["a".to_owned()];
        let cache = Mutex::new(BTreeMap::new());
        let body = br#"{"built":1,"hosts":[{"uuid":"u1","tether_id":"111"}]}"#.to_vec();
        let sent = Mutex::new(Vec::new());
        let ask = |answer: Result<(u16, Option<String>, Vec<u8>), String>| {
            status_with(&relays, &cache, |relay, h| {
                assert_eq!(relay, "a");
                sent.lock().unwrap().push(h.iter().find(|(n, _)| *n == "If-None-Match").map(|(_, v)| v.clone()));
                answer.clone()
            })
        };
        let hosts = |v: &Value| v[0]["hosts"][0]["uuid"].clone();
        let r = ask(Ok((200, Some("\"e1\"".into()), body.clone()))).unwrap();
        assert_eq!((hosts(&r), r[0].get("error")), (Value::from("u1"), None));
        // Unchanged: a 304 to the tag sent, the cached hosts.
        let r = ask(Ok((304, Some("\"e1\"".into()), vec![]))).unwrap();
        assert_eq!((hosts(&r), sent.lock().unwrap().last().cloned().flatten()), (Value::from("u1"), Some("\"e1\"".to_owned())));
        // Passing failures keep the cache: the hosts stay, with the error beside them.
        for a in [Ok((500, None, b"oops".to_vec())), Ok((503, None, b"busy".to_vec())), Ok((429, None, vec![])), Ok((408, None, vec![])), Err("offline: timed out".to_owned())] {
            let r = ask(a.clone()).unwrap();
            assert_eq!(hosts(&r), Value::from("u1"), "{a:?}");
            assert!(r[0]["error"].is_string(), "{a:?}");
        }
        assert_eq!(sent.lock().unwrap().last().cloned().flatten(), Some("\"e1\"".to_owned()), "the tag is still sent");
        // A real no (membership gone, no health support, reporting off): the cache goes.
        for a in [(401, b"unknown member".to_vec()), (403, vec![]), (404, vec![]), (503, b"status reporting is off".to_vec())] {
            ask(Ok((200, Some("\"e2\"".into()), body.clone()))).unwrap();
            assert!(ask(Ok((a.0, None, a.1.clone()))).is_err(), "{a:?}");
            assert!(cache.lock().unwrap().is_empty(), "{a:?}");
            assert!(ask(Ok((500, None, vec![]))).is_err(), "nothing cached to show: {a:?}");
            assert_eq!(sent.lock().unwrap().last().cloned().flatten(), None, "no tag after a drop: {a:?}");
        }
    }

    /// One answer per connection from a stand-in relay; the request heads it received.
    fn stand_in(answers: Vec<Vec<u8>>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for a in answers {
                let (mut s, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                    head.push(b[0]);
                }
                let _ = tx.send(String::from_utf8_lossy(&head).to_lowercase());
                let _ = s.write_all(&a);
            }
        });
        (format!("http://{addr}/api/team/status"), rx)
    }

    fn gz(b: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    fn reply(extra: &str, body: &[u8]) -> Vec<u8> {
        let mut r = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"0123456789abcdef\"\r\nVary: Accept-Encoding\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        r.extend_from_slice(body);
        r
    }

    /// The summary is asked for gzip (with the tag) and decoded, the decoded size bounded; a relay
    /// that ignores the header (an old one) is read as before.
    #[test]
    fn the_summary_is_asked_for_gzip_and_decoded_within_the_limit() {
        let plain = br#"{"built":1,"hosts":[{"uuid":"u1","tether_id":"111","last_seen":5,"stale":false}]}"#.repeat(1000);
        let bomb = gz(&vec![b' '; STATUS_MAX + 1]);
        assert!(bomb.len() < 64 << 10, "{}", bomb.len());
        let (url, heads) = stand_in(vec![reply("Content-Encoding: gzip\r\n", &gz(&plain)), reply("", &plain), reply("Content-Encoding: gzip\r\n", &bomb)]);
        // The relay API clients' settings that matter here (policy::api_via): reqwest's defaults.
        let c = reqwest::blocking::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let get = || answer(c.get(&url).header("If-None-Match", "W/\"0123456789abcdef\"").send().unwrap(), STATUS_MAX, "ETag");
        let (code, etag, raw) = get().unwrap();
        assert_eq!((code, etag.as_deref(), raw == plain), (200, Some("W/\"0123456789abcdef\""), true));
        let head = heads.recv().unwrap();
        assert!(head.lines().any(|l| l.starts_with("accept-encoding:") && l.contains("gzip")), "{head}");
        assert!(head.contains("if-none-match: w/\"0123456789abcdef\""), "{head}");
        // A relay that answers plain.
        assert_eq!(get().unwrap().2, plain);
        // A gzip answer that decodes to more than the limit is refused while it is read.
        assert!(get().unwrap_err().contains("larger than"));
    }

    #[test]
    fn sbom_answers() {
        // The text comes through unchanged, whatever it holds.
        let doc = "{\"components\": [ ]}
";
        assert_eq!(sbom_text(200, doc.as_bytes().to_vec()).unwrap(), doc);
        assert!(sbom_text(404, b"not found".to_vec()).unwrap_err().starts_with("none:"));
        assert!(sbom_text(200, vec![0xff, 0xfe]).unwrap_err().starts_with("bad answer"));
        assert!(sbom_text(403, vec![]).unwrap_err().contains("membership"));
        assert!(sbom_text(429, vec![]).unwrap_err().contains("Too many"));
        // An answer over the limit (the real reader, so a change of its text fails here) is "too large"; other errors pass.
        let e = tether_trust::read_limited(std::io::Cursor::new(vec![b'x'; SBOM_MAX + 1]), SBOM_MAX).unwrap_err();
        assert!(over_limit(e).starts_with("too-large:"));
        assert!(tether_trust::read_limited(std::io::Cursor::new(vec![b'x'; SBOM_MAX]), SBOM_MAX).is_ok());
        assert_eq!(over_limit("offline: connection refused".into()), "offline: connection refused");
        // Host and relay are checked before anything is sent.
        assert_eq!(status_sbom("relay.example", "../x").unwrap_err(), "invalid host id");
        assert_eq!(status_sbom("relay.example", "0123456789abcdef0123456789abcdef").unwrap_err(), "unknown server");
    }

    #[test]
    fn software_search_inputs_are_checked_before_any_request() {
        for (q, v) in [("x", ""), (&*"x".repeat(65), ""), ("ab\u{7}", ""), ("ab", &*"1".repeat(33)), ("ab", "1\n")] {
            assert_eq!(status_software("relay.example", q, v).unwrap_err(), "invalid search", "{q:?} {v:?}");
        }
        assert_eq!(status_software("relay.example", "chrome", "").unwrap_err(), "unknown server");
        // Characters, not bytes: 64 two-byte letters are allowed.
        assert_eq!(status_software("relay.example", &"ü".repeat(64), "").unwrap_err(), "unknown server");
        assert_eq!(software_path("google chrome", ""), "/api/team/status/software?q=google%20chrome");
        assert_eq!(software_path("a&v=1#", "120"), "/api/team/status/software?q=a%26v%3D1%23&v=120");
    }

    #[test]
    fn software_search_answers() {
        let ok = |raw: &str| software_answer(200, None, raw.as_bytes()).unwrap();
        let v = ok(r#"{"sbom":true,"built":7,"hosts":[{"uuid":"dev-0001","name":"Garnet\u0007 Browser","version":"126.0.2","extra":1},{"uuid":"../x","name":"n","version":"1"},{"uuid":"dev-0002"}],"more":3,"pending":4,"new_field":{"a":1}}"#);
        assert_eq!(v, serde_json::json!({"sbom": true, "built": 7, "hosts": [{"uuid": "dev-0001", "name": "Garnet Browser", "version": "126.0.2"}, {"uuid": "dev-0002", "name": "", "version": ""}], "more": 3, "pending": 4, "partial": false}));
        // Cut to the sidecar's bounds; at most 2000 hosts.
        let long = format!(r#"{{"sbom":true,"hosts":[{{"uuid":"dev-0001","name":"{}","version":"{}"}}]}}"#, "n".repeat(500), "1".repeat(500));
        let v = ok(&long);
        assert_eq!((v["hosts"][0]["name"].as_str().unwrap().len(), v["hosts"][0]["version"].as_str().unwrap().len()), (128, 64));
        let many = format!(r#"{{"sbom":true,"hosts":[{}],"partial":true}}"#, vec![r#"{"uuid":"dev-0001"}"#; 2500].join(","));
        let v = ok(&many);
        assert_eq!((v["hosts"].as_array().unwrap().len(), &v["partial"]), (2000, &Value::from(true)));
        // Switched off on that relay.
        assert_eq!(ok(r#"{"sbom":false,"hosts":[]}"#), serde_json::json!({"sbom": false, "hosts": []}));
        // Every refusal in a form the webview tells apart.
        assert!(software_answer(404, None, b"not found").unwrap_err().starts_with("unsupported: "));
        assert!(software_answer(403, None, b"").unwrap_err().starts_with("forbidden: "));
        // The relay's two 429s (server/api status.rs): busy with another search, or this member's limit.
        assert!(software_answer(429, Some("5"), b"busy").unwrap_err().starts_with("busy:5: "));
        assert!(software_answer(429, Some("junk"), b"busy").unwrap_err().starts_with("busy: "));
        assert!(software_answer(429, Some("42"), b"too many searches").unwrap_err().starts_with("limit:42: "));
        assert!(software_answer(429, Some("999999"), b"too many searches").unwrap_err().starts_with("limit:3600: "));
        assert!(software_answer(429, None, b"too many searches").unwrap_err().starts_with("limit: "));
        // The relay's general 429s are not the search limit.
        for b in [&b"too many requests"[..], b"too many failed requests"] {
            assert_eq!(software_answer(429, None, b).unwrap_err(), "Too many requests; try again in a minute.");
        }
        // The relay's 503s get their own state, not the health list's "off:".
        assert!(software_answer(503, Some("3600"), b"status reporting is off").unwrap_err().starts_with("reportoff: "));
        assert!(software_answer(503, Some("5"), b"status summary not ready").unwrap_err().starts_with("unavailable:5: "));
        assert!(software_answer(503, None, b"busy").unwrap_err().starts_with("overloaded: "));
        assert!(software_answer(503, Some("5"), b"busy").unwrap_err().starts_with("overloaded: "));
        assert!(software_answer(500, None, b"oops").unwrap_err().contains("500"));
        assert!(software_answer(200, None, b"{not json").unwrap_err().starts_with("bad answer"));
        assert!(software_answer(200, None, br#"{"sbom":true,"hosts":"x"}"#).unwrap_err().starts_with("bad answer"));
    }

    #[test]
    fn software_answers_fit_the_relays_worst_case() {
        // 2000 x (35 + uuid 64 + name 128 escaped to 256 + version 64 escaped to 128): 966 KB, twice over.
        const WORST: usize = 2000 * (35 + 64 + 256 + 128);
        assert!(SOFTWARE_MAX >= 2 * WORST, "{SOFTWARE_MAX} < 2 x {WORST}");
    }

    #[test]
    fn a_proof_fits_its_connection_and_brings_a_small_list() {
        let k = tether_trust::generate_key();
        let p = prove_with(&k, vec![1; access::MAX_ATTACHED], &[5; 32]).unwrap();
        assert_eq!(access::verify_proof(&p.key, &p.sig, &[5; 32]), Some(k.verifying_key()));
        assert_eq!(access::verify_proof(&p.key, &p.sig, &[6; 32]), None);
        assert_eq!(p.access.len(), access::MAX_ATTACHED);
        let p = prove_with(&k, vec![1; access::MAX_ATTACHED + 1], &[5; 32]).unwrap();
        assert!(p.access.is_empty() && !p.sig.is_empty(), "the proof goes without it");
    }

    #[test]
    fn permissions_read_as_the_relay_defaults_them() {
        let _g = crate::oidc::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let set = |v: Option<Value>| *ME.lock().unwrap() = v;
        // No team access: nothing hidden (today's behaviour).
        set(None);
        assert!(allows("agent") && allows("sbom") && allows("write"));
        // A plain roster's answer names write and audit only: sbom and agent stay allowed.
        set(Some(serde_json::json!({"name": "Anna", "write": false, "audit": true})));
        assert!(allows("agent") && allows("sbom") && !allows("write") && allows("audit"));
        set(Some(serde_json::json!({"name": "Anna", "write": true, "audit": false, "sbom": false, "agent": false, "customers": ["47*"], "service": false})));
        assert!(!allows("agent") && !allows("sbom") && allows("write") && !allows("audit"));
        assert_eq!(permissions(), serde_json::json!({"signed_in": false, "agent": false, "sbom": false, "write": true, "audit": false}));
        set(None);
    }

    #[test]
    fn unknown_permissions_are_asked_for_before_they_are_read() {
        let _g = crate::oidc::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let set = |v: Option<Value>| *ME.lock().unwrap() = v;
        // Simple mode: nothing loaded the roster entry's answer yet; the relay says no agent.
        set(None);
        learn_me_with(|| Ok(serde_json::json!({"name": "Anna", "write": true, "audit": false, "agent": false})));
        assert!(!allows("agent"));
        // Known already: not asked again.
        learn_me_with(|| panic!("asked again"));
        // No team access: the answer fails, everything stays allowed and is asked again next time.
        set(None);
        learn_me_with(|| Err("401 unknown member".into()));
        assert!(allows("agent") && ME.lock().unwrap().is_none());

        // Session notes: only when the relay says so. An answer from before its update is not the last word.
        set(Some(serde_json::json!({"name": "Anna", "agent": false})));
        assert!(!ask_notes_with(|| Err("offline: x".into())) && !allows("agent"), "a failure forgets nothing");
        assert!(!ask_notes_with(|| Ok(serde_json::json!({"name": "Anna"}))));
        assert!(ask_notes_with(|| Ok(serde_json::json!({"name": "Anna", "notes": true}))));
        assert!(ask_notes_with(|| panic!("asked again")));
        set(None);
    }

    #[test]
    fn audit_events_are_checked_and_need_membership() {
        for (what, rows, uuid) in [("hosts", 10_000_001, None), ("list", 1, None), ("sbom", 1, Some("../x"))] {
            assert!(audit_export(what, rows, uuid).is_err(), "{what}");
        }
        assert!(audit_export("failing", 3, None).is_ok() && audit_export("sbom", 200, Some("dev-0001")).is_ok());
        assert_eq!(error_text(401, "session expired: sign in again"), "Your sign-in has ended. Sign in again.");
        assert!(status_error(401, "session expired: sign in again").starts_with("expired:"));
    }

    #[test]
    fn status_errors_are_classified() {
        assert!(status_error(503, "status reporting is off").starts_with("off:"));
        assert!(!status_error(503, "busy").starts_with("off:"));
        for (code, body) in [(401, "unknown member"), (403, "x"), (404, "not found"), (503, "status reporting is off")] {
            assert!(status_drops_cache(code, body.as_bytes()), "{code} {body}");
        }
        for (code, body) in [(500, "oops"), (502, ""), (503, "busy"), (429, "too many requests"), (408, ""), (200, "not json")] {
            assert!(!status_drops_cache(code, body.as_bytes()), "{code} {body}");
        }
    }
}
