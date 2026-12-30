#![cfg_attr(all(not(debug_assertions), feature = "desktop"), windows_subsystem = "windows")]
// The service build never calls what signs, publishes or saves to a path (service::COMMANDS): dead there.
#![cfg_attr(feature = "service", allow(dead_code))]

mod access;
mod activity;
mod api;
mod cdn;
mod diag;
mod grants;
mod keys;
mod live;
mod private;
mod proposals;
#[path = "../../../desktop/src-tauri/src/proxy.rs"]
mod proxy;
#[cfg(test)]
mod relay_tests;
mod release;
mod report;
#[cfg(any(test, feature = "service"))]
mod service;
mod shell;
mod signin;
// The desktop's staff sign-in (OpenID Connect), shared: it calls `crate::policy` and `crate::team`
// (signin.rs) and is built for Manage with cfg `tether_manage` (build.rs).
#[path = "../../../desktop/src-tauri/src/oidc.rs"]
#[allow(dead_code)]
mod oidc;
#[cfg(feature = "service")]
mod accounts;
#[cfg(feature = "service")]
mod front;
#[cfg(feature = "service")]
mod worker;
// The relay's team audit log, shared: the service keeps its own in the same format. It calls
// `crate::now`, `crate::mkdirs`, `crate::audit` and `crate::status`.
#[cfg(feature = "service")]
#[path = "../../../../server/api/src/teamaudit.rs"]
mod teamaudit;
#[cfg(feature = "service")]
use {api::now, shell::relay::{audit, mkdirs, status}};

use keys::Keys;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::Mutex;
use tether_trust::custom::{self, CustomProfile};
use tether_trust::hostkey::HostKeyReset;
use shell::{async_runtime, AppHandle, Emitter, State};
use signin::{policy, team};
use tether_trust::policy::{Bundle, Effective, Layer};
use tether_trust::serverkeys::{KeyList, ServerKey};
use tether_trust::team::{Roster, TeamDoc, TeamMember};
use tether_trust::{envelope, SigningKey, VerifyingKey};

/// The admin keys the apps are built with (comma-separated, as for Tether and TetherQS). After an
/// admin key rotation the relays still serve release indexes signed with the old key; Manage builds
/// on them only when it was built with that key listed here (docs/management.md).
#[cfg(feature = "desktop")]
const TRUSTED_ADMIN_KEYS: Option<&str> = option_env!("TETHER_ADMIN_PUB_KEY");
/// The service trusts only the key of its configuration (`policy::admin_keys`).
#[cfg(feature = "service")]
const TRUSTED_ADMIN_KEYS: Option<&str> = None;

#[cfg(test)]
thread_local! {
    /// Tests: what [`TRUSTED_ADMIN_KEYS`] is (this thread only).
    static TEST_ADMIN_KEYS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn built_in_keys() -> String {
    #[cfg(test)]
    return TEST_ADMIN_KEYS.with(|k| k.borrow().clone());
    #[cfg(not(test))]
    TRUSTED_ADMIN_KEYS.unwrap_or("").to_owned()
}

struct App {
    dir: PathBuf,
    keys: Mutex<Option<Keys>>,
    diag: Mutex<Option<Vec<u8>>>,
}

type R<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl App {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
    /// Write via temp file + rename so a crash never leaves a half-written key or policy file.
    fn write(&self, name: &str, data: &[u8]) -> R<()> {
        use std::io::Write;
        let p = self.path(name);
        fs::create_dir_all(p.parent().unwrap()).map_err(err)?;
        let tmp = tmp_path(&p);
        // Synced before the rename: after a power loss the name must not point at an empty file.
        let r = fs::File::create(&tmp).and_then(|mut f| f.write_all(data).and_then(|_| f.sync_all())).and_then(|_| fs::rename(&tmp, &p));
        if r.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        r.map_err(err)
    }
    fn settings(&self) -> Value {
        let mut s = read_settings(&self.dir).unwrap_or(json!({}));
        s["server"] = json!(self.servers().join(","));
        s
    }
    /// Every relay node, in order (setting "server" may be a comma-separated list; see
    /// docs/relay-ha.md). The first one is used for reads. Empty: none was added yet.
    fn servers(&self) -> Vec<String> {
        servers_in(&self.dir)
    }
    /// [`App::servers`] for what needs a relay.
    fn relays(&self) -> R<Vec<String>> {
        read_settings(&self.dir)?;
        Some(self.servers()).filter(|v| !v.is_empty()).ok_or_else(|| NO_RELAY.to_owned())
    }
    /// A new vault: its relays are the ones the administrator adds, not those of whoever built
    /// this app ([`build_relays`]).
    fn start_without_relays(&self) -> R<()> {
        let mut s = read_settings(&self.dir)?;
        if s.get("server").is_none() {
            s["server"] = json!("");
            self.write("settings.json", &serde_json::to_vec_pretty(&s).unwrap())?;
        }
        Ok(())
    }
    /// The vault's admin key: everything that signs a document or an admin request as the admin.
    /// While a person is signed in, only with the KeyHolder role (design 12.4); without sign-in
    /// (vault only, the break-glass path) as before. The roles are asked from the relays now
    /// (signin::signing_roles), not taken from the last renewal.
    fn admin_key(&self) -> R<SigningKey> {
        let k = self.keys.lock().unwrap().as_ref().map(|k| k.admin.clone()).ok_or_else(|| "Unlock the keys first.".to_owned())?;
        let roles = signin::signing_roles();
        may_sign(roles.is_some(), &roles.unwrap_or_default())?;
        Ok(k)
    }
    /// The key admin requests are signed with: the vault's admin key, else the sign-in session's
    /// (the relay then allows what the person's Tether Manage role allows).
    fn request_key(&self) -> R<SigningKey> {
        match self.admin_key() {
            Ok(k) => Ok(k),
            Err(_) if signin::person().is_some() => Ok(signin::SESSION_KEY.clone()),
            Err(e) => Err(e),
        }
    }
    fn own_key(&self) -> Option<VerifyingKey> {
        self.keys.lock().unwrap().as_ref().map(|k| k.admin.verifying_key())
    }
    /// The admin keys live documents are verified with: the vault's (first) and the compiled-in
    /// ones, so that after an admin key rotation what the previous key signed can still be read and
    /// signed again; without the vault the compiled-in ones and the key remembered on this PC.
    fn verify_keys(&self) -> Vec<VerifyingKey> {
        match self.own_key() {
            Some(k) => trusted_admin_keys(k, &built_in_keys()),
            None => policy::admin_keys(),
        }
    }
    /// Whether another admin key than the unlocked vault's signed `raw` (a signed document, or a
    /// team upload): the views mark it, and it is reviewed as new before the vault signs it.
    fn previous_key(&self, raw: &[u8]) -> bool {
        let v: Value = serde_json::from_slice(raw).unwrap_or_default();
        let key = v["key"].as_str().or(v["team"]["key"].as_str()).and_then(|k| tether_trust::key_from_b64(k).ok());
        matches!((key, self.own_key()), (Some(k), Some(own)) if k != own)
    }
    /// Reads give up after [`api::QUICK`] (a relay that never answers must not hold up a view),
    /// small writes after [`api::WRITE`]. Diagnostics zips: [`api::admin_download`]; release files:
    /// [`api::admin_upload`].
    async fn call_on(&self, server: &str, method: &str, path: &str, body: Vec<u8>, ct: &str) -> R<Vec<u8>> {
        if method.eq_ignore_ascii_case("GET") {
            return api::admin_quick(server, &self.request_key()?, path).await;
        }
        api::admin(server, &self.request_key()?, method, path, body, ct).await
    }
    /// Reads ask every node at once and take the first in list order that answered; writes go to
    /// every node at once (each keeps a full copy of policy, releases, download page and tickets),
    /// so any node can serve clients alone, and one silent node fails after [`api::WRITE`].
    async fn call(&self, method: &str, path: &str, body: Vec<u8>, ct: &str) -> R<Vec<u8>> {
        let servers = self.relays()?;
        if method.eq_ignore_ascii_case("GET") {
            let got = futures_util::future::join_all(servers.iter().map(|sv| self.call_on(sv, method, path, Vec::new(), ct))).await;
            let mut last = String::new();
            for (sv, r) in servers.iter().zip(got) {
                match r {
                    Ok(out) => return Ok(out),
                    Err(e) => last = if servers.len() > 1 { format!("{sv}: {e}") } else { e },
                }
            }
            return Err(last);
        }
        let mut body = body;
        // The same diagnostics ticket code on every node: chosen here, so all nodes get it at once.
        if path == "/api/admin/diag-ticket" {
            if let Ok(mut req) = serde_json::from_slice::<Value>(&body) {
                if req.get("ticket").is_none() {
                    req["ticket"] = json!(diag::new_ticket());
                    body = serde_json::to_vec(&req).unwrap();
                }
            }
        }
        let got = futures_util::future::join_all(servers.iter().map(|sv| self.call_on(sv, method, path, body.clone(), ct))).await;
        let (mut first, mut failed) = (None, Vec::new());
        for (sv, r) in servers.iter().zip(got) {
            match r {
                Ok(out) => {
                    first.get_or_insert(out);
                }
                Err(e) => failed.push(format!("{sv}: {e}")),
            }
        }
        match (first, failed.is_empty()) {
            (Some(out), true) => Ok(out),
            (Some(_), false) => Err(format!("{PARTLY}{}", failed.join("; "))),
            (None, _) => Err(failed.join("; ")),
        }
    }
    async fn call_json(&self, method: &str, path: &str, body: Option<Value>) -> R<Value> {
        let body = body.map(|b| serde_json::to_vec(&b).unwrap()).unwrap_or_default();
        let out = self.call(method, path, body, "application/json").await?;
        if out.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&out).map_err(|_| format!("The server sent an unexpected answer: {}", String::from_utf8_lossy(&out).chars().take(200).collect::<String>()))
    }
    /// The same write to every relay, with one result per relay (the publish sheets show them).
    /// All relays at once: one slow relay does not delay the others.
    async fn fan_out(&self, method: &str, path: &str, body: Vec<u8>, ct: &str) -> Vec<RelayResult> {
        self.fan_out_to(&self.servers(), method, path, body, ct).await
    }
    async fn fan_out_to(&self, servers: &[String], method: &str, path: &str, body: Vec<u8>, ct: &str) -> Vec<RelayResult> {
        let got = futures_util::future::join_all(servers.iter().map(|sv| self.call_on(sv, method, path, body.clone(), ct))).await;
        servers.iter().zip(got).map(|(sv, r)| RelayResult::of(sv, r.map(|_| Value::Null))).collect()
    }
    /// The relays a publish writes to: every relay but those the sheet left out ("Publish to the
    /// others anyway"), and a result for each one left out.
    fn chosen(&self, skip: &Option<Vec<String>>) -> R<(Vec<String>, Vec<RelayResult>)> {
        let skip = skip.as_deref().unwrap_or_default();
        let (left, to): (Vec<String>, Vec<String>) = self.relays()?.into_iter().partition(|s| skip.contains(s));
        if to.is_empty() {
            return Err("Every relay was left out; nothing was published.".into());
        }
        Ok((to, left.iter().map(|s| RelayResult::of(s, Err(SKIPPED.into()))).collect()))
    }
    /// CDN credentials and base URL, when the CDN is on and the keys are unlocked.
    fn cdn_config(&self) -> Option<(cdn::Creds, String)> {
        let s = self.settings();
        if !s["cdn"]["enabled"].as_bool().unwrap_or(false) {
            return None;
        }
        let k = self.keys.lock().unwrap();
        let c = k.as_ref()?.cdn.clone()?;
        let set = |k: &str| s["cdn"][k].as_str().filter(|v| !v.is_empty()).map(str::to_owned);
        Some((cdn::Creds { account_id: c.account_id, token: c.token, worker: set("worker")? }, set("base")?))
    }
    /// This PC's published copies in `dir` (`policy/published`, `team/published`) by serial.
    fn published(&self, dir: &str) -> BTreeMap<u64, PathBuf> {
        fs::read_dir(self.path(dir))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((e.path().file_stem()?.to_str()?.parse().ok()?, e.path())))
            .collect()
    }
    /// The newest team document this PC published with the current admin key: its serial and the
    /// document. Copies that name another admin key (another organisation's vault was used in this data
    /// folder, or the key was rotated) do not count; the second value is the highest serial of those
    /// above the copy returned.
    fn team_copy(&self) -> (Option<(u64, R<TeamDoc>)>, Option<u64>) {
        let keys = self.own_key().map_or_else(policy::admin_keys, |k| vec![k]);
        let mut other = None;
        let copy = self.published("team/published").into_iter().rev().find_map(|(serial, p)| {
            let raw = fs::read(&p).unwrap_or_default();
            let doc = match serde_json::from_slice::<tether_trust::team::Upload>(&raw) {
                Ok(up) if tether_trust::key_from_b64(&up.team.key).is_ok_and(|k| !keys.contains(&k)) => {
                    other.get_or_insert(serial);
                    return None;
                }
                Ok(_) => tether_trust::team::open_stored(&raw, &keys).ok().map(|(d, _)| d),
                // Earlier versions kept the document without its signature: which key is not known.
                Err(_) => serde_json::from_slice(&raw).ok(),
            };
            Some((serial, doc.ok_or_else(|| format!("{}: not readable; repair it or move it away", p.display()))))
        });
        (copy, other)
    }
    fn custom_local(&self, id: &str) -> Option<CustomLocal> {
        fs::read(self.path(&format!("custom/{id}.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }
}

const NO_RELAY: &str = "No relay is set. Add yours under Status and relays.";

/// The settings of `dir`, `{}` when there are none yet. One that cannot be read is an error:
/// saving over it would lose the relay list, the page texts and the CDN settings.
/// The service has a configuration instead and never reads the file.
fn read_settings(dir: &std::path::Path) -> R<Value> {
    if cfg!(feature = "service") {
        return Ok(json!({}));
    }
    let p = dir.join("settings.json");
    let bad = |e: String| format!("{} could not be read ({e}). Repair it or move it away; until then no relay is contacted and settings cannot be saved.", p.display());
    match fs::read(&p) {
        Ok(b) => serde_json::from_slice::<serde_json::Map<String, Value>>(&b).map(Value::Object).map_err(|e| bad(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(bad(e.to_string())),
    }
}

/// Every relay of [`relay_list`], in order.
fn servers_in(dir: &std::path::Path) -> Vec<String> {
    relay_list(dir).split(',').map(|s| s.trim().trim_end_matches('/').to_owned()).filter(|s| !s.is_empty()).collect()
}

/// The relays of the settings in `dir` (setting "server", comma-separated). A vault from before
/// 0.7.2 that never saved a list used a built-in one: it keeps the relays of this build.
#[cfg(feature = "desktop")]
fn relay_list(dir: &std::path::Path) -> String {
    let Ok(s) = read_settings(dir) else { return String::new() };
    match s["server"].as_str() {
        Some(l) => l.to_owned(),
        None if dir.join("keys.json").exists() => build_relays(option_env!("TETHER_SERVER").unwrap_or("")),
        None => String::new(),
    }
}

/// The service's relays: only those of its configuration, whatever lies in `dir`.
#[cfg(feature = "service")]
fn relay_list(_dir: &std::path::Path) -> String {
    #[cfg(test)]
    if let Some(l) = service::TEST_RELAYS.lock().unwrap().get(_dir) {
        return l.clone();
    }
    service::config().relays.clone()
}

/// Tests: gives `app` this relay list (comma-separated) where this build reads it.
#[cfg(test)]
fn set_relays(app: &App, list: &str) {
    #[cfg(feature = "desktop")]
    app.write("settings.json", json!({ "server": list }).to_string().as_bytes()).unwrap();
    #[cfg(feature = "service")]
    service::TEST_RELAYS.lock().unwrap().insert(app.dir.clone(), list.to_owned());
}

/// `TETHER_SERVER` (host names or `wss://` addresses, as the apps are built with) as relay addresses.
fn build_relays(list: &str) -> String {
    list.split(',').map(|s| tether_trust::policy::server_host(s.trim())).filter(|h| !h.is_empty()).map(|h| format!("https://{h}")).collect::<Vec<_>>().join(",")
}

/// Whether the vault may sign: always without a sign-in (break-glass), with one only for KeyHolder.
fn may_sign(signed_in: bool, roles: &[String]) -> R<()> {
    if signed_in && !roles.iter().any(|r| r == "key-holder") {
        return Err(NOT_KEY_HOLDER.into());
    }
    Ok(())
}

/// Signing while signed in without the KeyHolder role.
const NOT_KEY_HOLDER: &str = "Your Tether Manage role does not include KeyHolder, so this app does not sign with the keys while you are signed in. A key holder signs and publishes; to use the keys alone (break-glass), sign out first.";

/// Temp file next to `p`, unique per call (process id + counter): two writes of the same file at
/// once never share one.
fn tmp_path(p: &std::path::Path) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    p.with_extension(format!("{}-{}.tmp", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))
}

/// Outcome of one operation on one relay.
#[derive(Serialize, Debug)]
struct RelayResult {
    server: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    detail: Value,
}

impl RelayResult {
    fn of(server: &str, r: R<Value>) -> Self {
        match r {
            Ok(detail) => RelayResult { server: server.to_owned(), ok: true, error: None, detail },
            Err(e) => RelayResult { server: server.to_owned(), ok: false, error: Some(e), detail: Value::Null },
        }
    }
}

/// Before the relays that did not take a write others took (`App::call`).
pub(crate) const PARTLY: &str = "Saved on some relays, but not on: ";

/// The result of a relay the publish sheet left out because it did not answer.
const SKIPPED: &str = "skipped (not reachable)";

/// Error text when a write reached no relay at all; otherwise the per-relay results go to the UI.
fn none_ok(results: &[RelayResult]) -> Option<String> {
    if results.is_empty() {
        return Some(NO_RELAY.into());
    }
    (!results.iter().any(|r| r.ok)).then(|| results.iter().map(|r| format!("{}: {}", r.server, r.error.as_deref().unwrap_or("failed"))).collect::<Vec<_>>().join("; "))
}

// ---- keys and settings ----

#[cfg_attr(feature = "desktop", tauri::command)]
fn state(app: State<App>) -> Value {
    let k = app.keys.lock().unwrap();
    json!({
        // The service has no vault and names no folder, whatever lies there.
        "exists": cfg!(feature = "desktop") && app.path("keys.json").exists(),
        "unlocked": k.is_some(),
        "admin_pub": k.as_ref().map(|k| k.admin_pub()),
        "updater_pub": k.as_ref().map(|k| k.updater_pub()),
        "server_keys": k.as_ref().map(|k| k.server_pubs()),
        "settings": app.settings(),
        "settings_error": read_settings(&app.dir).err(),
        "servers": app.servers(),
        "data_dir": if cfg!(feature = "desktop") { json!(app.dir) } else { Value::Null },
        "signin": signin_json(),
        "source": release::SOURCE,
    })
}

/// The sign-in as the UI shows it: the desktop module's status (no token) and the Manage roles.
fn signin_json() -> Value {
    let mut v = oidc::status_json();
    v["signed_in"] = json!(signin::person().is_some());
    v["manage"] = json!(signin::roles());
    v["oid"] = signin::person().map_or(Value::Null, |p| p["oid"].clone());
    v
}

/// The relays' sign-in offer (asks them) and the live sign-in.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn signin_status(check: bool) -> R<Value> {
    async_runtime::spawn_blocking(move || {
        if check {
            let _ = oidc::check();
        }
        signin_json()
    })
    .await
    .map_err(err)
}

/// Sign-in in the system browser; returns when it is done, failed or cancelled.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn signin_start() -> R<Value> {
    async_runtime::spawn_blocking(|| oidc::sign_in().map(|_| signin_json())).await.map_err(err)?
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn signin_cancel() -> Value {
    oidc::cancel();
    signin_json()
}

#[cfg_attr(feature = "desktop", tauri::command)]
async fn signin_out() -> R<Value> {
    async_runtime::spawn_blocking(|| {
        oidc::sign_out();
        signin_json()
    })
    .await
    .map_err(err)
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn keys_create(app: State<App>, passphrase: String) -> R<()> {
    if app.path("keys.json").exists() {
        return Err("Keys already exist. Unlock them or import a backup.".into());
    }
    let k = Keys::generate()?;
    app.start_without_relays()?;
    app.write("keys.json", &k.seal(&passphrase)?)?;
    signin::remember_admin(k.admin.verifying_key());
    *app.keys.lock().unwrap() = Some(k);
    Ok(())
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn keys_unlock(app: State<App>, passphrase: String) -> R<()> {
    let data = fs::read(app.path("keys.json")).map_err(|_| "No keys yet.".to_owned())?;
    let k = Keys::open(&data, &passphrase)?;
    signin::remember_admin(k.admin.verifying_key());
    *app.keys.lock().unwrap() = Some(k);
    Ok(())
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn keys_lock(app: State<App>) {
    *app.keys.lock().unwrap() = None;
}

/// Seals the key file with another passphrase. Copies made before (backups) keep the old one.
#[cfg_attr(feature = "desktop", tauri::command)]
fn keys_passphrase(app: State<App>, old: String, new: String) -> R<()> {
    reseal(&app, &old, &new, |_| ())
}

/// Opens the key file with `old`, applies `change` and seals it with `new`, only when it is the
/// vault that is unlocked now.
fn reseal<T>(app: &App, old: &str, new: &str, change: impl FnOnce(&mut Keys) -> T) -> R<T> {
    let data = fs::read(app.path("keys.json")).map_err(|_| "No keys yet.".to_owned())?;
    let mut keys = Keys::open(&data, old)?;
    let mut guard = app.keys.lock().unwrap();
    let current = guard.as_ref().ok_or("Unlock the keys first.")?;
    if keys.admin.to_bytes() != current.admin.to_bytes() {
        return Err("The key file on disk is not the one that is unlocked. Unlock again.".into());
    }
    let out = change(&mut keys);
    app.write("keys.json", &keys.seal(new)?)?;
    *guard = Some(keys);
    Ok(out)
}

/// The backup is the sealed key file itself: still encrypted with the passphrase.
#[cfg_attr(feature = "desktop", tauri::command)]
fn keys_export(app: State<App>, path: String) -> R<()> {
    fs::copy(app.path("keys.json"), path).map(|_| ()).map_err(err)
}

/// What importing this backup would change against the keys on this PC, for the question before it.
#[cfg_attr(feature = "desktop", tauri::command)]
fn keys_import_check(app: State<App>, path: String, passphrase: String) -> R<Vec<String>> {
    let new = Keys::open(&fs::read(path).map_err(err)?, &passphrase)?;
    Ok(match app.keys.lock().unwrap().as_ref() {
        Some(old) => import_changes(old, &new),
        None if app.path("keys.json").exists() => vec!["The keys on this PC are locked, so the backup was not compared with them.".into()],
        None => Vec::new(),
    })
}

fn import_changes(old: &Keys, new: &Keys) -> Vec<String> {
    let mut out = Vec::new();
    if old.admin_pub() != new.admin_pub() {
        out.push("The backup has a different admin key: devices and relays that trust the current one reject what the new one signs.".into());
    }
    if old.updater_pub() != new.updater_pub() {
        out.push("The backup has a different update signing key: installed apps reject updates signed with it.".into());
    }
    let have = new.server_pubs();
    out.extend(old.server_pubs().into_iter().filter(|k| !have.contains(k)).map(|k| format!("The backup lacks the server key {k} that this PC has.")));
    if old.cdn.is_some() && new.cdn.is_none() {
        out.push("The backup lacks the CDN credentials that this PC has.".into());
    }
    out
}

/// Answers the file name the keys that were here before are kept under, if there were any.
#[cfg_attr(feature = "desktop", tauri::command)]
fn keys_import(app: State<App>, path: String, passphrase: String) -> R<Option<String>> {
    import_keys(&app, &fs::read(path).map_err(err)?, &passphrase)
}

fn import_keys(app: &App, data: &[u8], passphrase: &str) -> R<Option<String>> {
    let k = Keys::open(data, passphrase)?;
    let kept = match fs::read(app.path("keys.json")) {
        Ok(old) => {
            let name = (api::now()..).map(|t| format!("keys-before-import-{t}.tmkeys")).find(|n| !app.path(n).exists()).unwrap();
            app.write(&name, &old)?;
            Some(name)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            app.start_without_relays()?;
            None
        }
        Err(e) => return Err(format!("The keys on this PC could not be kept, so nothing was imported: {e}")),
    };
    app.write("keys.json", data)?;
    signin::remember_admin(k.admin.verifying_key());
    *app.keys.lock().unwrap() = Some(k);
    Ok(kept)
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn settings_set(app: State<App>, settings: Value) -> R<()> {
    let server = settings.get("server").and_then(Value::as_str).unwrap_or("");
    for sv in server.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        server_ok(sv)?;
    }
    read_settings(&app.dir)?;
    app.write("settings.json", &serde_json::to_vec_pretty(&settings).unwrap())
}

/// A relay address is `https://host[:port]` and nothing else: requests are signed for the host
/// read from this text, so it must be the host the request really goes to (a backslash, `@`,
/// query or fragment can make the two differ).
fn server_ok(sv: &str) -> R<()> {
    let bad = |why: &str| Err(format!("{sv} is not a relay address: {why}. Enter it like https://relay.example.org"));
    if !sv.starts_with("https://") {
        return bad("it must start with https://");
    }
    if sv.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '@' | '?' | '#')) {
        return bad("no spaces, \\, @, ? or #");
    }
    match reqwest::Url::parse(sv) {
        Ok(u) if u.host_str().is_some_and(|h| !h.is_empty()) && u.username().is_empty() && u.password().is_none() && matches!(u.path(), "" | "/") => Ok(()),
        _ => bad("only a host name and an optional port"),
    }
}

/// An admin path as written: the URL parser and the relay must not read another one out of it.
fn admin_path(path: &str) -> R<()> {
    if !path.starts_with("/api/admin/") || path.contains("..") || path.contains(['%', '#', '\\']) {
        return Err("only admin endpoints".into());
    }
    Ok(())
}

/// Generic signed admin call for the simple JSON endpoints (status, devices, releases, diag…).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn admin(app: State<'_, App>, method: String, path: String, body: Option<Value>) -> R<Value> {
    admin_path(&path)?;
    #[cfg(feature = "service")]
    if !service::ADMIN.contains(&(method.as_str(), path.as_str())) {
        return Err("only admin endpoints".into());
    }
    app.call_json(&method, &path, body).await
}

/// Health of every configured relay (`GET /api/admin/status` on each).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn relays_check(app: State<'_, App>) -> R<Vec<RelayResult>> {
    let key = app.request_key()?;
    let servers = app.servers();
    let got = futures_util::future::join_all(servers.iter().map(|sv| api::admin_quick(sv, &key, "/api/admin/status"))).await;
    Ok(servers.iter().zip(got).map(|(sv, r)| RelayResult::of(sv, r.map(|b| serde_json::from_slice(&b).unwrap_or(Value::Null)))).collect())
}

/// Devices from every relay, merged by uuid (clients heartbeat to whichever relay they use).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn devices_all(app: State<'_, App>) -> R<Value> {
    let (mut lists, mut failed) = (Vec::new(), Vec::new());
    let servers = app.relays()?;
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", "/api/admin/devices", Vec::new(), "application/json"))).await;
    for (sv, r) in servers.iter().zip(got) {
        match r {
            Ok(b) => lists.push(serde_json::from_slice::<Vec<Value>>(&b).map_err(|_| format!("{sv}: unexpected device list"))?),
            Err(e) => failed.push(format!("{sv}: {e}")),
        }
    }
    if lists.is_empty() {
        return Err(failed.join("; "));
    }
    Ok(json!({ "devices": live::merge_devices(lists), "failed": failed }))
}

/// What one relay says about changed host keys (`GET /api/admin/host-keys`), with the resets that
/// verify: the newest per Tether ID, and the signed document to send on.
struct HostKeys {
    mode: Value,
    admin_key: Value,
    changes: Value,
    resets: BTreeMap<String, (HostKeyReset, Vec<u8>)>,
}

fn host_keys_of(raw: &[u8], keys: &[VerifyingKey]) -> R<HostKeys> {
    let mut v: Value = serde_json::from_slice(raw).map_err(|_| "unexpected list of host keys".to_owned())?;
    let mut resets: BTreeMap<String, (HostKeyReset, Vec<u8>)> = BTreeMap::new();
    for doc in v["resets"].as_array().into_iter().flatten().map(|d| d.to_string().into_bytes()) {
        let Ok(r) = HostKeyReset::open(&doc, keys) else { continue };
        if resets.get(&r.id).is_none_or(|o| o.0.at < r.at) {
            resets.insert(r.id.clone(), (r, doc));
        }
    }
    Ok(HostKeys { mode: v["mode"].take(), admin_key: v["admin_key"].take(), changes: v["changes"].take(), resets })
}

const HOST_KEYS: &str = "/api/admin/host-keys";

async fn read_host_keys(app: &App) -> Vec<(String, R<HostKeys>)> {
    let (servers, keys) = (app.servers(), app.verify_keys());
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", HOST_KEYS, Vec::new(), ""))).await;
    servers.into_iter().zip(got).map(|(sv, r)| (sv, r.and_then(|b| host_keys_of(&b, &keys)))).collect()
}

/// Changed host keys on every relay (docs/encryption.md, section 8). `old`: a relay without the route.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn host_keys_all(app: State<'_, App>) -> R<Vec<Value>> {
    app.request_key()?;
    let rows = read_host_keys(&app).await.into_iter().map(|(sv, r)| match r {
        Ok(h) => json!({ "server": sv, "error": null, "old": false, "mode": h.mode, "admin_key": h.admin_key, "changes": h.changes, "resets": h.resets.values().map(|r| &r.0).collect::<Vec<_>>() }),
        Err(e) => json!({ "server": sv, "old": e.contains("HTTP 404"), "error": e, "mode": null, "admin_key": null, "changes": [], "resets": [] }),
    });
    Ok(rows.collect())
}

/// Allows one device (its whole code) to use a Tether ID: signed here, stored on every relay.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn host_key_reset(app: State<'_, App>, id: String, device: String) -> R<Vec<RelayResult>> {
    reset_host_key(&app, &id, &device).await
}

async fn reset_host_key(app: &App, id: &str, device: &str) -> R<Vec<RelayResult>> {
    let admin = app.admin_key()?;
    let known = read_host_keys(app).await.into_iter().filter_map(|(_, r)| r.ok()?.resets.get(id).map(|r| r.0.at)).max();
    // Above the newest one: a clock that is behind must not make this one count as the older.
    let reset = HostKeyReset::new(id, device, api::now().max(known.map_or(0, |at| at.saturating_add(1))))?;
    let doc = serde_json::to_vec(&envelope::sign(&serde_json::to_vec(&reset).unwrap(), &admin)).unwrap();
    Ok(app.fan_out("POST", HOST_KEYS, doc, "application/json").await)
}

/// Brings every relay up to the newest reset per ID (one that was away, or was set up again).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn host_keys_send(app: State<'_, App>) -> R<Vec<RelayResult>> {
    send_host_keys(&app).await
}

async fn send_host_keys(app: &App) -> R<Vec<RelayResult>> {
    app.admin_key()?;
    let relays = read_host_keys(app).await;
    let mut newest: BTreeMap<&String, &(HostKeyReset, Vec<u8>)> = BTreeMap::new();
    for (id, r) in relays.iter().filter_map(|(_, r)| r.as_ref().ok()).flat_map(|h| &h.resets) {
        if newest.get(id).is_none_or(|o| o.0.at < r.0.at) {
            newest.insert(id, r);
        }
    }
    let newest = &newest;
    Ok(futures_util::future::join_all(relays.iter().map(|(sv, got)| async move {
        let send = async {
            let has = got.as_ref().map_err(Clone::clone)?;
            for (id, r) in newest.iter().filter(|(id, r)| has.resets.get(**id).is_none_or(|h| h.0.at < r.0.at)) {
                app.call_on(sv, "POST", HOST_KEYS, r.1.clone(), "application/json").await.map_err(|e| format!("ID {id}: {e}"))?;
            }
            Ok(Value::Null)
        };
        RelayResult::of(sv, send.await)
    }))
    .await)
}

/// Session audit records of every relay (`GET /api/admin/audit`), each tagged with `relay`. Hosts
/// post to the first relay of their build, so the lists differ; the page merges and dedupes them.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn audit_all(app: State<'_, App>, since: u64, limit: u32) -> R<Value> {
    let (mut events, mut failed, mut truncated, mut answered) = (Vec::new(), Vec::new(), Vec::new(), 0);
    let servers = app.relays()?;
    let path = format!("/api/admin/audit?since={since}&limit={limit}");
    let key = app.request_key()?;
    // The relay cuts a large answer by size and says so in this header.
    let got = futures_util::future::join_all(servers.iter().map(|sv| api::admin_quick_flags(sv, &key, &path, ["X-Audit-Truncated"]))).await;
    for (sv, r) in servers.iter().zip(got) {
        match r {
            Ok((b, [cut])) => {
                answered += 1;
                if cut {
                    truncated.push(sv.clone());
                }
                for mut e in serde_json::from_slice::<Vec<Value>>(&b).map_err(|_| format!("{sv}: unexpected audit list"))? {
                    e["relay"] = json!(sv);
                    events.push(e);
                }
            }
            Err(e) => failed.push(format!("{sv}: {e}")),
        }
    }
    if answered == 0 {
        return Err(failed.join("; "));
    }
    Ok(json!({ "events": events, "failed": failed, "truncated": truncated }))
}

/// Writes a text export (Sessions CSV) to the path the save dialog returned.
#[cfg_attr(feature = "desktop", tauri::command)]
fn text_save(path: String, text: String) -> R<()> {
    fs::write(path, text).map_err(err)
}

// ---- server key rotation (docs/key-rotation.md) ----

/// A new server key pair, sealed into `keys.json` right away. Needs the passphrase again because
/// only the decrypted keys are kept in memory.
#[cfg_attr(feature = "desktop", tauri::command)]
fn serverkeys_generate(app: State<App>, passphrase: String) -> R<String> {
    reseal(&app, &passphrase, &passphrase, Keys::add_server_key)
}

/// The signed key list every relay serves (`GET /api/server-keys`), verified with `keys` (the
/// vault's first).
async fn live_server_keys(server: &str, keys: &[VerifyingKey]) -> Value {
    match api::public_quick(server, "/api/server-keys").await {
        Ok(None) => json!({ "server": server, "reachable": true, "note": "No server key list published" }),
        Ok(Some(raw)) => match KeyList::open(&raw, keys) {
            Ok(l) => json!({ "server": server, "reachable": true, "verified": true, "serial": l.serial, "issued_at": l.issued_at, "keys": l.keys,
                "previous_key": KeyList::open(&raw, &keys[..1]).is_err() }),
            Err(e) => json!({ "server": server, "reachable": true, "verified": false, "serial": unverified_header(&raw).map(|h| h.0),
                "note": if e.contains("untrusted") { "Signed by a different admin key".to_owned() } else { format!("Not a valid server key list: {e}") } }),
        },
        Err(e) => json!({ "server": server, "reachable": false, "note": e }),
    }
}

/// One above the highest known serial. Callers pass only serials of documents that verify with
/// this admin key and of this PC's own published copies: a relay can report or serve any number,
/// and a huge one would end publishing for good (devices never accept a lower serial).
fn next_serial(known: impl IntoIterator<Item = u64>, what: &str) -> R<u64> {
    known.into_iter().max().unwrap_or(0).checked_add(1).ok_or_else(|| format!("The {what} serial is exhausted (a document signed with this admin key has the highest possible serial)."))
}

fn verified_serial(live: &Value) -> Option<u64> {
    live["verified"].as_bool().filter(|v| *v).and(live["serial"].as_u64())
}

/// An expiry that has passed (or passes within the hour) makes devices present the
/// new key at once, to relays that do not accept it yet.
fn check_expiry(keys: &[ServerKey], now: u64) -> Result<(), String> {
    match keys.iter().find(|k| k.expires != 0 && k.expires < now + 3600) {
        Some(k) => Err(format!("The expiry of {}… must be at least an hour ahead.", k.key.get(..8).unwrap_or(&k.key))),
        None => Ok(()),
    }
}

/// Public key the relay's hbbs signs device identities with: hbbs `/pubkey` on its health port,
/// public through Caddy as `/rendezvous/pubkey`. Older hbbs or Caddyfile: an error.
async fn signing_key(server: &str) -> R<String> {
    const OLD: &str = "This relay does not report the key hbbs signs with (update hbbs and the Caddyfile)";
    let raw = api::public_quick(server, "/rendezvous/pubkey").await?.ok_or(OLD)?;
    parse_signing_key(&raw).ok_or_else(|| OLD.to_owned())
}

/// One canonical base64 Ed25519 key (an older Caddyfile answers "Tether relay" instead).
fn parse_signing_key(raw: &[u8]) -> Option<String> {
    let k = std::str::from_utf8(raw).ok()?.trim();
    tether_trust::key_from_b64(k).ok().filter(|p| tether_trust::key_to_b64(p) == k).map(|_| k.to_owned())
}

#[cfg_attr(feature = "desktop", tauri::command)]
async fn serverkeys_live(app: State<'_, App>) -> R<Value> {
    app.admin_key()?;
    let keys = app.verify_keys();
    // Every relay and both reads at once, each bounded by api::QUICK.
    let servers = app.relays()?;
    let got = futures_util::future::join_all(servers.iter().map(|sv| futures_util::future::join(live_server_keys(sv, &keys), signing_key(sv)))).await;
    let mut relays = Vec::new();
    for (mut r, signing) in got {
        match signing {
            Ok(k) => r["signing"] = json!(k),
            Err(e) => r["signing_note"] = json!(e),
        }
        relays.push(r);
    }
    let rotation: Value = fs::read(app.path("server-keys/rotation.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}));
    Ok(json!({ "relays": relays, "rotation": rotation }))
}

/// Progress of a rotation (current and new public key, relays switched), kept on this PC.
#[cfg_attr(feature = "desktop", tauri::command)]
fn serverkeys_rotation_set(app: State<App>, rotation: Value) -> R<()> {
    app.write("server-keys/rotation.json", &serde_json::to_vec_pretty(&rotation).unwrap())
}

/// The list must hold every key a relay signs with now (`signing`: one answer per relay asked):
/// devices drop a relay whose key is not in the list they hold. `Ok(false)`: no relay reported
/// its key, so nothing could be checked.
fn check_signing(keys: &[ServerKey], signing: &[(String, R<String>)]) -> R<bool> {
    let missing: Vec<String> = signing.iter().filter_map(|(sv, k)| k.as_ref().ok().filter(|k| !keys.iter().any(|x| &x.key == *k)).map(|k| format!("{sv} ({}…)", k.get(..8).unwrap_or(k)))).collect();
    if !missing.is_empty() {
        return Err(format!("Not published: the list lacks the key these relays sign with now, and devices would stop trusting them: {}. Keep that key in the list until the relays use another one.", missing.join(", ")));
    }
    Ok(signing.iter().any(|(_, k)| k.is_ok()))
}

/// Sign the key list and publish it to every relay, then read each one back.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn serverkeys_publish(app: State<'_, App>, keys: Vec<ServerKey>, skip: Option<Vec<String>>) -> R<Value> {
    let admin = app.admin_key()?;
    // Only serials of lists signed by this admin key count: a relay can report or serve any
    // number, and a huge one would end rotations for good (devices never accept a lower serial).
    let vk = admin.verifying_key();
    let trusted = app.verify_keys();
    let (servers, left) = app.chosen(&skip)?;
    let (live, signing) = futures_util::future::join(
        futures_util::future::join_all(servers.iter().map(|sv| live_server_keys(sv, &trusted))),
        futures_util::future::join_all(servers.iter().map(|sv| signing_key(sv))),
    )
    .await;
    let signing_checked = check_signing(&keys, &servers.iter().cloned().zip(signing).collect::<Vec<_>>())?;
    let live: Vec<u64> = live.iter().filter_map(verified_serial).collect();
    let local = fs::read_dir(app.path("server-keys/published")).into_iter().flatten().flatten()
        .filter_map(|e| e.path().file_stem()?.to_str()?.parse::<u64>().ok());
    let serial = next_serial(live.into_iter().chain(local), "server key list")?;
    check_expiry(&keys, api::now())?;
    let list = KeyList { serial, issued_at: api::now(), keys };
    list.validate()?;
    let payload = serde_json::to_vec(&list).unwrap();
    let doc = serde_json::to_vec(&envelope::sign(&payload, &admin)).unwrap();
    // Every relay at once: the write bounded by api::WRITE, the read-back by api::QUICK.
    let (app, doc, vk, serial) = (&*app, &doc, &vk, list.serial);
    let results = futures_util::future::join_all(servers.iter().map(|sv| async move {
        let r = match app.call_on(sv, "PUT", "/api/admin/server-keys", doc.clone(), "application/json").await {
            Err(e) => Err(e),
            Ok(_) => match verified_serial(&live_server_keys(sv, std::slice::from_ref(vk)).await) {
                Some(s) if s == serial => Ok(json!({ "serial": s })),
                s => Err(format!("Uploaded, but the relay still serves serial {}", s.map_or("none".into(), |s| s.to_string()))),
            },
        };
        RelayResult::of(sv, r)
    }))
    .await;
    if let Some(e) = none_ok(&results) {
        return Err(e);
    }
    let mut results = results;
    results.extend(left);
    app.write(&format!("server-keys/published/{}.json", list.serial), &doc)?;
    Ok(json!({ "serial": list.serial, "relays": results, "signing_checked": signing_checked }))
}

/// `id_ed25519` and `id_ed25519.pub` of a server key generated here, for the relays. The private
/// key file can be opened by the current user only (private.rs); delete it after installing.
#[cfg_attr(feature = "desktop", tauri::command)]
fn serverkeys_save_files(app: State<App>, public: String, folder: String) -> R<()> {
    save_key_files(&app, &public, folder)
}

fn save_key_files(app: &App, public: &str, folder: String) -> R<()> {
    // The server's secret key leaves the vault: a key holder's (or break-glass) action only.
    app.admin_key()?;
    let (secret, public) = app.keys.lock().unwrap().as_ref().ok_or("Unlock the keys first.")?.server_key_files(public).ok_or("This key was not generated on this PC.")?;
    let dir = PathBuf::from(folder);
    // Saving the same key again is fine; any other pair of that name (e.g. an SSH key) stays.
    if key_files_of(&dir).is_some_and(|k| k != public) {
        return Err(format!("{} already holds another key pair named id_ed25519. Pick an empty folder.", dir.display()));
    }
    private::write(&dir.join("id_ed25519"), secret.as_bytes())?;
    fs::write(dir.join("id_ed25519.pub"), public).map_err(err)
}

/// The public key of the `id_ed25519` pair in `dir` ("" when `.pub` is missing or unreadable);
/// `None` when the folder has neither file.
fn key_files_of(dir: &std::path::Path) -> Option<String> {
    let public = fs::read_to_string(dir.join("id_ed25519.pub"));
    if public.is_err() && !dir.join("id_ed25519").exists() && !dir.join("id_ed25519.pub").exists() {
        return None;
    }
    Some(public.map(|p| p.trim().to_owned()).unwrap_or_default())
}

/// Delete the key files "Save key files…" wrote into `folder` (only those two names, and only
/// when the `.pub` there is a server key of this vault: an SSH pair of the same name stays).
#[cfg_attr(feature = "desktop", tauri::command)]
fn serverkeys_delete_files(app: State<App>, folder: String) -> R<()> {
    let ours = app.keys.lock().unwrap().as_ref().ok_or("Unlock the keys first.")?.server_pubs();
    match key_files_of(std::path::Path::new(&folder)) {
        None => return Ok(()),
        Some(k) if !ours.contains(&k) => return Err(format!("Nothing deleted: the id_ed25519 files in {folder} are not a server key saved from Tether Manage.")),
        Some(_) => {}
    }
    for name in ["id_ed25519", "id_ed25519.pub"] {
        match fs::remove_file(PathBuf::from(&folder).join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{name}: {e}")),
            _ => {}
        }
    }
    Ok(())
}

// ---- policy ----

/// What the policy editor offers.
#[cfg_attr(feature = "desktop", tauri::command)]
fn features() -> Value {
    json!(features_in(grants::BUILD))
}

fn features_in(agent: bool) -> Vec<&'static tether_trust::policy::Feature> {
    tether_trust::policy::FEATURES.iter().filter(|f| agent || !matches!(f.id, grants::AGENT | grants::GRANT)).collect()
}

/// `live`: start over from what the relays serve, whatever draft this PC has.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn policy_draft(app: State<'_, App>, live: Option<bool>) -> R<(Bundle, String)> {
    load_draft(&app, live.unwrap_or(false)).await
}

/// This PC's draft, else (first run) the newest policy a relay serves that an admin key we trust
/// signed. Empty only when every relay says that nothing is published: an empty draft after a read
/// error would delete the whole policy with the next publish. With it the hash of the live policy it
/// was started from, as the relays hash it ("": none, or not known), which a proposal of it names.
async fn load_draft(app: &App, live: bool) -> R<(Bundle, String)> {
    if !live {
        match fs::read(app.path(DRAFT)) {
            Ok(b) => {
                let draft = serde_json::from_slice(&b).map_err(|e| format!("Your policy draft is not readable: it is damaged or from a newer Tether Manage ({e})."))?;
                return Ok((draft, draft_base(app, &b)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Your policy draft could not be read: {e}")),
        }
    }
    let (keys, servers) = (app.verify_keys(), app.relays()?);
    let docs = futures_util::future::join_all(servers.iter().map(|sv| live_doc(sv, &keys))).await;
    if let Some((b, raw)) = newest_policy(&docs) {
        return Ok((b.clone(), proposals::sha256_hex(raw)));
    }
    let unread: Vec<String> = servers.iter().zip(&docs).filter(|(_, d)| d.note.as_deref() != Some(NO_POLICY)).map(|(sv, d)| format!("{sv}: {}", d.note.as_deref().unwrap_or("no answer"))).collect();
    if unread.is_empty() { Ok(Default::default()) } else { Err(format!("The live policy could not be read. {}", unread.join("; "))) }
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn policy_save_draft(app: State<App>, bundle: Bundle, base: String) -> R<()> {
    save_draft(&app, &bundle, &base)
}

const DRAFT: &str = "policy/draft.json";
const DRAFT_BASE: &str = "policy/draft-base.json";

/// The base of the saved draft `raw`; "" when it was saved without one (an earlier version, or a
/// save that was interrupted): the hash of the draft beside it is then another one.
fn draft_base(app: &App, raw: &[u8]) -> String {
    let v: Value = fs::read(app.path(DRAFT_BASE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if v["draft"] == proposals::sha256_hex(raw) { v["base"].as_str().unwrap_or("").to_owned() } else { String::new() }
}

fn save_base(app: &App, draft: &[u8], base: &str) -> R<()> {
    app.write(DRAFT_BASE, json!({ "base": base, "draft": proposals::sha256_hex(draft) }).to_string().as_bytes())
}

/// The draft, and in the grant journal: a replaced grant the draft carries again while it is revoked
/// nowhere is current again (a Renew whose draft was discarded), and the grants of a group the draft
/// no longer has are revoked (sent to every relay with the next publish). A damaged journal does not
/// stop the save. A draft file this version cannot read is kept beside the new one.
fn save_draft(app: &App, b: &Bundle, base: &str) -> R<()> {
    let old = match fs::read(app.path(DRAFT)) {
        Ok(raw) => Some(raw),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(err(e)),
    };
    let before = old.as_deref().and_then(|raw| serde_json::from_slice::<Bundle>(raw).ok());
    if let (Some(raw), None) = (&old, &before) {
        app.write(&format!("policy/draft-unreadable-{}.json", api::now()), raw)?;
    }
    let draft = serde_json::to_vec_pretty(b).unwrap();
    app.write(DRAFT, &draft)?;
    let _g = grants::LOCK.lock().unwrap();
    if let Ok(mut j) = grant_journal(app) {
        let mut changed = grants::restore(&mut j, b);
        for (name, g) in before.iter().flat_map(|d| &d.groups).filter(|(n, _)| !b.groups.contains_key(*n)) {
            changed |= grants::revoke_layer(&mut j, grants::grant_in(&g.overrides).unwrap_or(""), &format!("group:{name}"));
        }
        if changed {
            app.write(grants::JOURNAL, &serde_json::to_vec_pretty(&j).unwrap())?;
        }
    }
    save_base(app, &draft, base)
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn policy_check(app: State<App>, bundle: Bundle) -> R<()> {
    publish_check(&app, &bundle)
}

/// What publishing needs: a bundle the relays accept, and for every layer whose `health.agent`
/// needs one, an enrolment grant of this vault's admin key that is unexpired and not revoked (only
/// in a build that can make one: any other could not repair it and would publish nothing any more).
fn publish_check(app: &App, b: &Bundle) -> R<()> {
    publish_check_in(app, b, grants::BUILD)
}

fn publish_check_in(app: &App, b: &Bundle, agent: bool) -> R<()> {
    b.validate()?;
    check_size(b)?;
    // Signed in without the keys (a proposal): the relay's checks; grants are the key holder's.
    if app.admin_key().is_err() && signin::person().is_some() {
        return Ok(());
    }
    let keys = [app.admin_key()?.verifying_key()];
    if !agent {
        return Ok(());
    }
    grants::check(b, &keys, &grant_journal(app)?, api::now())
}

/// The relays and TetherQS take a signed policy up to `policy::MAX_DOC`: said here, not by a refused upload.
fn check_size(b: &Bundle) -> R<()> {
    // As it will be published: the serial and time of a draft can be shorter.
    let payload = serde_json::to_vec(&Bundle { serial: u64::MAX, issued_at: u64::MAX, ..b.clone() }).unwrap();
    // Base64, the signature, the key and the field names around them.
    let (size, max) = (payload.len().div_ceil(3) * 4 + 200, tether_trust::policy::MAX_DOC);
    if size <= max {
        return Ok(());
    }
    let devices = serde_json::to_vec(&b.assignments).unwrap().len() / 3 * 4;
    Err(format!(
        "The policy is too large: {} KiB signed, and relays and apps take at most {} KiB. Its {} device assignments make up {} KiB of that. Take devices out of their groups on the Devices page (set what applies to all of them in the profile instead), or remove rules.",
        size.div_ceil(1024), max >> 10, b.assignments.len(), devices.div_ceil(1024)
    ))
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn policy_preview(bundle: Bundle, profile: String, device: String) -> Effective {
    tether_trust::policy::resolve(Some(&bundle), &profile, &device, None)
}

/// What one relay serves at `GET /api/policy`.
struct LiveDoc {
    raw: Option<Vec<u8>>,
    /// Verified with this app's admin key.
    bundle: Option<Bundle>,
    serial: Option<u64>,
    issued_at: Option<u64>,
    note: Option<String>,
}

/// Serial and time of a signed policy without trusting it (to explain "signed by another key").
fn unverified_header(raw: &[u8]) -> Option<(u64, u64)> {
    use base64::Engine;
    let doc: envelope::Signed = serde_json::from_slice(raw).ok()?;
    let payload = base64::engine::general_purpose::STANDARD.decode(doc.payload).ok()?;
    let v: Value = serde_json::from_slice(&payload).ok()?;
    Some((v["serial"].as_u64()?, v["issued_at"].as_u64().unwrap_or(0)))
}

fn verified_policy(raw: &[u8], keys: &[VerifyingKey]) -> R<Bundle> {
    envelope::open_json(raw, keys).and_then(|p| read_policy(&p))
}

const NEWER_POLICY: &str = "This policy was written by a newer Tether Manage, or it is damaged. Update Tether Manage before you change it.";

/// Exact, not `Bundle::from_json`: what that leaves out, the next publish would delete for everybody.
/// Without `validate`: a policy with a bad value must open to be repaired.
fn read_policy(payload: &[u8]) -> R<Bundle> {
    serde_json::from_slice(payload).map_err(|e| {
        // Only a policy has `profiles` (as in `Bundle::from_json`). A relay can serve any document the admin key
        // signed, such as the public server key list; that must not keep a policy from the other relays.
        let policy = serde_json::from_slice::<Value>(payload).is_ok_and(|v| v.get("profiles").is_some());
        if policy { format!("{NEWER_POLICY} ({e})") } else { format!("another kind of document ({e})") }
    })
}

const NO_POLICY: &str = "No policy published";

async fn live_doc(server: &str, key: &[VerifyingKey]) -> LiveDoc {
    let mut d = LiveDoc { raw: None, bundle: None, serial: None, issued_at: None, note: None };
    match api::public_quick(server, "/api/policy").await {
        Ok(None) => d.note = Some(NO_POLICY.into()),
        Ok(Some(raw)) => {
            match verified_policy(&raw, key) {
                Ok(b) => {
                    (d.serial, d.issued_at) = (Some(b.serial), Some(b.issued_at));
                    d.bundle = Some(b);
                }
                Err(e) => {
                    if let Some((s, t)) = unverified_header(&raw) {
                        (d.serial, d.issued_at) = (Some(s), Some(t));
                    }
                    d.note = Some(if e.contains("untrusted") {
                        "Signed by a different admin key: devices built with this app's key reject it".into()
                    } else if e.starts_with(NEWER_POLICY) {
                        e
                    } else {
                        format!("Not a valid policy: {e}")
                    });
                }
            }
            d.raw = Some(raw);
        }
        Err(e) => d.note = Some(e),
    }
    d
}

/// The policy that counts as live, and its signed document: the first with the highest serial.
fn newest_policy(docs: &[LiveDoc]) -> Option<(&Bundle, &[u8])> {
    docs.iter().filter_map(|d| Some((d.bundle.as_ref()?, d.raw.as_deref()?))).reduce(|a, b| if b.0.serial > a.0.serial { b } else { a })
}

/// Policy and team: refuses to publish over a live document the admin has not seen. `reviewed` is the
/// one the list of changes was made against, and the ones other relays serve with the same serial
/// ([`split`]): each of them must have been reviewed, also when a document with a higher serial was
/// (a relay was rolled back): another key holder may have published on the older one since.
fn check_reviewed<T: PartialEq>(what: &str, live: &[(u64, &T)], reviewed: &[(u64, &T)]) -> R<()> {
    let Some(l) = live.iter().map(|(s, _)| *s).max() else { return Ok(()) };
    if live.iter().filter(|(s, _)| *s == l).all(|d| reviewed.contains(d)) {
        return Ok(());
    }
    Err(format!(
        "Not published: the live {what} is not the one you reviewed (it is serial {l} now; another key holder may have published it, or a relay was rolled back). The changes above are now compared with it: review them again. What the other publish changed is listed there as undone by yours."
    ))
}

/// The relays that serve another document than `base` with the same serial, and that document: two
/// key holders published at the same moment and each relay took the one that came first.
fn split<'a, T: PartialEq + Serialize + 'a>(base: (u64, &T), docs: impl Iterator<Item = (&'a String, u64, &'a T)>) -> Vec<Value> {
    docs.filter(|(_, s, d)| *s == base.0 && *d != base.1).map(|(sv, _, d)| json!({ "server": sv, "doc": d })).collect()
}

/// What is live now on every relay, the newest verified bundle, its effective values per profile,
/// the relays that serve another one with its serial ([`split`]), and relays the policy names that
/// are not in this app's relay list.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn policy_live(app: State<'_, App>) -> R<Value> {
    load_live(&app).await
}

async fn load_live(app: &App) -> R<Value> {
    let admin = app.request_key()?;
    let key = app.verify_keys();
    let servers = app.relays()?;
    let mut relays = Vec::new();
    // All relays at once, each request bounded by api::QUICK: one slow or dead relay must not
    // hold up the others (the view shows nothing until every relay has answered).
    let per = futures_util::future::join_all(servers.iter().map(|sv| futures_util::future::join(api::admin_quick(sv, &admin, "/api/admin/status"), live_doc(sv, &key)))).await;
    let (reached, docs): (Vec<_>, Vec<LiveDoc>) = per.into_iter().unzip();
    for ((sv, reach), d) in servers.iter().zip(reached).zip(&docs) {
        let reach = reach.map(|_| ());
        relays.push(json!({
            "server": sv,
            "reachable": reach.is_ok(),
            "error": reach.err(),
            "serial": d.serial,
            "issued_at": d.issued_at,
            "verified": d.bundle.is_some(),
            "note": d.note,
        }));
    }
    let (best, raw) = newest_policy(&docs).unzip();
    let previous_key = raw.is_some_and(|raw| app.previous_key(raw));
    let split = best.map(|x| split((x.serial, x), servers.iter().zip(&docs).filter_map(|(sv, d)| d.bundle.as_ref().map(|b| (sv, b.serial, b))))).unwrap_or_default();
    let draft: Option<Bundle> = fs::read(app.path(DRAFT)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let known: Vec<&Bundle> = best.into_iter().chain(draft.iter()).collect();
    Ok(json!({
        "relays": relays,
        "serial": best.map(|b| b.serial),
        "issued_at": best.map(|b| b.issued_at),
        "effective": {
            "technician": live::effective_rows(best, tether_trust::policy::PROFILE_TECHNICIAN),
            "customer": live::effective_rows(best, tether_trust::policy::PROFILE_CUSTOMER),
        },
        "unconfigured": live::unconfigured_hosts(&servers, &known),
        "bundle": best,
        "hash": raw.map(proposals::sha256_hex),
        "split": split,
        "previous_key": previous_key,
    }))
}

/// Changes from the live bundle (`None`: nothing published) to the draft, in plain words.
#[cfg_attr(feature = "desktop", tauri::command)]
fn policy_diff(from: Option<Bundle>, to: Bundle) -> Vec<live::Change> {
    live::changes(from.as_ref(), &to)
}

/// For the publish sheet: the layers whose minimum version no published release reaches.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn policy_minimum_check(app: State<'_, App>, bundle: Bundle) -> R<Vec<String>> {
    minimum_check(&app, &bundle).await
}

async fn minimum_check(app: &App, bundle: &Bundle) -> R<Vec<String>> {
    let servers = app.relays()?;
    let rows = live::minimums(bundle);
    // Each channel once and all at once: a silent relay costs one api::QUICK, not one per layer.
    let channels: std::collections::BTreeSet<&String> = rows.iter().map(|(.., channel)| channel).collect();
    let mut indexes = BTreeMap::new();
    for (channel, got) in channels.iter().zip(futures_util::future::join_all(channels.iter().map(|c| fetch_indexes_why(app, c, &servers))).await) {
        let (live, why) = got?;
        let unread = !why.is_empty() || live.iter().any(|(_, i)| i.is_err());
        indexes.insert(*channel, (live.into_iter().filter_map(|(_, i)| i.ok().flatten().map(|i| i.0)).max_by_key(|i| i.serial), unread));
    }
    let mut out = Vec::new();
    for (scope, profile, minimum, channel) in &rows {
        let (ix, unread) = &indexes[channel];
        if ix.is_none() && *unread {
            out.push(format!("{scope}: could not check minimum version {minimum}: the release index of channel {channel} could not be read."));
            continue;
        }
        let missing = release::out_of_reach(ix.as_ref(), profile, minimum);
        if !missing.is_empty() {
            out.push(format!("{scope}: minimum version {minimum} is above what channel {channel} offers ({}). Devices below it cannot start or accept sessions until a release reaches it.", missing.join(", ")));
        }
    }
    Ok(out)
}

/// Sign and publish to every relay, then read each relay's `GET /api/policy` back: a relay counts
/// as done only when it serves the new serial.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn policy_publish(app: State<'_, App>, bundle: Bundle, skip: Option<Vec<String>>, reviewed: Vec<Bundle>) -> R<Value> {
    publish(&app, bundle, skip, reviewed).await
}

/// `reviewed`: the live policies the changes were compared with: policy_live's `bundle` and those of
/// its `split` (empty: nothing published).
async fn publish(app: &App, bundle: Bundle, skip: Option<Vec<String>>, reviewed: Vec<Bundle>) -> R<Value> {
    let mut b = bundle;
    publish_check(app, &b)?;
    let key = app.admin_key()?;
    // An unreachable relay gets the document later (policy_sync); the serial only has to be above
    // every policy a trusted admin key signed that a relay serves, and this PC's own published ones.
    // Not `/api/admin/status` policy_serial: that is whatever the relay claims (see next_serial).
    let trusted = app.verify_keys();
    let (servers, left) = app.chosen(&skip)?;
    // The relays left out are read too: one may serve a newer policy than the one reviewed.
    let all = app.servers();
    let docs = futures_util::future::join_all(all.iter().map(|sv| live_doc(sv, &trusted))).await;
    if let Some((sv, e)) = all.iter().zip(&docs).find_map(|(sv, d)| Some((sv, d.note.as_deref().filter(|n| n.starts_with(NEWER_POLICY))?))) {
        return Err(format!("Not published. {sv}: {e}"));
    }
    let live: Vec<_> = docs.iter().filter_map(|d| d.bundle.as_ref().map(|b| (b.serial, b))).collect();
    check_reviewed("policy", &live, &reviewed.iter().map(|b| (b.serial, b)).collect::<Vec<_>>())?;
    b.serial = next_serial(live.iter().map(|(s, _)| *s).chain(reviewed.iter().map(|b| b.serial)).chain(app.published("policy/published").into_keys()), "policy")?;
    b.issued_at = api::now();
    let payload = serde_json::to_vec(&b).unwrap();
    let doc = serde_json::to_vec(&envelope::sign(&payload, &key)).unwrap();
    let mut results = put_policy(app, &servers, &doc, b.serial, &key.verifying_key()).await;
    if let Some(e) = none_ok(&results) {
        return Err(e);
    }
    // What every relay of the list serves now: this policy, the one read before (publish failed), or
    // not known (did not answer); renewed grants are revoked only once all of them are without it.
    let before: BTreeMap<&String, &LiveDoc> = all.iter().zip(&docs).collect();
    let served = served_now(app, &results, &grants::ids_in(&b), |sv| before.get(sv).and_then(|d| d.bundle.as_ref()));
    results.extend(left);
    revoke_and_note(app, served, &mut results).await;
    app.write(&format!("policy/published/{}.json", b.serial), &payload)?;
    let (draft, hash) = (serde_json::to_vec_pretty(&b).unwrap(), proposals::sha256_hex(&doc));
    app.write(DRAFT, &draft)?;
    save_base(app, &draft, &hash)?;
    Ok(json!({ "serial": b.serial, "relays": results, "hash": hash }))
}

/// PUT a signed policy document to `servers` and confirm each one serves `serial` afterwards.
async fn put_policy(app: &App, servers: &[String], doc: &[u8], serial: u64, key: &VerifyingKey) -> Vec<RelayResult> {
    // Every relay at once: the write bounded by api::WRITE, the read-back by api::QUICK.
    futures_util::future::join_all(servers.iter().map(|sv| async move {
        let r = match app.call_on(sv, "PUT", "/api/admin/policy", doc.to_vec(), "application/json").await {
            Err(e) => Err(e),
            Ok(_) => {
                let back = live_doc(sv, std::slice::from_ref(key)).await;
                if back.bundle.as_ref().map(|b| b.serial) == Some(serial) {
                    Ok(json!({ "serial": serial }))
                } else {
                    Err(format!("Uploaded, but the relay still serves serial {}", back.serial.map_or("none".into(), |s| s.to_string())))
                }
            }
        };
        RelayResult::of(sv, r)
    }))
    .await
}

/// Bring relays that are behind (or serve a document this key did not sign) to the newest policy
/// any relay serves, by PUTting that same signed document (docs/relay-ha.md).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn policy_sync(app: State<'_, App>) -> R<Vec<RelayResult>> {
    sync(&app).await
}

async fn sync(app: &App) -> R<Vec<RelayResult>> {
    let key = app.admin_key()?.verifying_key();
    let servers = app.relays()?;
    let got = futures_util::future::join_all(servers.iter().map(|sv| live_doc(sv, std::slice::from_ref(&key)))).await;
    let docs: Vec<(String, LiveDoc)> = servers.into_iter().zip(got).collect();
    let Some((serial, raw)) = docs.iter().filter_map(|(_, d)| Some((d.bundle.as_ref()?.serial, d.raw.clone()?))).max_by_key(|(s, _)| *s) else {
        let down = docs.iter().filter(|(_, d)| d.raw.is_none() && d.note.as_deref() != Some(NO_POLICY)).map(|(s, d)| format!("{s}: not reachable ({})", d.note.as_deref().unwrap_or(""))).collect();
        return Err(none_found("No relay serves a policy signed by this app's admin key. Publish one first.".into(), docs.len(), down));
    };
    let mut newest = docs.iter().filter_map(|(_, d)| d.bundle.as_ref().filter(|b| b.serial == serial));
    let first = newest.next();
    if newest.any(|b| Some(b) != first) {
        return Err(format!("The relays serve different policies with the same serial {serial}, so none of them is the newest. Review and publish the policy: that brings every relay to one."));
    }
    let behind: Vec<String> = docs.iter().filter(|(_, d)| d.bundle.as_ref().map(|b| b.serial) != Some(serial)).map(|(s, _)| s.clone()).collect();
    let mut out = put_policy(app, &behind, &raw, serial, &key).await;
    // A relay refuses a text that Tether Manage before 0.7.0 let through: say what to do about it.
    if let Some(Err(e)) = first.map(Bundle::validate) {
        for why in out.iter_mut().filter_map(|r| r.error.as_mut()) {
            *why += &format!(" The live policy holds a value that can no longer be published: {e}. Change it under Policy and publish again; that brings every relay up to date.");
        }
    }
    for (sv, _) in docs.iter().filter(|(s, _)| !behind.contains(s)) {
        out.push(RelayResult::of(sv, Ok(json!({ "serial": serial, "already": true }))));
    }
    let ids = docs.iter().find_map(|(_, d)| d.bundle.as_ref().filter(|b| b.serial == serial)).map(grants::ids_in).unwrap_or_default();
    let before: BTreeMap<&String, &LiveDoc> = docs.iter().map(|(s, d)| (s, d)).collect();
    let served = served_now(app, &out, &ids, |sv| before.get(sv).and_then(|d| d.bundle.as_ref()));
    revoke_and_note(app, served, &mut out).await;
    Ok(out)
}

/// Per relay of the list, the grant ids it serves now: `ids` where `results` says it took the
/// policy, else those of what it served before (`None`: not known).
fn served_now<'a>(app: &App, results: &[RelayResult], ids: &std::collections::BTreeSet<String>, before: impl Fn(&String) -> Option<&'a Bundle>) -> Vec<(String, Option<std::collections::BTreeSet<String>>)> {
    let took = |sv: &String| results.iter().any(|r| r.ok && &r.server == sv);
    app.servers().into_iter().map(|sv| { let got = if took(&sv) { Some(ids.clone()) } else { before(&sv).map(grants::ids_in) }; (sv, got) }).collect()
}

// ---- health monitoring agent: enrolment grants (grants.rs) ----

/// The grant commands of the editor work only in a build that has the feature.
fn grants_on() -> R<()> {
    if grants::BUILD { Ok(()) } else { Err("This build of Tether Manage does not manage the health monitoring agent.".into()) }
}

fn grant_journal(app: &App) -> R<grants::Journal> {
    grants::parse_journal(fs::read(app.path(grants::JOURNAL)).ok().as_deref())
}

/// A new grant for `layer` with the vault's admin key, journalled; with `old` (Renew) that grant
/// is marked replaced. Answers the token, which goes only into the layer's draft.
fn grant_new(app: &App, layer: &str, customer: &str, old: Option<&str>) -> R<String> {
    let admin = app.admin_key()?;
    let _g = grants::LOCK.lock().unwrap();
    let mut j = grant_journal(app)?;
    let (token, entry) = grants::create(layer, customer, &admin, api::now())?;
    if let Some(old) = old {
        grants::retire(&mut j, old, layer, grants::GrantState::Replaced);
    }
    j.push(entry);
    app.write(grants::JOURNAL, &serde_json::to_vec_pretty(&j).unwrap())?;
    Ok(token)
}

/// Create (`old` absent) or renew a layer's grant.
#[cfg_attr(feature = "desktop", tauri::command)]
fn grant_create(app: State<App>, layer: String, customer: String, old: Option<String>) -> R<String> {
    grants_on()?;
    grant_new(&app, &layer, &customer, old.as_deref())
}

/// Revoke a layer's grants on every relay now (Revoke without Renew): the current one and any it
/// replaced that is not revoked everywhere yet; the editor then sets the layer's `health.agent` to manual.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn grant_revoke(app: State<'_, App>, layer: String, token: String) -> R<Vec<RelayResult>> {
    grants_on()?;
    revoke_layer_now(&app, &layer, &token).await
}

async fn revoke_layer_now(app: &App, layer: &str, token: &str) -> R<Vec<RelayResult>> {
    app.admin_key()?;
    {
        let _g = grants::LOCK.lock().unwrap();
        let mut j = grant_journal(app)?;
        if !grants::revoke_layer(&mut j, token, layer) {
            return Err("This is not an enrolment grant; there is nothing to revoke.".into());
        }
        app.write(grants::JOURNAL, &serde_json::to_vec_pretty(&j).unwrap())?;
    }
    revoke_pending(app).await
}

/// The grant of each layer of `bundle` that carries one, the retired grants not yet revoked on
/// every relay, and the layers of `live` (the published policy) whose grant is revoked here.
#[cfg_attr(feature = "desktop", tauri::command)]
fn grants_info(app: State<App>, bundle: Bundle, live: Option<Bundle>) -> R<Value> {
    if !grants::BUILD {
        return Ok(json!({ "layers": {}, "pending": [] }));
    }
    let keys = [app.admin_key()?.verifying_key()];
    let j = grant_journal(&app)?;
    let now = api::now();
    let info = |b: &Bundle| -> BTreeMap<String, grants::Info> { grants::layers(b).into_iter().filter_map(|(k, l)| Some((k, grants::info(grants::grant_in(l)?, &keys, &j, now)))).collect() };
    let live_revoked: Vec<String> = live.as_ref().map(info).unwrap_or_default().into_iter().filter(|(_, i)| i.status == "revoked").map(|(k, _)| k).collect();
    Ok(json!({ "layers": info(&bundle), "pending": grants::pending(&j, &app.servers(), now), "live_revoked": live_revoked }))
}

/// Revoke again what is pending: each relay's live policy decides where a renewed grant may go.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn grants_revoke_pending(app: State<'_, App>) -> R<Vec<RelayResult>> {
    grants_on()?;
    revoke_pending(&app).await
}

/// One result per relay and grant, with the grant's `id` in `detail`.
async fn revoke_pending(app: &App) -> R<Vec<RelayResult>> {
    let key = app.admin_key()?.verifying_key();
    let servers = app.relays()?;
    let docs = futures_util::future::join_all(servers.iter().map(|sv| live_doc(sv, std::slice::from_ref(&key)))).await;
    let served = servers.into_iter().zip(docs).map(|(sv, d)| (sv, d.bundle.as_ref().map(grants::ids_in))).collect();
    let (done, _) = revoke_grants(app, served).await?;
    Ok(done
        .into_iter()
        .map(|(sv, id, r)| {
            let mut res = RelayResult::of(&sv, r.map(|()| json!({ "note": format!("Grant {id} revoked") })).map_err(|e| format!("Grant {id} not revoked: {e}")));
            res.detail["id"] = json!(id);
            res
        })
        .collect())
}

/// Send the revocations [`grants::targets`] names (`POST /api/admin/status/revoke`) and record
/// each relay that confirmed. One result per relay and grant, and the replaced grants held back
/// with the relays still missing a policy without them.
async fn revoke_grants(app: &App, served: Vec<(String, Option<std::collections::BTreeSet<String>>)>) -> R<(Vec<(String, String, R<()>)>, Vec<(String, Vec<String>)>)> {
    let (targets, held) = {
        let _g = grants::LOCK.lock().unwrap();
        let mut j = grant_journal(app)?;
        let now = api::now();
        let t = grants::targets(&mut j, &served, now);
        app.write(grants::JOURNAL, &serde_json::to_vec_pretty(&j).unwrap())?;
        let held = j.iter().filter(|e| e.state == grants::GrantState::Replaced && e.exp > now && e.revoked_on.is_empty() && !e.waiting.is_empty()).map(|e| (e.id.clone(), e.waiting.clone())).collect();
        (t, held)
    };
    let got = futures_util::future::join_all(targets.iter().map(|(sv, id, exp)| app.call_on(sv, "POST", "/api/admin/status/revoke", serde_json::to_vec(&json!({ "id": id, "exp": exp })).unwrap(), "application/json"))).await;
    let out: Vec<(String, String, R<()>)> = targets.into_iter().zip(got).map(|((sv, id, _), r)| (sv, id, r.map(|_| ()))).collect();
    if out.iter().any(|(_, _, r)| r.is_ok()) {
        let _g = grants::LOCK.lock().unwrap();
        let mut j = grant_journal(app)?;
        for (sv, id, _) in out.iter().filter(|(_, _, r)| r.is_ok()) {
            grants::mark_revoked_on(&mut j, sv, id);
        }
        app.write(grants::JOURNAL, &serde_json::to_vec_pretty(&j).unwrap())?;
    }
    Ok((out, held))
}

/// After a publish: revoke renewed grants on the relays that serve the new policy, and note the
/// outcome on each relay's result (a failure is a warning: the policy itself is live there).
async fn revoke_and_note(app: &App, served: Vec<(String, Option<std::collections::BTreeSet<String>>)>, results: &mut [RelayResult]) {
    // Without the switch there is no such area; every publish sends what is still pending.
    const AGAIN: &str = if grants::BUILD { "Use Revoke again under Policy, Health monitoring." } else { "It is tried again with the next policy you publish." };
    match revoke_grants(app, served).await {
        Ok((done, held)) => {
            for (id, waiting) in held {
                let line = format!("Old enrolment grant {id} stays valid until every relay serves a policy without it; not yet on {}.", waiting.join(", "));
                for res in results.iter_mut().filter(|r| r.ok) {
                    let prev = res.detail["note"].as_str().map(|p| format!("{p}\n")).unwrap_or_default();
                    res.detail["note"] = json!(format!("{prev}{line}"));
                }
            }
            for (sv, id, r) in done {
                let Some(res) = results.iter_mut().find(|x| x.server == sv) else { continue };
                let (field, line) = match r {
                    Ok(()) => ("note", format!("Old enrolment grant {id} revoked")),
                    Err(e) => ("warning", format!("Old enrolment grant {id} not revoked: {e} {AGAIN}")),
                };
                let prev = res.detail[field].as_str().map(|p| format!("{p}\n")).unwrap_or_default();
                res.detail[field] = json!(format!("{prev}{line}"));
            }
        }
        Err(e) => {
            for res in results.iter_mut().filter(|r| r.ok) {
                res.detail["warning"] = json!(format!("Old enrolment grants were not revoked: {e} {AGAIN}"));
            }
        }
    }
}

/// Server history merged with the local copies.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn policy_history(app: State<'_, App>) -> R<Vec<Value>> {
    let server = app.call_json("GET", "/api/admin/policy-history", None).await?;
    let local = app.published("policy/published");
    let mut rows: BTreeMap<u64, Value> = BTreeMap::new();
    for h in server.as_array().into_iter().flatten() {
        if let Some(s) = h["serial"].as_u64() {
            rows.insert(s, json!({"serial": s, "issued_at": h["issued_at"], "server": true, "local": local.contains_key(&s)}));
        }
    }
    for (s, p) in &local {
        rows.entry(*s).or_insert_with(|| {
            let issued = fs::read(p).ok().and_then(|b| serde_json::from_slice::<Bundle>(&b).ok()).map(|b| b.issued_at);
            json!({"serial": s, "issued_at": issued, "server": false, "local": true})
        });
    }
    Ok(rows.into_values().rev().collect())
}

/// Content of a published version: the local copy, else the signed document kept by the server
/// (verified with the admin keys this app trusts, so a tampered server copy is never republished).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn policy_local(app: State<'_, App>, serial: u64) -> R<Bundle> {
    if let Some(p) = app.published("policy/published").remove(&serial) {
        return read_policy(&fs::read(p).map_err(err)?);
    }
    let doc = app.call("GET", &format!("/api/admin/policy-history/{serial}"), Vec::new(), "application/json").await?;
    verified_policy(&doc, &app.verify_keys())
}

// ---- releases ----

#[derive(Deserialize)]
struct ReleaseArgs {
    file: String,
    kind: String,
    /// `windows-x86_64` or `darwin-universal`
    platform: String,
    channel: String,
    version: String,
    notes: String,
    mandatory: bool,
    minimum_version: String,
    forced: bool,
    /// Ramp preset (`standard` = D4 default, `fast`, `now`, `custom:<hours>=<percent>,…`); "" = standard.
    #[serde(default)]
    rollout: String,
    /// Unix seconds the ramp starts; 0 = now.
    #[serde(default)]
    rollout_start: u64,
    /// Security release: skips the ramp.
    #[serde(default)]
    security: bool,
    /// A reviewed release proposal's files: each file read is signed only if its SHA-256 is one of
    /// them. `None`: no proposal is under review.
    #[serde(default)]
    expect: Option<Vec<FileHash>>,
    /// The admin confirmed that the version is lower than the published one.
    #[serde(default)]
    allow_lower: bool,
}

/// A build file of a release proposal: its name and SHA-256 (lower-case hex).
#[derive(Serialize, Deserialize, Clone)]
struct FileHash {
    name: String,
    sha256: String,
}

/// The files' names and SHA-256, as a release proposal carries them.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn file_hashes(paths: Vec<String>) -> R<Vec<FileHash>> {
    async_runtime::spawn_blocking(move || {
        paths.iter().map(|p| {
            let name = std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Ok(FileHash { name, sha256: proposals::sha256_hex(&fs::read(p).map_err(|e| format!("{p}: {e}"))?) })
        }).collect()
    })
    .await
    .map_err(err)?
}

/// Before signing a file of a reviewed proposal: its SHA-256 must be one the proposal names.
fn expected(expect: Option<&[FileHash]>, file: &str, data: &[u8]) -> R<()> {
    let Some(expect) = expect else { return Ok(()) };
    if expect.is_empty() {
        return Err(format!("The proposal names no files, so {file} cannot be checked against it: nothing was published. Ask for a new proposal, or press Stop reviewing to publish without one."));
    }
    let h = proposals::sha256_hex(data);
    if expect.iter().any(|f| f.sha256.eq_ignore_ascii_case(&h)) {
        return Ok(());
    }
    let names: Vec<&str> = expect.iter().map(|f| f.name.as_str()).collect();
    Err(format!("{file} is not a file of the proposal (its SHA-256 {h} is not that of {}): nothing was published.", names.join(", ")))
}

/// One release as it goes to a relay: its files (artifact first) and the manifest fields.
struct Upload {
    channel: String,
    dir: String,
    platform: String,
    /// The updater artifact, the file `latest.json` points at.
    name: String,
    sig: String,
    files: Vec<(String, Vec<u8>)>,
    version: String,
    notes: String,
    mandatory: bool,
    minimum_version: String,
    forced: bool,
    pub_date: String,
    /// The gzip copy (TetherQS.exe), also in `files` as `<name>.gz`.
    packed: Option<Vec<u8>>,
    /// What releases-v2.json names (TetherQS.exe, macOS apps); its files are in `files` too.
    v2: Option<V2Art>,
}

/// The releases-v2.json artifact of a release: the artifact itself (TetherQS.exe) or its stored
/// twin (macOS, `release::stored_name`, signed on its own), and its xz copy `<name>.xz`.
struct V2Art {
    name: String,
    data: Vec<u8>,
    sig: String,
    xz: Vec<u8>,
}

/// Marker file in the Manage folder: write releases.json only (scripts/release-index-v1.sh).
const INDEX_V1_ONLY: &str = "release-index-v1-only";

/// Whether publishes also write releases-v2.json with xz copies (docs/updates.md).
fn index_v2_on(app: &App) -> bool {
    !app.path(INDEX_V1_ONLY).exists()
}

/// Event `release-progress` for the publish sheet: one release (`dir`, `version`) going to one
/// relay. `file` "" = signing; `done` = this relay is finished with it (failed if `error`).
#[derive(Serialize, Clone)]
struct Progress {
    dir: String,
    version: String,
    server: String,
    file: String,
    sent: u64,
    total: u64,
    done: bool,
    error: Option<String>,
}

impl Progress {
    fn new(u: &Upload, server: &str, file: &str) -> Self {
        Progress { dir: u.dir.clone(), version: u.version.clone(), server: server.to_owned(), file: file.to_owned(), sent: 0, total: 0, done: false, error: None }
    }
}

fn emit(ui: &AppHandle, p: Progress) {
    let _ = ui.emit("release-progress", p);
}

/// The release files (artifact first) to one relay.
async fn upload_files(app: &App, ui: &AppHandle, server: &str, u: &Upload) -> R<()> {
    let base = format!("/api/admin/release/{}/{}", u.channel, u.dir);
    for (f, bytes) in &u.files {
        let ct = if f.ends_with(".sig") { "text/plain" } else { "application/octet-stream" };
        let p = Progress { total: bytes.len() as u64, ..Progress::new(u, server, f) };
        emit(ui, p.clone());
        let ui = ui.clone();
        api::admin_upload(server, &app.admin_key()?, &format!("{base}/{f}"), bytes.clone(), ct, move |sent| emit(&ui, Progress { sent, ..p.clone() })).await?;
    }
    Ok(())
}

/// The legacy `latest.json` (clients up to 0.5.23), written last. Returns the update URL.
async fn put_manifest(app: &App, ui: &AppHandle, server: &str, u: &Upload) -> R<String> {
    let url = format!("{server}/download/{}/{}/{}", u.channel, u.dir, u.name);
    let new = release::platform_keys(&u.platform).iter().map(|k| (k.to_string(), release::Platform { signature: u.sig.clone(), url: url.clone() })).collect();
    // Read before writing: another OS's build of the same version in this manifest stays listed.
    let existing = api::public_quick(server, &format!("/download/{}/{}/latest.json", u.channel, u.dir)).await?;
    let manifest = release::Manifest {
        version: u.version.clone(),
        notes: u.notes.clone(),
        pub_date: u.pub_date.clone(),
        platforms: release::merge_platforms(existing.as_deref(), &u.version, new),
        mandatory: u.mandatory,
        minimum_version: u.minimum_version.clone(),
        forced: u.forced,
    };
    let base = format!("/api/admin/release/{}/{}", u.channel, u.dir);
    emit(ui, Progress::new(u, server, "latest.json"));
    app.call_on(server, "PUT", &format!("{base}/latest.json"), serde_json::to_vec_pretty(&manifest).unwrap(), "application/json").await?;
    Ok(url)
}

/// Every file of one release, in upload order: the artifact, its signature, and for the mac
/// technician app the manual-download disk image with its signature.
fn release_files(kind: &str, platform: &str, version: &str, name: &str) -> Vec<String> {
    let mut v = vec![name.to_owned(), format!("{name}.sig")];
    if release::wants_packed(kind, platform) {
        v.push(format!("{name}.gz"));
    }
    if (kind, platform) == ("technician", release::MAC) {
        let dmg = release::dmg_name(version);
        v.push(format!("{dmg}.sig"));
        v.insert(2, dmg);
    }
    v
}

#[cfg_attr(feature = "desktop", tauri::command)]
async fn release_publish(app: State<'_, App>, ui: AppHandle, args: ReleaseArgs, skip: Option<Vec<String>>, run: Option<u64>) -> R<Vec<RelayResult>> {
    api::begin(run);
    // Cancel pressed while the UI was starting this build (the next of several).
    if api::cancelled() {
        return Err(cancelled_msg());
    }
    let a = args;
    // The KeyHolder gate before the update key signs anything (the uploads check it again).
    app.admin_key()?;
    let chosen = app.chosen(&skip)?;
    if !release::valid_channel(&a.channel) {
        return Err("Channel: use 1-32 lowercase letters, digits or dashes.".into());
    }
    if !release::valid_version(&a.version) {
        return Err("Version must look like 0.3.1 or 0.3.1-beta.".into());
    }
    if !a.minimum_version.is_empty() && !release::valid_version(&a.minimum_version) {
        return Err("Minimum version must look like 0.3.0.".into());
    }
    if let Some(e) = minimum_above(&a.version, &a.minimum_version) {
        return Err(e);
    }
    let rollout = release::rollout(&a.rollout, if a.rollout_start == 0 { api::now() } else { a.rollout_start })?;
    let (dir, name) = release::target(&a.kind, &a.platform, &a.version)?;
    let data = fs::read(&a.file).map_err(|e| format!("Could not read the file: {e}"))?;
    expected(a.expect.as_deref(), &a.file, &data)?;
    let targets = check_release(&app, &a, &data, chosen).await?;
    let sign = |bytes: &[u8], file: &str| -> R<String> {
        // No server yet: the sheet shows "Signing <file>".
        emit(&ui, Progress { dir: dir.clone(), version: a.version.clone(), server: String::new(), file: file.to_owned(), sent: 0, total: bytes.len() as u64, done: false, error: None });
        let k = app.keys.lock().unwrap();
        k.as_ref().ok_or("Unlock the keys first.")?.sign_update(bytes, file, &a.version)
    };
    let sig = sign(&data, &name)?;
    let mut files = vec![(name.clone(), data), (format!("{name}.sig"), sig.clone().into_bytes())];
    // The mac technician release also carries the .dmg for manual downloads (download page).
    if (a.kind.as_str(), a.platform.as_str()) == ("technician", release::MAC) {
        let dmg_name = release::dmg_name(&a.version);
        let path = std::path::Path::new(&a.file).with_file_name(&dmg_name);
        let bytes = fs::read(&path).map_err(|_| format!("Put {dmg_name} next to the .app.tar.gz (scripts/build-macos.sh writes both to dist/macos)."))?;
        expected(a.expect.as_deref(), &dmg_name, &bytes)?;
        let dmg_sig = sign(&bytes, &dmg_name)?;
        files.push((dmg_name.clone(), bytes));
        files.push((format!("{dmg_name}.sig"), dmg_sig.into_bytes()));
    }
    let packed = release::wants_packed(&a.kind, &a.platform).then(|| release::gzip(&files[0].1));
    if let Some(p) = &packed {
        files.push((format!("{name}.gz"), p.clone()));
    }
    let v2 = if index_v2_on(&app) && release::wants_xz(&a.kind, &a.platform) {
        // macOS: the stored twin, signed on its own; then the xz copy. Up to a minute for a
        // universal mac app: off the async runtime; the sheet shows the step.
        let name2 = tether_trust::release::stored_name(&name).unwrap_or_else(|| name.clone());
        emit(&ui, Progress { dir: dir.clone(), version: a.version.clone(), server: String::new(), file: format!("{name2}.xz"), sent: 0, total: files[0].1.len() as u64, done: false, error: None });
        let (data, from, to) = (files[0].1.clone(), name.clone(), name2.clone());
        let (art, x) = async_runtime::spawn_blocking(move || -> R<(Vec<u8>, Vec<u8>)> {
            let art = if to != from { release::stored_copy(&from, &data)? } else { data };
            let x = release::xz(&art);
            Ok((art, x))
        })
        .await
        .map_err(err)??;
        let sig2 = if name2 != name {
            let s = sign(&art, &name2)?;
            files.push((name2.clone(), art.clone()));
            files.push((format!("{name2}.sig"), s.clone().into_bytes()));
            s
        } else {
            sig.clone()
        };
        files.push((format!("{name2}.xz"), x.clone()));
        Some(V2Art { name: name2, data: art, sig: sig2, xz: x })
    } else {
        None
    };
    let security = a.security;
    let u = Upload {
        channel: a.channel,
        dir,
        platform: a.platform,
        name,
        sig,
        files,
        version: a.version,
        notes: a.notes,
        mandatory: a.mandatory,
        minimum_version: a.minimum_version,
        forced: a.forced,
        pub_date: release::rfc3339(api::now()),
        packed,
        v2,
    };
    publish_upload(&app, &ui, &u, security, rollout, targets).await
}

/// Before anything is signed or uploaded: the file is the build the form names, and no relay (also
/// one left out) publishes this version with other bytes, whose files the upload would replace.
/// Answers `targets` ([`App::chosen`]) without the relays whose index could not be read: nothing may
/// be uploaded over files that could not be compared.
async fn check_release(app: &App, a: &ReleaseArgs, data: &[u8], targets: (Vec<String>, Vec<RelayResult>)) -> R<(Vec<String>, Vec<RelayResult>)> {
    let file = std::path::Path::new(&a.file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    release::check_file(&a.kind, &a.platform, &a.version, &file, data)?;
    let key = release::index_key(&a.kind, &a.platform);
    let (chosen, mut left) = targets;
    let (live, unread) = fetch_indexes_why(app, &a.channel, &app.relays()?).await?;
    let (to, others): (Vec<_>, Vec<_>) = live.into_iter().partition(|(sv, _)| chosen.contains(sv));
    let mut live = usable_indexes(to, &a.channel)?;
    live.extend(others.into_iter().map(|(sv, i)| (sv, i.ok().flatten())));
    // A lower version is judged by the newest index alone, as the review shows it (release_index): a
    // relay that is behind may not know of a halt yet.
    let newest = live.iter().filter_map(|(_, i)| i.as_ref().map(|i| i.0.serial)).max();
    for (ix, _) in live.iter().filter_map(|(_, i)| i.as_ref()) {
        if let Some(e) = ix.releases.get(&key) {
            release::check_published(e, &a.version, data, a.allow_lower || Some(ix.serial) != newest)?;
        }
    }
    let (silent, chosen): (Vec<String>, Vec<String>) = chosen.into_iter().partition(|sv| unread.contains_key(sv));
    let silent: Vec<RelayResult> = silent.iter().map(|sv| RelayResult::of(sv, Err(format!("its release index could not be read ({}); nothing was sent to it. Do this again once it answers.", unread[sv])))).collect();
    if let Some(e) = none_ok(&silent).filter(|_| chosen.is_empty()) {
        return Err(e);
    }
    left.extend(silent);
    Ok((chosen, left))
}

/// A minimum above the release itself: every device would count as too old even after updating.
fn minimum_above(version: &str, minimum: &str) -> Option<String> {
    tether_trust::version::below_minimum(version, minimum).then(|| format!("The minimum version {minimum} is above this release ({version}): no device could reach it. Use {version} or lower."))
}

/// The publish sheet's Cancel for run `run` (the UI's id of one press of Publish): ends its
/// uploads and file copies and stops it before its first release index write; what already went
/// out stays unused until the next publish. Once an index write has started the publish goes on
/// to the end and says so ([`too_late`]): an index cannot be taken back (serials only go up).
#[cfg_attr(feature = "desktop", tauri::command)]
fn release_cancel(run: Option<u64>) {
    api::cancel(run);
}

fn cancelled_msg() -> String {
    format!("{} Nothing was published; files that already went out stay unused until the next publish or Clean up.", api::CANCELLED)
}

/// The result line when Cancel came after the first release index write had started on `relays`.
fn too_late(what: &str, relays: &[String]) -> RelayResult {
    RelayResult::of("Cancel", Err(format!(
        "Too late to cancel: {what} is live on {} (the release index was already being written). To stop devices installing it, halt it under Rollouts.",
        relays.join(", ")
    )))
}

/// A relay result whose release index was written (the release is live there) but whose legacy
/// latest.json write failed with `e`: a success with a warning, not a failure.
fn live_without_manifest(e: &str) -> Value {
    json!({ "live": true, "warning": format!("release index written, so it is live here; legacy latest.json not updated: {e} Older apps (before 0.5.24) do not see this release yet; run Publish to missing relays later.") })
}

/// "27.2 MiB, over the CDN's 25 MiB per file: devices get it from the relays" from the size error.
fn cdn_too_big_note(e: &str) -> String {
    let size = e.split(" is ").nth(1).and_then(|s| s.split(';').next()).unwrap_or("over 25 MiB");
    format!("{size}, over the CDN's 25 MiB per file: devices get it from the relays")
}

/// The update file the CDN serves for a release in releases.json: the gzip copy if there is one,
/// else the artifact.
fn cdn_file(u: &Upload) -> (String, &[u8]) {
    match &u.packed {
        Some(p) => (format!("{}.gz", u.name), p.as_slice()),
        None => (u.name.clone(), u.files[0].1.as_slice()),
    }
}

/// The xz copy (releases-v2.json), if this release has one.
fn cdn_xz(u: &Upload) -> Option<(String, &[u8])> {
    u.v2.as_ref().map(|v| (format!("{}.xz", v.name), v.xz.as_slice()))
}

/// Upload order (docs/update-design.md §5.9): files to the relays in `targets` (all at once) and
/// the CDN, then the signed release index, then the legacy `latest.json`. One result per relay
/// (+ "CDN"; the relays left out get theirs from `targets`).
async fn publish_upload(app: &App, ui: &AppHandle, u: &Upload, security: bool, rollout: tether_trust::release::Rollout, targets: (Vec<String>, Vec<RelayResult>)) -> R<Vec<RelayResult>> {
    // A file over the CDN limit (universal mac builds) is not put there: its index entry then
    // lists the relay URL alone, as when the CDN is not set up. Its xz copy (releases-v2.json)
    // usually fits and goes to the CDN for the builds that read v2.
    let fits = |(f, b): &(String, &[u8])| cdn::check_size(f, b.len() as u64).is_ok();
    let (v1_file, xz_file) = (cdn_file(u), cdn_xz(u));
    let cdn_on = app.cdn_config().is_some();
    let v1_on_cdn = cdn_on && fits(&v1_file);
    let xz_on_cdn = cdn_on && xz_file.as_ref().is_some_and(fits);
    let to_cdn: Vec<(String, &[u8])> = [v1_on_cdn.then(|| v1_file.clone()), xz_file.clone().filter(|_| xz_on_cdn)].into_iter().flatten().collect();
    let too_big = (cdn_on && !v1_on_cdn).then(|| cdn::check_size(&v1_file.0, v1_file.1.len() as u64).err().unwrap_or_default());
    let (servers, left) = targets;
    // Every relay at once, each bounded by api::STALL / api::ANSWER: a silent relay fails on its
    // own (shown at once) and does not hold up the others.
    let errs: Vec<Option<String>> = futures_util::future::join_all(servers.iter().map(|server| async move {
        let r = upload_files(app, ui, server, u).await;
        match &r {
            Err(e) => emit(ui, Progress { done: true, error: Some(e.clone()), ..Progress::new(u, server, "") }),
            // File "": this relay has every file and waits for the others (then the index).
            Ok(()) => emit(ui, Progress::new(u, server, "")),
        }
        r.err()
    }))
    .await;
    if api::cancelled() {
        return Err(cancelled_msg());
    }
    if errs.iter().all(Option::is_some) {
        return Err(servers.iter().zip(&errs).map(|(s, e)| format!("{s}: {}", e.as_deref().unwrap_or(""))).collect::<Vec<_>>().join("; "));
    }
    let mut extra = Vec::new();
    let note = too_big.as_deref().map(|e| match &xz_file {
        Some((_, x)) if xz_on_cdn => format!("{}; app versions that read releases-v2.json take its {:.1} MiB xz copy from the CDN", cdn_too_big_note(e), x.len() as f64 / (1 << 20) as f64),
        _ => cdn_too_big_note(e),
    });
    let cdn_base = if to_cdn.is_empty() {
        if let Some(n) = &note {
            extra.push(RelayResult::of("CDN", Ok(json!({ "relaysOnly": true, "note": n }))));
        }
        Ok(None)
    } else {
        cdn_publish(app, ui, u, &servers, &to_cdn).await
    };
    let cdn_base = match cdn_base {
        Ok(b) => {
            b.map(|(b, warnings)| {
                let note: Vec<String> = note.into_iter().chain(warnings).collect();
                extra.push(RelayResult::of("CDN", Ok(json!({ "base": b, "note": (!note.is_empty()).then(|| note.join("; ")) }))));
                b
            })
        }
        Err(e) => {
            // The relays carry the release alone; clients use the relay URL.
            extra.push(RelayResult::of("CDN", Err(e)));
            None
        }
    };
    // A Cancel during the CDN step ends it there: the relays' index is not written either.
    if api::cancelled() {
        return Err(cancelled_msg());
    }
    let (_, data) = (&u.files[0].0, &u.files[0].1);
    let m = release::Manifest {
        version: u.version.clone(),
        notes: u.notes.clone(),
        pub_date: u.pub_date.clone(),
        platforms: Default::default(),
        mandatory: u.mandatory,
        minimum_version: u.minimum_version.clone(),
        forced: u.forced,
    };
    let e = release::entry(&u.channel, &u.dir, &u.name, data, &u.sig, u.packed.as_deref(), cdn_base.as_deref().filter(|_| v1_on_cdn), &m, security, rollout);
    let e2 = u.v2.as_ref().map(|v| release::entry_v2(&e, &u.channel, &u.dir, &v.name, &v.data, &v.sig, &v.xz, cdn_base.as_deref().filter(|_| xz_on_cdn)));
    let key = u.dir.clone();
    // Only relays that hold the files get the new index: clients fetch `{relay}` URLs from the
    // relay the index came from, so a relay without the files keeps its old index (devices there
    // stay on the old release; those that see both relays take the higher serial).
    let uploaded: Vec<String> = servers.iter().zip(&errs).filter(|(_, e)| e.is_none()).map(|(s, _)| s.clone()).collect();
    let v2 = e2.map(|e2| (key.clone(), e2));
    let index = publish_index(app, &u.channel, &servers, &uploaded, true, false, v2, move |r| {
        r.insert(key, e);
        Ok(())
    })
    .await;
    if matches!(&index, Err(e) if e == api::CANCELLED) {
        return Err(cancelled_msg());
    }
    let (errs, index) = (&errs, &index);
    let mut out = futures_util::future::join_all(servers.iter().enumerate().map(|(i, server)| async move {
        let r = match (&errs[i], index) {
            // Its failure was reported when it happened.
            (Some(e), _) => return RelayResult::of(server, Err(format!("{e} (release index not updated on this relay)"))),
            (None, Err(e)) => Err(format!("release index: {e}")),
            (None, Ok(per)) => match per.get(server) {
                Some(Err(e)) => Err(format!("release index: {e}")),
                // The index is written: the release is live here whatever latest.json does.
                _ => Ok(match put_manifest(app, ui, server, u).await {
                    Ok(url) => json!({ "url": url, "live": true }),
                    Err(e) => live_without_manifest(&e),
                }),
            },
        };
        emit(ui, Progress { done: true, error: r.as_ref().err().cloned(), ..Progress::new(u, server, "") });
        RelayResult::of(server, r)
    }))
    .await;
    if let Some(e) = none_ok(&out) {
        return Err(e);
    }
    let done: Vec<String> = out.iter().filter(|r| r.ok).map(|r| r.server.clone()).collect();
    let left_out = !left.is_empty();
    out.extend(left);
    out.extend(extra);
    // Skipped when Cancel came before or during it (it says so).
    let prune = auto_prune(app, left_out).await;
    if api::cancelled() {
        out.push(too_late(&format!("{} {}", u.name, u.version), &done));
    }
    out.extend(prune);
    Ok(out)
}

/// The CDN's next version: the release's update file plus what the CDN already holds. `Ok(None)`:
/// no CDN configured. With the CDN's address: what could not be kept on it.
async fn cdn_publish(app: &App, ui: &AppHandle, u: &Upload, relays: &[String], files: &[(String, &[u8])]) -> R<Option<(String, Vec<String>)>> {
    let Some((creds, base)) = app.cdn_config() else { return Ok(None) };
    let r = cdn_deploy(app, ui, u, creds, &base, relays, files).await;
    // Same events as a relay, target "CDN": the progress view and its finished list show it.
    emit(ui, Progress { done: true, error: r.as_ref().err().cloned(), ..Progress::new(u, "CDN", "") });
    r.map(|w| Some((base, w)))
}

/// `cdn-assets.json` is this PC's list, and a deploy replaces everything the CDN holds: puts into
/// `next` the files that the release indexes on `relays` name under the CDN address `base` and the
/// list lacks (published from another PC, or the list was lost). Answers what could not be kept.
/// An error, before anything is deployed, when a relay could not be asked what there is.
async fn cdn_adopt(app: &App, relays: &[String], dead: &Dead, base: &str, next: &mut cdn::Assets) -> R<Vec<String>> {
    let unknown = |errors: Vec<String>| format!("Left as it was: could not check which files it has to keep. Devices get this release from the relays. {}", errors.join("; "));
    let mut warnings = Vec::new();
    let (channels, errors) = index_channels(app, relays).await;
    if !errors.is_empty() {
        return Err(unknown(errors));
    }
    for ch in channels {
        for name in [tether_trust::release::INDEX_FILE, tether_trust::release::INDEX_V2_FILE] {
            let (live, unread) = fetch_named_indexes(app, &ch, relays, name).await?;
            if !unread.is_empty() {
                return Err(unknown(unread.into_iter().map(|(sv, e)| format!("{sv}: {e}")).collect()));
            }
            for (sv, e) in live.iter().filter_map(|(sv, i)| Some((sv, i.as_ref().err()?))) {
                warnings.push(format!("{sv}: {ch}/{name} is not signed by a trusted admin key ({e}); files only it names are no longer on the CDN"));
            }
            let Some(ix) = live.into_iter().filter_map(|(_, i)| i.ok().flatten().map(|i| i.0)).max_by_key(|i| i.serial) else { continue };
            for (key, e) in &ix.releases {
                let files = e.urls.iter().map(|u| (u, &e.sha256)).chain(e.packed.iter().flat_map(|p| p.urls.iter().map(|u| (u, &p.sha256))));
                let files: Vec<(String, &String)> = files.filter_map(|(u, h)| Some((u.strip_prefix(base).filter(|p| p.starts_with('/'))?.to_owned(), h))).collect();
                for (path, sha256) in files {
                    if next.contains_key(&path) {
                        continue;
                    }
                    let why = match fetch_file(relays, dead, &format!("/download{path}")).await {
                        Ok(Some(b)) if tether_trust::release::sha256_hex(&b) == *sha256 => {
                            next.insert(path.clone(), cdn::Asset { hash: cdn::asset_hash(&b, &path), size: b.len() as u64, group: format!("{ch}/{key}"), version: e.version.clone() });
                            continue;
                        }
                        Ok(Some(_)) => "a relay has another file of that name".to_owned(),
                        Ok(None) => "no relay has it".to_owned(),
                        Err(e) if e == api::CANCELLED => return Err(e),
                        Err(e) => e,
                    };
                    warnings.push(format!("{path} is no longer on the CDN ({why}); devices get it from the relays"));
                }
            }
        }
    }
    Ok(warnings)
}

async fn cdn_deploy(app: &App, ui: &AppHandle, u: &Upload, creds: cdn::Creds, base: &str, relays: &[String], files: &[(String, &[u8])]) -> R<Vec<String>> {
    let files: Vec<(String, &[u8])> = files.iter().map(|(f, b)| (format!("/{}/{}/{}", u.channel, u.dir, f), *b)).collect();
    let current: cdn::Assets = fs::read(app.path("cdn-assets.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut next = cdn::next_assets(&current, &format!("{}/{}", u.channel, u.dir), &u.version, &files)?;
    let relays = std::sync::Arc::new((relays.to_vec(), Dead::default()));
    let warnings = cdn_adopt(app, &relays.0, &relays.1, base, &mut next).await?;
    let new: std::sync::Arc<BTreeMap<String, Vec<u8>>> = std::sync::Arc::new(files.iter().map(|(p, b)| (p.clone(), b.to_vec())).collect());
    let (ui2, base) = (ui.clone(), Progress::new(u, "CDN", ""));
    let on: cdn::OnProgress = std::sync::Arc::new(move |step: &str, sent, total| emit(&ui2, Progress { file: step.to_owned(), sent, total, ..base.clone() }));
    cdn::deploy(api::client(cdn::API).await, cdn::API, &creds, &next, move |p: String| {
        let (new, relays) = (new.clone(), relays.clone());
        async move {
            if let Some(b) = new.get(&p) {
                return Ok(b.clone());
            }
            // An older file Cloudflare no longer has: the relays keep every release file.
            fetch_file(&relays.0, &relays.1, &format!("/download{p}")).await?.ok_or_else(|| format!("{p} is missing on every relay"))
        }
    }, on)
    .await?;
    app.write("cdn-assets.json", &serde_json::to_vec_pretty(&next).unwrap())?;
    Ok(warnings)
}

/// The sources that failed during one copy (relay, error): not asked again for its other files,
/// so a relay that stalls costs one api::STALL per copy, not one per file.
type Dead = Mutex<BTreeMap<String, String>>;

/// A release file from the first of `relays` that has it (in order; each bounded by api::QUICK to
/// the first byte and api::STALL after that), skipping those in `dead` and adding the ones that
/// fail. `Ok(None)`: every relay asked answered that it has none.
async fn fetch_file(relays: &[String], dead: &Dead, path: &str) -> R<Option<Vec<u8>>> {
    let mut errors = Vec::new();
    for sv in relays {
        if let Some(e) = dead.lock().unwrap().get(sv) {
            errors.push(format!("{sv}: {e} (not asked again)"));
            continue;
        }
        match api::file(sv, path).await {
            Ok(Some(b)) => return Ok(Some(b)),
            Ok(None) => {}
            Err(e) if e == api::CANCELLED => return Err(e),
            Err(e) => {
                errors.push(format!("{sv}: {e}"));
                dead.lock().unwrap().insert(sv.clone(), e);
            }
        }
    }
    if errors.is_empty() { Ok(None) } else { Err(format!("{path}: {}", errors.join("; "))) }
}

type LiveIndex = Option<(tether_trust::release::Index, Vec<u8>)>;

/// This PC's admin key and the ones the apps trust ([`TRUSTED_ADMIN_KEYS`]).
fn trusted_admin_keys(own: VerifyingKey, built_in: &str) -> Vec<VerifyingKey> {
    let mut keys = vec![own];
    keys.extend(built_in.split(',').filter(|k| !k.trim().is_empty()).filter_map(|k| tether_trust::key_from_b64(k).ok()).filter(|k| *k != own));
    keys
}

/// Per relay: its release index verified with `keys`, `Ok(None)` when it serves none (or cannot be
/// reached), `Err` when it serves one that no trusted key verifies.
fn open_indexes(got: Vec<(String, Option<Vec<u8>>)>, keys: &[VerifyingKey], channel: &str) -> Vec<(String, R<LiveIndex>)> {
    got.into_iter().map(|(sv, raw)| {
        let ix = raw.map(|raw| tether_trust::release::Index::open(&raw, keys, channel).map(|i| (i, raw))).transpose();
        (sv, ix)
    }).collect()
}

/// The indexes to build the next one on. A relay's index no trusted key verifies (signed with an
/// admin key this build does not list, or damaged) stops the publish: building without it would
/// drop its releases and could take a serial below the devices' floor.
fn usable_indexes(live: Vec<(String, R<LiveIndex>)>, channel: &str) -> R<Vec<(String, LiveIndex)>> {
    live.into_iter().map(|(sv, ix)| ix.map(|i| (sv.clone(), i)).map_err(|e| format!(
        "{sv} serves a release index for {channel} that no trusted admin key verifies ({e}). Publishing now would drop the releases in it. If the admin key was rotated, build Tether Manage with TETHER_ADMIN_PUB_KEY listing the keys the apps trust (docs/management.md)."
    ))).collect()
}

async fn fetch_indexes(app: &App, channel: &str, servers: &[String]) -> R<Vec<(String, R<LiveIndex>)>> {
    Ok(fetch_indexes_why(app, channel, servers).await?.0)
}

/// [`fetch_indexes`] plus the read error of each relay that did not answer (its index counts as
/// none). All relays at once, each bounded by [`api::QUICK`].
async fn fetch_indexes_why(app: &App, channel: &str, servers: &[String]) -> R<(Vec<(String, R<LiveIndex>)>, BTreeMap<String, String>)> {
    fetch_named_indexes(app, channel, servers, tether_trust::release::INDEX_FILE).await
}

/// [`fetch_indexes_why`] for the index file `name` (releases.json or releases-v2.json).
async fn fetch_named_indexes(app: &App, channel: &str, servers: &[String], name: &str) -> R<(Vec<(String, R<LiveIndex>)>, BTreeMap<String, String>)> {
    // Signed in without the keys (a read-only view): the compiled-in keys and the remembered vault key.
    let keys = app.verify_keys();
    let path = format!("/download/{channel}/{name}");
    let raw = futures_util::future::join_all(servers.iter().map(|sv| api::public_quick(sv, &path))).await;
    let mut errors = BTreeMap::new();
    let got = servers.iter().zip(raw).map(|(sv, r)| (sv.clone(), r.unwrap_or_else(|e| { errors.insert(sv.clone(), e); None }))).collect();
    Ok((open_indexes(got, &keys, channel), errors))
}

/// Every relay's release index for `channel` that a trusted admin key signed: `(server, index, raw)`.
/// For views; one that does not verify counts as none.
async fn relay_indexes(app: &App, channel: &str, servers: &[String]) -> R<Vec<(String, LiveIndex)>> {
    Ok(fetch_indexes(app, channel, servers).await?.into_iter().map(|(s, i)| (s, i.ok().flatten())).collect())
}

/// Sign the next index (the highest verified one on `servers`, changed by `change`) and put it on
/// the relays in `targets`. Serial: max(relays, this PC's last) + 1. Per target: the outcome.
/// `can_cancel`: a release publish, which stops here with [`api::CANCELLED`] when cancelled: the
/// last point before a relay publishes anything. Unless switched off ([`INDEX_V1_ONLY`]) the same
/// index with xz copies goes out as releases-v2.json too (same serial, after releases.json): `v2`
/// is the new release's v2 entry, the others are carried over from the relays' current v2.
/// Nothing is signed, noted or sent when `change` fails.
async fn publish_index(app: &App, channel: &str, servers: &[String], targets: &[String], can_cancel: bool, halt: bool, v2: Option<(String, tether_trust::release::Entry)>, change: impl FnOnce(&mut BTreeMap<String, tether_trust::release::Entry>) -> R<()>) -> R<BTreeMap<String, R<()>>> {
    let (live, unread) = fetch_indexes_why(app, channel, servers).await?;
    let live = usable_indexes(live, channel)?;
    let local_path = format!("releases/{channel}.serial");
    let local: u64 = fs::read_to_string(app.path(&local_path)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let base = live.iter().filter_map(|(_, i)| i.as_ref().map(|i| i.0.clone())).max_by_key(|i| i.serial);
    let live_path = format!("releases/{channel}.live");
    let sent = sent_serial(fs::read_to_string(app.path(&live_path)).ok().as_deref());
    let all_read = unread.is_empty() && app.servers().iter().all(|sv| servers.contains(sv));
    let stale = match stale_base(base.as_ref().map_or(0, |i| i.serial), sent, all_read, halt) {
        Stale::Refuse(e) => return Err(e),
        Stale::Warn(w) => w,
        Stale::No => String::new(),
    };
    let serial = next_serial(live.iter().filter_map(|(_, i)| i.as_ref().map(|i| i.0.serial)).chain([local]), "release index")?;
    let ix = release::next_index(base, channel, serial, api::now(), change).map_err(|e| {
        let e = none_found(e, servers.len(), unread.iter().map(|(sv, why)| format!("{sv}: not reachable ({why})")).collect());
        if stale.is_empty() { e } else { format!("{e} The newest release index read is older than the one this PC published (serial {sent}). Nothing was changed; reload Rollouts.") }
    })?;
    let doc = serde_json::to_vec(&envelope::sign(&serde_json::to_vec(&ix).unwrap(), &app.admin_key()?)).unwrap();
    let ix2 = if index_v2_on(app) {
        let (live2, _) = fetch_named_indexes(app, channel, servers, tether_trust::release::INDEX_V2_FILE).await?;
        let base2 = live2.into_iter().filter_map(|(_, i)| i.ok().flatten()).map(|i| i.0).max_by_key(|i| i.serial);
        let ix2 = release::index_v2(&ix, base2.as_ref(), v2.as_ref().map(|(k, e)| (k.as_str(), e)));
        ix2.validate()?;
        Some(ix2)
    } else {
        None
    };
    let key = app.admin_key()?;
    let doc2 = ix2.as_ref().map(|i| serde_json::to_vec(&envelope::sign(&serde_json::to_vec(i).unwrap(), &key)).unwrap());
    app.write(&local_path, serial.to_string().as_bytes())?;
    // Devices fetch `{relay}` URLs from the relay the index came from: a relay that lacks one of
    // the files keeps its old index.
    let mut paths = relay_paths(&ix);
    if let Some(i) = &ix2 {
        paths.extend(relay_paths(i));
        paths.sort();
        paths.dedup();
    }
    // A relay that did not answer the read just now is not checked or written.
    let (reached, silent): (Vec<String>, Vec<String>) = targets.iter().cloned().partition(|sv| !unread.contains_key(sv));
    let (missing, gone) = lacking(&reached, &paths).await;
    let reached: Vec<String> = reached.into_iter().filter(|sv| !gone.contains_key(sv)).collect();
    let (send, mut out) = index_targets(&reached, &missing);
    for (sv, e) in silent.into_iter().map(|sv| (sv.clone(), unread[&sv].clone())).chain(gone) {
        // After a halt on an older base: said at each relay that may hold the newer index.
        let warn = if unread.contains_key(&sv) { stale.as_str() } else { "" };
        out.insert(sv, Err(not_reachable(&e) + warn));
    }
    // A halt on an older base that every relay served: no relay to say it at, so a row of its own.
    if all_read && !stale.is_empty() {
        out.insert("Release index".into(), Err(stale.clone()));
    }
    if can_cancel && api::cancelled() {
        return Err(api::CANCELLED.into());
    }
    let path = format!("/api/admin/release/{channel}/releases.json");
    let path2 = format!("/api/admin/release/{channel}/releases-v2.json");
    let (doc, doc2) = (&doc, &doc2);
    let put = futures_util::future::join_all(send.iter().map(|sv| {
        let (path, path2) = (&path, &path2);
        async move {
            app.call_on(sv, "PUT", path, doc.clone(), "application/json").await?;
            // releases.json is live: a v2 that failed is stale there, and readers then take v1
            // (higher serial). Not an error of the release.
            if let Some(d2) = doc2 {
                if let Err(e) = app.call_on(sv, "PUT", path2, d2.clone(), "application/json").await {
                    eprintln!("{sv}: releases-v2.json not updated: {e}");
                }
            }
            Ok::<_, String>(())
        }
    }))
    .await;
    if put.iter().any(Result::is_ok) {
        // The index is live: a failed note of its serial must not report a failed publish.
        if let Err(e) = app.write(&live_path, serial.to_string().as_bytes()) {
            eprintln!("{live_path} not written: {e}");
        }
    }
    out.extend(send.into_iter().zip(put));
    Ok(out)
}

/// Per relay which of the files `paths` it lacks, and the relays that did not answer. Every relay
/// and file at once (each check bounded by api::QUICK).
async fn lacking(relays: &[String], paths: &[String]) -> (BTreeMap<String, Vec<String>>, BTreeMap<String, String>) {
    let checks = futures_util::future::join_all(relays.iter().map(|sv| futures_util::future::join_all(paths.iter().map(move |p| api::exists(sv, p))))).await;
    let mut missing = BTreeMap::new();
    let mut gone = BTreeMap::new();
    for (sv, got) in relays.iter().zip(checks) {
        let mut m = Vec::new();
        for (p, r) in paths.iter().zip(got) {
            match r {
                Ok(true) => {}
                Ok(false) => m.push(p.clone()),
                Err(e) => {
                    gone.entry(sv.clone()).or_insert(e);
                }
            }
        }
        missing.insert(sv.clone(), m);
    }
    (missing, gone)
}

/// The last serial a relay took from this PC (`releases/<channel>.live`); 0 while that file does
/// not exist: the `.serial` file is no stand-in, it is written before any relay takes the index.
fn sent_serial(live_file: Option<&str>) -> u64 {
    live_file.and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

#[derive(Debug, PartialEq)]
enum Stale {
    No,
    /// A halt goes out anyway; the text is added to the result of each relay that did not answer.
    Warn(String),
    Refuse(String),
}

/// The next index is built on the newest one read (`base`, serial 0 = none). When this PC already
/// got a newer one (`sent`) onto a relay, building on the older base would sign its releases and
/// settings again at a new serial and drop the newer one's releases and halts, so it is refused:
/// either a relay that did not answer or was left out still holds the newer index, or every relay
/// read lost it or was rolled back (restored from a backup, or replaying an older signed index).
/// A halt is the safety action and always goes to the relays that answer, with a warning.
fn stale_base(base: u64, sent: u64, all_read: bool, halt: bool) -> Stale {
    if base >= sent {
        return Stale::No;
    }
    let read = if base == 0 { "none".to_owned() } else { format!("serial {base}") };
    match (all_read, halt) {
        (false, true) => Stale::Warn(format!(" It may hold a newer release index (serial {sent}; the halt was built on the newest one read, {read}) in which this release is not halted. Halt it again when this relay answers, and check that no release is missing under Rollouts.")),
        (true, true) => Stale::Warn(format!("The relays serve an older release index ({read}) than the one this PC published (serial {sent}): a relay lost or was rolled back to an older index. The halt went out, built on the older one: check under Rollouts that no release is missing and that every earlier halt is still in place.")),
        (false, false) => Stale::Refuse(format!(
            "Not published: a relay that did not answer or was left out may hold a newer release index (serial {sent}; the newest one read has {read}). Building on the older one would drop its releases and halts. Do this again when that relay answers; if it is gone for good, take it out of the server list under Status and relays, delete releases/<channel>.live in Tether Manage's data folder and check every rollout under Rollouts after the next publish. Halt still works."
        )),
        (true, false) => Stale::Refuse(format!(
            "Not published: every relay serves an older release index ({read}) than the one this PC published (serial {sent}): a relay lost its index or was rolled back to an older one (restored from a backup, or replaying an index signed earlier). Building on it would sign its releases again past what devices have, and lift the halts of serial {sent}. Put the newest index back on the relays (download/<channel>/releases.json from a backup); if it is lost for good, delete releases/<channel>.live in Tether Manage's data folder and check every rollout under Rollouts after the next publish. Halt still works."
        )),
    }
}

/// The `/download/…` paths devices fetch from the relay that served `ix` (artifacts and packed copies).
fn relay_paths(ix: &tether_trust::release::Index) -> Vec<String> {
    let urls = ix.releases.values().flat_map(|e| e.urls.iter().chain(e.packed.iter().flat_map(|p| p.urls.iter())));
    let mut v: Vec<String> = urls.filter_map(|u| u.strip_prefix("https://{relay}").map(str::to_owned)).collect();
    v.sort();
    v.dedup();
    v
}

/// "Not found" only when every relay answered: otherwise which relays did not (`down`: "relay:
/// not reachable (why)" each) out of `total`.
fn none_found(what: String, total: usize, down: Vec<String>) -> String {
    match down.len() {
        0 => what,
        n if n == total => format!("No relay answered: {}", down.join("; ")),
        _ => format!("{what} Not checked on the relays that did not answer: {}", down.join("; ")),
    }
}

/// A relay that did not answer while its index was being updated: it may well have the files.
fn not_reachable(e: &str) -> String {
    format!("not reachable ({e}); its release index was not updated. Do this again once it answers.")
}

/// The targets that serve every file of the new index, and an error for each one that does not.
fn index_targets(targets: &[String], missing: &BTreeMap<String, Vec<String>>) -> (Vec<String>, BTreeMap<String, R<()>>) {
    let mut send = Vec::new();
    let mut skipped = BTreeMap::new();
    for sv in targets {
        match missing.get(sv).filter(|m| !m.is_empty()) {
            None => send.push(sv.clone()),
            Some(m) => {
                skipped.insert(sv.clone(), Err(format!("the relay lacks {}; not updated, use Publish to missing relays", m.join(", "))));
            }
        }
    }
    (send, skipped)
}

/// The rollout view: the highest verified index on the relays, with the ramp's percent now.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn release_index(app: State<'_, App>, channel: String) -> R<Value> {
    if !release::valid_channel(&channel) {
        return Err("invalid channel".into());
    }
    let servers = app.relays()?;
    let (live, why) = fetch_indexes_why(&app, &channel, &servers).await?;
    let relays: Vec<Value> = live.iter().map(|(s, i)| json!({ "server": s, "serial": i.as_ref().ok().and_then(Option::as_ref).map(|i| i.0.serial), "error": i.as_ref().err().or(why.get(s)) })).collect();
    let Some(ix) = live.into_iter().filter_map(|(_, i)| i.ok().flatten().map(|i| i.0)).max_by_key(|i| i.serial) else {
        return Ok(json!({ "channel": channel, "serial": null, "relays": relays, "entries": [] }));
    };
    let now = api::now();
    let entries: Vec<Value> = ix
        .releases
        .iter()
        .map(|(k, e)| {
            json!({ "key": k, "version": e.version, "percent": e.percent(now), "halted": e.halted, "security": e.security,
                "mandatory": e.mandatory, "forced": e.forced, "start": e.rollout.start, "steps": e.rollout.steps, "cdn": e.urls.len() > 1 || e.packed.as_ref().is_some_and(|p| p.urls.len() > 1) })
        })
        .collect();
    Ok(json!({ "channel": channel, "serial": ix.serial, "expires": ix.expires, "days_left": (ix.expires.saturating_sub(now)) / 86_400, "stale": ix.stale(now), "relays": relays, "entries": entries }))
}

/// Halt, resume, or restart the ramp of one release: a re-signed index (new serial). Devices see it
/// within about a minute (hbbs push) and re-check right before installing.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn release_control(app: State<'_, App>, channel: String, key: String, action: String, preset: Option<String>) -> R<Vec<RelayResult>> {
    control_release(&app, channel, key, action, preset).await
}

async fn control_release(app: &App, channel: String, key: String, action: String, preset: Option<String>) -> R<Vec<RelayResult>> {
    if !release::valid_channel(&channel) {
        return Err("invalid channel".into());
    }
    let servers = app.relays()?;
    let preset = preset.unwrap_or_default();
    let ramp = if action == "ramp" { Some(release::rollout(&preset, api::now())?) } else { None };
    let per = publish_index(app, &channel, &servers, &servers, false, action == "halt", None, |r| {
        // Not in the newest index read (an older view, a relay restored from a backup): signing that
        // index again would only lift the halts of the newer one.
        let e = r.get_mut(&key).ok_or_else(|| format!("{key} is not in the release index of {channel}."))?;
        match action.as_str() {
            "halt" => e.halted = true,
            "resume" => e.halted = false,
            "security" => e.security = true,
            _ => {
                if let Some(ramp) = ramp {
                    e.rollout = ramp;
                }
            }
        }
        Ok(())
    })
    .await?;
    let out: Vec<RelayResult> = per.into_iter().map(|(s, r)| RelayResult::of(&s, r.map(|_| Value::Null))).collect();
    if let Some(e) = none_ok(&out) {
        return Err(e);
    }
    Ok(out)
}

/// The channels with a release index on any of `servers`, and the relays that could not say.
async fn index_channels(app: &App, servers: &[String]) -> (Vec<String>, Vec<String>) {
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", "/api/admin/releases", Vec::new(), "application/json"))).await;
    let (mut channels, mut errors): (Vec<String>, Vec<String>) = Default::default();
    for (sv, r) in servers.iter().zip(got) {
        let files = r.and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).map_err(err)).unwrap_or_else(|e| {
            errors.push(format!("{sv}: {e}"));
            Vec::new()
        });
        for f in files {
            if let Some(c) = f["channel"].as_str().filter(|c| f["path"] == "releases.json" && !channels.iter().any(|x| x == c)) {
                channels.push(c.to_owned());
            }
        }
    }
    (channels, errors)
}

/// After unlocking: re-sign every channel's index that expires within 15 days (D3: clients only
/// warn after expiry, so this keeps "update information is out of date" from showing).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn release_index_refresh(app: State<'_, App>) -> R<Vec<Value>> {
    let servers = app.servers();
    let mut out = Vec::new();
    for ch in index_channels(&app, &servers).await.0 {
        let live = relay_indexes(&app, &ch, &servers).await?;
        let Some(expires) = live.iter().filter_map(|(_, i)| i.as_ref()).max_by_key(|i| i.0.serial).map(|i| i.0.expires) else { continue };
        if expires > api::now() + 15 * 86_400 {
            continue;
        }
        // One channel that cannot be re-signed now does not stop the others.
        out.push(match publish_index(&app, &ch, &servers, &servers, false, false, None, |_| Ok(())).await {
            Ok(per) => json!({ "channel": ch, "ok": per.values().all(Result::is_ok) }),
            Err(e) => json!({ "channel": ch, "ok": false, "error": e }),
        });
    }
    Ok(out)
}

/// CDN settings (secrets are never sent to the UI).
#[cfg_attr(feature = "desktop", tauri::command)]
fn cdn_state(app: State<App>) -> Value {
    let s = app.settings();
    let k = app.keys.lock().unwrap();
    json!({
        "enabled": s["cdn"]["enabled"].as_bool().unwrap_or(false),
        "base": s["cdn"]["base"].as_str().unwrap_or(""),
        "worker": s["cdn"]["worker"].as_str().unwrap_or(""),
        "credentials": k.as_ref().map(|k| k.cdn.as_ref().map(|c| c.account_id.clone())),
    })
}

/// Seal `creds` into the vault. The passphrase is checked against the vault on disk before
/// anything changes, and a failed save puts the unlocked keys back as they were.
fn cdn_store(app: &App, creds: keys::CdnCreds, pass: &str) -> R<()> {
    let on_disk = fs::read(app.path("keys.json")).map_err(err)?;
    Keys::open(&on_disk, pass).map_err(|_| "Wrong passphrase.".to_owned())?;
    let mut k = app.keys.lock().unwrap();
    let keys = k.as_mut().ok_or("Unlock the keys first.")?;
    let before = keys.cdn.replace(creds);
    let saved = keys.seal(pass).and_then(|sealed| app.write("keys.json", &sealed));
    if saved.is_err() {
        keys.cdn = before;
    }
    saved
}

/// Store the Cloudflare account API token and account id in the key vault (sealed with the
/// passphrase), from the fields or a `cf.env` file; base URL and worker name in the settings.
#[cfg_attr(feature = "desktop", tauri::command)]
fn cdn_configure(app: State<App>, enabled: bool, base: String, worker: String, account_id: Option<String>, token: Option<String>, env_file: Option<String>, passphrase: Option<String>) -> R<()> {
    let mut s = read_settings(&app.dir)?;
    if (enabled || !base.is_empty()) && (!base.starts_with("https://") || base.contains(char::is_whitespace)) {
        return Err("The CDN address must start with https://".into());
    }
    if (enabled && worker.is_empty()) || !worker.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err("Worker name: lowercase letters, digits and dashes.".into());
    }
    let creds = match (env_file.filter(|f| !f.is_empty()), account_id.filter(|a| !a.is_empty()), token.filter(|t| !t.is_empty())) {
        (Some(f), _, _) => Some(cdn::parse_env(&fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?)?),
        (None, Some(a), Some(t)) => Some((t, a)),
        _ => None,
    };
    if let Some((token, account_id)) = creds {
        let pass = passphrase.filter(|p| !p.is_empty()).ok_or("Enter the key passphrase to store the Cloudflare token.")?;
        cdn_store(&app, keys::CdnCreds { account_id, token }, &pass)?;
    }
    if enabled && app.keys.lock().unwrap().as_ref().is_some_and(|k| k.cdn.is_none()) {
        return Err("Store the Cloudflare credentials first.".into());
    }
    s["cdn"] = json!({ "enabled": enabled, "base": base.trim_end_matches('/'), "worker": worker });
    app.write("settings.json", &serde_json::to_vec_pretty(&s).unwrap())
}

/// Files in `dir` and its subfolders, two levels deep (`dist/windows/...`, `dist/macos/...`).
fn files_below(dir: &std::path::Path, depth: u8, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                files_below(&p, depth - 1, out);
            }
        } else {
            out.push(p);
        }
    }
}

/// The newest build of each app and platform in a local folder (e.g. `dist`), with the highest
/// version the relays publish on `channel` for it. `newer`: worth publishing.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn release_scan(app: State<'_, App>, folder: String, channel: String) -> R<Vec<Value>> {
    if !release::valid_channel(&channel) {
        return Err("Channel: use 1-32 lowercase letters, digits or dashes.".into());
    }
    let root = std::path::Path::new(&folder);
    if !root.is_dir() {
        return Err(format!("{folder} is not a folder."));
    }
    let mut files = Vec::new();
    files_below(root, 2, &mut files);
    let mut out = Vec::new();
    let builds = release::latest_builds(files);
    let servers = app.relays()?;
    let dirs = builds.iter().map(|((kind, platform), (version, _))| release::target(kind, platform, version).map(|t| t.0)).collect::<R<Vec<_>>>()?;
    // Every relay's latest.json of every build at once, each bounded by api::QUICK.
    let ch = channel.as_str();
    let urls: Vec<(&str, String)> = dirs.iter().flat_map(|dir| servers.iter().map(move |sv| (sv.as_str(), format!("/download/{ch}/{dir}/latest.json")))).collect();
    let mut got = futures_util::future::join_all(urls.iter().map(|(sv, p)| api::public_quick(sv, p))).await.into_iter();
    for ((kind, platform), (version, path)) in builds {
        let mut published: Option<String> = None;
        for _ in &servers {
            let Some(Ok(Some(b))) = got.next() else { continue };
            let Ok(m) = serde_json::from_slice::<release::Manifest>(&b) else { continue };
            if published.as_ref().map_or(true, |p| tether_trust::version::compare(&m.version, p) == Some(std::cmp::Ordering::Greater)) {
                published = Some(m.version);
            }
        }
        let newer = published.as_ref().map_or(true, |p| tether_trust::version::compare(&version, p) == Some(std::cmp::Ordering::Greater));
        let dmg = release::dmg_name(&version);
        let problem = ((kind, platform) == ("technician", release::MAC) && !path.with_file_name(&dmg).exists()).then(|| format!("{dmg} is missing next to it"));
        out.push(json!({ "kind": kind, "platform": platform, "version": version, "file": path.to_string_lossy(), "published": published, "newer": newer, "problem": problem }));
    }
    Ok(out)
}

/// Per channel × app × platform: the highest uploaded version and what each relay's public
/// `latest.json` publishes now.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn releases_overview(app: State<'_, App>) -> R<Value> {
    let servers = app.relays()?;
    let mut listings: Vec<Option<Vec<(String, String)>>> = Vec::new();
    let mut errors = Vec::new();
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", "/api/admin/releases", Vec::new(), "application/json"))).await;
    for (sv, r) in servers.iter().zip(got) {
        match r {
            Ok(b) => {
                let v: Vec<Value> = serde_json::from_slice(&b).unwrap_or_default();
                listings.push(Some(v.iter().filter_map(|f| Some((f["channel"].as_str()?.to_owned(), f["path"].as_str()?.to_owned()))).collect()));
            }
            Err(e) => {
                errors.push(format!("{sv}: {e}"));
                listings.push(None);
            }
        }
    }
    let latest = release::latest_versions(listings.iter().flatten().flatten().map(|(c, p)| (c.as_str(), p.as_str())));
    let mut rows = Vec::new();
    let targets = latest.into_iter().map(|(k, v)| release::target(k.1, k.2, &v).map(|t| (k, v, t))).collect::<R<Vec<_>>>()?;
    // Every relay's latest.json of every row at once, each bounded by api::QUICK.
    let urls: Vec<(&str, String)> = targets.iter().flat_map(|((channel, _, _), _, (dir, _))| servers.iter().map(move |sv| (sv.as_str(), format!("/download/{channel}/{dir}/latest.json")))).collect();
    let mut manifests = futures_util::future::join_all(urls.iter().map(|(sv, p)| api::public_quick(sv, p))).await.into_iter();
    for ((channel, kind, platform), version, (dir, name)) in targets {
        let mut relays = Vec::new();
        for (sv, listing) in servers.iter().zip(&listings) {
            let manifest = manifests.next().expect("one per relay and row");
            let published = match &manifest {
                Ok(Some(b)) => serde_json::from_slice::<release::Manifest>(b).ok().map(|m| m.version),
                _ => None,
            };
            relays.push(json!({
                "server": sv,
                "published": published,
                "has_latest": listing.as_ref().map(|l| l.iter().any(|(c, p)| c == &channel && p == &format!("{dir}/{name}"))),
                "error": manifest.err(),
            }));
        }
        rows.push(json!({ "channel": channel, "kind": kind, "platform": platform, "latest": version, "relays": relays }));
    }
    Ok(json!({ "rows": rows, "errors": errors }))
}

/// Copy a published release to the relays that do not publish it: the files come from a relay
/// whose `latest.json` has that version (signatures included, nothing is re-signed), and each
/// target gets its own manifest pointing at itself. A target behind on the release index also gets
/// the newest index, after every file that index names (other releases too) is copied to it.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn release_sync(app: State<'_, App>, ui: AppHandle, channel: String, kind: String, platform: String, version: String, skip: Option<Vec<String>>, run: Option<u64>) -> R<Vec<RelayResult>> {
    api::begin(run);
    if !release::valid_channel(&channel) || !release::valid_version(&version) {
        return Err("invalid channel or version".into());
    }
    let (dir, name) = release::target(&kind, &platform, &version)?;
    let (servers, left) = app.chosen(&skip)?;
    let mut source = None;
    let mut sources = Vec::new();
    let mut targets = Vec::new();
    let mut down = Vec::new();
    let path = format!("/download/{channel}/{dir}/latest.json");
    let got = futures_util::future::join_all(servers.iter().map(|sv| api::public_quick(sv, &path))).await;
    for (sv, m) in servers.iter().zip(got) {
        let m = match m {
            Ok(b) => b.and_then(|b| serde_json::from_slice::<release::Manifest>(&b).ok()),
            Err(e) => {
                down.push(format!("{sv}: not reachable ({e})"));
                None
            }
        };
        match m {
            Some(m) if m.version == version => {
                sources.push(sv.clone());
                source.get_or_insert((sv.clone(), m));
            }
            _ => targets.push(sv.clone()),
        }
    }
    let Some((src, m)) = source else {
        return Err(none_found(format!("No relay publishes {version} yet. Publish it with Sign and publish."), servers.len(), down));
    };
    let dead = Dead::default();
    let mut files = Vec::new();
    for f in release_files(&kind, &platform, &version, &name) {
        // From the first relay that publishes it and answers (one that failed is not asked again).
        match fetch_file(&sources, &dead, &format!("/download/{channel}/{dir}/{f}")).await? {
            Some(bytes) => files.push((f, bytes)),
            // Releases from before the release index have no gzip copy. (The releases-v2.json
            // files come along with its index, copy_index_files below.)
            None if f.ends_with(".gz") => {}
            None => return Err(format!("{src} publishes {version} but has no {f}")),
        }
    }
    let sig = String::from_utf8(files[1].1.clone()).map_err(|_| format!("{name}.sig is not text"))?;
    let packed = files.iter().find(|(f, _)| f.ends_with(".gz")).map(|(_, b)| b.clone());
    let u = Upload {
        channel,
        dir,
        platform,
        name,
        sig,
        files,
        version,
        notes: m.notes,
        mandatory: m.mandatory,
        minimum_version: m.minimum_version,
        forced: m.forced,
        pub_date: m.pub_date,
        packed,
        v2: None,
    };
    // The newest signed release index goes to the relays that lack it (the same document: relays
    // accept an identical copy), before their latest.json.
    let live = relay_indexes(&app, &u.channel, &servers).await?;
    let best = live.iter().filter_map(|(_, i)| i.as_ref()).max_by_key(|i| i.0.serial);
    // Its releases-v2.json twin (same serial), copied along when a relay has it.
    let live2 = fetch_named_indexes(&app, &u.channel, &servers, tether_trust::release::INDEX_V2_FILE).await?.0;
    let best2 = best.and_then(|b| live2.into_iter().filter_map(|(_, i)| i.ok().flatten()).find(|i| i.0.serial == b.0.serial));
    let best2 = &best2;
    let serial = |sv: &String| live.iter().find(|(s, _)| s == sv).and_then(|(_, i)| i.as_ref()).map(|i| i.0.serial);
    // Where the index's other files come from: relays with the newest index first.
    let mut order: Vec<String> = servers.clone();
    order.sort_by_key(|sv| std::cmp::Reverse(serial(sv)));
    // Every relay at once; the file uploads are bounded by api::STALL / api::ANSWER.
    let (app, ui, u, targets, order, dead) = (&*app, &ui, &u, &targets, &order, &dead);
    let out = futures_util::future::join_all(servers.iter().map(|sv| {
        let behind = best.filter(|b| serial(sv) < Some(b.0.serial));
        async move {
            if !targets.contains(sv) {
                return RelayResult::of(sv, Ok(json!({ "already": true })));
            }
            let r = async {
                upload_files(app, ui, sv, u).await?;
                if let Some((ix, _)) = behind {
                    let others: Vec<String> = order.iter().filter(|s| *s != sv).cloned().collect();
                    for ix in std::iter::once(ix).chain(best2.as_ref().map(|b| &b.0)) {
                        copy_index_files(app, ui, sv, u, ix, &others, dead).await.map_err(|e| {
                            if e == api::CANCELLED { e } else { format!("the newest release index names files this relay lacks, and they could not be copied ({e}); not published on this relay") }
                        })?;
                    }
                }
                // The last point to stop: with the index written this relay publishes the release.
                if api::cancelled() {
                    return Err(api::CANCELLED.to_owned());
                }
                if let Some((_, raw)) = behind {
                    app.call_on(sv, "PUT", &format!("/api/admin/release/{}/releases.json", u.channel), raw.clone(), "application/json").await?;
                    if let Some((_, raw2)) = best2 {
                        if let Err(e) = app.call_on(sv, "PUT", &format!("/api/admin/release/{}/releases-v2.json", u.channel), raw2.clone(), "application/json").await {
                            eprintln!("{sv}: releases-v2.json not copied: {e}");
                        }
                    }
                }
                // With the index written the release is live here whatever latest.json does.
                Ok(match put_manifest(app, ui, sv, u).await {
                    Ok(url) => json!({ "url": url, "live": behind.is_some() }),
                    Err(e) if behind.is_some() => live_without_manifest(&e),
                    Err(e) => return Err(e),
                })
            }
            .await
            .map_err(|e| if e == api::CANCELLED { format!("{e} Not published on this relay; files that already went out stay unused until the next publish or Clean up.") } else { e });
            emit(ui, Progress { done: true, error: r.as_ref().err().cloned(), ..Progress::new(u, sv, "") });
            RelayResult::of(sv, r)
        }
    }))
    .await;
    let mut out = out;
    let done: Vec<String> = out.iter().filter(|r| r.ok && r.detail.get("already").is_none()).map(|r| r.server.clone()).collect();
    out.extend(left);
    if api::cancelled() && !done.is_empty() {
        out.push(too_late(&format!("{} {}", u.name, u.version), &done));
    }
    Ok(out)
}

/// Copies to `sv` every file the release index `ix` names that `sv` lacks (with its signature),
/// from the first of `others` that has it: an index must never point devices at a missing file.
async fn copy_index_files(app: &App, ui: &AppHandle, sv: &str, u: &Upload, ix: &tether_trust::release::Index, others: &[String], dead: &Dead) -> R<()> {
    let paths = relay_paths(ix);
    let have = futures_util::future::join_all(paths.iter().map(|p| api::exists(sv, p))).await;
    let key = app.admin_key()?;
    for (p, h) in paths.iter().zip(have) {
        if h.map_err(|e| format!("could not check {p}: {e}"))? {
            continue;
        }
        let sig = format!("{p}.sig");
        // A packed copy (.gz) has no signature of its own.
        let wanted = if p.ends_with(".gz") { vec![p.as_str()] } else { vec![p.as_str(), sig.as_str()] };
        for f in wanted {
            let bytes = match fetch_file(others, dead, f).await? {
                Some(b) => b,
                None if f.ends_with(".sig") => continue,
                None => return Err(format!("{f} is on no other relay")),
            };
            let ct = if f.ends_with(".sig") { "text/plain" } else { "application/octet-stream" };
            let pr = Progress { total: bytes.len() as u64, ..Progress::new(u, sv, f.rsplit('/').next().unwrap_or(f)) };
            emit(ui, pr.clone());
            let ui = ui.clone();
            api::admin_upload(sv, &key, &format!("/api/admin/release{}", &f["/download".len()..]), bytes, ct, move |sent| emit(&ui, Progress { sent, ..pr.clone() })).await?;
        }
    }
    Ok(())
}

// ---- release clean-up (docs/release-cleanup.md) ----

/// One version of one release folder, as the prune endpoint names it.
#[derive(Deserialize, Serialize, Clone, PartialEq, Debug)]
struct PruneVer {
    channel: String,
    /// `<app>/<platform>`
    dir: String,
    version: String,
}

/// Older versions kept besides the published one (Releases › Clean up; decision 2026-11-07: 2).
fn prune_keep(app: &App, keep: Option<usize>) -> usize {
    keep.or_else(|| app.settings()["prune"]["keep"].as_u64().map(|k| k as usize)).unwrap_or(tether_trust::release::PRUNE_KEEP).min(tether_trust::release::PRUNE_KEEP_MAX)
}

/// Every version the CDN holds (`cdn-assets.json`): the next CDN deploy re-reads them from a relay.
fn cdn_pins(assets: &cdn::Assets) -> Vec<PruneVer> {
    let mut out: Vec<PruneVer> = Vec::new();
    for a in assets.values() {
        let Some((channel, dir)) = a.group.split_once('/') else { continue };
        let v = PruneVer { channel: channel.into(), dir: dir.into(), version: a.version.clone() };
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

fn prune_error(e: String) -> String {
    if e.contains("HTTP 404") {
        "This relay cannot clean up releases yet: update its tether-api first.".into()
    } else {
        e
    }
}

/// The relays' plans merged per channel/folder/version. A version is offered for deletion only
/// when every relay that has it would drop it (one relay's protection wins).
fn merge_plans(keep: usize, plans: &[(String, Value)]) -> Value {
    let mut groups: BTreeMap<(String, String), (BTreeMap<String, Value>, Vec<Value>)> = BTreeMap::new();
    let mut serials: BTreeMap<String, Vec<Option<u64>>> = BTreeMap::new();
    for (server, plan) in plans {
        for g in plan["groups"].as_array().into_iter().flatten() {
            let (Some(ch), Some(dir)) = (g["channel"].as_str(), g["dir"].as_str()) else { continue };
            serials.entry(ch.to_owned()).or_default().push(g["index_serial"].as_u64());
            let (versions, published) = groups.entry((ch.into(), dir.into())).or_default();
            published.push(json!({ "server": server, "version": g["published"] }));
            for state in ["keep", "drop"] {
                for v in g[state].as_array().into_iter().flatten() {
                    let Some(ver) = v["version"].as_str() else { continue };
                    let e = versions.entry(ver.to_owned()).or_insert_with(|| json!({ "version": ver, "files": v["files"], "bytes": v["bytes"], "why": [], "relays": {} }));
                    e["relays"][server] = json!(state);
                    for w in v["why"].as_array().into_iter().flatten() {
                        let why = e["why"].as_array_mut().expect("array");
                        if !why.contains(w) {
                            why.push(w.clone());
                        }
                    }
                }
            }
        }
    }
    let (mut n, mut files, mut bytes, mut kept) = (0u64, 0u64, 0u64, 0u64);
    let groups: Vec<Value> = groups
        .into_iter()
        .map(|((channel, dir), (versions, published))| {
            let mut vs: Vec<Value> = versions.into_values().collect();
            for v in &mut vs {
                let offer = v["relays"].as_object().is_some_and(|r| r.values().all(|s| s == "drop"));
                v["offer"] = json!(offer);
                if offer {
                    n += 1;
                    files += v["files"].as_array().map_or(0, |f| f.len() as u64);
                    bytes += v["bytes"].as_u64().unwrap_or(0);
                } else {
                    kept += 1;
                }
            }
            vs.sort_by(|a, b| tether_trust::version::compare(b["version"].as_str().unwrap_or(""), a["version"].as_str().unwrap_or("")).unwrap_or(std::cmp::Ordering::Equal));
            json!({ "channel": channel, "dir": dir, "published": published, "versions": vs })
        })
        .collect();
    let index_differs = serials.values().any(|s| s.iter().any(|x| *x != s[0]));
    json!({ "keep": keep, "relays": plans.iter().map(|p| &p.0).collect::<Vec<_>>(), "index_differs": index_differs, "groups": groups,
        "offer": { "versions": n, "files": files, "bytes": bytes }, "kept_versions": kept })
}

/// Dry run on every relay (pins: every CDN version), merged over the relays that answered.
/// `blocked` lists the ones that did not (server, error); while there is one, nothing is offered:
/// a version is deleted only when every relay that has it would drop it, and a silent relay's
/// plan is unknown (docs/release-cleanup.md §4.4). No relay answered: an error.
async fn prune_plan(app: &App, keep: usize) -> R<(Value, Vec<PruneVer>)> {
    let assets: cdn::Assets = fs::read(app.path("cdn-assets.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let pin = cdn_pins(&assets);
    let body = serde_json::to_vec(&json!({ "dry_run": true, "keep": keep, "pin": pin })).unwrap();
    let mut plans = Vec::new();
    let servers = app.relays()?;
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "POST", "/api/admin/releases/prune", body.clone(), "application/json"))).await;
    let mut blocked = Vec::new();
    for (sv, out) in servers.into_iter().zip(got) {
        match out {
            Ok(out) => plans.push((sv, serde_json::from_slice::<Value>(&out).map_err(err)?)),
            Err(e) => blocked.push(json!({ "server": sv, "error": prune_error(e) })),
        }
    }
    if plans.is_empty() {
        return Err(blocked.iter().map(|b| format!("{}: {}", b["server"].as_str().unwrap_or(""), b["error"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("; "));
    }
    let mut plan = merge_plans(keep, &plans);
    if !blocked.is_empty() {
        withhold(&mut plan);
    }
    plan["blocked"] = json!(blocked);
    Ok((plan, pin))
}

/// Nothing offered: what the relays that answered would delete stays visible, unticked.
fn withhold(plan: &mut Value) {
    for g in plan["groups"].as_array_mut().into_iter().flatten() {
        for v in g["versions"].as_array_mut().into_iter().flatten() {
            if v["offer"] == true {
                v["offer"] = json!(false);
                v["withheld"] = json!(true);
            }
        }
    }
    plan["offer"] = json!({ "versions": 0, "files": 0, "bytes": 0 });
}

/// Per relay, why nothing was deleted while `blocked` (from [`prune_plan`]) does not answer.
fn prune_blocked(servers: &[String], blocked: &[Value]) -> Vec<RelayResult> {
    let silent: Vec<&str> = blocked.iter().filter_map(|b| b["server"].as_str()).collect();
    servers.iter().map(|sv| {
        let e = match blocked.iter().find(|b| b["server"] == sv.as_str()) {
            Some(b) => format!("not reachable ({}); nothing deleted", b["error"].as_str().unwrap_or("")),
            None => format!("nothing deleted: {} does not answer, and a version is only deleted when every relay that has it would drop it", silent.join(", ")),
        };
        RelayResult::of(sv, Err(e))
    }).collect()
}

/// The versions a merged plan offers.
fn offered(plan: &Value) -> Vec<PruneVer> {
    let mut out = Vec::new();
    for g in plan["groups"].as_array().into_iter().flatten() {
        for v in g["versions"].as_array().into_iter().flatten().filter(|v| v["offer"] == true) {
            out.push(PruneVer { channel: g["channel"].as_str().unwrap_or("").into(), dir: g["dir"].as_str().unwrap_or("").into(), version: v["version"].as_str().unwrap_or("").into() });
        }
    }
    out
}

/// Execute on every relay: each recomputes its plan and deletes only what it still would drop.
async fn prune_execute(app: &App, keep: usize, pin: &[PruneVer], delete: &[PruneVer]) -> Vec<RelayResult> {
    let body = serde_json::to_vec(&json!({ "dry_run": false, "keep": keep, "pin": pin, "delete": delete })).unwrap();
    let servers = app.servers();
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "POST", "/api/admin/releases/prune", body.clone(), "application/json"))).await;
    servers.iter().zip(got).map(|(sv, r)| RelayResult::of(sv, r.map_err(prune_error).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(err)))).collect()
}

#[cfg_attr(feature = "desktop", tauri::command)]
async fn release_prune_plan(app: State<'_, App>, keep: Option<usize>) -> R<Value> {
    app.admin_key()?;
    Ok(prune_plan(&app, prune_keep(&app, keep)).await?.0)
}

/// Deletes the reviewed versions (`delete`, ticked in the sheet) on every relay.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn release_prune(app: State<'_, App>, keep: Option<usize>, delete: Vec<PruneVer>) -> R<Vec<RelayResult>> {
    let keep = prune_keep(&app, keep);
    let (plan, pin) = prune_plan(&app, keep).await?;
    if let Some(b) = plan["blocked"].as_array().filter(|b| !b.is_empty()) {
        return Ok(prune_blocked(&app.servers(), b));
    }
    // Only what the plan computed just now offers: the sheet's list is a request, not the rule.
    let delete = still_offered(delete, &offered(&plan));
    let out = prune_execute(&app, keep, &pin, &delete).await;
    if let Some(e) = none_ok(&out) {
        return Err(e);
    }
    Ok(out)
}

fn still_offered(delete: Vec<PruneVer>, offered: &[PruneVer]) -> Vec<PruneVer> {
    delete.into_iter().filter(|d| offered.contains(d)).collect()
}

/// Setting "Clean up after each publish": the merged plan's offer, executed without a prompt.
/// One result line "Cleanup" for the publish sheet. `left_out`: the publish left relays out; they
/// get no request, and like a silent relay that blocks a clean-up, nothing is deleted anywhere.
async fn auto_prune(app: &App, left_out: bool) -> Option<RelayResult> {
    if app.settings()["prune"]["auto"].as_bool() != Some(true) {
        return None;
    }
    const CANCELLED: &str = "skipped: Cancel was pressed, so no old versions were deleted. The release stays live; use Clean up later.";
    if api::cancelled() {
        return Some(RelayResult::of("Cleanup", Err(CANCELLED.into())));
    }
    if left_out {
        return Some(RelayResult::of("Cleanup", Err("skipped: relays were left out of this publish, so nothing was deleted anywhere. Use Clean up once every relay answers.".into())));
    }
    let keep = prune_keep(app, None);
    let r: R<Value> = async {
        // The plan only reads: a Cancel ends it at once, and nothing is deleted after a Cancel.
        let (plan, pin) = api::cancellable(prune_plan(app, keep)).await.map_err(|e| if e == api::CANCELLED { CANCELLED.to_owned() } else { e })?;
        if api::cancelled() {
            return Err(CANCELLED.into());
        }
        if let Some(b) = plan["blocked"].as_array().filter(|b| !b.is_empty()) {
            let who: Vec<String> = b.iter().map(|b| format!("{} ({})", b["server"].as_str().unwrap_or(""), b["error"].as_str().unwrap_or(""))).collect();
            return Err(format!("skipped: {} does not answer, so nothing was deleted anywhere", who.join(", ")));
        }
        let delete = offered(&plan);
        if delete.is_empty() {
            return Ok(json!({ "published": ["Cleanup: nothing to delete"] }));
        }
        let out = prune_execute(app, keep, &pin, &delete).await;
        let failed: Vec<String> = out.iter().filter(|r| !r.ok).map(|r| format!("{}: {}", r.server, r.error.as_deref().unwrap_or(""))).collect();
        if !failed.is_empty() {
            return Err(failed.join("; "));
        }
        let freed = out.iter().filter_map(|r| r.detail["freed_bytes"].as_u64()).max().unwrap_or(0);
        Ok(json!({ "published": [format!("Cleanup: {} old versions deleted, {:.1} MB freed per relay (keep {keep})", delete.len(), freed as f64 / 1e6)] }))
    }
    .await;
    Some(RelayResult::of("Cleanup", r))
}

// ---- download page ----

#[cfg_attr(feature = "desktop", tauri::command)]
async fn page_render(app: State<'_, App>, title: String, intro: String, technician: bool, customer: bool, skip: Option<Vec<String>>) -> R<String> {
    render_page(&app, &title, &intro, technician, customer, &skip).await
}

async fn render_page(app: &App, title: &str, intro: &str, technician: bool, customer: bool, skip: &Option<Vec<String>>) -> R<String> {
    let servers = app.chosen(skip)?.0;
    const OS: [(&str, &str, &str); 2] = [("windows", "Windows", release::WINDOWS), ("macos", "macOS", release::MAC)];
    const APPS: [(&str, &str); 2] = [("technician", "Tether for technicians"), ("customer", "Tether Quick Support")];
    let path = |kind: &str, platform: &str| format!("/download/stable/{kind}/{platform}/latest.json");
    // Every read at once (the index and each latest.json on every relay), each bounded by
    // api::QUICK: one silent relay costs one QUICK, not one per read.
    let reads = OS.iter().flat_map(|(_, _, p)| APPS.iter().map(move |(k, _)| (*k, *p))).flat_map(|(k, p)| servers.iter().map(move |sv| (sv, path(k, p))));
    let (indexes, got) = futures_util::future::join(relay_indexes(app, "stable", &servers), futures_util::future::join_all(reads.map(|(sv, p)| async move { api::public_quick(sv, &p).await }))).await;
    // Halt changes only the signed index, not latest.json.
    let ix = indexes?.into_iter().filter_map(|(_, i)| i.map(|i| i.0)).max_by_key(|i| i.serial);
    let mut got = got.into_iter();
    let mut halted = vec![];
    let mut stored = None;
    let mut sections = vec![];
    for (id, name, platform) in OS {
        let mut offers = vec![];
        for (kind, label) in APPS {
            // This manifest on every relay, in relay order (the order of `reads`).
            let mine: Vec<_> = got.by_ref().take(servers.len()).collect();
            if !(if kind == "technician" { technician } else { customer }) {
                continue;
            }
            let path = path(kind, platform);
            // The first relay in list order that answered.
            let m: Option<Value> = match first_answer(&servers, mine)? {
                Some(b) => Some(serde_json::from_slice(&b).map_err(|_| format!("{path} is not valid JSON"))?),
                None => None,
            };
            let mut version = m.as_ref().and_then(|m| m["version"].as_str()).unwrap_or("?").to_owned();
            // The updater artifact latest.json points at; uploaded before latest.json by
            // release_publish, so it exists when the manifest does.
            let mut artifact = m.as_ref().and_then(|m| published_artifact(m, kind, platform));
            if let Some(e) = halted_entry(ix.as_ref(), kind, platform, &version) {
                if stored.is_none() {
                    stored = Some(stable_files(app, &servers).await?);
                }
                match older_release(stored.as_deref().unwrap_or_default(), kind, platform, e) {
                    Some((v, a)) => (version, artifact) = (v, Some(a)),
                    None => {
                        halted.push(format!("{label} {version} ({name})"));
                        continue;
                    }
                }
            }
            let detail = match (kind, platform) {
                ("technician", release::WINDOWS) => format!("Windows installer · version {version}"),
                ("technician", _) => format!("Disk image for Apple silicon and Intel · version {version}"),
                (_, release::WINDOWS) => "Windows · no installation needed · run it when support asks you to".to_owned(),
                _ => "Mac · no installation needed · unzip and open it when support asks you to".to_owned(),
            };
            let href = page_files(kind, platform, &version, artifact.as_deref());
            offers.push(release::Offer { label, detail, href });
        }
        sections.push(release::OsSection { id, name, offers });
    }
    if !halted.is_empty() {
        return Err(format!("{} halted in the stable release index, and the relays have no older version to offer instead. Private links of custom apps are affected too. Publish the version before it again, or a newer one, then publish the download page.", halted.join(", ") + if halted.len() > 1 { " are" } else { " is" }));
    }
    if sections.iter().flat_map(|s| &s.offers).all(|o| o.href.is_none()) {
        return Err("There is no stable release of the offered apps yet. Publish one first.".into());
    }
    Ok(release::download_page(title, intro, &sections))
}

/// The release files (`<app>/<platform>/<file>`) of channel stable on each of `servers`, without
/// those of versions the relay never offers instead of a halted one (`held`).
async fn stable_files(app: &App, servers: &[String]) -> R<Vec<Vec<String>>> {
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", "/api/admin/releases", Vec::new(), "application/json"))).await;
    servers.iter().zip(got).map(|(sv, r)| {
        let list = r.and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).map_err(err)).map_err(|e| format!("{sv}: {e}"))?;
        Ok(list.iter().filter(|f| f["channel"] == "stable" && f["held"] != true).filter_map(|f| f["path"].as_str().map(str::to_owned)).collect())
    }).collect()
}

/// The newest version below the halted release `e` whose download every relay has (`stored`), and
/// its artifact: what `/q/` links serve meanwhile (tether-api `customer_release`).
fn older_release(stored: &[Vec<String>], kind: &str, platform: &str, e: &tether_trust::release::Entry) -> Option<(String, String)> {
    use tether_trust::version::{below_minimum, compare};
    let dir = format!("{kind}/{platform}/");
    let versions = stored.first()?.iter().filter_map(|f| tether_trust::release::build_of(f.strip_prefix(&dir)?).map(|b| b.2));
    let v = versions
        .filter(|v| compare(v, &e.version).is_some_and(|o| o.is_lt()) && !below_minimum(v, &e.minimum_version))
        .filter(|v| {
            let name = release::target(kind, platform, v).map(|t| t.1).ok();
            page_files(kind, platform, v, name.as_deref()).is_some_and(|href| stored.iter().all(|files| files.iter().any(|f| href.strip_prefix("/download/stable/") == Some(f))))
        })
        .max_by(|a, b| compare(a, b).unwrap_or(std::cmp::Ordering::Equal))?;
    let name = release::target(kind, platform, &v).ok()?.1;
    Some((v, name))
}

/// The artifact file name in a relay's `latest.json`, only when it is exactly the name Manage
/// publishes for that app, platform and version: the manifest is unsigned, and the name goes into
/// the page's links and its copy-paste PowerShell command.
fn published_artifact(m: &Value, kind: &str, platform: &str) -> Option<String> {
    let version = m["version"].as_str().filter(|v| release::valid_version(v))?;
    let name = m["platforms"][platform]["url"].as_str()?.rsplit('/').next()?;
    (release::target(kind, platform, version).ok()?.1 == name).then(|| name.to_owned())
}

/// The first answer in relay order (a 404 is an answer: `None`); every relay's error when none answered.
fn first_answer(servers: &[String], got: Vec<R<Option<Vec<u8>>>>) -> R<Option<Vec<u8>>> {
    let mut errors = Vec::new();
    for (sv, r) in servers.iter().zip(got) {
        match r {
            Ok(b) => return Ok(b),
            Err(e) => errors.push(format!("{sv}: {e}")),
        }
    }
    Err(errors.join("; "))
}

/// The signed index's entry of `kind/platform` when it halts `version`.
fn halted_entry<'a>(ix: Option<&'a tether_trust::release::Index>, kind: &str, platform: &str, version: &str) -> Option<&'a tether_trust::release::Entry> {
    ix.and_then(|i| i.releases.get(&release::index_key(kind, platform))).filter(|e| e.halted && e.version == version)
}

/// The primary download of a release and the files that belong to it ("More files").
fn page_files(kind: &str, platform: &str, version: &str, artifact: Option<&str>) -> Option<String> {
    let at = |f: &str| format!("/download/stable/{kind}/{platform}/{f}");
    match artifact {
        None => None,
        // Mac technician: the disk image is the download (the updater archive is for updates).
        Some(_) if (kind, platform) == ("technician", release::MAC) => Some(at(&release::dmg_name(version))),
        Some(a) => Some(at(a)),
    }
}

#[cfg_attr(feature = "desktop", tauri::command)]
async fn page_publish(app: State<'_, App>, html: String, skip: Option<Vec<String>>) -> R<Vec<RelayResult>> {
    publish_page(&app, html, skip).await
}

/// The release files (`/download/…`) a page links on the relay that serves it: relative links, and
/// absolute ones that name one of `relays`.
fn page_links(html: &str, relays: &[String]) -> Vec<String> {
    let end = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | '\\' | '`' | '=' | ',' | ';');
    let mut out: Vec<String> = Vec::new();
    for (at, _) in html.match_indices("/download/") {
        let start = html[..at].rfind(end).map_or(0, |i| i + html[i..].chars().next().map_or(1, char::len_utf8));
        let base = &html[start..at];
        if !base.is_empty() && !relays.iter().any(|r| r == base) {
            continue;
        }
        let path = html[at..].split(|c| end(c) || matches!(c, '?' | '#' | '&')).next().unwrap_or_default().to_owned();
        if path.rsplit('/').next().is_some_and(|f| f.contains('.')) && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// A relay that lacks a file the page links keeps its page: its visitors would get dead links.
async fn publish_page(app: &App, html: String, skip: Option<Vec<String>>) -> R<Vec<RelayResult>> {
    let (chosen, left) = app.chosen(&skip)?;
    let (missing, gone) = lacking(&chosen, &page_links(&html, &app.servers())).await;
    let kept: Vec<RelayResult> = chosen.iter().filter_map(|sv| {
        let why = match (gone.get(sv), missing.get(sv).filter(|m| !m.is_empty())) {
            (Some(e), _) => format!("not reachable ({e}); the page was not updated there. Publish it again once the relay answers."),
            (None, Some(m)) => format!("the relay lacks {}; the page was not updated there. Use Publish to missing relays under Releases, then publish the page again.", m.join(", ")),
            _ => return None,
        };
        Some(RelayResult::of(sv, Err(why)))
    }).collect();
    let servers: Vec<String> = chosen.into_iter().filter(|sv| !kept.iter().any(|r| &r.server == sv)).collect();
    let mut out = app.fan_out_to(&servers, "PUT", "/api/admin/download-page", html.into_bytes(), "text/html; charset=utf-8").await;
    out.extend(kept);
    match none_ok(&out) {
        Some(e) => Err(e),
        None => Ok({
            out.extend(left);
            out
        }),
    }
}

/// What a custom page template can show (docs/download-page.md): every release in the highest
/// verified (signed) stable index, keyed `kind/platform`. For the macOS technician app the page
/// offers the disk image, which is not in the index: its size and SHA-256 come from the first
/// relay's copy (a missing one leaves the release out).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn page_data(app: State<'_, App>, skip: Option<Vec<String>>) -> R<Value> {
    let servers = app.chosen(&skip)?.0;
    let live = relay_indexes(&app, "stable", &servers).await?;
    let mut out = serde_json::Map::new();
    let Some(ix) = live.into_iter().filter_map(|(_, i)| i.map(|i| i.0)).max_by_key(|i| i.serial) else { return Ok(Value::Object(out)) };
    for (key, e) in ix.releases.iter().filter(|(_, e)| !e.halted) {
        let (mut file, mut size, mut sha256, mut cdn_url) = (e.file.clone(), e.size, e.sha256.clone(), (e.urls.len() > 1).then(|| e.urls[0].clone()));
        if key == &release::index_key("technician", release::MAC) {
            file = release::dmg_name(&e.version);
            let Some((n, h)) = dmg_facts(&servers, &file).await? else { continue };
            (size, sha256, cdn_url) = (n, h, None);
        }
        out.insert(key.clone(), json!({ "version": e.version, "file": file, "size": size, "sha256": sha256, "notes": e.notes,
            "minimum_version": e.minimum_version, "mandatory": e.mandatory, "date": e.rollout.start, "cdn_url": cdn_url }));
    }
    Ok(Value::Object(out))
}

/// Size and SHA-256 of a disk image (not in the signed index): downloaded from the first relay in
/// list order that sends it, each try bounded ([`api::QUICK`] to start, [`api::DMG`] in all). File
/// names carry the version, so one download per version and session.
async fn dmg_facts(servers: &[String], file: &str) -> R<Option<(u64, String)>> {
    static SEEN: Mutex<BTreeMap<String, (u64, String)>> = Mutex::new(BTreeMap::new());
    if let Some(f) = SEEN.lock().unwrap().get(file) {
        return Ok(Some(f.clone()));
    }
    let path = format!("/download/stable/technician/{}/{file}", release::MAC);
    let mut errors = Vec::new();
    for sv in servers {
        match api::public_download(sv, &path, api::DMG).await {
            Ok(Some(b)) => {
                let f = (b.len() as u64, tether_trust::release::sha256_hex(&b));
                SEEN.lock().unwrap().insert(file.to_owned(), f.clone());
                return Ok(Some(f));
            }
            Ok(None) => {}
            Err(e) => errors.push(format!("{sv}: {e}")),
        }
    }
    if errors.len() == servers.len() {
        return Err(errors.join("; "));
    }
    Ok(None)
}

/// Uploaded page templates: every version is kept as `page-templates/<millis>-<name>.html`.
const PAGE_TEMPLATES: &str = "page-templates";
const PAGE_TEMPLATE_MAX: usize = 512 << 10;

fn template_file_ok(f: &str) -> bool {
    (6..=100).contains(&f.len()) && f.ends_with(".html") && !f.starts_with('.') && f.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn template_file_name(millis: u128, name: &str) -> String {
    let stem: String = name.trim_end_matches(".html").trim_end_matches(".htm").chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(60).collect();
    format!("{millis}-{}.html", if stem.is_empty() { "template".into() } else { stem })
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn page_template_save(app: State<App>, name: String, html: String) -> R<String> {
    if html.len() > PAGE_TEMPLATE_MAX {
        return Err("The template is larger than 512 KiB (the relay's page limit).".into());
    }
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    let file = template_file_name(millis, &name);
    app.write(&format!("{PAGE_TEMPLATES}/{file}"), html.as_bytes())?;
    Ok(file)
}

/// Stored templates, newest first: `{file, size}` (the file name starts with the save time).
#[cfg_attr(feature = "desktop", tauri::command)]
fn page_template_list(app: State<App>) -> Vec<Value> {
    let mut v: Vec<(String, u64)> = fs::read_dir(app.path(PAGE_TEMPLATES))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok().filter(|f| template_file_ok(f))?, e.metadata().ok()?.len())))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|(file, size)| json!({ "file": file, "size": size })).collect()
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn page_template_read(app: State<App>, file: String) -> R<String> {
    if !template_file_ok(&file) {
        return Err("invalid template name".into());
    }
    fs::read_to_string(app.path(&format!("{PAGE_TEMPLATES}/{file}"))).map_err(|_| format!("The stored template {file} is missing or not UTF-8."))
}

/// Why `file` must stay: it is what the published download page is built from (the page is rebuilt
/// from it after every stable release). Standard design: every template may go.
fn template_in_use(settings: &Value, file: &str) -> Option<&'static str> {
    (settings["page_design"] == "custom" && settings["page_template"] == file)
        .then_some("The published download page uses this template. Publish another template or the Standard design first.")
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn page_template_delete(app: State<App>, file: String) -> R<()> {
    if !template_file_ok(&file) {
        return Err("invalid template name".into());
    }
    if let Some(why) = template_in_use(&app.settings(), &file) {
        return Err(why.into());
    }
    match fs::remove_file(app.path(&format!("{PAGE_TEMPLATES}/{file}"))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
        _ => Ok(()),
    }
}

// ---- custom apps ----

/// Local copy of a custom app (the relay list has no logo or settings): `custom/<id>.json`.
#[derive(Serialize, Deserialize)]
struct CustomLocal {
    profile: CustomProfile,
    token: String,
    expires: u64,
    channel: String,
    /// Revoked here, but not yet on every relay.
    #[serde(default)]
    revoked: bool,
}

#[derive(Deserialize)]
struct CustomArgs {
    /// `None`: create a new app.
    id: Option<String>,
    name: String,
    accent: String,
    welcome: String,
    logo_png: String,
    layer: Layer,
    channel: String,
    /// Link valid for this many days from now (1-366).
    days: u64,
    /// Issue a new token: the old link stops working.
    new_link: bool,
}

/// Random custom app id, `[a-z0-9]{16}` (fits `CustomProfile::validate`).
fn new_custom_id() -> String {
    custom::new_token().to_ascii_lowercase().chars().filter(char::is_ascii_alphanumeric).take(16).collect()
}

fn custom_expiry(now: u64, days: u64) -> R<u64> {
    if !(1..=366).contains(&days) {
        return Err("The link can be valid for 1 to 366 days.".into());
    }
    Ok(now + days * 86_400)
}

/// The `PUT /api/admin/custom/<id>` body (docs/api.md, "Custom apps").
fn custom_body(p: &CustomProfile, key: &SigningKey, token: &str, expires: u64, channel: &str) -> R<Value> {
    if let Some(id) = p.layer.keys().find(|id| id.starts_with("health.")) {
        return Err(format!("A custom app cannot set {id}: its signed profile has no serial and cannot be revoked. Set the health monitoring agent in the policy (Policy, Health monitoring)."));
    }
    p.validate()?;
    let doc = envelope::sign(&serde_json::to_vec(p).unwrap(), key);
    Ok(json!({ "profile": doc, "token": token, "expires": expires, "channel": channel }))
}

/// Create (no id) or update a custom app on every relay. Updating keeps the link unless `new_link`.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn custom_save(app: State<'_, App>, args: CustomArgs, skip: Option<Vec<String>>) -> R<Value> {
    let a = args;
    if !release::valid_channel(&a.channel) {
        return Err("Channel: use 1-32 lowercase letters, digits or dashes.".into());
    }
    let now = api::now();
    let expires = custom_expiry(now, a.days)?;
    let existing = a.id.as_deref().and_then(|id| app.custom_local(id));
    if a.id.is_some() && existing.is_none() {
        return Err("This custom app was created on another PC; its settings are not here. Revoke it and create a new one.".into());
    }
    let id = a.id.unwrap_or_else(new_custom_id);
    let token = match existing {
        Some(e) if !a.new_link && !e.revoked => e.token,
        _ => custom::new_token(),
    };
    let profile = CustomProfile { id: id.clone(), name: a.name.trim().to_owned(), accent: a.accent.trim().to_owned(), welcome: a.welcome.trim().to_owned(), logo_png: a.logo_png, layer: a.layer, issued_at: now, ..Default::default() };
    let body = custom_body(&profile, &app.admin_key()?, &token, expires, &a.channel)?;
    let (servers, left) = app.chosen(&skip)?;
    let mut results = app.fan_out_to(&servers, "PUT", &format!("/api/admin/custom/{id}"), serde_json::to_vec(&body).unwrap(), "application/json").await;
    if let Some(e) = none_ok(&results) {
        return Err(e);
    }
    results.extend(left);
    let link = format!("{}/q/{token}", results.iter().find(|r| r.ok).map_or("", |r| r.server.as_str()));
    let local = CustomLocal { profile, token, expires, channel: a.channel, revoked: false };
    app.write(&format!("custom/{id}.json"), &serde_json::to_vec_pretty(&local).unwrap())?;
    Ok(json!({ "id": id, "link": link, "relays": results }))
}

/// What a relay lists of a custom app (`GET /api/admin/custom`).
#[derive(Deserialize, Clone)]
struct CustomRow {
    id: String,
    name: String,
    token: String,
    expires: u64,
    channel: String,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    last_download: Option<u64>,
}

/// One custom app over all relays (`lists`: per relay its rows, `None`: it did not answer) and this
/// PC's copy. What counts is this copy, unless a relay took another link after it was saved here
/// (another PC changed the app); without a copy the newest link. `relays` says per relay: `ok`,
/// `missing`, `old-link`, `differs` (expiry, channel or name), `still-active` (revoked here) or
/// `unknown`; `behind`: the relays "Bring up to date" would write to.
fn custom_view(id: &str, lists: &[(String, Option<Vec<CustomRow>>)], local: Option<&CustomLocal>, now: u64) -> Value {
    let on = |l: &Option<Vec<CustomRow>>| l.as_ref().and_then(|l| l.iter().find(|r| r.id == id)).cloned();
    let rows: Vec<CustomRow> = lists.iter().filter_map(|(_, l)| on(l)).collect();
    let newest = rows.iter().max_by_key(|r| r.created).cloned();
    let mine = local.filter(|l| newest.as_ref().is_none_or(|n| n.token == l.token || n.created <= l.profile.issued_at));
    let revoked = mine.is_some_and(|l| l.revoked);
    let want = match (mine, newest) {
        (Some(l), n) => CustomRow { id: id.into(), name: l.profile.name.clone(), token: l.token.clone(), expires: l.expires, channel: l.channel.clone(), created: n.map_or(l.profile.issued_at, |n| n.created), downloads: 0, last_download: None },
        (None, Some(n)) => n,
        (None, None) => return Value::Null,
    };
    let same = |r: &CustomRow| (&r.token, r.expires, &r.channel, &r.name) == (&want.token, want.expires, &want.channel, &want.name);
    let relays: Vec<(&String, &str)> = lists.iter().map(|(sv, l)| (sv, match (l, on(l)) {
        (None, _) => "unknown",
        (_, None) if revoked => "ok",
        (_, Some(_)) if revoked => "still-active",
        (_, None) => "missing",
        (_, Some(r)) if r.token != want.token => "old-link",
        (_, Some(r)) if !same(&r) => "differs",
        _ => "ok",
    })).collect();
    let status = if rows.is_empty() { "not-on-relay" } else if revoked { "revoked" } else if want.expires <= now { "expired" } else { "active" };
    // An expired app has to be extended (edited), a relay takes no past expiry.
    let fixable = mine.is_some() && matches!(status, "active" | "revoked");
    let behind: Vec<&String> = relays.iter().filter(|(_, s)| fixable && !matches!(*s, "ok" | "unknown")).map(|(sv, _)| *sv).collect();
    let served: Vec<&CustomRow> = rows.iter().filter(|r| r.token == want.token).collect();
    let host = lists.iter().find(|(_, l)| on(l).is_some_and(|r| r.token == want.token)).or(lists.first()).map_or("", |(sv, _)| sv.as_str());
    json!({
        "id": id, "name": want.name, "token": want.token, "expires": want.expires, "channel": want.channel, "created": want.created,
        "downloads": served.iter().map(|r| r.downloads).sum::<u64>(), "last_download": served.iter().filter_map(|r| r.last_download).max(),
        "link": format!("{host}/q/{}", want.token), "status": status, "local": local.map(|l| &l.profile),
        "relays": relays.iter().map(|(sv, s)| json!({ "server": sv, "state": s })).collect::<Vec<_>>(), "behind": behind,
    })
}

/// Every relay's custom apps; `None` for a relay that did not answer. An error when none did.
async fn custom_rows(app: &App, servers: &[String]) -> R<Vec<(String, Option<Vec<CustomRow>>)>> {
    // Every relay at once, each bounded by api::QUICK.
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", "/api/admin/custom", Vec::new(), "application/json"))).await;
    let (mut lists, mut errors) = (Vec::new(), Vec::new());
    for (sv, r) in servers.iter().zip(got) {
        let r = r.map_err(|e| errors.push(format!("{sv}: {e}"))).ok();
        lists.push((sv.clone(), r.map(|b| serde_json::from_slice(&b).map_err(|_| format!("{sv}: unexpected custom app list"))).transpose()?));
    }
    if lists.iter().all(|(_, l)| l.is_none()) {
        return Err(errors.join("; "));
    }
    Ok(lists)
}

/// The custom apps of every relay merged with the local copies (logo, colours, settings).
/// `skip`: relays left out (a publish's download page render); they get no request.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn custom_list(app: State<'_, App>, skip: Option<Vec<String>>) -> R<Vec<Value>> {
    list_custom(&app, &skip).await
}

async fn list_custom(app: &App, skip: &Option<Vec<String>>) -> R<Vec<Value>> {
    let lists = custom_rows(app, &app.chosen(skip)?.0).await?;
    let local: BTreeMap<String, CustomLocal> = fs::read_dir(app.path("custom"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| serde_json::from_slice::<CustomLocal>(&fs::read(e.path()).ok()?).ok())
        .map(|c| (c.profile.id.clone(), c))
        .collect();
    // Revoked here and by now gone from every relay.
    let (gone, local): (BTreeMap<_, _>, BTreeMap<_, _>) = local.into_iter().partition(|(id, c)| c.revoked && skip.is_none() && lists.iter().all(|(_, l)| l.as_ref().is_some_and(|l| l.iter().all(|r| &r.id != id))));
    for id in gone.keys() {
        let _ = fs::remove_file(app.path(&format!("custom/{id}.json")));
    }
    let mut ids: Vec<&String> = Vec::new();
    for id in lists.iter().flat_map(|(_, l)| l.iter().flatten().map(|r| &r.id)).chain(local.keys()) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids.into_iter().map(|id| custom_view(id, &lists, local.get(id), api::now())).collect())
}

/// "Bring up to date": the relays that are behind get this PC's copy again (the same link), or,
/// after a revoke that did not reach every relay, the revoke.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn custom_sync(app: State<'_, App>, id: String) -> R<Vec<RelayResult>> {
    sync_custom(&app, &id).await
}

async fn sync_custom(app: &App, id: &str) -> R<Vec<RelayResult>> {
    custom_id_ok(id)?;
    let local = app.custom_local(id).ok_or("This custom app was created on another PC; its settings are not here.")?;
    if local.revoked {
        return revoke_custom(app, id).await;
    }
    let view = custom_view(id, &custom_rows(app, &app.relays()?).await?, Some(&local), api::now());
    let behind: Vec<String> = serde_json::from_value(view["behind"].clone()).unwrap_or_default();
    if behind.is_empty() {
        return Err("Nothing to bring up to date: reload the list. If another PC changed this app, bring it up to date there.".into());
    }
    let body = custom_body(&local.profile, &app.admin_key()?, &local.token, local.expires, &local.channel)?;
    Ok(app.fan_out_to(&behind, "PUT", &format!("/api/admin/custom/{id}"), serde_json::to_vec(&body).unwrap(), "application/json").await)
}

#[cfg_attr(feature = "desktop", tauri::command)]
async fn custom_delete(app: State<'_, App>, id: String) -> R<Vec<RelayResult>> {
    revoke_custom(&app, &id).await
}

fn custom_id_ok(id: &str) -> R<()> {
    if id.is_empty() || id.len() > 40 || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err("invalid id".into());
    }
    Ok(())
}

async fn revoke_custom(app: &App, id: &str) -> R<Vec<RelayResult>> {
    custom_id_ok(id)?;
    let out = app.fan_out_to(&app.relays()?, "DELETE", &format!("/api/admin/custom/{id}"), Vec::new(), "").await;
    let file = format!("custom/{id}.json");
    // Unknown on a relay (404) counts as revoked there.
    let gone = |r: &RelayResult| r.ok || r.error.as_deref().is_some_and(|e| e.contains("HTTP 404"));
    if !out.iter().any(gone) {
        // The link still works everywhere: the copy stays as it is.
        return Err(none_ok(&out).unwrap_or_default());
    }
    if out.iter().all(gone) {
        let _ = fs::remove_file(app.path(&file));
    } else if let Some(local) = app.custom_local(id) {
        app.write(&file, &serde_json::to_vec_pretty(&CustomLocal { revoked: true, ..local }).unwrap())?;
    }
    Ok(out)
}

// ---- team (technician access) ----

/// A relay's `GET /api/admin/team` answer as a team document: the signed upload opened with
/// `keys` (the document and whether it is signed), or a plain roster as the first document it
/// becomes (every entry keeps today's rights: `sbom`, `agent`, every customer; serial 0). Opened
/// as the relay opens its stored one (team::open_stored): a name accepted before format characters
/// were refused still loads; drafts and uploads keep the strict rule (team_check, team_upload).
fn team_doc_of(raw: &[u8], keys: &[VerifyingKey]) -> R<(TeamDoc, bool)> {
    let v: Value = serde_json::from_slice(raw).map_err(|_| "unexpected team document".to_owned())?;
    if v.get("team").is_some() {
        let (doc, _) = tether_trust::team::open_stored(raw, keys).map_err(|e| match e {
            tether_trust::team::OpenError::Untrusted(e) => format!("The relay's team document is not signed by this app's admin key ({e})."),
            tether_trust::team::OpenError::Bad(e) => format!("The relay's team document is not valid: {e}"),
        })?;
        return Ok((doc, true));
    }
    let r: Roster = serde_json::from_value(v).map_err(|_| "unexpected team roster".to_owned())?;
    let members = r.members.iter().map(|m| TeamMember { name: m.name.clone(), key: m.key.clone(), write: m.write, audit: m.audit, sbom: true, agent: true, customers: vec!["*".into()], service: false, manage: Vec::new() }).collect();
    Ok((TeamDoc { serial: 0, oidc: None, roles: BTreeMap::new(), deny: Vec::new(), oidc_only: false, members }, false))
}

/// The team document of every relay (`GET /api/admin/team`): the newest one (a plain roster is
/// shown as the first document it would become), its hash (`base`: what a draft started from it,
/// and a proposal of that draft, is based on), the relays whose document differs (`split`: those of them that serve the
/// newest live serial, with their document) and those that failed. When this PC
/// published a higher serial than any relay serves (`team/published/`: a relay lost its document
/// or was rolled back), this PC's copy is the base instead, with `rolled_back` saying so: edits
/// and proposals are then reviewed against it and against the live document (`split`), and
/// publishing puts it back. `ignored`: this PC holds a higher serial signed with another admin key.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn team_load(app: State<'_, App>) -> R<Value> {
    load_team(&app).await
}

async fn load_team(app: &App) -> R<Value> {
    let keys = app.verify_keys();
    let servers = app.relays()?;
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", "/api/admin/team", Vec::new(), "application/json"))).await;
    let (mut docs, mut failed) = (Vec::new(), Vec::new());
    for (sv, r) in servers.into_iter().zip(got) {
        match r.and_then(|b| team_doc_of(&b, &keys).map(|d| (d, proposals::sha256_hex(&b), app.previous_key(&b)))) {
            Ok(((d, signed), hash, previous)) => docs.push((sv, d, signed, hash, previous)),
            Err(e) => failed.push(format!("{sv}: {e}")),
        }
    }
    let best = docs.iter().max_by_key(|(_, d, ..)| d.serial).ok_or_else(|| failed.join("; "))?;
    let (copy, other) = app.team_copy();
    let (base, signed, hash, rolled_back) = match copy.filter(|(f, _)| *f > best.1.serial) {
        Some((floor, mine)) => {
            let mine = mine?;
            let why = format!("The relays serve team document serial {} but this PC published serial {floor}: a relay lost its document or was rolled back to an older one (restored from a backup, or replaying a document signed earlier), and that one is in force there. Below is this PC's copy of serial {floor}; sign and publish it to put it back. Another key holder may have published serial {0} after the rollback: the review also lists what changes against that one.", best.1.serial);
            let hash = proposals::sha256_hex(&fs::read(app.path(&format!("team/published/{floor}.json"))).map_err(err)?);
            (mine, true, hash, Some(why))
        }
        None => (best.1.clone(), best.2, best.3.clone(), None),
    };
    let differ: Vec<&String> = docs.iter().filter(|(_, d, ..)| d != &base).map(|(sv, ..)| sv).collect();
    let previous_key = rolled_back.is_none() && best.4;
    let ignored = other.filter(|o| *o > base.serial).map(|o| format!("This PC also holds a published copy of team document serial {o}, signed with another admin key. It is ignored. If you replaced the admin key, compare the members, roles and deny list below with that document before you publish."));
    let split = split((best.1.serial, &base), docs.iter().map(|(sv, d, ..)| (sv, d.serial, d)));
    Ok(json!({ "doc": base, "signed": signed, "differ": differ, "split": split, "failed": failed, "base": hash, "rolled_back": rolled_back, "ignored": ignored, "previous_key": previous_key }))
}

/// The relay's checks of a team document (tether_trust::team::TeamDoc::validate) before anything
/// is signed or proposed.
#[cfg_attr(feature = "desktop", tauri::command)]
fn team_check(doc: TeamDoc) -> R<()> {
    let d = TeamDoc { serial: doc.serial.max(1), ..doc };
    d.validate().map(|_| ())
}

/// Signs `doc` with the vault (serial: one above every relay's, whatever the draft or proposal
/// says) and its `oidc` part as the config the relays serve, checks the upload exactly as a relay
/// does, and `PUT /api/admin/team` to every relay. Needs the keys (and, while signed in, the
/// KeyHolder role).
#[cfg_attr(feature = "desktop", tauri::command)]
async fn team_publish(app: State<'_, App>, doc: TeamDoc, skip: Option<Vec<String>>, reviewed: Vec<TeamDoc>) -> R<Value> {
    publish_team(&app, doc, skip, reviewed).await
}

/// `reviewed`: the documents team_load answered (`doc` and those of `split`), which the changes were
/// compared with.
async fn publish_team(app: &App, doc: TeamDoc, skip: Option<Vec<String>>, reviewed: Vec<TeamDoc>) -> R<Value> {
    let admin = app.admin_key()?;
    let keys = app.verify_keys();
    let servers = app.relays()?;
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", "/api/admin/team", Vec::new(), "application/json"))).await;
    let live: Vec<TeamDoc> = got.iter().filter_map(|r| r.as_ref().ok().and_then(|b| team_doc_of(b, &keys).ok())).map(|(d, _)| d).collect();
    check_reviewed("team document", &live.iter().map(|d| (d.serial, d)).collect::<Vec<_>>(), &reviewed.iter().map(|d| (d.serial, d)).collect::<Vec<_>>())?;
    // A proposal's serial is not taken: a huge one would leave no serial above it. Above this PC's
    // own published ones too: a relay rolled back to an older document must not set the serial.
    let doc = TeamDoc { serial: next_serial(live.iter().chain(&reviewed).map(|d| d.serial).chain(app.team_copy().0.map(|(f, _)| f)), "team document")?, ..doc };
    let up = team_upload(&doc, &admin)?;
    let (to, left) = app.chosen(&skip)?;
    let mut out = app.fan_out_to(&to, "PUT", "/api/admin/team", up.clone(), "application/json").await;
    match none_ok(&out) {
        Some(e) => Err(e),
        None => {
            // This PC's floor and copy (load_team): a relay serving an older one was rolled back.
            // Signed, so team_copy knows which admin key it belongs to.
            // shortcut: one file per serial, so it replaces another admin key's copy with the same
            // serial, a folder per key when one data folder is to serve several organisations.
            app.write(&format!("team/published/{}.json", doc.serial), &up)?;
            out.extend(left);
            Ok(json!({ "serial": doc.serial, "relays": out }))
        }
    }
}

/// The signed upload of `doc` (tether_trust::team::Upload), opened again as a relay opens it.
fn team_upload(doc: &TeamDoc, admin: &SigningKey) -> R<Vec<u8>> {
    let payload = serde_json::to_vec(doc).map_err(err)?;
    let config = doc.oidc.as_ref().map(|o| envelope::sign(&serde_json::to_vec(&tether_trust::team::Config { serial: doc.serial, oidc: o.clone() }).unwrap(), admin));
    let up = serde_json::to_vec(&tether_trust::team::Upload { team: envelope::sign(&payload, admin), config }).map_err(err)?;
    tether_trust::team::open(&up, &[admin.verifying_key()]).map_err(|e| match e {
        tether_trust::team::OpenError::Bad(e) | tether_trust::team::OpenError::Untrusted(e) => e,
    })?;
    Ok(up)
}

// ---- diagnostics ----

/// Why no relay sent an upload: every relay's answer, those that answered first ("not on this
/// relay" says more than a timeout of another one).
fn diag_errors(many: bool, mut errors: Vec<(String, String)>) -> String {
    if !many {
        return errors.pop().map(|e| e.1).unwrap_or_default();
    }
    errors.sort_by_key(|(_, e)| api::unreachable_error(e));
    errors
        .iter()
        .map(|(sv, e)| match e {
            e if e.contains("HTTP 404") => format!("{sv}: not on this relay ({e})"),
            e if api::unreachable_error(e) => format!("{sv}: not reachable ({e})"),
            e => format!("{sv}: {e}"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[derive(Serialize)]
struct DiagFile {
    name: String,
    size: u64,
}

/// The upload of `ticket` on `relay` (from the list's `uploads`), or without `relay` from whichever
/// relay sends it first. A relay that does not start answering within [`api::QUICK`] fails, so a
/// silent relay cannot hold up a zip another relay has.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn diag_open(app: State<'_, App>, ticket: String, relay: Option<String>) -> R<Value> {
    if !diag::valid_ticket(&ticket) {
        return Err("invalid ticket".into());
    }
    let key = app.request_key()?;
    let path = format!("/api/admin/diag/{ticket}");
    let servers = match relay {
        // Only a configured relay gets this signed request.
        Some(r) => vec![app.servers().into_iter().find(|s| *s == r).ok_or("This relay is not in the relay list.")?],
        None => app.relays()?,
    };
    let many = servers.len() > 1;
    let (key, path) = (&key, &path);
    use futures_util::StreamExt;
    let mut tries: futures_util::stream::FuturesUnordered<_> = servers.iter().map(|sv| async move { (sv, api::admin_download(sv, key, path, api::DIAG).await) }).collect();
    let (mut zip, mut errors) = (None, Vec::new());
    // The first relay that sends it; the others are dropped then.
    while let Some((sv, r)) = tries.next().await {
        match r {
            Ok(z) => {
                zip = Some(z);
                break;
            }
            Err(e) => errors.push((sv.clone(), e)),
        }
    }
    drop(tries);
    let Some(zip) = zip else { return Err(diag_errors(many, errors)) };
    let (files, diagnostics) = read_upload(&zip)?;
    let size = zip.len();
    *app.diag.lock().unwrap() = Some(zip);
    Ok(json!({"files": files, "diagnostics": diagnostics, "size": size}))
}

/// The most text of an upload's diagnostics.json that is shown indented.
const DIAG_TEXT: usize = 8 << 20;

/// `v` indented, or `None` above [`DIAG_TEXT`]: deep nesting makes a small file many times larger.
fn indented(v: &Value) -> Option<String> {
    let mut out = Cursor::new(vec![0; DIAG_TEXT].into_boxed_slice());
    serde_json::to_writer_pretty(&mut out, v).ok()?;
    let n = out.position() as usize;
    String::from_utf8(out.into_inner()[..n].to_vec()).ok()
}

/// The files of an upload and its diagnostics.json, indented; as it was sent if it is not valid
/// JSON or too large indented.
fn read_upload(zip: &[u8]) -> R<(Vec<DiagFile>, Option<String>)> {
    let mut ar = zip::ZipArchive::new(Cursor::new(zip)).map_err(|e| format!("The upload is not a valid zip: {e}"))?;
    let mut files = vec![];
    let mut diagnostics = None;
    for i in 0..ar.len() {
        let mut f = ar.by_index(i).map_err(err)?;
        files.push(DiagFile { name: f.name().to_owned(), size: f.size() });
        if f.name().rsplit('/').next() == Some("diagnostics.json") && diagnostics.is_none() {
            let mut s = String::new();
            // Bounded read: a zip bomb must not blow up the app.
            (&mut f).take(4 << 20).read_to_string(&mut s).map_err(err)?;
            diagnostics = Some(serde_json::from_str::<Value>(&s).ok().and_then(|v| indented(&v)).unwrap_or(s));
        }
    }
    Ok((files, diagnostics))
}

/// Tickets of every relay, merged by code (`diag::merge`): active ones, or with `archived` the
/// closed ones. `failed`: relays that did not answer.
#[cfg_attr(feature = "desktop", tauri::command)]
async fn diag_list(app: State<'_, App>, archived: bool) -> R<Value> {
    let path = if archived { "/api/admin/diag?archived=1" } else { "/api/admin/diag" };
    let (mut lists, mut failed) = (Vec::new(), Vec::new());
    let servers = app.relays()?;
    let got = futures_util::future::join_all(servers.iter().map(|sv| app.call_on(sv, "GET", path, Vec::new(), "application/json"))).await;
    for (sv, r) in servers.into_iter().zip(got) {
        match r {
            Ok(b) => lists.push((sv.clone(), serde_json::from_slice::<Vec<Value>>(&b).map_err(|_| format!("{sv}: unexpected ticket list"))?)),
            Err(e) => failed.push(format!("{sv}: {e}")),
        }
    }
    if lists.is_empty() {
        return Err(failed.join("; "));
    }
    Ok(json!({ "tickets": diag::merge(lists, archived, api::now()), "failed": failed }))
}

/// Close (`close`: archive, no more uploads) or delete (for good, with the zip) a ticket on every
/// relay; one result per relay. A relay without the ticket counts as done.
async fn diag_change(app: &App, ticket: &str, close: bool) -> R<Vec<RelayResult>> {
    if !diag::valid_ticket(ticket) {
        return Err("invalid ticket".into());
    }
    let (method, path) = if close { ("POST", format!("/api/admin/diag/{ticket}/close")) } else { ("DELETE", format!("/api/admin/diag/{ticket}")) };
    let mut out = app.fan_out(method, &path, Vec::new(), "application/json").await;
    for r in &mut out {
        if r.error.as_deref().is_some_and(|e| e.contains("(HTTP 404")) {
            *r = RelayResult::of(&r.server, Ok(json!("not on this relay")));
        }
    }
    if let Some(e) = none_ok(&out) {
        return Err(e);
    }
    Ok(out)
}

#[cfg_attr(feature = "desktop", tauri::command)]
async fn diag_close(app: State<'_, App>, ticket: String) -> R<Vec<RelayResult>> {
    diag_change(&app, &ticket, true).await
}

#[cfg_attr(feature = "desktop", tauri::command)]
async fn diag_delete(app: State<'_, App>, ticket: String) -> R<Vec<RelayResult>> {
    diag_change(&app, &ticket, false).await
}

#[cfg_attr(feature = "desktop", tauri::command)]
fn diag_save(app: State<App>, path: String) -> R<()> {
    let d = app.diag.lock().unwrap();
    fs::write(path, d.as_ref().ok_or("Open a diagnostics upload first.")?).map_err(err)
}

/// Windows: libraries loaded later by name also come from System32 only, not from the folder of the
/// exe or the current one (those it is linked to: apps/build_common.rs).
#[cfg(windows)]
fn system_dlls_only() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetDefaultDllDirectories(flags: u32) -> i32;
    }
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

#[cfg(feature = "service")]
fn main() {
    std::process::exit(service::main());
}

#[cfg(feature = "desktop")]
fn main() {
    use tauri::Manager;
    #[cfg(windows)]
    system_dlls_only();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // TETHER_MANAGE_DIR: a separate vault (tests, or several deployments on one PC).
            let dir = match std::env::var_os("TETHER_MANAGE_DIR") {
                Some(d) => std::path::PathBuf::from(d),
                None => app.path().data_dir()?.join("Tether-Manage"),
            };
            fs::create_dir_all(&dir)?;
            let _ = signin::DIR.set(dir.clone());
            app.manage(App { dir, keys: Mutex::new(None), diag: Mutex::new(None) });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            state,
            signin_status,
            signin_start,
            signin_cancel,
            signin_out,
            keys_create,
            keys_unlock,
            keys_lock,
            keys_passphrase,
            keys_export,
            keys_import_check,
            keys_import,
            settings_set,
            admin,
            relays_check,
            devices_all,
            host_keys_all,
            host_key_reset,
            host_keys_send,
            audit_all,
            report::session_report,
            text_save,
            features,
            serverkeys_generate,
            serverkeys_live,
            serverkeys_rotation_set,
            serverkeys_publish,
            serverkeys_save_files,
            serverkeys_delete_files,
            policy_draft,
            policy_save_draft,
            policy_check,
            policy_preview,
            policy_live,
            policy_diff,
            policy_minimum_check,
            policy_publish,
            policy_sync,
            grant_create,
            grant_revoke,
            grants_info,
            grants_revoke_pending,
            policy_history,
            policy_local,
            release_publish,
            file_hashes,
            release_cancel,
            release_index,
            release_control,
            release_index_refresh,
            cdn_state,
            cdn_configure,
            releases_overview,
            release_sync,
            release_prune_plan,
            release_prune,
            release_scan,
            page_render,
            page_publish,
            page_data,
            page_template_save,
            page_template_list,
            page_template_read,
            page_template_delete,
            custom_save,
            custom_list,
            custom_sync,
            custom_delete,
            team_load,
            team_check,
            team_publish,
            access::access_load,
            access::access_check,
            access::access_publish,
            access::access_key_use,
            proposals::proposal_put,
            proposals::proposals_list,
            proposals::proposal_delete,
            activity::team_activity,
            activity::team_activity_accept,
            activity::audit_export,
            diag_open,
            diag_list,
            diag_close,
            diag_delete,
            diag_save
        ])
        .run(tauri::generate_context!())
        .expect("error while running Tether Manage");
}

#[cfg(test)]
mod server_list_tests {
    use super::*;

    fn app_with(server: Option<&str>) -> App {
        let dir = std::env::temp_dir().join(format!("tether-manage-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let app = App { dir, keys: Mutex::new(None), diag: Mutex::new(None) };
        set_relays(&app, server.unwrap_or(""));
        app
    }

    #[test]
    fn several_relays_in_order_none_when_empty() {
        let a = app_with(Some(" https://a.example/ , https://b.example,,"));
        assert_eq!(a.servers(), vec!["https://a.example", "https://b.example"]);
        assert!(app_with(Some(" , ")).servers().is_empty());
    }

    /// The vault signs without a sign-in (break-glass) and, while someone is signed in, only for a
    /// KeyHolder: an Auditor, Operator, PolicyEditor or Publisher who knows the passphrase does not.
    #[test]
    fn the_vault_signs_only_for_a_key_holder_while_signed_in() {
        let r = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(may_sign(false, &[]).is_ok());
        assert!(may_sign(true, &r(&["key-holder"])).is_ok());
        assert!(may_sign(true, &r(&["auditor", "key-holder"])).is_ok());
        for roles in [r(&[]), r(&["auditor"]), r(&["operator"]), r(&["policy-editor"]), r(&["publisher"])] {
            assert_eq!(may_sign(true, &roles), Err(NOT_KEY_HOLDER.to_owned()), "{roles:?}");
        }
        // Not signed in: the vault alone, as before; no key at all: the old message.
        let a = app_with(None);
        assert_eq!(a.admin_key().unwrap_err(), "Unlock the keys first.");
        assert_eq!(a.request_key().unwrap_err(), "Unlock the keys first.");
        *a.keys.lock().unwrap() = Some(Keys::generate().unwrap());
        assert_eq!(a.request_key().unwrap().verifying_key(), a.admin_key().unwrap().verifying_key());
        assert_eq!(a.verify_keys(), vec![a.admin_key().unwrap().verifying_key()]);
    }

    /// A plain roster becomes the first team document (today's rights); a signed one is opened with
    /// the admin key; what is published is checked exactly as a relay checks it.
    #[test]
    fn team_documents_from_rosters_and_signed_uploads() {
        let admin = tether_trust::generate_key();
        let k = tether_trust::key_to_b64(&tether_trust::generate_key().verifying_key());
        let roster = json!({"members": [{"name": "Anna", "key": k, "write": true, "audit": false}]}).to_string();
        let (d, signed) = team_doc_of(roster.as_bytes(), &[admin.verifying_key()]).unwrap();
        assert!(!signed);
        assert_eq!((d.serial, d.members[0].write, d.members[0].sbom, d.members[0].agent, d.members[0].customers.clone(), d.members[0].service), (0, true, true, true, vec!["*".to_owned()], false));
        let mut doc = TeamDoc { serial: 4, ..d };
        doc.oidc = Some(tether_trust::team::Oidc { issuer: "https://login.example.com/t/v2.0".into(), tenant: "t".into(), audience: "api".into(), client_id: "app".into(), scope: "api://x/access".into() });
        doc.roles.insert("Tether.Manage.KeyHolder".into(), serde_json::from_value(json!({"manage": "key-holder"})).unwrap());
        let up = team_upload(&doc, &admin).unwrap();
        let (back, signed) = team_doc_of(&up, &[admin.verifying_key()]).unwrap();
        assert!(signed);
        assert_eq!(back, doc);
        // The config the relays serve says the same serial and provider.
        let v: Value = serde_json::from_slice(&up).unwrap();
        let cfg: tether_trust::team::Config = serde_json::from_slice(&envelope::open_json(&serde_json::to_vec(&v["config"]).unwrap(), &[admin.verifying_key()]).unwrap()).unwrap();
        assert_eq!((cfg.serial, cfg.oidc), (4, doc.oidc.clone().unwrap()));
        assert!(team_doc_of(&up, &[tether_trust::generate_key().verifying_key()]).unwrap_err().contains("not signed by this app's admin key"));
        // A document a relay stored before names refused format characters (soft hyphen) still
        // loads; a draft with one is still refused.
        let mut old = TeamDoc { oidc: None, ..doc.clone() };
        old.members[0].name = "An\u{ad}na".into();
        let stored = serde_json::to_vec(&tether_trust::team::Upload { team: envelope::sign(&serde_json::to_vec(&old).unwrap(), &admin), config: None }).unwrap();
        assert_eq!(team_doc_of(&stored, &[admin.verifying_key()]).unwrap().0, old);
        assert!(team_check(old.clone()).is_err() && team_upload(&old, &admin).is_err());
        // The relay's validation: oidc_only without oidc, a Manage role with a team permission.
        assert!(team_check(TeamDoc { oidc_only: true, oidc: None, ..doc.clone() }).is_err());
        let mut bad = doc.clone();
        bad.roles.insert("Tether.Manage.Operator".into(), serde_json::from_value(json!({"manage": "operator", "write": true})).unwrap());
        assert!(team_check(bad.clone()).is_err() && team_upload(&bad, &admin).is_err());
        assert!(team_check(TeamDoc { serial: 0, ..doc }).is_ok(), "a first document's serial is chosen at publish");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed_index(key: &SigningKey, serial: u64, versions: &[(&str, &str, bool)]) -> Vec<u8> {
        let m = |v: &str| release::Manifest { version: v.into(), notes: String::new(), pub_date: String::new(), platforms: BTreeMap::new(), mandatory: false, minimum_version: String::new(), forced: false };
        let ix = release::next_index(None, "stable", serial, 1000, |r| {
            for (dir, v, halted) in versions {
                let mut e = release::entry("stable", dir, "f", b"x", "S", None, None, &m(v), false, release::rollout("now", 0).unwrap());
                e.halted = *halted;
                r.insert((*dir).into(), e);
            }
            Ok(())
        })
        .unwrap();
        serde_json::to_vec(&envelope::sign(&serde_json::to_vec(&ix).unwrap(), key)).unwrap()
    }

    fn temp_app(name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("tether-manage-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        App { dir, keys: Mutex::new(None), diag: Mutex::new(None) }
    }

    #[test]
    fn an_older_base_than_this_pc_published_is_refused_and_a_halt_only_warns() {
        // The relay with serial 9 (a Halt) is silent or left out; the newest one read is 8.
        let Stale::Refuse(e) = stale_base(8, 9, false, false) else { panic!("not refused") };
        assert!(e.contains("serial 9") && e.contains("serial 8"), "{e}");
        assert!(matches!(stale_base(0, 9, false, false), Stale::Refuse(_)), "no index read at all");
        // First publish ever, base up to date, and a relay back after a long time (base = newest).
        for (base, sent) in [(0, 0), (9, 9), (10, 9)] {
            assert_eq!(stale_base(base, sent, false, false), Stale::No);
        }
        // Every relay answered with the older index (restored, or replaying one signed earlier):
        // re-signing it at serial 10 would lift serial 9's halt on every device.
        let Stale::Refuse(e) = stale_base(8, 9, true, false) else { panic!("a rolled-back index was built on") };
        assert!(e.contains("serial 9") && e.contains("serial 8") && e.contains("rolled back"), "{e}");
        assert!(matches!(stale_base(0, 9, true, false), Stale::Refuse(_)), "every relay lost its index");
        let Stale::Warn(w) = stale_base(8, 9, true, true) else { panic!("a halt was refused") };
        assert!(w.contains("rolled back") && w.contains("serial 9"), "{w}");
        // A halt is never refused: it goes out with a warning for the relays that did not answer.
        let Stale::Warn(w) = stale_base(8, 9, false, true) else { panic!("a halt was refused") };
        assert!(w.contains("serial 9") && w.contains("Halt it again"), "{w}");
        assert_eq!(stale_base(9, 9, false, true), Stale::No);
        // No .live file yet (after the upgrade): no refusal, whatever .serial says.
        assert_eq!(sent_serial(None), 0);
        assert_eq!(stale_base(8, sent_serial(None), false, false), Stale::No);
        assert_eq!((sent_serial(Some("9\n")), sent_serial(Some("x"))), (9, 0));
    }

    /// Rollouts showed a release that the index the relay serves now (an older one) does not have.
    #[test]
    fn a_halt_of_a_release_the_index_lacks_changes_nothing() {
        let _one = api::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use std::io::{Read, Write};
        let relay = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let app = temp_app("halt");
        set_relays(&app, &format!("http://{}", relay.local_addr().unwrap()));
        app.write("releases/stable.live", b"9").unwrap();
        let keys = Keys::generate().unwrap();
        let index = signed_index(&keys.admin, 8, &[("technician/windows-x86_64", "0.6.3", false)]);
        *app.keys.lock().unwrap() = Some(keys);
        let asked = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for s in relay.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                seen.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_owned());
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", index.len()).as_bytes());
                let _ = s.write_all(&index);
            }
        });
        let e = match async_runtime::block_on(control_release(&app, "stable".into(), "customer/windows-x86_64".into(), "halt".into(), None)) {
            Err(e) => e,
            Ok(_) => panic!("halted a release that is not there"),
        };
        assert!(e.contains("customer/windows-x86_64 is not in the release index") && e.contains("serial 9") && e.contains("Nothing was changed"), "{e}");
        assert!(!app.path("releases/stable.serial").exists(), "a serial was used");
        assert_eq!(fs::read(app.path("releases/stable.live")).unwrap(), b"9");
        let asked = asked.lock().unwrap();
        assert!(!asked.is_empty() && asked.iter().all(|l| l.starts_with("GET ")), "{asked:?}");
        let _ = fs::remove_dir_all(&app.dir);
    }

    #[test]
    fn deeply_nested_diagnostics_are_shown_as_sent() {
        let mut s = "0".to_owned();
        for _ in 0..12 {
            s = format!("{}{{\"$serde_json::private::RawValue\":{}}}{}", "[".repeat(120), json!(s), "]".repeat(120));
        }
        assert!(serde_json::from_str::<Value>(&s).is_err());
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        w.start_file("diagnostics.json", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut w, s.as_bytes()).unwrap();
        let (files, diagnostics) = read_upload(&w.finish().unwrap().into_inner()).unwrap();
        assert_eq!((files.len(), diagnostics), (1, Some(s)));
    }

    #[test]
    fn small_diagnostics_do_not_become_huge_text() {
        // 100 levels deep every "0" gets a line with 200 spaces: about 400 MiB indented.
        let s = format!("{}{}0{}", "[".repeat(100), "0,".repeat((2 << 20) - 200), "]".repeat(100));
        let zip = |s: &str| {
            let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
            w.start_file("diagnostics.json", zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut w, s.as_bytes()).unwrap();
            w.finish().unwrap().into_inner()
        };
        let text = read_upload(&zip(&s)).unwrap().1.unwrap();
        assert!(text.len() <= DIAG_TEXT && text == s, "shown as sent");
        assert_eq!(read_upload(&zip("{\"a\":1}")).unwrap().1.unwrap(), "{\n  \"a\": 1\n}");
    }

    #[test]
    fn an_admin_path_is_taken_as_written() {
        for ok in ["/api/admin/releases", "/api/admin/release/stable/customer/windows/0.7.2/TetherQS.exe?force=1"] {
            assert!(admin_path(ok).is_ok(), "{ok}");
        }
        for bad in ["/api/policy", "/api/admin/x/../status", "/api/admin/%2e%2e/status", "/api/admin/status#x", "/api/admin/x\\status"] {
            assert!(admin_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn relay_addresses_are_a_host_and_nothing_else() {
        for ok in ["https://relay.example.org", "https://relay.example.org/", "https://relay.example.org:8443", "https://10.0.0.5", "https://[::1]:443"] {
            assert!(server_ok(ok).is_ok(), "{ok}");
        }
        // Signed for relay.example.com, sent to evil.com (a backslash is a slash to URL parsers).
        for bad in [
            "https://evil.com\\@relay.example.com", "https://user@relay.example.org", "https://user:pw@relay.example.org", "https://relay.example.org?x=1", "https://relay.example.org#x",
            "https://relay.example.org/api", "https://relay example.org", "http://relay.example.org", "https://", "https:relay.example.org", "relay.example.org",
        ] {
            assert!(server_ok(bad).unwrap_err().contains("is not a relay address"), "{bad}");
        }
    }

    #[test]
    fn download_page_takes_only_the_artifact_name_manage_publishes() {
        let m = |v: &str, file: &str| json!({ "version": v, "platforms": { release::WINDOWS: { "url": format!("https://r/download/stable/technician/windows-x86_64/{file}"), "signature": "s" } } });
        assert_eq!(published_artifact(&m("0.5.1", "Tether_0.5.1_x64-setup.exe"), "technician", release::WINDOWS).unwrap(), "Tether_0.5.1_x64-setup.exe");
        // A quote would end the URL in the page's PowerShell command `iwr '<url>' …`.
        assert_eq!(published_artifact(&m("0.5.1", "x';calc;'.exe"), "technician", release::WINDOWS), None);
        assert_eq!(published_artifact(&m("0.5.1';calc;'", "Tether_0.5.1';calc;'_x64-setup.exe"), "technician", release::WINDOWS), None);
        assert_eq!(published_artifact(&m("0.5.1", "Tether_0.5.0_x64-setup.exe"), "technician", release::WINDOWS), None, "another version's file");
        assert_eq!(published_artifact(&json!({ "version": "0.5.1" }), "technician", release::WINDOWS), None);
    }

    #[test]
    fn key_files_never_replace_or_delete_another_key_pair() {
        let app = temp_app("keyfiles");
        assert_eq!(key_files_of(&app.dir), None, "empty folder: save goes ahead");
        // An SSH pair of the same name: its public key is not the server key being saved.
        fs::write(app.path("id_ed25519"), "ssh-private").unwrap();
        assert_eq!(key_files_of(&app.dir).unwrap(), "", "a private key alone is never ours");
        fs::write(app.path("id_ed25519.pub"), "ssh-ed25519 AAAA me@pc\n").unwrap();
        assert_eq!(key_files_of(&app.dir).unwrap(), "ssh-ed25519 AAAA me@pc");
        fs::write(app.path("id_ed25519.pub"), "SERVERKEY\n").unwrap();
        assert_eq!(key_files_of(&app.dir).unwrap(), "SERVERKEY", "the same key again: compared trimmed");
        fs::remove_dir_all(&app.dir).unwrap();
    }

    #[test]
    fn writes_use_their_own_temp_file_and_leave_none() {
        let app = temp_app("write");
        assert_ne!(tmp_path(&app.path("keys.json")), tmp_path(&app.path("keys.json")));
        app.write("keys.json", b"one").unwrap();
        app.write("keys.json", b"two").unwrap();
        assert_eq!(fs::read(app.path("keys.json")).unwrap(), b"two");
        assert_eq!(fs::read_dir(&app.dir).unwrap().count(), 1);
        fs::remove_dir_all(&app.dir).unwrap();
    }

    #[test]
    fn cdn_credentials_stay_unchanged_after_a_wrong_passphrase() {
        let app = temp_app("cdn");
        let k = Keys::generate().unwrap();
        app.write("keys.json", &k.seal("correct horse").unwrap()).unwrap();
        *app.keys.lock().unwrap() = Some(k);
        let creds = || keys::CdnCreds { account_id: "acc".into(), token: "tok".into() };
        assert_eq!(cdn_store(&app, creds(), "wrong horse").unwrap_err(), "Wrong passphrase.");
        assert_eq!(app.keys.lock().unwrap().as_ref().unwrap().cdn, None, "not active in memory either");
        cdn_store(&app, creds(), "correct horse").unwrap();
        assert_eq!(Keys::open(&fs::read(app.path("keys.json")).unwrap(), "correct horse").unwrap().cdn, Some(creds()));
        fs::remove_dir_all(&app.dir).unwrap();
    }

    #[test]
    fn a_key_list_without_a_relays_signing_key_is_refused() {
        let k = |key: &str| ServerKey { key: key.into(), not_before: 0, expires: 0 };
        let relays = |b: R<String>| vec![("https://a".to_owned(), Ok("K2".to_owned())), ("https://b".to_owned(), b)];
        // Cancel after the switch, then Generate: [K1, K3] while the relays sign with K2.
        let e = check_signing(&[k("K1"), k("K3")], &relays(Ok("K2".into()))).unwrap_err();
        assert!(e.contains("https://a") && e.contains("https://b"), "{e}");
        assert_eq!(check_signing(&[k("K1"), k("K2")], &relays(Err("old hbbs".into()))), Ok(true));
        assert_eq!(check_signing(&[k("K1")], &[("https://a".to_owned(), Err("down".into()))]), Ok(false), "nothing to check against");
    }

    #[test]
    fn minimum_version_and_prune_list_are_checked_here() {
        assert!(minimum_above("0.5.1", "0.5.2").unwrap().contains("0.5.2"));
        assert!(minimum_above("0.5.1", "0.5.1").is_none() && minimum_above("0.5.1", "").is_none());
        let v = |version: &str| PruneVer { channel: "stable".into(), dir: "technician/windows-x86_64".into(), version: version.into() };
        assert_eq!(still_offered(vec![v("0.5.1"), v("0.5.9")], &[v("0.5.1"), v("0.5.2")]), [v("0.5.1")], "the published 0.5.9 is not deleted on request");
    }

    #[test]
    fn cdn_note_names_the_size() {
        let e = cdn::check_size("/stable/customer/darwin-universal/TetherQS-0.5.30-universal.zip", 28_514_378).unwrap_err();
        assert_eq!(cdn_too_big_note(&e), "27.2 MiB, over the CDN's 25 MiB per file: devices get it from the relays");
    }

    #[test]
    fn indexes_signed_with_a_rotated_admin_key_are_built_on_or_refused() {
        let (old, new) = (tether_trust::generate_key(), tether_trust::generate_key());
        let raw = signed_index(&old, 7, &[("technician/windows-x86_64", "0.5.24", false), ("customer/windows-x86_64", "0.5.24", false)]);
        let got = || vec![("https://a".to_owned(), Some(raw.clone())), ("https://b".to_owned(), None)];
        // Built with the old key listed (the apps' TETHER_ADMIN_PUB_KEY): base and serial come from it.
        let keys = trusted_admin_keys(new.verifying_key(), &format!("{}, {} ,", tether_trust::key_to_b64(&old.verifying_key()), tether_trust::key_to_b64(&new.verifying_key())));
        assert_eq!(keys.len(), 2);
        let live = usable_indexes(open_indexes(got(), &keys, "stable"), "stable").unwrap();
        let base = live.iter().find_map(|(_, i)| i.as_ref()).unwrap();
        assert_eq!((base.0.serial, base.0.releases.len()), (7, 2));
        assert!(live[1].1.is_none());
        // Only this PC's key: the relay's index is not silently dropped, the publish is refused.
        let e = usable_indexes(open_indexes(got(), &trusted_admin_keys(new.verifying_key(), ""), "stable"), "stable").unwrap_err();
        assert!(e.contains("https://a") && e.contains("TETHER_ADMIN_PUB_KEY"), "{e}");
    }

    #[test]
    fn the_index_goes_only_to_relays_that_serve_all_its_files() {
        let k = tether_trust::generate_key();
        let ix = tether_trust::release::Index::open(&signed_index(&k, 1, &[("technician/windows-x86_64", "0.5.25", false), ("customer/windows-x86_64", "0.5.24", false)]), &[k.verifying_key()], "stable").unwrap();
        let paths = relay_paths(&ix);
        assert_eq!(paths, ["/download/stable/customer/windows-x86_64/f", "/download/stable/technician/windows-x86_64/f"]);
        let (a, b, c) = ("https://a".to_owned(), "https://b".to_owned(), "https://c".to_owned());
        let missing = BTreeMap::from([(a.clone(), vec![]), (b.clone(), vec![paths[1].clone()])]);
        let (send, skipped) = index_targets(&[a.clone(), b.clone(), c.clone()], &missing);
        assert_eq!(send, [a, c]);
        let e = skipped[&b].as_ref().unwrap_err();
        assert!(e.contains(&paths[1]) && e.contains("Publish to missing relays"), "{e}");
        assert_eq!(skipped.len(), 1);
    }

    #[test]
    fn halted_releases_are_not_offered_on_the_download_page() {
        let k = tether_trust::generate_key();
        let ix = tether_trust::release::Index::open(&signed_index(&k, 1, &[("technician/windows-x86_64", "0.5.24", true), ("customer/windows-x86_64", "0.5.24", false)]), &[k.verifying_key()], "stable").unwrap();
        assert!(halted_entry(Some(&ix), "technician", release::WINDOWS, "0.5.24").is_some());
        assert!(halted_entry(Some(&ix), "technician", release::WINDOWS, "0.5.23").is_none(), "latest.json already points elsewhere");
        assert!(halted_entry(Some(&ix), "customer", release::WINDOWS, "0.5.24").is_none());
        assert!(halted_entry(None, "technician", release::WINDOWS, "0.5.24").is_none());
    }

    #[test]
    fn the_published_template_cannot_be_deleted() {
        let s = json!({ "page_design": "custom", "page_template": "1-a.html" });
        assert!(template_in_use(&s, "1-a.html").is_some());
        assert!(template_in_use(&s, "2-b.html").is_none(), "other versions may go");
        let standard = json!({ "page_design": "standard", "page_template": "1-a.html" });
        assert!(template_in_use(&standard, "1-a.html").is_none(), "Standard published: the kept choice may go");
        assert!(template_in_use(&json!({}), "1-a.html").is_none());
    }

    #[test]
    fn page_template_names_stay_in_their_folder() {
        assert_eq!(template_file_name(1, "My Page (v2).html"), "1-My_Page__v2_.html");
        assert_eq!(template_file_name(1, "../../x.htm"), "1-______x.html");
        assert_eq!(template_file_name(1, ".html"), "1-template.html");
        assert!(template_file_ok(&template_file_name(1, "a b")) && template_file_ok("1-a.html"));
        assert!(!template_file_ok("../a.html") && !template_file_ok("a/b.html") && !template_file_ok("a.txt") && !template_file_ok(".x.html"));
    }

    #[test]
    fn build_folder_scan_two_levels_deep() {
        let root = std::env::temp_dir().join(format!("tether-scan-{}", std::process::id()));
        for (dir, f) in [("windows", "Tether_0.5.1_x64-setup.exe"), ("quick", "TetherQS-0.5.1.exe"), ("a/b", "TetherQS-0.4.0.exe"), ("a/b/c", "TetherQS-9.9.9.exe")] {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join(f), b"x").unwrap();
        }
        let mut files = Vec::new();
        files_below(&root, 2, &mut files);
        let b = release::latest_builds(files);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(b[&("technician", release::WINDOWS)].0, "0.5.1");
        // a/b/c is three levels deep: not searched.
        assert_eq!(b[&("customer", release::WINDOWS)], ("0.5.1".to_owned(), root.join("quick").join("TetherQS-0.5.1.exe")));
    }

    #[test]
    fn custom_downloads_sum_over_relays_same_token_only() {
        let row = |token: &str, created: u64, downloads: u64, last: u64| Some(vec![CustomRow { id: "a".into(), name: "A".into(), token: token.into(), expires: 9, channel: "stable".into(), created, downloads, last_download: Some(last) }]);
        let v = custom_view("a", &[("r1".into(), row("old", 1, 7, 99)), ("r2".into(), row("t1", 2, 2, 5)), ("r3".into(), row("t1", 2, 1, 9)), ("r4".into(), None)], None, 0);
        assert_eq!((&v["token"], &v["downloads"], &v["last_download"], &v["link"]), (&json!("t1"), &json!(3), &json!(9), &json!("r2/q/t1")));
        assert_eq!((&v["relays"][0]["state"], &v["relays"][3]["state"], &v["behind"]), (&json!("old-link"), &json!("unknown"), &json!([])), "no copy here: nothing to send");
    }

    #[test]
    fn custom_app_body_is_what_the_relay_and_tetherqs_accept() {
        let key = tether_trust::generate_key();
        let id = new_custom_id();
        assert_eq!(id.len(), 16);
        assert_ne!(id, new_custom_id());
        let p = CustomProfile { id: id.clone(), name: "ACME Support".into(), issued_at: 1, ..Default::default() };
        let token = custom::new_token();
        let body = custom_body(&p, &key, &token, 99, "stable").unwrap();
        assert!(custom::valid_token(body["token"].as_str().unwrap()));
        assert_eq!((body["expires"].as_u64(), body["channel"].as_str()), (Some(99), Some("stable")));
        // The profile verifies with the admin key and passes CustomProfile::validate.
        let doc = serde_json::to_vec(&body["profile"]).unwrap();
        assert_eq!(custom::open(&doc, &[key.verifying_key()]).unwrap(), p);
        // Invalid profiles are refused before anything is sent.
        assert!(custom_body(&CustomProfile { name: " ".into(), ..p.clone() }, &key, &token, 99, "stable").is_err());
        assert!(custom_body(&CustomProfile { accent: "red".into(), ..p }, &key, &token, 99, "stable").is_err());
    }

    #[test]
    fn link_expiry_is_bounded() {
        assert_eq!(custom_expiry(1000, 30).unwrap(), 1000 + 30 * 86_400);
        assert!(custom_expiry(0, 366).is_ok());
        assert!(custom_expiry(0, 0).is_err() && custom_expiry(0, 367).is_err());
    }

    #[test]
    fn files_that_belong_to_a_release() {
        assert_eq!(release_files("technician", release::WINDOWS, "0.3.1", "Tether_0.3.1_x64-setup.exe"), ["Tether_0.3.1_x64-setup.exe", "Tether_0.3.1_x64-setup.exe.sig"]);
        assert_eq!(release_files("customer", release::WINDOWS, "0.3.1", "TetherQS-0.3.1.exe"), ["TetherQS-0.3.1.exe", "TetherQS-0.3.1.exe.sig", "TetherQS-0.3.1.exe.gz"]);
        assert_eq!(
            release_files("technician", release::MAC, "0.3.1", "Tether_0.3.1_universal.app.tar.gz"),
            ["Tether_0.3.1_universal.app.tar.gz", "Tether_0.3.1_universal.app.tar.gz.sig", "Tether_0.3.1_universal.dmg", "Tether_0.3.1_universal.dmg.sig"]
        );
        let href = page_files("technician", release::MAC, "0.3.1", Some("Tether_0.3.1_universal.app.tar.gz"));
        assert_eq!(href.unwrap(), "/download/stable/technician/darwin-universal/Tether_0.3.1_universal.dmg");
        let href = page_files("customer", release::WINDOWS, "0.3.1", Some("TetherQS-0.3.1.exe"));
        assert_eq!(href.unwrap(), "/download/stable/customer/windows-x86_64/TetherQS-0.3.1.exe");
        assert_eq!(page_files("customer", release::MAC, "0.3.1", None), None);
    }

    /// Writes the browser mock's download page preview:
    /// `TETHER_SAMPLE_PAGE=../src/lib/mock-page.html cargo test sample_page -- --ignored`
    #[test]
    #[ignore]
    fn sample_page() {
        let offer = |label, kind, platform, artifact: Option<&str>, detail: &str| {
            let href = page_files(kind, platform, "0.4.0", artifact);
            release::Offer { label, detail: detail.into(), href }
        };
        let sections = [
            release::OsSection {
                id: "windows",
                name: "Windows",
                offers: vec![
                    offer("Tether for technicians", "technician", release::WINDOWS, Some("Tether_0.4.0_x64-setup.exe"), "Windows installer · version 0.4.0"),
                    offer("Tether Quick Support", "customer", release::WINDOWS, Some("TetherQS-0.4.0.exe"), "Windows · no installation needed · run it when support asks you to"),
                ],
            },
            release::OsSection {
                id: "macos",
                name: "macOS",
                offers: vec![
                    offer("Tether for technicians", "technician", release::MAC, Some("Tether_0.4.0_universal.app.tar.gz"), "Disk image for Apple silicon and Intel · version 0.4.0"),
                    offer("Tether Quick Support", "customer", release::MAC, None, ""),
                ],
            },
        ];
        let html = release::download_page("Remote support", "Download Tether to get help from our support team.", &sections);
        fs::write(std::env::var("TETHER_SAMPLE_PAGE").expect("TETHER_SAMPLE_PAGE"), html).unwrap();
    }

    #[test]
    fn unverified_header_reads_serial_of_a_foreign_document() {
        let other = tether_trust::generate_key();
        let raw = serde_json::to_vec(&envelope::sign(br#"{"serial":3,"issued_at":7}"#, &other)).unwrap();
        assert_eq!(unverified_header(&raw), Some((3, 7)));
        assert_eq!(unverified_header(b"nope"), None);
    }

    #[test]
    fn policy_serial_ignores_what_a_relay_claims() {
        let admin = tether_trust::generate_key();
        let key = admin.verifying_key();
        let signed = |serial: u64, k: &SigningKey| serde_json::to_vec(&envelope::sign(&serde_json::to_vec(&Bundle { serial, ..Default::default() }).unwrap(), k)).unwrap();
        // What a malicious relay can do: report u64::MAX in /api/admin/status (no longer read),
        // serve it unsigned, or signed with its own key. None of it counts.
        let unsigned = serde_json::to_vec(&Bundle { serial: u64::MAX, ..Default::default() }).unwrap();
        let foreign = signed(u64::MAX, &tether_trust::generate_key());
        let ours = signed(4, &admin);
        let live: Vec<u64> = [unsigned, foreign, ours].iter().filter_map(|raw| verified_policy(raw, &[key]).ok().map(|b| b.serial)).collect();
        assert_eq!(live, [4]);
        // This PC published up to 6: the next serial is 7.
        assert_eq!(next_serial(live.into_iter().chain([2, 6]), "policy").unwrap(), 7);
        // Only a document this admin key really signed with u64::MAX can exhaust it, with a clear error.
        assert!(verified_policy(&signed(u64::MAX, &admin), &[key]).is_ok());
        assert!(next_serial([u64::MAX], "policy").unwrap_err().contains("policy serial is exhausted"));
    }

    #[test]
    fn a_build_without_the_agent_offers_no_health_feature_and_publishes_a_policy_that_has_them() {
        let ids = |agent| features_in(agent).iter().filter(|f| f.area == "health").map(|f| f.id).collect::<Vec<_>>();
        assert_eq!((ids(true), ids(false)), (vec![grants::AGENT, grants::GRANT], vec![]));
        assert_eq!(features_in(false).len() + 2, tether_trust::policy::FEATURES.len());
        assert_eq!(features(), json!(features_in(grants::BUILD)));
        // No grant, which only the other build could make: not a reason to refuse the rest.
        let app = temp_app("noagent");
        let mut b: Bundle = serde_json::from_str(r#"{"serial":1,"issued_at":0,"profiles":{"technician":{"health.agent":{"state":"on","value":"install"}}}}"#).unwrap();
        assert_eq!(publish_check_in(&app, &b, false).unwrap_err(), "Unlock the keys first.");
        *app.keys.lock().unwrap() = Some(Keys::generate().unwrap());
        publish_check_in(&app, &b, false).unwrap();
        assert!(publish_check_in(&app, &b, true).is_err());
        b.assignments.insert("u".into(), "nope".into());
        assert!(publish_check_in(&app, &b, false).unwrap_err().contains("unknown group"));
    }

    #[test]
    fn a_policy_over_the_limit_is_named_before_publishing() {
        let with = |n: usize| {
            let mut b = Bundle::default();
            b.groups.insert("reception".into(), tether_trust::policy::Group { profile: "technician".into(), overrides: Default::default() });
            b.assignments.extend((0..n).map(|i| (format!("a1b2c3d4-0000-4000-8000-{i:012}"), "reception".to_owned())));
            b
        };
        let signed = |b: &Bundle| serde_json::to_vec(&envelope::sign(&serde_json::to_vec(b).unwrap(), &tether_trust::generate_key())).unwrap().len();
        let max = tether_trust::policy::MAX_DOC;
        // Never refused by the relay without having been named here, and not far below the limit either.
        let most = (3000..5000).step_by(20).rev().find(|n| check_size(&with(*n)).is_ok()).unwrap();
        assert!(signed(&with(most)) <= max && signed(&with(most + 40)) > max, "{most}");
        let e = check_size(&with(5000)).unwrap_err();
        assert!(e.contains("at most 256 KiB") && e.contains("5000 device assignments"), "{e}");
    }

    #[test]
    fn publish_check_needs_an_unrevoked_grant_of_the_vault_key() {
        let publish_check = |app: &App, b: &Bundle| publish_check_in(app, b, true);
        let app = temp_app("grants");
        let mut b: Bundle = serde_json::from_str(r#"{"serial":1,"issued_at":0,"groups":{"monitored":{"profile":"technician","overrides":{"health.agent":{"state":"on","value":"install"}}}}}"#).unwrap();
        // Locked: no grant check without the vault.
        assert_eq!(publish_check(&app, &b).unwrap_err(), "Unlock the keys first.");
        *app.keys.lock().unwrap() = Some(Keys::generate().unwrap());
        assert!(publish_check(&app, &b).unwrap_err().contains("has no enrolment grant"));
        let token = grant_new(&app, "group:monitored", "4711", None).unwrap();
        let rule = tether_trust::policy::Rule { state: tether_trust::policy::State::On, value: Some(token.clone()) };
        b.groups.get_mut("monitored").unwrap().overrides.insert(grants::GRANT.into(), rule);
        publish_check(&app, &b).unwrap();
        // Journalled without the token.
        let j = fs::read_to_string(app.path(grants::JOURNAL)).unwrap();
        assert!(j.contains("\"group:monitored\"") && j.contains("\"4711\"") && !j.contains(&token), "{j}");
        // Renew: the old one is replaced, still valid while it is revoked nowhere (a discarded Renew
        // publishes as before); once a relay revoked it, it blocks publish.
        let renewed = grant_new(&app, "group:monitored", "", Some(&token)).unwrap();
        publish_check(&app, &b).unwrap();
        let mut j = grant_journal(&app).unwrap();
        grants::mark_revoked_on(&mut j, "a", &grants::peek(&token).unwrap().id);
        app.write(grants::JOURNAL, &serde_json::to_vec(&j).unwrap()).unwrap();
        assert!(publish_check(&app, &b).unwrap_err().contains("was revoked"));
        b.groups.get_mut("monitored").unwrap().overrides.get_mut(grants::GRANT).unwrap().value = Some(renewed);
        publish_check(&app, &b).unwrap();
        // A bundle the trust crate refuses is still refused first.
        b.assignments.insert("u".into(), "nope".into());
        assert!(publish_check(&app, &b).unwrap_err().contains("unknown group"));
    }

    /// A relay for the grant tests: serves the last policy PUT to it at `GET /api/policy`, answers
    /// the PUT and `POST /api/admin/status/revoke` with the status codes in `codes` (changeable),
    /// and records each request as "METHOD path body".
    fn fake_relay() -> (String, std::sync::Arc<Mutex<(u16, u16)>>, std::sync::Arc<Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Write};
        use std::sync::Arc;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let (codes, seen) = (Arc::new(Mutex::new((200u16, 200u16))), Arc::new(Mutex::new(Vec::new())));
        let (c, log) = (codes.clone(), seen.clone());
        std::thread::spawn(move || {
            let mut policy: Option<Vec<u8>> = None;
            for s in listener.incoming().flatten() {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    continue;
                }
                let mut len = 0usize;
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut body = vec![0; len];
                let _ = r.read_exact(&mut body);
                let mut parts = line.split_whitespace();
                let (method, path) = (parts.next().unwrap_or("").to_owned(), parts.next().unwrap_or("").to_owned());
                log.lock().unwrap().push(format!("{method} {path} {}", String::from_utf8_lossy(&body)));
                let (put, revoke) = *c.lock().unwrap();
                let (code, text) = match (method.as_str(), path.as_str()) {
                    ("GET", "/api/policy") => policy.clone().map_or((404, b"not found".to_vec()), |p| (200, p)),
                    ("PUT", "/api/admin/policy") if put == 200 => {
                        policy = Some(body);
                        (200, b"{}".to_vec())
                    }
                    ("PUT", "/api/admin/policy") => (put, b"down".to_vec()),
                    ("POST", "/api/admin/status/revoke") => (revoke, if revoke == 200 { b"{}".to_vec() } else { b"down".to_vec() }),
                    _ => (404, b"not found".to_vec()),
                };
                let _ = write!(&s, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", text.len());
                let _ = (&s).write_all(&text);
            }
        });
        (server, codes, seen)
    }

    fn revokes(seen: &Mutex<Vec<String>>) -> Vec<String> {
        seen.lock().unwrap().iter().filter(|l| l.starts_with("POST /api/admin/status/revoke")).cloned().collect()
    }

    fn with_relays(name: &str, relays: &[&String]) -> App {
        let app = temp_app(name);
        set_relays(&app, &relays.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(","));
        *app.keys.lock().unwrap() = Some(Keys::generate().unwrap());
        app
    }

    /// What the review of an up-to-date Manage was compared with.
    fn reviewed_policy(app: &App) -> Vec<Bundle> {
        reviewed(async_runtime::block_on(load_live(app)).unwrap(), "bundle")
    }

    fn reviewed_team(app: &App) -> Vec<TeamDoc> {
        reviewed(async_runtime::block_on(load_team(app)).unwrap(), "doc")
    }

    fn reviewed<T: serde::de::DeserializeOwned>(l: Value, base: &str) -> Vec<T> {
        let docs = std::iter::once(&l[base]).chain(l["split"].as_array().unwrap().iter().map(|s| &s["doc"]));
        docs.filter(|d| !d.is_null()).map(|d| serde_json::from_value(d.clone()).unwrap()).collect()
    }

    /// Two PCs with the same keys.
    fn two_admins(name: &str, relays: &[&String]) -> (App, App) {
        let (a, b) = (with_relays(&format!("{name}-a"), relays), with_relays(&format!("{name}-b"), relays));
        let sealed = a.keys.lock().unwrap().as_ref().unwrap().seal("passphrase").unwrap();
        *b.keys.lock().unwrap() = Some(Keys::open(&sealed, "passphrase").unwrap());
        (a, b)
    }

    fn with_minimum(v: &str) -> Bundle {
        serde_json::from_value(json!({"serial": 0, "issued_at": 0, "profiles": {"technician": {"update.minimum-version": {"state": "locked", "value": v}}}})).unwrap()
    }

    #[test]
    fn the_second_admin_reviews_the_policy_the_first_published() {
        let ((r1, ..), (r2, ..)) = (fake_relay(), fake_relay());
        let (a, b) = two_admins("policy-race", &[&r1, &r2]);
        let publish = |app: &App, doc: Bundle, skip: Option<Vec<String>>, seen: Vec<Bundle>| async_runtime::block_on(publish(app, doc, skip, seen));
        // Both opened Manage while nothing was published.
        assert_eq!(publish(&a, with_minimum("0.6.1"), None, vec![]).unwrap()["serial"], 1);
        assert!(publish(&b, with_minimum("0.6.2"), None, vec![]).unwrap_err().contains("serial 1 now"));
        let seen = reviewed_policy(&b);
        assert_eq!(seen[0].profiles, with_minimum("0.6.1").profiles, "nothing was replaced");
        // A publishes again, to the second relay only; B leaves that one out.
        assert_eq!(publish(&a, with_minimum("0.6.3"), Some(vec![r1.clone()]), seen.clone()).unwrap()["serial"], 2);
        assert!(publish(&b, with_minimum("0.6.2"), Some(vec![r2.clone()]), seen).unwrap_err().contains("serial 2 now"));
        assert_eq!(publish(&b, with_minimum("0.6.2"), None, reviewed_policy(&b)).unwrap()["serial"], 3);
        // The same serial with other content is not the reviewed one either; an older live one is.
        let (x, y) = (Bundle { serial: 3, ..with_minimum("0.6.1") }, Bundle { serial: 3, ..with_minimum("0.6.2") });
        assert!(check_reviewed("policy", &[(3, &x)], &[(3, &y)]).is_err());
        assert!(check_reviewed("policy", &[(3, &x)], &[(3, &x)]).is_ok());
        assert!(check_reviewed("policy", &[(2, &x)], &[(3, &y)]).is_err(), "a higher reviewed serial does not cover it");
        assert!(check_reviewed("policy", &[(2, &x)], &[(3, &y), (2, &x)]).is_ok());
    }

    #[test]
    fn different_policies_with_one_serial_are_all_reviewed() {
        let ((r1, ..), (r2, ..)) = (fake_relay(), fake_relay());
        let app = with_relays("policy-split", &[&r1, &r2]);
        let key = app.admin_key().unwrap();
        // Two key holders pressed Publish together: each relay took another serial 12.
        let (x, y) = (Bundle { serial: 12, ..with_minimum("0.6.1") }, Bundle { serial: 12, ..with_minimum("0.6.2") });
        for (r, b) in [(&r1, &x), (&r2, &y)] {
            let doc = serde_json::to_vec(&envelope::sign(&serde_json::to_vec(b).unwrap(), &key)).unwrap();
            assert!(async_runtime::block_on(put_policy(&app, &[r.clone()], &doc, 12, &key.verifying_key()))[0].ok);
        }
        let l = async_runtime::block_on(load_live(&app)).unwrap();
        assert_eq!((&l["bundle"], &l["split"]), (&json!(x), &json!([{ "server": r2, "doc": y }])));
        assert!(async_runtime::block_on(sync(&app)).unwrap_err().contains("different policies"));
        let publish = |seen: Vec<Bundle>| async_runtime::block_on(publish(&app, with_minimum("0.6.3"), None, seen));
        assert!(publish(vec![x.clone()]).unwrap_err().contains("not the one you reviewed"), "the second relay's was not shown");
        assert_eq!(publish(reviewed_policy(&app)).unwrap()["serial"], 13);
        assert_eq!(async_runtime::block_on(load_live(&app)).unwrap()["split"], json!([]));
    }

    #[test]
    fn the_second_admin_reviews_the_team_document_the_first_published() {
        let (r, served) = team_relay();
        let (a, b) = two_admins("team-race", &[&r]);
        let seen = reviewed_team(&b);
        let doc = |deny: &[&str]| TeamDoc { deny: deny.iter().map(|d| d.to_string()).collect(), ..seen[0].clone() };
        let blocked = "00000000-0000-0000-0000-000000000001";
        async_runtime::block_on(publish_team(&a, doc(&[blocked]), None, seen.clone())).unwrap();
        let before = served.lock().unwrap().clone();
        let e = async_runtime::block_on(publish_team(&b, doc(&[]), None, seen.clone())).unwrap_err();
        assert!(e.contains("team document is not the one you reviewed"), "{e}");
        assert_eq!(*served.lock().unwrap(), before, "the deny list is still in force");
        assert_eq!(async_runtime::block_on(publish_team(&b, doc(&[blocked]), None, reviewed_team(&b))).unwrap()["serial"], 2);
    }

    #[test]
    fn no_empty_draft_after_a_read_error() {
        // A port nothing listens on.
        let down = format!("http://{}", std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap());
        let (up, ..) = fake_relay();
        let (a, b) = two_admins("draft", &[&down, &up]);
        let load = |live| async_runtime::block_on(load_draft(&b, live));
        assert!(load(false).unwrap_err().contains("could not be read"), "one relay is silent, the other has none");
        async_runtime::block_on(publish(&a, with_minimum("0.6.1"), None, vec![])).unwrap();
        assert_eq!(load(false).unwrap().0.profiles, with_minimum("0.6.1").profiles, "from the second relay");
        // Nothing published anywhere is the one case that starts empty.
        let (fresh, ..) = fake_relay();
        assert_eq!(async_runtime::block_on(load_draft(&with_relays("draft-fresh", &[&fresh]), false)).unwrap(), Default::default());
        // A policy signed by a key this Manage does not know is no empty policy.
        assert!(async_runtime::block_on(load_draft(&with_relays("draft-foreign", &[&up]), false)).unwrap_err().contains("different admin key"));
        // A draft that cannot be read is an error, and is kept when another one is saved.
        b.write(DRAFT, b"{\"newer\":1}").unwrap();
        assert!(load(false).unwrap_err().contains("not readable"));
        let (draft, base) = load(true).unwrap();
        save_draft(&b, &draft, &base).unwrap();
        assert_eq!(load(false).unwrap().0.profiles, with_minimum("0.6.1").profiles);
        let kept: Vec<PathBuf> = fs::read_dir(b.path("policy")).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains("unreadable")).collect();
        assert_eq!(kept.iter().map(|p| fs::read(p).unwrap()).collect::<Vec<_>>(), [b"{\"newer\":1}"]);
    }

    #[test]
    fn a_policy_of_a_newer_manage_is_not_opened_nor_replaced() {
        let ((r1, ..), (r2, ..)) = (fake_relay(), fake_relay());
        let app = with_relays("policy-newer", &[&r1, &r2]);
        let key = app.admin_key().unwrap();
        let put = |r: &String, payload: &str, serial| {
            let doc = serde_json::to_vec(&envelope::sign(payload.as_bytes(), &key)).unwrap();
            async_runtime::block_on(put_policy(&app, &[r.clone()], &doc, serial, &key.verifying_key())).remove(0);
        };
        let served = |r: &String| async_runtime::block_on(live_doc(r, &[key.verifying_key()]));
        // An old policy with a value that can no longer be published opens, to be repaired.
        let old = r#"{"serial":1,"issued_at":0,"profiles":{"technician":{"update.minimum-version":{"state":"locked","value":"0.5.x"}}}}"#;
        put(&r1, old, 1);
        put(&r2, old, 1);
        let draft = async_runtime::block_on(load_draft(&app, true)).unwrap().0;
        assert!(draft.validate().is_err() && draft.profiles["technician"].len() == 1);
        let seen = reviewed_policy(&app);
        // One relay has a policy with a rule this version cannot read; publishing would delete the rule.
        put(&r2, r#"{"serial":2,"issued_at":0,"profiles":{"technician":{"permission.audio":{"state":"forced"},"permission.clipboard":{"state":"off"}}}}"#, 2);
        let d = served(&r2);
        assert!(d.bundle.is_none() && d.serial == Some(2) && d.note.as_deref().unwrap().starts_with(NEWER_POLICY), "{:?}", d.note);
        let e = async_runtime::block_on(publish(&app, with_minimum("0.6.1"), None, seen)).unwrap_err();
        assert!(e.starts_with("Not published. ") && e.contains(NEWER_POLICY) && e.contains("forced"), "{e}");
        assert_eq!((served(&r1).serial, served(&r2).serial), (Some(1), Some(2)), "nothing was published");
        // On every relay: no draft either.
        put(&r1, r#"{"serial":2,"issued_at":0,"profiles":{},"not_after":9}"#, 2);
        let e = async_runtime::block_on(load_draft(&app, true)).unwrap_err();
        assert!(e.contains("could not be read") && e.contains(NEWER_POLICY) && e.contains("not_after"), "{e}");
    }

    /// A relay that was taken over has the server key list, which the admin key signed too.
    #[test]
    fn another_signed_document_served_as_the_policy_does_not_stop_a_publish() {
        let ((r1, ..), (r2, ..)) = (fake_relay(), fake_relay());
        let app = with_relays("policy-other-doc", &[&r1, &r2]);
        let key = app.admin_key().unwrap();
        let list = serde_json::to_vec(&envelope::sign(br#"{"serial":9,"issued_at":0,"keys":[]}"#, &key)).unwrap();
        async_runtime::block_on(put_policy(&app, &[r2.clone()], &list, 9, &key.verifying_key()));
        let live = async_runtime::block_on(live_doc(&r2, &[key.verifying_key()]));
        assert!(live.bundle.is_none() && live.note.as_deref().unwrap().starts_with("Not a valid policy: another kind of document"), "{:?}", live.note);
        let out = async_runtime::block_on(publish(&app, with_minimum("0.6.1"), Some(vec![r2.clone()]), vec![])).unwrap();
        assert_eq!(out["serial"], 1);
        assert!(async_runtime::block_on(live_doc(&r1, &[key.verifying_key()])).bundle.is_some());
    }

    #[test]
    fn an_import_keeps_the_old_keys_and_names_what_the_backup_lacks() {
        let app = temp_app("import");
        let mut old = Keys::generate().unwrap();
        let older = old.seal("passphrase").unwrap();
        let server = old.add_server_key();
        let first = old.seal("passphrase").unwrap();
        let other = Keys::generate().unwrap();
        assert_eq!(import_keys(&app, &first, "passphrase").unwrap(), None, "nothing to keep");
        assert!(import_keys(&app, &older, "wrong passphrase").is_err());
        assert_eq!(fs::read(app.path("keys.json")).unwrap(), first);
        let kept = [other.seal("passphrase").unwrap(), older.clone()].map(|d| import_keys(&app, &d, "passphrase").unwrap().unwrap());
        assert_ne!(kept[0], kept[1], "no kept file is overwritten");
        assert_eq!(Keys::open(&fs::read(app.path(&kept[0])).unwrap(), "passphrase").unwrap().admin_pub(), old.admin_pub());
        let lacks = import_changes(&old, &Keys::open(&older, "passphrase").unwrap());
        assert!(lacks.len() == 1 && lacks[0].contains(&server), "{lacks:?}");
        assert!(import_changes(&old, &other)[0].contains("different admin key"));
        assert!(import_changes(&old, &Keys::open(&first, "passphrase").unwrap()).is_empty());
    }

    #[test]
    fn a_release_is_checked_against_every_relay_before_signing() {
        let keys = Keys::generate().unwrap();
        // signed_index publishes the bytes "x"; the relay is one the sheet left out.
        let index = signed_index(&keys.admin, 3, &[("customer/darwin-universal", "0.7.0", false)]);
        let (r, seen) = api::tests::fake_relay(move |_, p, _| if p == "/download/stable/releases.json" { (200, index.clone()) } else { (404, b"not found".to_vec()) });
        // Behind: it does not know that 0.9.0 was halted, and nothing newer than that.
        let old = signed_index(&keys.admin, 2, &[("customer/darwin-universal", "0.9.0", false)]);
        let (behind, _) = api::tests::fake_relay(move |_, _, _| (200, old.clone()));
        let foreign = signed_index(&SigningKey::from_bytes(&[7; 32]), 4, &[]);
        let (foreign, _) = api::tests::fake_relay(move |_, _, _| (200, foreign.clone()));
        let (broken, _) = api::tests::fake_relay(|_, _, _| (500, b"down".to_vec()));
        let (empty, ..) = fake_relay();
        let app = with_relays("release-check", &[&empty, &r, &behind, &foreign, &broken]);
        *app.keys.lock().unwrap() = Some(keys);
        let check_on = |version: &str, data: &[u8], to: &[&String]| {
            let a: ReleaseArgs = serde_json::from_value(json!({"file": format!("C:/dist/TetherQS-{version}-universal.zip"), "kind": "customer", "platform": "darwin-universal", "channel": "stable", "version": version, "notes": "", "mandatory": false, "minimum_version": "", "forced": false})).unwrap();
            async_runtime::block_on(check_release(&app, &a, data, (to.iter().map(|s| s.to_string()).collect(), vec![])))
        };
        let check = |version: &str, data: &[u8]| check_on(version, data, &[&empty]);
        check("0.7.0", b"x").unwrap();
        check("0.7.1", b"y").unwrap();
        assert!(check("0.7.0", b"y").unwrap_err().contains("other bytes"));
        assert!(check("0.6.4", b"y").unwrap_err().contains("lower than the published 0.7.0"));
        assert!(check("0.9.0", b"y").unwrap_err().contains("other bytes"), "the relay that is behind counts too");
        // A relay whose index cannot be read gets no files; one no trusted key verifies stops the publish.
        let (to, left) = check_on("0.7.1", b"y", &[&empty, &broken]).unwrap();
        assert_eq!((to, left.len(), left[0].server.as_str(), left[0].ok), (vec![empty.clone()], 1, broken.as_str(), false));
        assert!(check_on("0.7.1", b"y", &[&broken]).unwrap_err().contains("could not be read"));
        assert!(check_on("0.7.1", b"y", &[&empty, &foreign]).unwrap_err().contains("no trusted admin key"));
        // The same index answers the policy's minimum version.
        let mut b = Bundle::default();
        b.profiles.insert("customer".into(), with_minimum("0.8.0").profiles["technician"].clone());
        b.groups.insert("desk".into(), tether_trust::policy::Group { profile: "customer".into(), overrides: with_minimum("0.7.5").profiles["technician"].clone() });
        seen.lock().unwrap().clear();
        let w = async_runtime::block_on(minimum_check(&app, &b)).unwrap();
        assert!(w.len() == 2 && w[0].contains("macOS: 0.7.0") && w[0].contains("Windows: no release") && w[1].starts_with("Group desk"), "{w:?}");
        assert_eq!(seen.lock().unwrap().len(), 1, "one read per channel, not per layer");
    }

    /// A key holder publishes a team proposal through Manage's own code, with a fake relay: the
    /// proposal is stored with the live document's hash, listed, signed with the vault at one above
    /// the live serial (not the proposal's huge one), then removed with the person's session key
    /// (`kid`: the relay's record names them); without a sign-in (break-glass) admin-signed.
    #[test]
    fn a_key_holder_publishes_a_proposal_and_removes_it_as_the_person() {
        let roster = br#"{"members":[]}"#.to_vec();
        let live = proposals::sha256_hex(&roster);
        let stored: std::sync::Arc<Mutex<Vec<Value>>> = Default::default();
        let (st, live_c) = (stored.clone(), live.clone());
        let (a, seen) = api::tests::fake_relay(move |m, p, body| match (m, p) {
            ("GET", "/api/admin/team") => (200, roster.clone()),
            ("PUT", "/api/admin/proposals/team") => {
                let mut v: Value = serde_json::from_slice(body).unwrap();
                v["id"] = json!("0123456789abcdef");
                v["author"] = json!({"key_fingerprint": "aa", "name": "Ed", "oid": "o1"});
                v["created"] = json!(1);
                st.lock().unwrap().push(v);
                (200, br#"{"id":"0123456789abcdef"}"#.to_vec())
            }
            ("GET", "/api/admin/proposals/team") => (200, serde_json::to_vec(&json!({"live": live_c, "proposals": *st.lock().unwrap()})).unwrap()),
            ("PUT", "/api/admin/team") | ("DELETE", "/api/admin/proposals/team/0123456789abcdef") => (204, Vec::new()),
            _ => (404, b"not found".to_vec()),
        });
        let app = with_relays("propose-publish", &[&a]);
        let doc = TeamDoc { serial: u64::MAX, oidc: None, roles: BTreeMap::new(), deny: Vec::new(), oidc_only: false, members: Vec::new() };
        let base = async_runtime::block_on(load_team(&app)).unwrap()["base"].as_str().unwrap().to_owned();
        assert_eq!(base, live, "hashed as the relay hashes it");
        async_runtime::block_on(proposals::put(&app, "team", &serde_json::to_value(&doc).unwrap(), "why", &base)).unwrap();
        let listed = async_runtime::block_on(proposals::list(&app, "team")).unwrap();
        let p = &listed["proposals"][0];
        assert_eq!((p["stale"].clone(), p["author"]["name"].clone()), (json!([]), json!("Ed")));
        let reviewed = reviewed_team(&app);
        let out = async_runtime::block_on(publish_team(&app, serde_json::from_value(p["doc"].clone()).unwrap(), None, reviewed)).unwrap();
        assert_eq!(out["serial"], 1, "one above the live serial, not the proposal's");
        let ids: BTreeMap<String, String> = serde_json::from_value(p["ids"].clone()).unwrap();
        async_runtime::block_on(proposals::delete(&app, "team", &ids, true)).unwrap();
        async_runtime::block_on(proposals::delete(&app, "team", &ids, false)).unwrap();
        let seen = seen.lock().unwrap();
        let put = seen.iter().find(|r| (r.0.as_str(), r.1.as_str()) == ("PUT", "/api/admin/team")).unwrap();
        let admin = app.admin_key().unwrap().verifying_key();
        assert_eq!(tether_trust::team::open(&put.3, &[admin]).unwrap().0.serial, 1, "signed with the vault");
        assert_eq!(tether_trust::reqauth::header_kid(&put.2), None);
        let dels: Vec<Option<&str>> = seen.iter().filter(|r| r.0 == "DELETE").map(|r| tether_trust::reqauth::header_kid(&r.2)).collect();
        assert_eq!(dels, [Some(tether_trust::team::key_id(&signin::SESSION_KEY.verifying_key()).as_str()), None]);
    }

    /// A relay with a team document (a plain roster at first), and what it serves.
    fn team_relay() -> (String, std::sync::Arc<Mutex<Vec<u8>>>) {
        let served = std::sync::Arc::new(Mutex::new(br#"{"members":[]}"#.to_vec()));
        let s = served.clone();
        let (r, _) = api::tests::fake_relay(move |m, p, body| match (m, p) {
            ("GET", "/api/admin/team") => (200, s.lock().unwrap().clone()),
            ("PUT", "/api/admin/team") => {
                *s.lock().unwrap() = body.to_vec();
                (204, Vec::new())
            }
            _ => (404, b"not found".to_vec()),
        });
        (r, served)
    }

    fn team_doc(serial: u64, deny: &[&str]) -> TeamDoc {
        TeamDoc { serial, oidc: None, roles: BTreeMap::new(), deny: deny.iter().map(|d| d.to_string()).collect(), oidc_only: false, members: Vec::new() }
    }

    #[test]
    fn a_publish_after_a_rollback_is_reviewed_before_this_pcs_copy_replaces_it() {
        let (r, served) = team_relay();
        let (a, b) = two_admins("team-rollback", &[&r]);
        let publish = |app: &App, d: TeamDoc, seen: Vec<TeamDoc>| async_runtime::block_on(publish_team(app, d, None, seen));
        for _ in 0..3 {
            publish(&a, team_doc(0, &[]), reviewed_team(&a)).unwrap();
        }
        // Restored from a backup; then B, whose PC knows of no higher serial, blocks a person.
        *served.lock().unwrap() = br#"{"members":[]}"#.to_vec();
        let old = reviewed_team(&a);
        let blocked = "00000000-0000-0000-0000-000000000001";
        assert_eq!(publish(&b, team_doc(0, &[blocked]), reviewed_team(&b)).unwrap()["serial"], 1);
        let before = served.lock().unwrap().clone();
        for seen in [old, vec![team_doc(3, &[])]] {
            let e = publish(&a, team_doc(0, &[]), seen).unwrap_err();
            assert!(e.contains("not the one you reviewed") && e.contains("serial 1 now"), "{e}");
        }
        assert_eq!(*served.lock().unwrap(), before, "the deny list is still in force");
        let l = async_runtime::block_on(load_team(&a)).unwrap();
        assert_eq!((&l["doc"]["serial"], &l["split"]), (&json!(3), &json!([{ "server": r, "doc": team_doc(1, &[blocked]) }])), "listed for comparison");
        assert_eq!(publish(&a, team_doc(0, &[blocked]), reviewed_team(&a)).unwrap()["serial"], 4);
    }

    #[test]
    fn team_copies_made_with_another_admin_key_do_not_count() {
        let (r, _) = team_relay();
        let app = with_relays("team-keys", &[&r]);
        // Another organisation's copy with a higher serial in the same data folder.
        let first = app.keys.lock().unwrap().replace(Keys::generate().unwrap()).unwrap().admin;
        app.write("team/published/30.json", &team_upload(&team_doc(30, &[]), &first).unwrap()).unwrap();
        let load = || async_runtime::block_on(load_team(&app));
        let l = load().unwrap();
        assert_eq!((&l["rolled_back"], &l["doc"]["serial"]), (&Value::Null, &json!(0)));
        assert!(l["ignored"].as_str().unwrap().contains("serial 30, signed with another admin key"), "{l}");
        assert_eq!(async_runtime::block_on(publish_team(&app, team_doc(0, &[]), None, reviewed_team(&app))).unwrap()["serial"], 1, "not above the other key's serial");
        // One this key signed counts, and so does one kept without its signature by an earlier version.
        app.write("team/published/7.json", &team_upload(&team_doc(7, &[]), &app.admin_key().unwrap()).unwrap()).unwrap();
        assert_eq!(load().unwrap()["doc"]["serial"], 7);
        app.write("team/published/8.json", &serde_json::to_vec(&team_doc(8, &[])).unwrap()).unwrap();
        assert_eq!(load().unwrap()["doc"]["serial"], 8);
        use base64::Engine;
        // Damaged copies of this key are an error, not another key's: broken JSON, or a signature that does not match.
        let mut changed: Value = serde_json::from_slice(&team_upload(&team_doc(9, &[]), &app.admin_key().unwrap()).unwrap()).unwrap();
        changed["team"]["payload"] = json!(base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(&team_doc(9, &["x"])).unwrap()));
        for damaged in [b"{".to_vec(), serde_json::to_vec(&changed).unwrap()] {
            app.write("team/published/9.json", &damaged).unwrap();
            assert!(load().unwrap_err().contains("9.json: not readable"));
        }
    }

    /// The team document's floor on this PC (M1-1): after the relay was rolled back to an older
    /// document it signed, Manage neither reuses a serial nor builds on the older document: it
    /// loads this PC's copy, says why, and publishes above this PC's serial.
    #[test]
    fn a_rolled_back_team_document_is_not_built_on() {
        let (a, served) = team_relay();
        let app = with_relays("team-floor", &[&a]);
        let member = |name: &str, k: &VerifyingKey| TeamMember { name: name.into(), key: tether_trust::key_to_b64(k), write: false, audit: false, sbom: true, agent: true, customers: vec!["*".into()], service: false, manage: Vec::new() };
        let anna = member("Anna", &app.admin_key().unwrap().verifying_key());
        let doc = |members: Vec<TeamMember>| TeamDoc { serial: 0, oidc: None, roles: BTreeMap::new(), deny: Vec::new(), oidc_only: false, members };
        let publish = |d: TeamDoc| async_runtime::block_on(publish_team(&app, d, None, reviewed_team(&app))).unwrap()["serial"].as_u64().unwrap();
        assert_eq!(publish(doc(vec![anna.clone()])), 1);
        let first = served.lock().unwrap().clone();
        // Anna removed at serial 2; then the relay is restored from a backup holding serial 1.
        assert_eq!(publish(doc(Vec::new())), 2);
        *served.lock().unwrap() = first;
        let l = async_runtime::block_on(load_team(&app)).unwrap();
        assert_eq!(l["doc"]["members"], json!([]), "this PC's copy of serial 2, not the relay's serial 1 with Anna");
        assert!(l["rolled_back"].as_str().unwrap().contains("serial 1 but this PC published serial 2"), "{l}");
        assert_eq!(l["differ"], json!([a]));
        assert_eq!(publish(doc(Vec::new())), 3, "above this PC's serial, not one above the relay's");
        let l = async_runtime::block_on(load_team(&app)).unwrap();
        assert_eq!((l["rolled_back"].clone(), l["doc"]["serial"].clone()), (Value::Null, json!(3)));
    }

    /// While signed in without KeyHolder (roles as the relays state them now), the vault signs
    /// nothing and does not hand out a server's secret key; with KeyHolder it does.
    #[test]
    fn without_key_holder_the_vault_does_not_hand_out_the_server_key() {
        let app = temp_app("gate");
        *app.keys.lock().unwrap() = Some(Keys::generate().unwrap());
        let folder = app.path("out").to_string_lossy().into_owned();
        signin::TEST_ROLES.with(|t| *t.borrow_mut() = Some(vec!["auditor".into()]));
        assert_eq!(save_key_files(&app, "x", folder.clone()), Err(NOT_KEY_HOLDER.to_owned()));
        assert_eq!(app.admin_key().unwrap_err(), NOT_KEY_HOLDER);
        signin::TEST_ROLES.with(|t| *t.borrow_mut() = Some(vec!["key-holder".into()]));
        assert_eq!(save_key_files(&app, "x", folder), Err("This key was not generated on this PC.".to_owned()));
        signin::TEST_ROLES.with(|t| *t.borrow_mut() = None);
    }

    #[test]
    fn a_proposals_files_are_checked_by_hash_before_signing() {
        let f = vec![FileHash { name: "Tether_0.7.0_x64-setup.exe".into(), sha256: proposals::sha256_hex(b"build").to_uppercase() }];
        assert!(expected(Some(&f), "C:\\dist\\x.exe", b"build").is_ok());
        assert!(expected(None, "x.exe", b"other").is_ok(), "no proposal: nothing to compare");
        assert!(expected(Some(&[]), "x.exe", b"other").unwrap_err().contains("names no files"), "a proposal without files");
        let e = expected(Some(&f), "x.exe", b"other").unwrap_err();
        assert!(e.contains("Tether_0.7.0_x64-setup.exe") && e.contains(&proposals::sha256_hex(b"other")) && e.ends_with("nothing was published."), "{e}");
    }

    fn with_grant(token: &str) -> Bundle {
        let mut b: Bundle = serde_json::from_str(r#"{"serial":0,"issued_at":0,"groups":{"monitored":{"profile":"technician","overrides":{"health.agent":{"state":"on","value":"install"}}}}}"#).unwrap();
        b.groups.get_mut("monitored").unwrap().overrides.insert(grants::GRANT.into(), tether_trust::policy::Rule { state: tether_trust::policy::State::On, value: Some(token.into()) });
        b
    }

    /// Renew, publish, a relay that failed, Bring up to date and Revoke again, with fake relays:
    /// the old grant is revoked on all relays or on none, and what each step says.
    #[test]
    fn a_renewed_grant_is_revoked_only_once_every_relay_serves_the_new_policy() {
        let _one = api::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let ((a, _, seen_a), (b, codes_b, seen_b)) = (fake_relay(), fake_relay());
        let app = with_relays("renew-relays", &[&a, &b]);
        let old = grant_new(&app, "group:monitored", "", None).unwrap();
        async_runtime::block_on(publish(&app, with_grant(&old), None, reviewed_policy(&app))).unwrap();
        let new = grant_new(&app, "group:monitored", "", Some(&old)).unwrap();
        let old_id = grants::peek(&old).unwrap().id;
        // b refuses the new policy: a serves it, b still the old one, so the old grant is revoked nowhere.
        codes_b.lock().unwrap().0 = 500;
        let out = async_runtime::block_on(publish(&app, with_grant(&new), None, reviewed_policy(&app))).unwrap();
        assert!(revokes(&seen_a).is_empty() && revokes(&seen_b).is_empty(), "{:?}", revokes(&seen_a));
        let note = out["relays"][0]["detail"]["note"].as_str().unwrap();
        assert_eq!(note, format!("Old enrolment grant {old_id} stays valid until every relay serves a policy without it; not yet on {b}."));
        let j = grant_journal(&app).unwrap();
        assert_eq!(grants::pending(&j, &app.servers(), api::now())[0]["waiting"], json!([b]));
        // Bring up to date: b takes it, the old grant goes to both at once.
        codes_b.lock().unwrap().0 = 200;
        let out = async_runtime::block_on(sync(&app)).unwrap();
        assert_eq!((revokes(&seen_a).len(), revokes(&seen_b).len()), (1, 1));
        assert!(revokes(&seen_b)[0].contains(&old_id), "{:?}", revokes(&seen_b));
        let by = |sv: &String| out.iter().find(|r| &r.server == sv).unwrap().detail.clone();
        assert_eq!(by(&a)["note"], json!(format!("Old enrolment grant {old_id} revoked")));
        assert_eq!(by(&b)["note"], json!(format!("Old enrolment grant {old_id} revoked")));
        assert!(grants::pending(&grant_journal(&app).unwrap(), &app.servers(), api::now()).is_empty());
    }

    /// The warning when a relay refuses the revoke, and Revoke again.
    /// Two relays, one of which has an old reset for the ID, signed on a PC whose clock is ahead.
    #[test]
    fn a_device_is_allowed_on_every_relay_and_a_relay_that_lacks_it_is_brought_up_to_date() {
        let admin = tether_trust::generate_key();
        let sign = |at| serde_json::to_value(envelope::sign(&serde_json::to_vec(&HostKeyReset::new("123456789", &"a".repeat(64), at).unwrap()).unwrap(), &admin)).unwrap();
        let relay = |resets: Vec<Value>| {
            let list = Mutex::new(resets);
            api::tests::fake_relay(move |method, path, body| {
                assert_eq!(path, HOST_KEYS);
                let mut l = list.lock().unwrap();
                if method == "POST" {
                    l.push(serde_json::from_slice(body).unwrap());
                    return (204, Vec::new());
                }
                (200, json!({"mode": "count", "admin_key": true, "changes": [], "resets": *l}).to_string().into_bytes())
            })
        };
        let ahead = api::now() + 1000;
        let foreign = serde_json::to_value(envelope::sign(&serde_json::to_vec(&HostKeyReset::new("123456789", &"c".repeat(64), ahead + 50).unwrap()).unwrap(), &tether_trust::generate_key())).unwrap();
        let (a, _) = relay(vec![sign(ahead), sign(5), foreign]);
        let (b, seen_b) = relay(vec![]);
        let app = with_relays("host-keys", &[&a, &b]);
        app.keys.lock().unwrap().as_mut().unwrap().admin = admin.clone();
        use async_runtime::block_on as run;
        let posts = || seen_b.lock().unwrap().iter().filter(|r| r.0 == "POST").map(|r| HostKeyReset::open(&r.3, &[admin.verifying_key()]).unwrap()).collect::<Vec<_>>();

        // Sent on: the newest one that verifies, once.
        assert!(run(send_host_keys(&app)).unwrap().iter().all(|r| r.ok));
        assert!(run(send_host_keys(&app)).unwrap().iter().all(|r| r.ok));
        assert_eq!(posts().iter().map(|r| r.at).collect::<Vec<_>>(), [ahead]);
        // A new one is newer than every one the relays have.
        assert!(run(reset_host_key(&app, "123456789", &"b".repeat(64))).unwrap().iter().all(|r| r.ok));
        assert_eq!((posts()[1].at, posts()[1].device.as_str()), (ahead + 1, "b".repeat(64).as_str()));
        assert!(run(reset_host_key(&app, "123456789", "3FA9 01C2")).is_err());
    }

    #[test]
    fn a_refused_revoke_is_a_warning_and_revoke_again_finishes_it() {
        let _one = api::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let ((a, codes_a, seen_a), (b, _, _)) = (fake_relay(), fake_relay());
        let app = with_relays("revoke-warn", &[&a, &b]);
        let old = grant_new(&app, "group:monitored", "", None).unwrap();
        async_runtime::block_on(publish(&app, with_grant(&old), None, reviewed_policy(&app))).unwrap();
        let new = grant_new(&app, "group:monitored", "", Some(&old)).unwrap();
        let old_id = grants::peek(&old).unwrap().id;
        codes_a.lock().unwrap().1 = 500;
        let out = async_runtime::block_on(publish(&app, with_grant(&new), None, reviewed_policy(&app))).unwrap();
        let warn = out["relays"][0]["detail"]["warning"].as_str().unwrap();
        assert!(warn.starts_with(&format!("Old enrolment grant {old_id} not revoked: ")), "{warn}");
        assert_eq!((warn.ends_with("Use Revoke again under Policy, Health monitoring."), warn.ends_with("It is tried again with the next policy you publish.")), (grants::BUILD, !grants::BUILD), "{warn}");
        assert_eq!(out["relays"][1]["detail"]["note"], json!(format!("Old enrolment grant {old_id} revoked")));
        let p = grants::pending(&grant_journal(&app).unwrap(), &app.servers(), api::now());
        assert_eq!(p[0]["relays"], json!([a]));
        codes_a.lock().unwrap().1 = 200;
        let again = async_runtime::block_on(revoke_pending(&app)).unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!((again[0].server.as_str(), again[0].ok, again[0].detail["note"].as_str(), again[0].detail["id"].as_str()), (a.as_str(), true, Some(format!("Grant {old_id} revoked").as_str()), Some(old_id.as_str())));
        assert_eq!(revokes(&seen_a).len(), 2);
    }

    /// Revoke after a Renew: the new grant and the old one (the one live on the relays), on every
    /// relay at once; the results name each grant.
    #[test]
    fn revoke_after_renew_revokes_the_live_grant_too() {
        let _one = api::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let ((a, _, seen_a), (b, codes_b, seen_b)) = (fake_relay(), fake_relay());
        let app = with_relays("revoke-renew", &[&a, &b]);
        let old = grant_new(&app, "group:monitored", "", None).unwrap();
        async_runtime::block_on(publish(&app, with_grant(&old), None, reviewed_policy(&app))).unwrap();
        let new = grant_new(&app, "group:monitored", "", Some(&old)).unwrap();
        codes_b.lock().unwrap().1 = 500;
        let out = async_runtime::block_on(revoke_layer_now(&app, "group:monitored", &new)).unwrap();
        let (old_id, new_id) = (grants::peek(&old).unwrap().id, grants::peek(&new).unwrap().id);
        for id in [&old_id, &new_id] {
            assert!(revokes(&seen_a).iter().any(|l| l.contains(id.as_str())) && revokes(&seen_b).iter().any(|l| l.contains(id.as_str())), "{id}");
            let on_a = out.iter().find(|r| r.server == a && r.detail["id"] == json!(id)).unwrap();
            assert_eq!(on_a.detail["note"], json!(format!("Grant {id} revoked")));
            let on_b = out.iter().find(|r| r.server == b && r.detail["id"] == json!(id)).unwrap();
            assert!(!on_b.ok && on_b.error.as_deref().unwrap().starts_with(&format!("Grant {id} not revoked: ")), "{on_b:?}");
        }
        assert_eq!(out.len(), 4);
        // The published policy still carries the old grant: now revoked here, so it blocks publish.
        assert!(publish_check_in(&app, &with_grant(&old), true).unwrap_err().contains("was revoked"));
    }

    /// A policy that does not use the health features goes out byte for byte as before: the
    /// signed body is the 0.6 serialisation with the new serial and time.
    #[test]
    fn a_policy_without_the_features_publishes_the_same_bytes() {
        let _one = api::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (a, _, seen) = fake_relay();
        let app = with_relays("same-bytes", &[&a]);
        let old = r#"{"serial":7,"issued_at":1700000000,"profiles":{"technician":{"permission.clipboard":{"state":"off"}}},"groups":{"g":{"profile":"customer","overrides":{}}},"assignments":{"u1":"g"}}"#;
        let out = async_runtime::block_on(publish(&app, serde_json::from_str(old).unwrap(), None, reviewed_policy(&app))).unwrap();
        let put = seen.lock().unwrap().iter().find(|l| l.starts_with("PUT /api/admin/policy ")).cloned().unwrap();
        let doc: envelope::Signed = serde_json::from_str(put.trim_start_matches("PUT /api/admin/policy ")).unwrap();
        use base64::Engine;
        let body = base64::engine::general_purpose::STANDARD.decode(&doc.payload).unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["serial"], out["serial"]);
        let want = old.replace("\"serial\":7,\"issued_at\":1700000000", &format!("\"serial\":{},\"issued_at\":{}", v["serial"], v["issued_at"]));
        assert_eq!(String::from_utf8(body).unwrap(), want);
        assert!(revokes(&seen).is_empty());
    }

    #[test]
    fn a_custom_app_cannot_set_the_health_features() {
        let key = tether_trust::generate_key();
        for id in [grants::AGENT, grants::GRANT] {
            let p = CustomProfile { id: "x".into(), name: "X".into(), accent: String::new(), welcome: String::new(), logo_png: String::new(), layer: Layer::from([(id.to_owned(), tether_trust::policy::Rule { state: tether_trust::policy::State::On, value: Some("install".into()) })]), issued_at: 0, ..Default::default() };
            let e = custom_body(&p, &key, "t", 1, "stable").unwrap_err();
            assert!(e.starts_with(&format!("A custom app cannot set {id}: its signed profile has no serial and cannot be revoked.")), "{e}");
        }
    }

    #[test]
    fn saving_a_draft_with_the_old_grant_again_restores_it() {
        let app = with_relays("restore", &[&"http://127.0.0.1:9".to_owned()]);
        let old = grant_new(&app, "group:monitored", "", None).unwrap();
        let _new = grant_new(&app, "group:monitored", "", Some(&old)).unwrap();
        save_draft(&app, &with_grant(&old), "").unwrap();
        let j = grant_journal(&app).unwrap();
        assert_eq!((j[0].state, j[1].state), (grants::GrantState::Active, grants::GrantState::Replaced));
    }

    #[test]
    fn deleting_a_group_revokes_its_grants_for_the_next_publish() {
        let app = with_relays("group-gone", &[&"http://127.0.0.1:9".to_owned()]);
        let token = grant_new(&app, "group:monitored", "", None).unwrap();
        grant_new(&app, "profile:technician", "", None).unwrap();
        save_draft(&app, &with_grant(&token), "").unwrap();
        assert_eq!(grant_journal(&app).unwrap().iter().map(|e| e.state).collect::<Vec<_>>(), [grants::GrantState::Active, grants::GrantState::Active]);
        // The group leaves the draft: its grant is revoked (pending on every relay), the profile's one is not.
        save_draft(&app, &Bundle::default(), "").unwrap();
        let j = grant_journal(&app).unwrap();
        assert_eq!(j.iter().map(|e| e.state).collect::<Vec<_>>(), [grants::GrantState::Revoked, grants::GrantState::Active]);
        let p = grants::pending(&j, &app.servers(), api::now());
        assert_eq!((p.len(), p[0]["id"].as_str(), p[0]["layer"].as_str()), (1, Some(grants::peek(&token).unwrap().id.as_str()), Some("group:monitored")));
    }

    #[test]
    fn signing_key_answer_must_be_one_key() {
        let k = tether_trust::key_to_b64(&tether_trust::generate_key().verifying_key());
        assert_eq!(parse_signing_key(format!("{k}\n").as_bytes()), Some(k.clone()));
        assert_eq!(parse_signing_key(b"Tether relay"), None);
        assert_eq!(parse_signing_key(format!("{k}{k}").as_bytes()), None);
    }

    #[test]
    fn prune_plans_merge_one_relay_protects() {
        let v = |ver: &str, why: &[&str]| json!({ "version": ver, "files": [format!("TetherQS-{ver}.exe"), format!("TetherQS-{ver}.exe.sig")], "bytes": 20, "why": why });
        let plan = |serial: u64, keep: Vec<Value>, drop: Vec<Value>| json!({ "groups": [{ "channel": "stable", "dir": "customer/windows-x86_64", "published": "0.5.24", "index_serial": serial, "keep": keep, "drop": drop }] });
        let a = plan(8, vec![v("0.5.24", &["index"])], vec![v("0.5.21", &[]), v("0.5.22", &[]), v("0.5.9", &[])]);
        // Relay b still publishes 0.5.22 (lagging) and never had 0.5.9.
        let b = plan(7, vec![v("0.5.24", &["newer"]), v("0.5.22", &["index"])], vec![v("0.5.21", &[])]);
        let m = merge_plans(2, &[("https://a".into(), a), ("https://b".into(), b)]);
        let vs = m["groups"][0]["versions"].as_array().unwrap();
        assert_eq!(vs.iter().map(|v| (v["version"].as_str().unwrap(), v["offer"] == true)).collect::<Vec<_>>(), [("0.5.24", false), ("0.5.22", false), ("0.5.21", true), ("0.5.9", true)]);
        assert_eq!(vs[0]["why"], json!(["index", "newer"]));
        assert_eq!(vs[1]["relays"], json!({ "https://a": "drop", "https://b": "keep" }));
        assert_eq!((m["offer"]["versions"].as_u64(), m["offer"]["files"].as_u64(), m["offer"]["bytes"].as_u64(), m["kept_versions"].as_u64()), (Some(2), Some(4), Some(40), Some(2)));
        assert_eq!(m["index_differs"], true);
        let d = |v: &str| PruneVer { channel: "stable".into(), dir: "customer/windows-x86_64".into(), version: v.into() };
        assert_eq!(offered(&m), vec![d("0.5.21"), d("0.5.9")]);
        // Same serials: no "sync first".
        let same = merge_plans(2, &[("https://a".into(), plan(8, vec![], vec![])), ("https://b".into(), plan(8, vec![], vec![]))]);
        assert_eq!(same["index_differs"], false);
    }

    #[test]
    fn cdn_assets_pin_their_versions() {
        let a = |g: &str, v: &str| cdn::Asset { hash: "h".into(), size: 1, group: g.into(), version: v.into() };
        let assets: cdn::Assets = [
            ("/stable/customer/windows-x86_64/TetherQS-0.5.24.exe.gz".to_owned(), a("stable/customer/windows-x86_64", "0.5.24")),
            ("/stable/customer/windows-x86_64/TetherQS-0.5.23.exe.gz".to_owned(), a("stable/customer/windows-x86_64", "0.5.23")),
            ("/stable/customer/windows-x86_64/TetherQS-0.5.23.exe.sig".to_owned(), a("stable/customer/windows-x86_64", "0.5.23")),
            ("/stable/technician/windows-x86_64/Tether_0.5.24_x64-setup.exe".to_owned(), a("stable/technician/windows-x86_64", "0.5.24")),
        ]
        .into_iter()
        .collect();
        let pins = cdn_pins(&assets);
        assert_eq!(pins.len(), 3);
        assert!(pins.contains(&PruneVer { channel: "stable".into(), dir: "customer/windows-x86_64".into(), version: "0.5.23".into() }));
        assert!(prune_error("Not found on the server. (HTTP 404: not found)".into()).contains("update its tether-api"));
    }

    /// While one relay does not answer the dry run, nothing is offered or deleted, and every relay
    /// gets a result naming the silent one.
    #[test]
    fn prune_waits_for_a_silent_relay() {
        let v = |ver: &str| json!({ "version": ver, "files": ["f"], "bytes": 5, "why": [] });
        let plan = json!({ "groups": [{ "channel": "stable", "dir": "customer/windows-x86_64", "published": "3", "index_serial": 1, "keep": [], "drop": [v("1")] }] });
        let mut m = merge_plans(2, &[("https://a".into(), plan)]);
        assert_eq!(offered(&m).len(), 1);
        withhold(&mut m);
        assert!(offered(&m).is_empty());
        assert_eq!(m["groups"][0]["versions"][0]["withheld"], true);
        assert_eq!(m["offer"]["versions"], 0);
        let out = prune_blocked(&["https://a".into(), "https://b".into()], &[json!({ "server": "https://b", "error": "No answer" })]);
        assert!(out.iter().all(|r| !r.ok));
        assert!(out[0].error.as_deref().unwrap().contains("https://b does not answer"), "{out:?}");
        assert!(out[1].error.as_deref().unwrap().starts_with("not reachable (No answer)"), "{out:?}");
    }

    /// A release copy from the first relay that answers: one that accepts and never answers costs
    /// api::QUICK, then the next one serves it; for the copy's next file it is not asked again.
    #[test]
    fn fetch_file_moves_on_from_a_silent_relay() {
        let _one = api::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use std::io::{Read, Write};
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let good = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let relays = vec![format!("http://{}", silent.local_addr().unwrap()), format!("http://{}", good.local_addr().unwrap())];
        let hold = std::thread::spawn(move || {
            let s = silent.accept().unwrap();
            std::thread::sleep(api::QUICK + std::time::Duration::from_secs(3));
            drop(s);
        });
        std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = good.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").unwrap();
            }
        });
        let t = std::time::Instant::now();
        let dead = Dead::default();
        let got = async_runtime::block_on(fetch_file(&relays, &dead, "/download/stable/x/a.exe")).unwrap();
        assert_eq!(got.as_deref(), Some(&b"hello"[..]));
        assert!(t.elapsed() < api::QUICK + std::time::Duration::from_secs(2), "{:?}", t.elapsed());
        assert!(dead.lock().unwrap().contains_key(&relays[0]));
        let t = std::time::Instant::now();
        let got = async_runtime::block_on(fetch_file(&relays, &dead, "/download/stable/x/a.exe.sig")).unwrap();
        assert_eq!(got.as_deref(), Some(&b"hello"[..]));
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "the silent relay was asked again: {:?}", t.elapsed());
        hold.join().unwrap();
    }

    /// "Not found" only when every relay answered; a 404 is shown before another relay's timeout.
    #[test]
    fn silent_relays_are_named_not_hidden_behind_not_found() {
        assert_eq!(none_found("x is not there.".into(), 2, vec![]), "x is not there.");
        assert_eq!(none_found("x is not there.".into(), 1, vec!["a: not reachable (t)".into()]), "No relay answered: a: not reachable (t)");
        assert!(none_found("x is not there.".into(), 2, vec!["a: not reachable (t)".into()]).starts_with("x is not there. Not checked"));
        let e = diag_errors(true, vec![("a".into(), "No answer from the server in time.".into()), ("b".into(), "Not found on the server. (HTTP 404: not found)".into())]);
        assert!(e.starts_with("b: not on this relay") && e.contains("a: not reachable (No answer"), "{e}");
        assert_eq!(diag_errors(false, vec![("a".into(), "boom".into())]), "boom");
    }

    #[test]
    fn none_ok_only_when_every_relay_failed() {
        let ok = RelayResult::of("a", Ok(Value::Null));
        assert!(none_ok(&[ok, RelayResult::of("b", Err("down".into()))]).is_none());
        assert_eq!(none_ok(&[RelayResult::of("b", Err("down".into()))]).unwrap(), "b: down");
    }

    #[test]
    fn server_key_serial_only_from_verified_lists_and_expiry_ahead() {
        // A relay serving or claiming a huge serial it could not get signed must not count.
        assert_eq!(verified_serial(&json!({ "verified": false, "serial": u64::MAX })), None);
        assert_eq!(verified_serial(&json!({ "reachable": true, "note": "none" })), None);
        assert_eq!(verified_serial(&json!({ "verified": true, "serial": 4 })), Some(4));
        assert_eq!(next_serial([3, 9, 4], "x").unwrap(), 10);
        assert_eq!(next_serial([], "x").unwrap(), 1);
        assert!(next_serial([u64::MAX], "x").unwrap_err().contains("exhausted"));
        let k = |expires| ServerKey { key: "k".repeat(44), not_before: 0, expires };
        assert!(check_expiry(&[k(0)], 1000).is_ok());
        assert!(check_expiry(&[k(1000 + 7200), k(0)], 1000).is_ok());
        assert!(check_expiry(&[k(999), k(0)], 1000).is_err(), "already passed");
        assert!(check_expiry(&[k(1000 + 60), k(0)], 1000).is_err(), "too soon");
    }
}
