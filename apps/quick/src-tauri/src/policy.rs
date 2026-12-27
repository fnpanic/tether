//! Minimal policy client for the `customer` profile (docs/api.md): fetch the signed bundle,
//! verify it against the compiled-in admin key(s), reject older serials, cache it, resolve it and
//! apply the core options. Every relay is asked, the highest serial wins. Heartbeat after every
//! check. The signed server key list (docs/key-rotation.md) and the access list (`access.rs`) are
//! fetched, cached (`server-keys.json`, `access.json`) and applied the same way.

use std::{
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, RwLock,
    },
    time::{Duration, Instant},
};

use hbb_common::config::{Config, LocalConfig, DEFAULT_SETTINGS, OVERWRITE_SETTINGS};
use reqwest::blocking::{Client, RequestBuilder, Response};
use tether_trust::{
    envelope,
    policy::{feature, parse_servers, resolve_with, server_host, Bundle, Effective, FLOOR, MAX_DOC, PROFILE_CUSTOMER, SERVERS_LIST, DIRECT},
    relays, serverkeys, VerifyingKey,
};

const ADMIN_KEYS: Option<&str> = option_env!("TETHER_ADMIN_PUB_KEY");
const SERVER: Option<&str> = option_env!("TETHER_SERVER");

static EFFECTIVE: RwLock<Option<Effective>> = RwLock::new(None);
/// Core options this module put into OVERWRITE_SETTINGS, removed again when policy unlocks them.
static APPLIED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn current() -> Effective {
    EFFECTIVE
        .read()
        .unwrap()
        .clone()
        .unwrap_or_else(|| resolved(None, ""))
}

/// Policy for this module: bundle layers plus the custom app's settings and branding, if any.
fn resolved(bundle: Option<&Bundle>, device: &str) -> Effective {
    let mut eff = resolve_with(bundle, PROFILE_CUSTOMER, device, crate::custom::layer(), None);
    if let Some(p) = crate::custom::profile() {
        crate::custom::brand(&mut eff, p);
    }
    eff
}

/// The API server that answered last (else the first compiled-in one), or None in builds without
/// a pinned server.
pub fn base_url() -> Option<String> {
    base_urls().into_iter().next()
}

/// Debug builds only: `TETHER_DEV_API` (comma-separated `http://` stand-ins) replaces the servers,
/// for the end-to-end tests (as in the technician app). Always `None` in release builds.
pub fn dev_apis() -> Option<Vec<String>> {
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("TETHER_DEV_API") {
        return Some(v.split(',').map(|b| b.trim().trim_end_matches('/').to_owned()).filter(|b| !b.is_empty()).collect());
    }
    None
}

/// `https://<host>` of every server (compiled-in, then policy `servers.list`), last good first.
pub fn base_urls() -> Vec<String> {
    if let Some(v) = dev_apis() {
        return v;
    }
    if SERVER.is_none() {
        return Vec::new(); // never the upstream public servers
    }
    let mut v: Vec<String> = hbb_common::config::own_rendezvous_servers()
        .iter()
        .map(|h| server_host(h.trim()))
        .filter(|h| !h.is_empty())
        .map(|h| format!("https://{h}"))
        .collect();
    v.dedup();
    let last = LAST_BASE.lock().unwrap().clone();
    if let Some(i) = v.iter().position(|b| *b == last) {
        let b = v.remove(i);
        v.insert(0, b);
    }
    v
}

static LAST_BASE: Mutex<String> = Mutex::new(String::new());

/// `servers.list` → extra rendezvous servers (host names only, see `parse_servers`); the host
/// registers with all of them. True when the list changed.
fn apply_servers(eff: &Effective) -> bool {
    let list = parse_servers(eff.get(SERVERS_LIST)).unwrap_or_default();
    let mut cur = hbb_common::config::POLICY_RENDEZVOUS_SERVERS.write().unwrap();
    if *cur == list {
        return false;
    }
    hbb_common::log::info!("policy servers: {list:?}");
    *cur = list;
    true
}

/// HTTPS requests that take the routes of the relay connection (as `api_via` and `fetch` of the
/// technician app): through the detected system proxy, then direct; to a relay on port 443, then 80.
/// TLS is always verified.
pub struct Http {
    proxy: Option<String>,
    https_only: bool,
}

/// The route that worked last is tried first: `(through the proxy, port 443)`.
static ROUTE: Mutex<(bool, bool)> = Mutex::new((true, true));

/// Through the proxy of the relay connection (`netpolicy::apply`).
pub fn http() -> Http {
    Http { proxy: DEFAULT_SETTINGS.read().unwrap().get("proxy-url").cloned(), https_only: dev_apis().is_none() }
}

impl Http {
    /// Request to a relay's API: the first route with an answer counts, whatever its status.
    pub fn api(&self, url: &str, build: impl Fn(&Client, &str) -> RequestBuilder) -> Result<Response, String> {
        self.api_within(url, Duration::from_secs(30), Duration::from_secs(120), build)
    }

    /// [`Http::api`] with limits for one route and for all of them.
    pub fn api_within(&self, url: &str, each: Duration, all: Duration, build: impl Fn(&Client, &str) -> RequestBuilder) -> Result<Response, String> {
        self.send(url, true, each, all, build)
    }

    /// GET of a release file, also from a CDN: only success counts, and only port 443 is tried.
    pub fn download(&self, url: &str, all: Duration) -> Result<Response, String> {
        self.send(url, false, all, all, |c, u| c.get(u))
    }

    fn send(&self, url: &str, api: bool, each: Duration, all: Duration, build: impl Fn(&Client, &str) -> RequestBuilder) -> Result<Response, String> {
        let end = Instant::now() + all;
        let mut routes = Vec::new();
        for proxy in self.proxy.as_deref().map(Some).into_iter().chain([None]) {
            routes.push((proxy, true, url.to_owned()));
            routes.extend(on_port_80(url).filter(|_| api).map(|u| (proxy, false, u)));
        }
        let good = *ROUTE.lock().unwrap();
        routes.sort_by_key(|(p, tls_port, _)| (p.is_some(), *tls_port) != good);
        let mut error = None;
        for (proxy, tls_port, u) in routes {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let r = self.client(proxy, api).and_then(|c| build(&c, &u).timeout(each.min(left)).send()).and_then(|r| if api { Ok(r) } else { r.error_for_status() });
            match r {
                Ok(r) => {
                    *ROUTE.lock().unwrap() = (proxy.is_some(), tls_port);
                    return Ok(r);
                }
                // Of the first route: the others fail on most networks for a reason of their own.
                Err(e) => drop(error.get_or_insert_with(|| crate::commands::with_causes(&e))),
            }
        }
        Err(error.unwrap_or_else(|| "timed out".into()))
    }

    fn client(&self, proxy: Option<&str>, api: bool) -> reqwest::Result<Client> {
        let mut b = Client::builder()
            .use_native_tls() // Windows trust store: corporate TLS-inspection roots work.
            .https_only(self.https_only)
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .user_agent(concat!("TetherQS/", env!("CARGO_PKG_VERSION")));
        if api {
            // To the relay itself, never where it points.
            b = b.redirect(reqwest::redirect::Policy::none());
        }
        if let Some(p) = proxy {
            b = b.proxy(reqwest::Proxy::all(p)?);
        }
        b.build()
    }
}

/// The same request to a relay's port 80 (TLS too); None for a URL that names a port, or is not https.
fn on_port_80(url: &str) -> Option<String> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    (!host.contains(':')).then(|| format!("https://{host}:80/{path}"))
}

pub fn trusted_keys() -> Vec<VerifyingKey> {
    ADMIN_KEYS
        .unwrap_or("")
        .split(',')
        .filter(|k| !k.trim().is_empty())
        .filter_map(|k| tether_trust::key_from_b64(k).ok())
        .collect()
}

fn open(raw: &[u8], keys: &[VerifyingKey]) -> Result<Bundle, String> {
    Bundle::from_json(&envelope::open_json(raw, keys)?)
}

/// A fetched document is accepted only if valid and not older than the applied serial and the
/// `floor` (the highest serial ever accepted). `Ok(None)`: the applied serial, nothing to do.
fn accept(raw: &[u8], keys: &[VerifyingKey], applied: u64, floor: u64) -> Result<Option<Bundle>, String> {
    let b = open(raw, keys)?;
    let last = applied.max(floor);
    if b.serial < last {
        return Err(format!("policy serial {} is older than {last}", b.serial));
    }
    Ok((b.serial != applied).then_some(b))
}

/// Highest policy serial ever accepted, kept beside the cache (as the technician app does): with
/// `policy.json` missing or replaced, an older signed policy still does not come back.
fn serial_floor(dir: &Path) -> u64 {
    std::fs::read_to_string(dir.join("policy-serial")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// Stable per-install id for heartbeat and group assignment.
pub fn device_uuid() -> String {
    let u = LocalConfig::get_option("tether-uuid");
    if !u.is_empty() {
        return u;
    }
    let u = uuid::Uuid::new_v4().to_string();
    LocalConfig::set_option("tether-uuid".into(), u.clone());
    u
}

fn set(bundle: Option<&Bundle>) {
    let eff = resolved(bundle, &device_uuid());
    if !eff.rejected.is_empty() {
        hbb_common::log::warn!("policy {}: rules not applied: {}", eff.serial, eff.rejected.join("; "));
    }
    apply_core(&eff);
    // Also after start: the admin's wording arrives with the first fetch.
    librustdesk::ui::cm::set_record_consent_text(text(&eff, "recording.consent-text"));
    // Servers first: apply_direct points STUN at every server.
    let servers_changed = apply_servers(&eff);
    crate::netpolicy::apply_direct(eff.get(DIRECT));
    let group = eff.group.clone();
    *EFFECTIVE.write().unwrap() = Some(eff);
    crate::access::load(Config::path("access.json"), trusted_keys(), PROFILE_CUSTOMER, group);
    apply_incoming();
    crate::commands::revoke_denied(&current());
    if servers_changed {
        librustdesk::ui::api::restart_rendezvous();
    }
}

/// Why new sessions are refused: the reason for the window, and the text the technician sees (the
/// technician app's `incoming_refusal`).
fn refusal_for(incoming_on: bool, update_required: bool) -> Option<(&'static str, &'static str)> {
    if !incoming_on {
        Some(("incoming-disabled", "This device does not accept incoming sessions (set by its organisation)."))
    } else if update_required {
        Some(("update-required", "This device must be updated before it accepts sessions."))
    } else {
        None
    }
}

pub fn refusal() -> Option<(&'static str, &'static str)> {
    refusal_for(current().on("connect.incoming"), crate::update::blocked())
}

/// Tells the core whether to refuse new sessions before any login (`Connection::on_open`): after
/// every policy and update check.
pub fn apply_incoming() {
    let text = refusal().map_or("", |r| r.1);
    // Always present (empty = accept): a value stored in the config file never counts.
    let old = OVERWRITE_SETTINGS.write().unwrap().insert("tether-refuse-incoming".to_owned(), text.to_owned());
    if old.as_deref().unwrap_or_default() != text {
        hbb_common::log::warn!("incoming sessions: {}", if text.is_empty() { "accepted again" } else { text });
    }
}

/// A text shown to the customer: the organisation's own as it is, the built-in one in the system's
/// language. Never empty for the recording question: without a wording of the organisation, also with
/// the feature off, it is the built-in one.
pub fn text(eff: &Effective, id: &str) -> String {
    text_in(eff, id, crate::lang::german())
}

fn text_in(eff: &Effective, id: &str, german: bool) -> String {
    let own = eff.get(id);
    let missing = id == "recording.consent-text" && own.trim().is_empty();
    let own = if missing { feature(id).map_or(own, |f| f.default) } else { own };
    german_default(id).filter(|_| german && (missing || !eff.given.contains(id))).unwrap_or(own).to_owned()
}

fn german_default(id: &str) -> Option<&'static str> {
    match id {
        "customer.welcome" => Some("Nennen Sie Ihrem Techniker diese ID und das Passwort."),
        "recording.consent-text" => Some("Der Techniker möchte diese Sitzung aufzeichnen. Erlauben Sie das?"),
        _ => None,
    }
}

/// Locked features become overrides, the rest defaults. Floor keys are never touched.
fn apply_core(eff: &Effective) {
    let mut applied = APPLIED.lock().unwrap();
    let mut o = OVERWRITE_SETTINGS.write().unwrap();
    for k in applied.drain(..) {
        o.remove(&k);
    }
    for (k, v) in eff.core_overrides().into_iter().filter(|(k, _)| !FLOOR.contains(k)) {
        o.insert(k.to_owned(), v);
        applied.push(k.to_owned());
    }
    drop(o);
    let mut d = DEFAULT_SETTINGS.write().unwrap();
    for (k, v) in eff.core_defaults().into_iter().filter(|(k, _)| !FLOOR.contains(k)) {
        d.insert(k.to_owned(), v);
    }
}

/// Serial of the applied server key list (heartbeat `server_keys_serial`; 0 = none).
static SERVER_KEYS_SERIAL: AtomicU64 = AtomicU64::new(0);

/// Cached server key list → the core's presented and trusted server keys (none: the compiled-in
/// key only). Re-run on every check so expiries take effect.
fn apply_server_keys(keys: &[VerifyingKey]) {
    let list = serverkeys::load(&Config::path("server-keys.json"), keys);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let active = list.as_ref().map(|l| l.active(now)).unwrap_or_default();
    SERVER_KEYS_SERIAL.store(list.map_or(0, |l| l.serial), Ordering::Relaxed);
    let mut cur = hbb_common::config::POLICY_SERVER_KEYS.write().unwrap();
    if *cur != active {
        hbb_common::log::info!("server keys: {active:?}");
        *cur = active;
    }
}

/// A signed document of one relay. `Ok(None)`: the one with `serial` (304), or none published (404).
fn signed_doc(client: &Http, url: &str, serial: u64, limit: usize) -> Result<Option<Vec<u8>>, String> {
    // Shorter than other requests, as the heartbeat and the next check wait for the slowest relay;
    // long enough for each of the four routes.
    let resp = client
        .api_within(url, Duration::from_secs(10), Duration::from_secs(40), |c, u| c.get(u).header("If-None-Match", format!("\"{serial}\"")))
        .map_err(|e| format!("offline: {e}"))?;
    match resp.status().as_u16() {
        304 | 404 => Ok(None),
        200 => tether_trust::read_limited(resp, limit).map(Some),
        s => Err(format!("HTTP {s}")),
    }
}

/// Before the core starts: last verified policy (or built-in defaults).
pub fn load_cached() {
    apply_server_keys(&trusted_keys());
    let cached = std::fs::read(Config::path("policy.json"))
        .ok()
        .and_then(|raw| open(&raw, &trusted_keys()).ok())
        .filter(|b| b.serial >= serial_floor(&Config::path("")));
    set(cached.as_ref());
}

/// Stores a newer policy in `dir`. `Ok(None)`: the applied one.
fn take(dir: &Path, raw: &[u8], keys: &[VerifyingKey], applied: u64) -> Result<Option<Bundle>, String> {
    let Some(b) = accept(raw, keys, applied, serial_floor(dir))? else { return Ok(None) };
    let path = dir.join("policy.json");
    let tmp = path.with_extension("json.tmp");
    // The floor only after the cache: a floor above the cached policy would drop that cache at
    // the next offline start.
    if std::fs::write(&tmp, raw).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
        hbb_common::log::warn!("could not cache policy");
    } else if tether_trust::write_atomic(&dir.join("policy-serial"), b.serial.to_string().as_bytes()).is_err() {
        hbb_common::log::warn!("could not store the policy serial");
    }
    Ok(Some(b))
}

/// What a check found: a newer policy or server key list, already stored, or a relay's access list,
/// which `access::offer` still has to judge.
enum New {
    Policy(Bundle),
    ServerKeys,
    Access(Vec<u8>),
}

/// Asks every relay for the server key list, the policy and the access list: the highest serial
/// wins, whichever relay has it. Each document is handed to `new` at once. The relays with a usable
/// answer about the policy, quickest first; none: an error.
fn check(dir: &Path, client: &Http, relays: &[String], keys: &[VerifyingKey], (list_serial, mut serial, access_serial): (u64, u64, u64), mut new: impl FnMut(&str, New)) -> Result<Vec<String>, String> {
    let (asked, mut answered, mut error) = (serial, Vec::new(), None);
    relays::ask_all(
        relays,
        |base| match signed_doc(client, &format!("{base}/api/server-keys"), list_serial, 16 * 1024) {
            // Not twice through every route to a relay that is gone.
            Err(e) if e.starts_with("offline:") => (Err(e.clone()), Err(e), Ok(None)),
            list => (
                list,
                signed_doc(client, &format!("{base}/api/policy"), asked, MAX_DOC),
                signed_doc(client, &format!("{base}/api/access"), access_serial, tether_trust::access::MAX_DOC),
            ),
        },
        |base, (list, policy, access)| {
            match list.and_then(|raw| raw.map_or(Ok(None), |raw| serverkeys::accept(&dir.join("server-keys.json"), &raw, keys))) {
                Ok(Some(l)) => {
                    hbb_common::log::info!("server key list {} of {base} applied", l.serial);
                    new(base, New::ServerKeys);
                }
                Ok(None) => {}
                Err(e) => hbb_common::log::warn!("server key list of {base}: {e}"),
            }
            match policy.and_then(|raw| raw.map_or(Ok(None), |raw| take(dir, &raw, keys, serial))) {
                Ok(bundle) => {
                    answered.push(base.to_owned());
                    if let Some(b) = bundle {
                        hbb_common::log::info!("policy serial {} of {base} applied", b.serial);
                        serial = b.serial;
                        new(base, New::Policy(b));
                    }
                    // One answer is enough to go on; a newer policy still counts when it comes.
                    CHECKED.store(true, Ordering::Relaxed);
                }
                Err(e) => {
                    hbb_common::log::warn!("policy of {base}: {e}");
                    error.get_or_insert(e);
                }
            }
            // After the policy: the group in it decides how strict this computer is.
            match access {
                Ok(raw) => raw.into_iter().for_each(|raw| new(base, New::Access(raw))),
                Err(e) => hbb_common::log::warn!("access list of {base}: {e}"),
            }
        },
    );
    if answered.is_empty() { Err(error.unwrap_or_else(|| "no server".into())) } else { Ok(answered) }
}

/// One check. The preferred relay stays the preferred one as long as it answers.
fn fetch(keys: &[VerifyingKey], on_change: &impl Fn()) -> Result<(), String> {
    let relays = base_urls();
    let serials = (SERVER_KEYS_SERIAL.load(Ordering::Relaxed), current().serial, crate::access::serial().unwrap_or(0));
    let answered = check(&Config::path(""), &http(), &relays, keys, serials, |base, doc| match doc {
        New::ServerKeys => apply_server_keys(keys),
        New::Policy(b) => {
            set(Some(&b));
            on_change();
        }
        New::Access(raw) => crate::access::offer(base, &raw),
    })?;
    if !answered.contains(&relays[0]) {
        *LAST_BASE.lock().unwrap() = answered[0].clone();
    }
    Ok(())
}

fn heartbeat() -> Result<(), String> {
    let base = base_url().ok_or("no server")?;
    let mut body = serde_json::json!({
        "uuid": device_uuid(),
        "id": librustdesk::ui::api::get_id(),
        "profile": PROFILE_CUSTOMER,
        "version": env!("CARGO_PKG_VERSION"),
        "os": format!("{} {}", std::env::consts::OS, hbb_common::whoami::distro()).chars().take(64).collect::<String>(),
        "serial": current().serial,
    });
    // Only with a list: relay APIs from before key rotation reject unknown fields.
    let keys_serial = SERVER_KEYS_SERIAL.load(Ordering::Relaxed);
    if keys_serial > 0 {
        body["server_keys_serial"] = serde_json::json!(keys_serial);
    }
    let plain = body.clone();
    let report = crate::access::applied().map(|(serial, mode)| {
        let mut b = plain.clone();
        b["access"] = serde_json::json!({ "serial": serial, "mode": mode });
        b
    });
    // Update state only to relays that answered with a release generation: older ones reject
    // unknown fields (400), and then the plain heartbeat goes again.
    let new_relay = RELAY_HAS_RELEASES.load(Ordering::Relaxed);
    if new_relay {
        let (state, serial, version) = crate::update::heartbeat_fields();
        body["release_serial"] = serde_json::json!(serial);
        body["update_state"] = serde_json::json!(state);
        if tether_trust::release::valid_version(&version) {
            body["update_version"] = serde_json::json!(version);
        }
    }
    let client = http();
    // Signed, so that the relay lets nobody else change this device's row in the device list.
    let send = |b: &serde_json::Value| {
        let raw = b.to_string();
        client.api(&format!("{base}/api/heartbeat"), |c, u| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let signed = tether_trust::reqauth::heartbeat_headers(&hbb_common::get_uuid(), &device_uuid(), u, raw.as_bytes(), now);
            let rq = c.post(u).header("Content-Type", "application/json");
            signed.into_iter().fold(rq, |rq, (k, v)| rq.header(k, v)).body(raw.clone())
        })
    };
    // Sessions are let in here too, so this program also sends the hosting process's report
    // (docs/api.md). A relay before 1.0 answers 400: not sent again without `access`.
    if let Some(r) = report {
        match send(&r) {
            Ok(r) if r.status().is_success() || r.status().as_u16() == 429 => {}
            Ok(r) => hbb_common::log::info!("report of the access list: {}", r.status()),
            Err(e) => hbb_common::log::debug!("report of the access list: {e}"),
        }
    }
    let mut resp = send(&body)?;
    if new_relay && resp.status().as_u16() == 400 {
        RELAY_HAS_RELEASES.store(false, Ordering::Relaxed);
        resp = send(&plain)?;
    }
    // `{"releases": G}`: the relay's release generation; a change means "check for updates".
    if resp.status().as_u16() == 200 {
        if let Some(g) = tether_trust::read_limited(resp, 1024).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["releases"].as_u64()) {
            RELAY_HAS_RELEASES.store(true, Ordering::Relaxed);
            crate::update::hint(server_host(base.trim_start_matches("https://")), g, 60);
        }
    }
    Ok(())
}

/// The heartbeat relay answered with a release generation (it knows the update fields).
static RELAY_HAS_RELEASES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The first policy check of this run is over, whatever came of it.
static CHECKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn checked() -> bool {
    CHECKED.load(Ordering::Relaxed)
}

/// Background refresh every `policy.refresh-minutes` (1 with `policy.fast-apply`).
/// Builds without an admin key (debug only, see build.rs) keep the defaults and stay offline.
pub fn spawn(on_change: impl Fn() + Send + 'static) {
    let keys = trusted_keys();
    if keys.is_empty() {
        CHECKED.store(true, Ordering::Relaxed);
        hbb_common::log::warn!("no TETHER_ADMIN_PUB_KEY: policy disabled, using defaults");
        return;
    }
    let (mut failed, mut beat) = (0, None::<Instant>);
    std::thread::spawn(move || loop {
        let checked = fetch(&keys, &on_change);
        failed = if checked.is_ok() { 0 } else { failed + 1 };
        if let Err(e) = checked {
            hbb_common::log::warn!("policy: {e}");
        }
        apply_server_keys(&keys);
        CHECKED.store(true, Ordering::Relaxed);
        let eff = current();
        let mins: u64 = if eff.on("policy.fast-apply") { 1 } else { eff.get("policy.refresh-minutes").parse().unwrap_or(15) };
        let normal = Duration::from_secs(mins.max(1) * 60);
        // The heartbeat keeps its normal pace while failed checks are repeated sooner.
        if failed == 0 || beat.map_or(true, |t| t.elapsed() >= normal) {
            beat = Some(Instant::now());
            if let Err(e) = heartbeat() {
                hbb_common::log::debug!("heartbeat: {e}");
            }
        }
        std::thread::sleep(relays::pause(failed, normal));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_trust::policy::resolve;

    fn doc(serial: u64, key: &tether_trust::SigningKey, extra: &str) -> Vec<u8> {
        let payload = format!(r#"{{"serial":{serial},"issued_at":0,"profiles":{{"customer":{{{extra}}}}}}}"#);
        serde_json::to_vec(&envelope::sign(payload.as_bytes(), key)).unwrap()
    }

    /// One route each: a proxy that is gone does not stop a request, a relay's redirect is not
    /// followed, port 80 is only for relays.
    #[test]
    fn a_dead_proxy_does_not_stop_requests() {
        use std::io::{Read, Write};
        let relay = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/policy", relay.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in relay.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let _ = s.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let http = Http { proxy: Some(format!("http://{dead}")), https_only: false };
        assert_eq!(http.api(&url, |c, u| c.get(u)).unwrap().status().as_u16(), 302);
        assert_eq!(*ROUTE.lock().unwrap(), (false, true), "tried first next time");
        // Not without TLS outside the tests' stand-ins.
        assert!(Http { proxy: None, https_only: true }.api(&url, |c, u| c.get(u)).is_err());
        assert_eq!(on_port_80("https://relay.example/api/policy").as_deref(), Some("https://relay.example:80/api/policy"));
        assert_eq!((on_port_80("https://relay.example:8443/x"), on_port_80(&url)), (None, None));
    }

    /// Relays that serve an older policy, always answer 304, fail or are gone do not hide the newest one.
    #[test]
    fn the_newest_document_of_all_relays_wins() {
        use std::io::{Read, Write};
        let admin = tether_trust::generate_key();
        let keys = [admin.verifying_key()];
        let relay = |code: u16, policy: Vec<u8>, list: Vec<u8>, access: Vec<u8>| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", l.local_addr().unwrap());
            std::thread::spawn(move || {
                for s in l.incoming() {
                    let (mut s, mut head) = (s.unwrap(), Vec::new());
                    let mut b = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                        head.push(b[0]);
                    }
                    let head = String::from_utf8_lossy(&head);
                    let body = if head.contains("/api/server-keys") { &list } else if head.contains("/api/access") { &access } else { &policy };
                    let _ = s.write_all(format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                    let _ = s.write_all(body);
                }
            });
            base
        };
        let server_key = tether_trust::key_to_b64(&tether_trust::generate_key().verifying_key());
        let list = |serial: u64| serde_json::to_vec(&envelope::sign(format!(r#"{{"serial":{serial},"issued_at":0,"keys":[{{"key":"{server_key}"}}]}}"#).as_bytes(), &admin)).unwrap();
        let access = |serial: u64| tether_trust::access::Draft { serial, issued_at: 0, org: "Example IT".into(), staff: vec![], rules: vec![] }.sign(&admin).unwrap();
        // Takes the connection and gives no answer.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gone = format!("http://{}", l.local_addr().unwrap());
        let asked = std::sync::Arc::new(AtomicU64::new(0));
        let count = asked.clone();
        std::thread::spawn(move || l.incoming().for_each(|s| drop((s, count.fetch_add(1, Ordering::Relaxed)))));
        let (stuck, old, new) = (relay(304, vec![], vec![], vec![]), relay(200, doc(3, &admin, ""), list(1), access(2)), relay(200, doc(7, &admin, ""), list(5), access(6)));
        let relays = [stuck.clone(), old.clone(), relay(500, vec![], vec![], vec![]), gone, new.clone()];
        let dir = std::env::temp_dir().join(format!("tether-quick-relays-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let http = Http { proxy: None, https_only: false };
        let mut got = Vec::new();
        let take_list = |raw: Vec<u8>| tether_trust::access::accept(&dir.join("access.json"), &raw, &keys, PROFILE_CUSTOMER, None);
        let answered = check(&dir, &http, &relays, &keys, (0, 2, 0), |_, d| match d {
            New::Policy(b) => got.push(b.serial),
            New::ServerKeys => {}
            New::Access(raw) => drop(take_list(raw)),
        });
        let applied = tether_trust::access::load(&dir.join("access.json"), &keys, PROFILE_CUSTOMER, None).list.map(|l| l.serial);
        let kept = serverkeys::load(&dir.join("server-keys.json"), &keys).map(|l| l.serial);
        let only_old = check(&dir, &http, &[old], &keys, (5, 7, 6), |_, d| match d {
            New::Access(raw) => assert!(take_list(raw).unwrap_err().contains("older")),
            _ => panic!("an older one counts"),
        });
        let floor = serial_floor(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        let answered = answered.unwrap();
        assert!(answered.contains(&stuck) && answered.contains(&new) && answered.len() <= 3, "{answered:?}");
        assert_eq!((got.last(), kept, floor, applied), (Some(&7), Some(5), 7, Some(6)));
        assert!(only_old.unwrap_err().contains("older"));
        assert_eq!(asked.load(Ordering::Relaxed), 1, "no second request to a relay without an answer");
    }

    #[test]
    fn a_switched_off_or_outdated_app_refuses_before_the_login() {
        assert_eq!(refusal_for(true, false), None);
        assert_eq!(refusal_for(true, true).unwrap().0, "update-required");
        assert_eq!(refusal_for(false, true).unwrap().0, "incoming-disabled");
        // Every one of these texts reaches the technician's window as it is.
        assert!(refusal_for(true, true).unwrap().1.contains("must be updated"));
        // The core gets it with the policy.
        let k = tether_trust::generate_key();
        let b = open(&doc(1, &k, r#""connect.incoming":{"state":"off"}"#), &[k.verifying_key()]).unwrap();
        set(Some(&b));
        let told = OVERWRITE_SETTINGS.read().unwrap().get("tether-refuse-incoming").cloned();
        set(None);
        assert_eq!(told.as_deref(), Some(refusal_for(false, false).unwrap().1));
    }

    /// Only the built-in wording is translated, never the organisation's own, also when it chose
    /// the same words.
    #[test]
    fn the_organisations_texts_are_not_translated() {
        let rule = |id: &str, rule: &str| {
            let b = Bundle::from_json(format!(r#"{{"serial":1,"issued_at":0,"profiles":{{"customer":{{"{id}":{rule}}}}}}}"#).as_bytes()).unwrap();
            resolve(Some(&b), PROFILE_CUSTOMER, "u", None)
        };
        for id in ["customer.welcome", "recording.consent-text"] {
            let default = resolve(None, PROFILE_CUSTOMER, "u", None);
            assert_eq!(text_in(&default, id, true), german_default(id).unwrap());
            assert_eq!(text_in(&default, id, false), default.get(id));
            assert_eq!(text_in(&rule(id, r#"{"state":"on","value":"Hello from ACME"}"#), id, true), "Hello from ACME");
            for state in ["on", "locked"] {
                let same = rule(id, &format!(r#"{{"state":"{state}","value":"{}"}}"#, default.get(id)));
                assert_eq!(text_in(&same, id, true), default.get(id), "{id} {state}");
            }
            // No wording given: the built-in one; switched off: none, but a question is always asked.
            assert_eq!(text_in(&rule(id, r#"{"state":"on"}"#), id, true), german_default(id).unwrap());
            for state in ["off", "hidden"] {
                let off = rule(id, &format!(r#"{{"state":"{state}"}}"#));
                let question = id == "recording.consent-text";
                assert_eq!(text_in(&off, id, true), if question { german_default(id).unwrap() } else { "" }, "{id} {state}");
                assert_eq!(text_in(&off, id, false), if question { default.get(id) } else { "" }, "{id} {state}");
            }
        }
        let mut eff = resolve(None, PROFILE_CUSTOMER, "u", None);
        let welcome = eff.get("customer.welcome").to_owned();
        crate::custom::brand(&mut eff, &tether_trust::custom::CustomProfile { welcome: welcome.clone(), ..Default::default() });
        assert_eq!(text_in(&eff, "customer.welcome", true), welcome);
        assert_eq!(text_in(&resolve(None, PROFILE_CUSTOMER, "u", None), "customer.title", true), "Tether Support");
    }

    #[test]
    fn accepts_newer_rejects_older_and_untrusted() {
        let k = tether_trust::generate_key();
        let keys = [k.verifying_key()];
        assert!(accept(&doc(5, &k, ""), &keys, 3, 0).unwrap().is_some());
        assert!(accept(&doc(5, &k, ""), &keys, 5, 5).unwrap().is_none());
        assert!(accept(&doc(2, &k, ""), &keys, 5, 0).is_err());
        let other = tether_trust::generate_key();
        assert!(accept(&doc(9, &other, ""), &keys, 0, 0).is_err());
        // Cache gone (nothing applied): the floor still refuses an older policy and lets the
        // last accepted one back in.
        assert!(accept(&doc(4, &k, ""), &keys, 0, 5).is_err());
        assert!(accept(&doc(5, &k, ""), &keys, 0, 5).unwrap().is_some());
    }

    #[test]
    fn applies_customer_policy_without_touching_the_floor() {
        crate::security::apply_policy();
        let k = tether_trust::generate_key();
        let raw = doc(1, &k, r#""permission.clipboard":{"state":"off"},"customer.title":{"state":"locked","value":"ACME"}"#);
        let b = open(&raw, &[k.verifying_key()]).unwrap();
        let eff = resolve(Some(&b), PROFILE_CUSTOMER, "dev", None);
        apply_core(&eff);
        assert_eq!(eff.get("customer.title"), "ACME");
        assert_eq!(OVERWRITE_SETTINGS.read().unwrap().get("enable-clipboard").map(String::as_str), Some("N"));
        assert_eq!(OVERWRITE_SETTINGS.read().unwrap().get("allow-insecure-tls-fallback").map(String::as_str), Some("N"));
        // Unlocking removes the override again.
        apply_core(&resolve(None, PROFILE_CUSTOMER, "dev", None));
        assert!(OVERWRITE_SETTINGS.read().unwrap().get("enable-clipboard").is_none());
    }
}
