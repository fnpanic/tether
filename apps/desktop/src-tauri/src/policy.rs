//! Admin policy client (profile `technician`): signed bundle from `GET /api/policy` of every relay
//! (the highest serial wins), cached in the config dir, resolved with the machine layer (GPO/MDM)
//! and applied to the core options.
//! Contract: docs/api.md; model and crypto: crates/tether-trust; feature list: docs/policy.md.
//!
//! Every process role loads the cached bundle at startup without network (`init`); the main UI and
//! the `--server` role keep it fresh (`start`), only the main UI sends heartbeats.
//! The signed server key list (docs/key-rotation.md) and the access list (`access.rs`) travel the
//! same way: `server-keys.json`, `access.json`. The process that hosts reports the latter.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        LazyLock, RwLock,
    },
    time::{Duration, Instant},
};

use hbb_common::{
    config::{keys::OPTION_DISABLE_CHANGE_PERMANENT_PASSWORD, Config, BUILTIN_SETTINGS, DEFAULT_DISPLAY_SETTINGS, DEFAULT_SETTINGS, OVERWRITE_DISPLAY_SETTINGS, OVERWRITE_SETTINGS},
    log,
};
use serde_json::{json, Value};
use tether_trust::{
    envelope,
    policy::{layer_from_json, parse_servers, resolve, server_host, Bundle, Effective, Layer, FEATURES, FLOOR, PROFILE_TECHNICIAN, SERVERS_LIST, DIRECT},
    relays, serverkeys, VerifyingKey,
};

pub const PROFILE: &str = PROFILE_TECHNICIAN;
/// Comma-separated base64 Ed25519 keys; release builds refuse to compile without (build.rs).
const ADMIN_KEYS: Option<&str> = option_env!("TETHER_ADMIN_PUB_KEY");
pub const SERVER: Option<&str> = option_env!("TETHER_SERVER");
/// Options that change which server this app talks to (`settings.server`).
const SERVER_OPTIONS: &[&str] = &["custom-rendezvous-server", "relay-server", "key"];
/// Per-peer session options (the viewer reads them from the peer config, not the global options),
/// so policy must go to the display-settings layers for them to take effect.
const DISPLAY_OPTIONS: &[&str] = &["codec-preference"];

/// First compiled-in server host, without port (`TETHER_SERVER` may list several).
pub fn primary_host() -> &'static str {
    server_host(SERVER.unwrap_or_default().split(',').next().unwrap_or_default().trim())
}

/// API hosts, best first: the last one that answered, then compiled-in and policy servers.
pub fn api_hosts() -> Vec<String> {
    let mut v = configured_hosts();
    let last = LAST_API_HOST.read().unwrap().clone();
    if let Some(i) = v.iter().position(|h| *h == last) {
        let h = v.remove(i);
        v.insert(0, h);
    }
    v
}

/// API hosts in their configured order: compiled-in, then policy servers.
fn configured_hosts() -> Vec<String> {
    if SERVER.is_none() {
        return Vec::new(); // never the upstream public servers
    }
    let mut v: Vec<String> = hbb_common::config::own_rendezvous_servers()
        .iter()
        .map(|h| server_host(h).to_owned())
        .filter(|h| !h.is_empty())
        .collect();
    v.dedup();
    v
}

/// The relays for the team's shared tags: always in the configured order, whichever answered
/// another request last, so that everybody edits the document on the same relay.
pub(crate) fn tag_relays() -> Vec<String> {
    let dev = dev_apis();
    if dev.is_empty() { configured_hosts() } else { dev }
}

static LAST_API_HOST: RwLock<String> = RwLock::new(String::new());

/// `servers.list` → extra rendezvous servers in the core (hosts register with every one, viewers
/// ask them all). Only host names pass, see `parse_servers`. True when the list changed.
fn apply_servers(eff: &Effective) -> bool {
    let list = parse_servers(eff.get(SERVERS_LIST)).unwrap_or_else(|e| {
        log::error!("policy {SERVERS_LIST} ignored: {e}");
        Vec::new()
    });
    let mut cur = hbb_common::config::POLICY_RENDEZVOUS_SERVERS.write().unwrap();
    if *cur == list {
        return false;
    }
    log::info!("policy servers: {list:?}");
    *cur = list;
    true
}

#[derive(Default)]
struct State {
    bundle: Option<Bundle>,
    eff: Effective,
    /// Overwrite keys this module set, removed again when a feature is unlocked.
    applied: Vec<String>,
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(|| {
    let eff = resolve(None, PROFILE, "", None);
    RwLock::new(State { eff, ..Default::default() })
});

// ----------------------------------------------------------------------------- public API

/// Effective value of a feature ("" for unknown ids).
pub fn get(id: &str) -> String {
    STATE.read().unwrap().eff.get(id).to_owned()
}

/// Bool feature is on ("Y").
pub fn on(id: &str) -> bool {
    STATE.read().unwrap().eff.on(id)
}

pub fn effective() -> Effective {
    STATE.read().unwrap().eff.clone()
}

/// `locked:<feature>: <text>` error when `feature` is off.
pub fn require(id: &str, text: &str) -> Result<(), String> {
    if on(id) {
        Ok(())
    } else {
        Err(format!("locked:{id}: {text}"))
    }
}

/// Opening an outgoing session: allowed by policy and not blocked by a required update.
pub fn check_outgoing() -> Result<(), String> {
    require("connect.outgoing", "Your organisation does not allow connecting to other devices.")?;
    crate::update::guard()
}

/// `set_option` guard: refuses options locked by policy and server fields unless allowed.
pub fn check_option_write(eff: &Effective, key: &str) -> Result<(), String> {
    if SERVER_OPTIONS.contains(&key) && !eff.on("settings.server") {
        return Err("locked:settings.server: Your organisation manages the server settings.".into());
    }
    match FEATURES.iter().find(|f| f.option == Some(key)) {
        Some(f) if eff.is_locked(f.id) => Err(format!("locked:{}: Managed by your organisation.", f.id)),
        _ => Ok(()),
    }
}

/// State for the UI (`policy_state` command and `policy` event). Secrets are not sent.
pub fn state_json() -> Value {
    let mut eff = effective();
    if let Some(v) = eff.values.get_mut("recording.upload-token") {
        if !v.is_empty() {
            *v = "********".into();
        }
    }
    serde_json::to_value(eff).unwrap_or_default()
}

/// Core option the main UI publishes its install uuid in: options live in the server process
/// (IPC), so the Windows service's `--server` (LocalSystem, its own config dir) reads it there.
const UUID_OPTION: &str = "tether-install-uuid";

fn valid_uuid(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// One PC, one uuid (the one heartbeated and assigned to groups in Tether Manage): the service's
/// process and the windows beside a service use the service's, every other process its own.
fn pick_uuid(service: bool, published: &str, own: impl FnOnce() -> String) -> String {
    if service && valid_uuid(published) {
        published.to_owned()
    } else {
        own()
    }
}

/// Install uuid (heartbeat `uuid`, group assignment): generated once per config dir.
pub fn install_uuid() -> String {
    let service = librustdesk::platform::is_root() || librustdesk::ui::api::is_service_registered();
    pick_uuid(service, &Config::get_option(UUID_OPTION), own_uuid)
}

/// The uuid selects the policy group, so the service has one from the start and an ordinary user's
/// window cannot set it (core ipc/gate.rs). An existing one stays: groups refer to it.
#[cfg(windows)]
fn store_service_uuid() {
    if librustdesk::platform::is_root() && !valid_uuid(&Config::get_option(UUID_OPTION)) {
        Config::set_option(UUID_OPTION.to_owned(), own_uuid());
    }
}

/// Beside a service: takes its uuid over into this profile, once per start. False: it has not
/// answered, and a heartbeat now would show a second device in Tether Manage.
fn uuid_known(asked: &mut bool) -> bool {
    if *asked || !librustdesk::ui::api::is_service_registered() {
        return true;
    }
    let Some(host) = librustdesk::ui::api::host_options().and_then(|o| o.get(UUID_OPTION).cloned()).filter(|u| valid_uuid(u)) else {
        return false;
    };
    *asked = true;
    if Config::get_option(UUID_OPTION) != host {
        Config::set_option(UUID_OPTION.to_owned(), host);
        let cached = STATE.read().unwrap().bundle.clone();
        apply(cached);
    }
    true
}

/// Main UI without a Windows service: a service installed later imports this uuid.
fn publish_uuid() {
    if librustdesk::ui::api::is_service_registered() {
        return;
    }
    let own = own_uuid();
    if librustdesk::ui::api::get_option(UUID_OPTION) != own {
        librustdesk::ui::api::set_option(UUID_OPTION.to_owned(), own);
    }
}

fn own_uuid() -> String {
    let path = Config::path("install-uuid");
    if let Ok(s) = std::fs::read_to_string(&path) {
        let s = s.trim();
        if valid_uuid(s) {
            return s.to_owned();
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    if let Err(e) = write_atomic(&path, id.as_bytes()) {
        log::warn!("cannot store install uuid: {e}");
    }
    id
}

// ----------------------------------------------------------------------------- load / apply

/// The compiled-in admin keys (policy, server key list, release index).
pub(crate) fn admin_keys() -> Vec<VerifyingKey> {
    trusted_keys()
}

fn trusted_keys() -> Vec<VerifyingKey> {
    ADMIN_KEYS
        .unwrap_or("")
        .split(',')
        .filter(|k| !k.trim().is_empty())
        .filter_map(|k| tether_trust::key_from_b64(k).map_err(|e| log::error!("admin key: {e}")).ok())
        .collect()
}

fn open(raw: &[u8], keys: &[VerifyingKey]) -> Result<Bundle, String> {
    Bundle::from_json(&envelope::open_json(raw, keys)?)
}

fn last_serial(dir: &Path) -> u64 {
    std::fs::read_to_string(dir.join("policy-serial"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

pub(crate) use tether_trust::write_atomic;

/// Serial of the applied server key list (heartbeat `server_keys_serial`; 0 = none).
static SERVER_KEYS_SERIAL: AtomicU64 = AtomicU64::new(0);

/// The cached server key list → the core's presented and trusted server keys. Without a list the
/// core uses the compiled-in key only. Re-run on every check so expiries take effect.
fn apply_server_keys(keys: &[VerifyingKey]) {
    let list = serverkeys::load(&Config::path("server-keys.json"), keys);
    let active = list.as_ref().map(|l| l.active(api_now())).unwrap_or_default();
    SERVER_KEYS_SERIAL.store(list.map_or(0, |l| l.serial), Ordering::Relaxed);
    let mut cur = hbb_common::config::POLICY_SERVER_KEYS.write().unwrap();
    if *cur != active {
        log::info!("server keys: {active:?}");
        *cur = active;
    }
}

fn api_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A signed document of one relay. `Ok(None)`: the one with `serial` (304), or none (404: nothing
/// published, or a relay API without the endpoint).
fn signed_doc(relay: &str, path: &str, serial: Option<u64>, limit: usize) -> Result<Option<Vec<u8>>, String> {
    let r = api_via(&[relay.to_owned()], |c, base| {
        let rq = c.get(format!("{base}{path}"));
        match serial {
            Some(s) => rq.header("If-None-Match", format!("\"{s}\"")),
            None => rq,
        }
    })?;
    match r.status().as_u16() {
        304 | 404 => Ok(None),
        200 => tether_trust::read_limited(r, limit).map(Some).map_err(|e| format!("{path}: {e}")),
        s => Err(format!("{path}: server answered {s}")),
    }
}

/// A fetched policy: stored in `dir` when it is newer than the `applied` one. `Ok(None)`: the same.
fn accept(dir: &Path, raw: &[u8], keys: &[VerifyingKey], applied: Option<u64>) -> Result<Option<Bundle>, String> {
    let bundle = open(raw, keys)?;
    let last = last_serial(dir).max(applied.unwrap_or(0));
    if bundle.serial < last {
        return Err(format!("policy serial {} is older than the last accepted {last}", bundle.serial));
    }
    if applied == Some(bundle.serial) {
        return Ok(None);
    }
    write_atomic(&dir.join("policy.json"), raw).map_err(|e| e.to_string())?;
    write_atomic(&dir.join("policy-serial"), bundle.serial.to_string().as_bytes()).map_err(|e| e.to_string())?;
    Ok(Some(bundle))
}

/// What a check found: a newer policy or server key list, already stored, or a relay's access list,
/// which `access::offer` still has to judge.
enum New {
    Policy(Bundle),
    ServerKeys,
    Access(Vec<u8>),
}

/// Asks every relay for the server key list, the policy and the access list: the highest serial
/// wins, whichever relay has it. Each document is handed to `new` at once. An error only when no
/// relay had a usable answer about the policy.
fn check(dir: &Path, relays: &[String], keys: &[VerifyingKey], (list_serial, mut serial, access_serial): (Option<u64>, Option<u64>, Option<u64>), mut new: impl FnMut(&str, New)) -> Result<(), String> {
    let (asked, mut answered, mut errors) = (serial, false, Vec::new());
    relays::ask_all(
        relays,
        |relay| match signed_doc(relay, "/api/server-keys", list_serial, 16 * 1024) {
            // Not twice through every route to a relay that is gone.
            Err(e) if e.starts_with("offline:") => (Err(e.clone()), Err(e), Ok(None)),
            list => (list, signed_doc(relay, "/api/policy", asked, 512 * 1024), signed_doc(relay, "/api/access", access_serial, tether_trust::access::MAX_DOC)),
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

/// Startup, every role, no network: cached bundle (if still valid) + machine layer.
pub fn init() {
    let keys = trusted_keys();
    apply_server_keys(&keys);
    let bundle = std::fs::read(Config::path("policy.json")).ok().and_then(|raw| {
        open(&raw, &keys)
            .map_err(|e| log::warn!("cached policy ignored: {e}"))
            .ok()
            .filter(|b| b.serial >= last_serial(&Config::path("")))
    });
    apply(bundle);
}

fn apply(bundle: Option<Bundle>) -> bool {
    let machine = machine_layer();
    let eff = resolve(bundle.as_ref(), PROFILE, &install_uuid(), machine.as_ref());
    let mut st = STATE.write().unwrap();
    let changed = st.eff != eff;
    apply_core(&eff, &mut st.applied);
    #[cfg(windows)]
    BUILTIN_SETTINGS.write().unwrap().insert(
        librustdesk::ipc::gate::USER_SETTINGS.to_owned(),
        if users_may_change(&eff, bundle.as_ref(), machine.as_ref()) { "Y" } else { "N" }.to_owned(),
    );
    // Servers first: apply_direct points STUN at every server.
    let servers_changed = apply_servers(&eff);
    crate::netpolicy::apply_direct(eff.get(DIRECT));
    if changed && !eff.rejected.is_empty() {
        log::warn!("policy rules not applied: {}", eff.rejected.join("; "));
    }
    let group = eff.group.clone();
    st.eff = eff;
    st.bundle = bundle;
    drop(st);
    crate::access::load(Config::path("access.json"), trusted_keys(), PROFILE, group);
    apply_incoming();
    if changed {
        crate::sink::enforce_permission_locks();
    }
    if servers_changed {
        librustdesk::ui::api::restart_rendezvous();
    }
    if changed {
        crate::app::emit("policy", state_json());
    }
    changed
}

/// `security.user-settings`, which a group can turn off but not on: the uuid that selects the group
/// is no secret and no proof.
#[cfg_attr(not(windows), allow(dead_code))]
fn users_may_change(eff: &Effective, bundle: Option<&Bundle>, machine: Option<&Layer>) -> bool {
    const ID: &str = "security.user-settings";
    eff.on(ID) && resolve(bundle, PROFILE, "", machine).on(ID)
}

/// Why new incoming sessions are refused, as the text the viewer shows; None = accepted.
pub(crate) fn incoming_refusal(incoming_on: bool, update_required: bool) -> Option<&'static str> {
    if !incoming_on {
        Some("This device does not accept incoming sessions (set by its organisation).")
    } else if update_required {
        Some("This device must be updated before it accepts sessions.")
    } else {
        None
    }
}

/// Tells the core (`Connection::on_open`) whether to refuse new incoming sessions. Every role
/// that can host the server runs this on each policy and update check; the Windows service has
/// no release state of its own, so there `update::blocked` is the policy minimum version only.
pub fn apply_incoming() {
    // Only the main UI checks for releases; every other role takes over what it cached, each
    // time: a halted release stops refusing, a newly required one starts.
    if !IS_UI.load(Ordering::Relaxed) {
        crate::update::reload();
    }
    let refusal = crate::unattended::refusal().or_else(|| incoming_refusal(on("connect.incoming"), crate::update::blocked())).unwrap_or_default();
    // Always present (empty = accept): a value stored in the config file never counts.
    let old = OVERWRITE_SETTINGS.write().unwrap().insert("tether-refuse-incoming".to_owned(), refusal.to_owned());
    if old.as_deref().unwrap_or_default() != refusal {
        log::warn!("incoming sessions: {}", if refusal.is_empty() { "accepted again" } else { refusal });
    }
}

/// Locked features → overwrite settings, unlocked ones → defaults. Floor options are never touched
/// and the security settings are re-applied last.
fn apply_core(eff: &Effective, applied: &mut Vec<String>) {
    let mut o = OVERWRITE_SETTINGS.write().unwrap();
    let mut od = OVERWRITE_DISPLAY_SETTINGS.write().unwrap();
    for k in applied.drain(..) {
        o.remove(&k);
        od.remove(&k);
    }
    for (k, v) in eff.core_overrides().into_iter().filter(|(k, _)| !FLOOR.contains(k)) {
        let map = if DISPLAY_OPTIONS.contains(&k) { &mut od } else { &mut o };
        map.insert(k.to_owned(), v);
        applied.push(k.to_owned());
    }
    // A server or key stored while settings.server was allowed (or written into the config file)
    // must not stay the trust anchor: locked means the built-in servers and signed key list.
    // These are FLOOR keys, so never in `applied`: policy can only blank them, not set them.
    for k in SERVER_OPTIONS {
        if eff.on("settings.server") {
            o.remove(*k);
        } else {
            o.insert((*k).to_owned(), String::new());
        }
    }
    drop((o, od));
    let mut d = DEFAULT_SETTINGS.write().unwrap();
    let mut dd = DEFAULT_DISPLAY_SETTINGS.write().unwrap();
    for (k, v) in eff.core_defaults().into_iter().filter(|(k, _)| !FLOOR.contains(k)) {
        let map = if DISPLAY_OPTIONS.contains(&k) { &mut dd } else { &mut d };
        map.insert(k.to_owned(), v);
    }
    drop((d, dd));
    // The hosting process refuses a new password itself, whoever sends it (commands.rs, cli.rs).
    BUILTIN_SETTINGS.write().unwrap().insert(OPTION_DISABLE_CHANGE_PERMANENT_PASSWORD.to_owned(), if eff.on("security.permanent-password") { "N" } else { "Y" }.to_owned());
    crate::security::enforce();
}

/// GPO/MDM layer: a `Layer` JSON in `HKLM\SOFTWARE\Policies\Tether` `PolicyJson` (REG_SZ) or
/// `/Library/Managed Preferences/net.tether.app.plist` key `PolicyJson`. An instance build
/// (`TETHER_INSTANCE`) reads `…\Policies\Tether-<i>` and `net.tether.app.<i>`.
fn machine_layer() -> Option<Layer> {
    let (layer, left_out) = layer_from_json(&machine_json()?).map_err(|e| log::error!("machine policy ignored: {e}")).ok()?;
    for e in left_out {
        log::warn!("machine policy: {e}");
    }
    Some(layer)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const MACHINE_POLICY_KEY: &str = concat!("SOFTWARE\\Policies\\", env!("TETHER_APP_NAME"));

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn managed_preferences_domain() -> String {
    match env!("TETHER_INSTANCE") {
        "" => "net.tether.app".to_owned(),
        i => format!("net.tether.app.{i}"),
    }
}

#[cfg(windows)]
fn machine_json() -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (key, name) = (wide(MACHINE_POLICY_KEY), wide("PolicyJson"));
    unsafe {
        let mut size = 0u32;
        let get = |buf: *mut std::ffi::c_void, size: &mut u32| {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf, size)
        };
        if get(std::ptr::null_mut(), &mut size) != 0 || size == 0 || size > 1 << 20 {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2];
        if get(buf.as_mut_ptr().cast(), &mut size) != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

#[cfg(target_os = "macos")]
fn machine_json() -> Option<String> {
    // shortcut: reads via `defaults`, no plist crate; fine for one string key. Upgrade (plist crate
    // or CFPreferences) when a second managed key or a non-string value is read.
    let out = std::process::Command::new("/usr/bin/defaults")
        .args(["read", format!("/Library/Managed Preferences/{}", managed_preferences_domain()).as_str(), "PolicyJson"])
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn machine_json() -> Option<String> {
    None
}

// ----------------------------------------------------------------------------- network

/// Proxy URL for API requests: the user's or the detected system proxy (`netpolicy.rs`).
pub fn proxy_url() -> Option<String> {
    let s = Config::get_socks()?;
    let p = s.proxy.trim();
    if p.is_empty() {
        return None;
    }
    let mut u = url::Url::parse(&if p.contains("://") { p.to_owned() } else { format!("http://{p}") }).ok()?;
    if !s.username.is_empty() {
        let _ = u.set_username(&s.username);
        let _ = u.set_password(Some(&s.password));
    }
    Some(u.to_string())
}

/// HTTPS request to the relay API, tried like the relay route racer: port 443 then 80, through
/// the proxy first (if any), then direct. TLS is always verified (OS trust store, so
/// TLS-inspecting corporate proxies with a deployed root work). Errors starting `offline:` mean
/// no route reached the server.
pub(crate) fn api(
    build: impl Fn(&reqwest::blocking::Client, &str) -> reqwest::blocking::RequestBuilder,
) -> Result<reqwest::blocking::Response, String> {
    api_via(&api_hosts(), build)
}

/// Debug builds only: tests point the API at local stand-ins (`TETHER_DEV_API=http://127.0.0.1:<port>`;
/// several, comma-separated, stand for several relays).
fn dev_apis() -> Vec<String> {
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("TETHER_DEV_API") {
        return v.split(',').map(|b| b.trim().trim_end_matches('/').to_owned()).filter(|b| !b.is_empty()).collect();
    }
    Vec::new()
}

fn dev_api() -> Option<String> {
    dev_apis().into_iter().next()
}

/// Relays to ask one by one (update checks ask every relay, the highest release wins), with the
/// base URL `{relay}` stands for in the release index. A debug build's dev APIs are the only ones
/// (several: each named by its base URL).
pub(crate) fn relay_bases() -> Vec<(String, String)> {
    let dev = dev_apis();
    if dev.len() > 1 {
        return dev.into_iter().map(|b| (b.clone(), b)).collect();
    }
    match dev_api() {
        Some(b) => vec![(server_host(b.trim_start_matches("http://")).to_owned(), b)],
        None => api_hosts().into_iter().map(|h| (h.clone(), format!("https://{h}"))).collect(),
    }
}

/// [`api`] against the given hosts only, in order.
pub(crate) fn api_via(
    hosts: &[String],
    build: impl Fn(&reqwest::blocking::Client, &str) -> reqwest::blocking::RequestBuilder,
) -> Result<reqwest::blocking::Response, String> {
    if let Some(first) = dev_api() {
        let base = dev_apis().into_iter().find(|b| hosts.contains(b)).unwrap_or(first);
        let client = reqwest::blocking::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(10)).build().map_err(|e| e.to_string())?;
        return build(&client, &base).send().map_err(|e| format!("offline: {e}"));
    }
    if hosts.is_empty() {
        return Err("offline: no server compiled into this build".into());
    }
    let proxy = proxy_url();
    let mut last = String::new();
    // First reachable server: each one over all routes before the next.
    for host in hosts {
        for via_proxy in [true, false] {
            if via_proxy && proxy.is_none() {
                continue;
            }
            let mut b = reqwest::blocking::Client::builder()
                .use_rustls_tls()
                .no_proxy()
                // Signed team requests and policy go to the relay itself, never where it points.
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(6))
                .timeout(Duration::from_secs(30))
                .user_agent(concat!("Tether/", env!("CARGO_PKG_VERSION")));
            if via_proxy {
                b = b.proxy(reqwest::Proxy::all(proxy.as_deref().unwrap_or_default()).map_err(|e| e.to_string())?);
            }
            let client = b.build().map_err(|e| e.to_string())?;
            for base in [format!("https://{host}"), format!("https://{host}:80")] {
                match build(&client, &base).send() {
                    Ok(r) => {
                        // Checks that ask every relay say nothing about which one to prefer.
                        if hosts.len() > 1 {
                            *LAST_API_HOST.write().unwrap() = host.clone();
                        }
                        return Ok(r);
                    }
                    Err(e) => last = e.to_string(),
                }
            }
        }
    }
    Err(format!("offline: {last}"))
}

/// GET of any https URL (release downloads, also on a CDN): through the proxy first (if any),
/// then direct; TLS verified against the OS trust store. `http://` only for a debug build's dev API.
pub(crate) fn fetch(url: &str, timeout: Duration) -> Result<reqwest::blocking::Response, String> {
    if !url.starts_with("https://") && !dev_apis().iter().any(|b| url.starts_with(b.as_str())) {
        return Err(format!("not an https URL: {url}"));
    }
    let proxy = proxy_url();
    let mut last = String::new();
    for via_proxy in [true, false] {
        if via_proxy && proxy.is_none() {
            continue;
        }
        let mut b = reqwest::blocking::Client::builder()
            .use_rustls_tls()
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(timeout)
            .user_agent(concat!("Tether/", env!("CARGO_PKG_VERSION")));
        if via_proxy {
            b = b.proxy(reqwest::Proxy::all(proxy.as_deref().unwrap_or_default()).map_err(|e| e.to_string())?);
        }
        match b.build().map_err(|e| e.to_string())?.get(url).send().and_then(|r| r.error_for_status()) {
            Ok(r) => return Ok(r),
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("download failed: {last}"))
}

/// One check of the policy and the server key list. `Ok(true)` when a newer policy was applied.
pub fn refresh() -> Result<bool, String> {
    let keys = trusted_keys();
    if keys.is_empty() {
        // Debug builds without TETHER_ADMIN_PUB_KEY run with defaults (+ machine layer) only.
        return Ok(apply(None));
    }
    let relays: Vec<String> = relay_bases().into_iter().map(|(host, _)| host).collect();
    let list = Some(SERVER_KEYS_SERIAL.load(Ordering::Relaxed)).filter(|s| *s > 0);
    let policy = STATE.read().unwrap().bundle.as_ref().map(|b| b.serial);
    let mut new = false;
    let checked = check(&Config::path(""), &relays, &keys, (list, policy, crate::access::serial()), |relay, doc| match doc {
        New::ServerKeys => apply_server_keys(&keys),
        New::Policy(b) => {
            apply(Some(b));
            new = true;
        }
        New::Access(raw) => crate::access::offer(relay, &raw),
    });
    apply_server_keys(&keys);
    checked?;
    // Also without a newer one: the machine layer may have changed.
    let cached = STATE.read().unwrap().bundle.clone();
    Ok(apply(cached) || new)
}

/// For a decision that must not rest on a policy never asked for (a fresh install): asks the
/// relays now; when that fails, the cached policy decides, and without one it is an error.
pub fn refresh_or_cached() -> Result<(), String> {
    match refresh() {
        Err(e) if STATE.read().unwrap().bundle.is_none() => Err(e),
        Err(e) => {
            log::warn!("policy check: {e}; the cached policy counts");
            Ok(())
        }
        Ok(_) => Ok(()),
    }
}

fn heartbeat_body() -> Value {
    json!({
        "uuid": install_uuid(),
        "id": librustdesk::ui::api::get_id(),
        "profile": PROFILE,
        "version": env!("CARGO_PKG_VERSION"),
        "os": hbb_common::whoami::distro(),
        "serial": effective().serial,
    })
}

/// This process lets sessions in: the server role, or the window's process where nothing else does.
fn hosts() -> bool {
    librustdesk::common::is_server() || librustdesk::common::is_server_running()
}

/// The hosting process tells the relay which access list it really applies, beside the window's
/// heartbeat (docs/api.md). Nothing without a list. A relay before 1.0 answers 400: not sent again
/// without `access`, that would be a window's heartbeat.
fn report_access() {
    let Some((serial, mode)) = crate::access::applied() else { return };
    let mut body = heartbeat_body();
    body["access"] = json!({ "serial": serial, "mode": mode });
    match api(|c, base| heartbeat_post(c, base, &body)) {
        Ok(r) if r.status().is_success() || r.status().as_u16() == 429 => {}
        Ok(r) => log::info!("report of the access list: {}", r.status()),
        Err(e) => log::debug!("report of the access list: {e}"),
    }
}

/// `POST /api/heartbeat`, best effort.
pub fn heartbeat() {
    let mut body = heartbeat_body();
    // Only with a list: relay APIs from before key rotation reject unknown fields.
    let keys_serial = SERVER_KEYS_SERIAL.load(Ordering::Relaxed);
    if keys_serial > 0 {
        body["server_keys_serial"] = json!(keys_serial);
    }
    let plain = body.clone();
    // Update state only to relays that answered with a release generation: older ones reject
    // unknown fields (400), and then the plain heartbeat goes again.
    let new_relay = RELAY_HAS_RELEASES.load(Ordering::Relaxed);
    if new_relay {
        let (state, serial, version) = crate::update::heartbeat_fields();
        body["release_serial"] = json!(serial);
        body["update_state"] = json!(state);
        if tether_trust::release::valid_version(&version) {
            body["update_version"] = json!(version);
        }
    }
    let mut r = api(|c, base| heartbeat_post(c, base, &body));
    if new_relay && r.as_ref().is_ok_and(|r| r.status().as_u16() == 400) {
        RELAY_HAS_RELEASES.store(false, Ordering::Relaxed);
        r = api(|c, base| heartbeat_post(c, base, &plain));
    }
    match r {
        // `{"releases": G}`: the relay's release generation; a change means "check for updates".
        Ok(r) if r.status().as_u16() == 200 => {
            // The relay that answered is first (api_hosts puts the last good one first).
            let host = relay_bases().into_iter().next().map(|h| h.0).unwrap_or_default();
            if let Some(g) = tether_trust::read_limited(r, 1024).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["releases"].as_u64()) {
                RELAY_HAS_RELEASES.store(true, Ordering::Relaxed);
                crate::update::hint(&host, g, 60);
            }
        }
        Ok(r) if r.status().is_success() || r.status().as_u16() == 429 => {}
        Ok(r) => log::debug!("heartbeat: {}", r.status()),
        Err(e) => log::debug!("heartbeat: {e}"),
    }
}

/// Signed, so that the relay lets nobody else change this device's row in the device list.
fn heartbeat_post(c: &reqwest::blocking::Client, base: &str, body: &Value) -> reqwest::blocking::RequestBuilder {
    let raw = body.to_string();
    let signed = tether_trust::reqauth::heartbeat_headers(&hbb_common::get_uuid(), &install_uuid(), base, raw.as_bytes(), api_now());
    let rq = c.post(format!("{base}/api/heartbeat")).header("Content-Type", "application/json");
    signed.into_iter().fold(rq, |rq, (k, v)| rq.header(k, v)).body(raw)
}

/// The heartbeat relay answered with a release generation (it knows the update fields).
static RELAY_HAS_RELEASES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn interval() -> Duration {
    if on("policy.fast-apply") {
        return Duration::from_secs(60);
    }
    Duration::from_secs(get("policy.refresh-minutes").parse::<u64>().unwrap_or(15).max(1) * 60)
}

/// This is the main UI process (set by `start`).
static IS_UI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Background refresh loop. `ui`: this is the main UI process (heartbeat, update checks).
pub fn start(ui: bool) {
    IS_UI.store(ui, Ordering::Relaxed);
    #[cfg(windows)]
    store_service_uuid();
    let mut uuid_asked = false;
    let (mut failed, mut full) = (0, None::<Instant>);
    std::thread::spawn(move || loop {
        let checked = refresh();
        failed = if checked.is_ok() { 0 } else { failed + 1 };
        match checked {
            Ok(true) => crate::update::on_policy_change(),
            Ok(_) => {}
            Err(e) => log::info!("policy check: {e}"),
        }
        // Everything below keeps its normal pace while failed checks are repeated sooner.
        if failed > 0 && full.is_some_and(|t| t.elapsed() < interval()) {
            std::thread::sleep(relays::pause(failed, interval()));
            continue;
        }
        full = Some(Instant::now());
        // The health agent: inert unless the policy asks and this is the LocalSystem service.
        if !ui {
            let eff = effective();
            std::thread::spawn(move || crate::agent::tick(&eff, api_now()));
        }
        // Dev builds without admin keys stay out of the production device list.
        if ui && ADMIN_KEYS.is_some_and(|k| !k.trim().is_empty()) {
            // The service may still be starting with the PC.
            let known = (0..20).any(|_| uuid_known(&mut uuid_asked) || {
                std::thread::sleep(Duration::from_secs(3));
                false
            });
            if known {
                heartbeat();
            }
        }
        if ui {
            publish_uuid();
        }
        // The server role hosts in a moment, whether or not it does yet at the first check.
        if hosts() && ADMIN_KEYS.is_some_and(|k| !k.trim().is_empty()) {
            report_access();
        }
        std::thread::sleep(relays::pause(failed, interval()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_trust::policy::{Group, Rule, State as S};

    #[test]
    fn machine_policy_names_follow_the_app_name() {
        assert_eq!(MACHINE_POLICY_KEY, format!("SOFTWARE\\Policies\\{}", crate::APP_NAME));
        match env!("TETHER_INSTANCE") {
            "" => {
                assert_eq!(MACHINE_POLICY_KEY, "SOFTWARE\\Policies\\Tether");
                assert_eq!(managed_preferences_domain(), "net.tether.app");
                // The generated docs/policy.md text is today's, byte for byte.
                assert!(render_doc().contains(
                    "(`HKLM\\SOFTWARE\\Policies\\Tether` REG_SZ `PolicyJson`, or \
                     `/Library/Managed Preferences/net.tether.app.plist` key `PolicyJson`,"
                ));
            }
            i => {
                assert_eq!(managed_preferences_domain(), format!("net.tether.app.{i}"));
                let doc = render_doc();
                assert!(doc.contains(&format!("`HKLM\\SOFTWARE\\Policies\\Tether-{i}` REG_SZ")));
                assert!(doc.contains(&format!("`/Library/Managed Preferences/net.tether.app.{i}.plist`")));
            }
        }
    }

    fn bundle_locking_everything() -> Bundle {
        let layer: Layer = FEATURES
            .iter()
            .filter(|f| f.profiles.contains(&PROFILE))
            .map(|f| (f.id.to_owned(), Rule { state: S::Off, value: None }))
            .collect();
        let mut b = Bundle { serial: 3, ..Default::default() };
        b.profiles.insert(PROFILE.into(), layer);
        b.groups.insert("g".into(), Group { profile: PROFILE.into(), overrides: Layer::new() });
        b.validate().unwrap();
        b
    }

    #[test]
    fn floor_and_security_are_never_weakened() {
        crate::security::apply_policy();
        let eff = resolve(Some(&bundle_locking_everything()), PROFILE, "dev", None);
        let mut applied = vec![];
        apply_core(&eff, &mut applied);
        assert!(Config::is_disable_change_permanent_password(), "security.permanent-password = N");
        assert!(applied.iter().all(|k| !FLOOR.contains(&k.as_str())));
        assert!(applied.contains(&"enable-clipboard".to_owned()));
        let o = OVERWRITE_SETTINGS.read().unwrap();
        for (k, v) in crate::security::ENFORCED {
            assert_eq!(o.get(*k).map(String::as_str), Some(*v), "{k} weakened");
        }
        assert_eq!(o.get("enable-clipboard").map(String::as_str), Some("N"));
        drop(o);
        for (k, v) in crate::security::ENFORCED_LOCAL {
            assert_eq!(hbb_common::config::OVERWRITE_LOCAL_SETTINGS.read().unwrap().get(*k).map(String::as_str), Some(*v), "{k} weakened");
        }
        // video.codec is a per-peer option: it must be forced where the viewer reads it.
        assert!(applied.contains(&"codec-preference".to_owned()));
        assert!(OVERWRITE_DISPLAY_SETTINGS.read().unwrap().contains_key("codec-preference"));
        assert!(!OVERWRITE_SETTINGS.read().unwrap().contains_key("codec-preference"));
        // Unlocking removes what policy forced; settings.server stays off, so the server options
        // stay blanked.
        let mut applied2 = applied.clone();
        apply_core(&resolve(None, PROFILE, "dev", None), &mut applied2);
        assert!(applied2.is_empty());
        assert_eq!(OVERWRITE_SETTINGS.read().unwrap().get("key").map(String::as_str), Some(""));
        let mut allow = resolve(None, PROFILE, "dev", None);
        allow.values.insert("settings.server".into(), "Y".into());
        apply_core(&allow, &mut applied2);
        assert!(OVERWRITE_SETTINGS.read().unwrap().get("key").is_none());
        assert!(!OVERWRITE_DISPLAY_SETTINGS.read().unwrap().contains_key("codec-preference"));
        assert!(OVERWRITE_SETTINGS.read().unwrap().get("enable-clipboard").is_none());
        crate::security::enforce();
    }

    #[test]
    fn incoming_sessions_are_refused_by_policy_or_required_update() {
        assert_eq!(incoming_refusal(true, false), None);
        assert!(incoming_refusal(false, false).unwrap().contains("incoming"));
        assert!(incoming_refusal(true, true).unwrap().contains("updated"));
        assert!(incoming_refusal(false, true).unwrap().contains("incoming"));
    }

    #[test]
    fn one_uuid_per_pc_with_a_service() {
        let own = || "own-uuid-1".to_owned();
        assert_eq!(pick_uuid(true, "pc-uuid-12", own), "pc-uuid-12");
        // Not known yet, or a damaged value.
        assert_eq!(pick_uuid(true, "", own), "own-uuid-1");
        assert_eq!(pick_uuid(true, "../x y", own), "own-uuid-1");
        // Without a service the option does not count.
        assert_eq!(pick_uuid(false, "pc-uuid-12", own), "own-uuid-1");
    }

    #[test]
    fn a_group_alone_does_not_open_the_settings_for_users() {
        let layer = |on: Option<bool>| on.map_or_else(Layer::new, |on| {
            let rule = if on { Rule { state: S::On, value: Some("Y".into()) } } else { Rule { state: S::Off, value: None } };
            Layer::from([("security.user-settings".to_owned(), rule)])
        });
        let may = |profile, group, machine| {
            let mut b = Bundle { serial: 1, ..Default::default() };
            b.profiles.insert(PROFILE.into(), layer(profile));
            b.groups.insert("g".into(), Group { profile: PROFILE.into(), overrides: layer(group) });
            b.assignments.insert("dev".into(), "g".into());
            let m = layer(machine);
            users_may_change(&resolve(Some(&b), PROFILE, "dev", Some(&m)), Some(&b), Some(&m))
        };
        assert!(!may(None, None, None), "off by default");
        assert!(!may(None, Some(true), None), "group alone");
        assert!(may(Some(true), None, None));
        assert!(may(None, None, Some(true)));
        assert!(!may(Some(true), Some(false), None), "a group turns it off");
    }

    /// A stand-in relay: `[policy, server key list, access list]`, each with its serial, or a status
    /// for all. It answers 304 to its own serial, and keeps the requests.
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
                let _ = s.write_all(format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = s.write_all(body);
            }
        });
        (url, seen)
    }

    #[test]
    fn the_newest_document_of_all_relays_wins() {
        let _g = crate::oidc::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tether-policy-relays-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let admin = tether_trust::generate_key();
        let keys = [admin.verifying_key()];
        let sign = |json: String| serde_json::to_vec(&envelope::sign(json.as_bytes(), &admin)).unwrap();
        let server_key = tether_trust::key_to_b64(&tether_trust::generate_key().verifying_key());
        let access = |serial: u64| tether_trust::access::Draft { serial, issued_at: 0, org: "Example IT".into(), staff: vec![], rules: vec![] }.sign(&admin).unwrap();
        let docs = |policy: u64, list: u64| {
            Ok([(policy, sign(json!({"serial": policy, "issued_at": 0}).to_string())), (list, sign(json!({"serial": list, "issued_at": 0, "keys": [{"key": server_key}]}).to_string())), (list + 1, access(list + 1))])
        };
        let (stuck, _) = stand_in(Err(304));
        let (old, _) = stand_in(docs(3, 1));
        let (new, seen) = stand_in(docs(7, 5));
        let (broken, _) = stand_in(Err(500));
        let gone = format!("http://{}", std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap());
        let relays = [stuck, old.clone(), broken, gone, new];
        std::env::set_var("TETHER_DEV_API", relays.join(","));
        let run = |relays: &[String], serials| {
            let (mut got, mut lists) = (Vec::new(), Vec::new());
            let r = check(&dir, relays, &keys, serials, |_, doc| match doc {
                New::Policy(b) => got.push(b.serial),
                New::ServerKeys => {}
                New::Access(raw) => lists.push(tether_trust::access::accept(&dir.join("access.json"), &raw, &keys, PROFILE, None).map(|a| a.is_some())),
            });
            (r, got, lists)
        };
        let first = run(&relays, (None, Some(2), None));
        let applied = tether_trust::access::load(&dir.join("access.json"), &keys, PROFILE, None).list.map(|l| l.serial);
        let list = serverkeys::load(&dir.join("server-keys.json"), &keys).map(|l| l.serial);
        seen.lock().unwrap().clear();
        let again = run(&relays, (Some(5), Some(7), Some(6)));
        let only_old = run(&[old], (Some(5), Some(7), Some(6)));
        std::env::remove_var("TETHER_DEV_API");
        let floor = last_serial(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(first.0, Ok(()));
        assert_eq!(first.1.last(), Some(&7), "{:?}", first.1);
        assert_eq!(applied, Some(6), "{:?}", first.2);
        assert_eq!((list, floor), (Some(5), 7));
        assert_eq!((again.0, again.1), (Ok(()), vec![]));
        assert!(again.2.iter().chain(&only_old.2).all(Result::is_err), "an older access list does not come back");
        let seen = seen.lock().unwrap();
        assert!(seen.len() == 3 && seen.iter().all(|h| h.contains("if-none-match: ")), "{seen:?}");
        assert!(only_old.0.unwrap_err().contains("older") && only_old.1.is_empty());
    }

    #[test]
    fn api_requests_do_not_follow_redirects() {
        use std::io::{Read as _, Write as _};
        // TETHER_DEV_API is process-wide: removing it below while a sign-in test runs sends that test to the build's relays.
        let _g = crate::oidc::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.read(&mut [0u8; 4096]);
            let _ = s.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:9/\r\nContent-Length: 0\r\n\r\n");
        });
        std::env::set_var("TETHER_DEV_API", format!("http://{addr}"));
        let r = api_via(&[], |c, base| c.get(format!("{base}/api/team/me")));
        std::env::remove_var("TETHER_DEV_API");
        assert_eq!(r.unwrap().status().as_u16(), 307);
    }

    #[test]
    fn locked_options_are_refused() {
        let eff = resolve(Some(&bundle_locking_everything()), PROFILE, "dev", None);
        let e = check_option_write(&eff, "enable-clipboard").unwrap_err();
        assert!(e.starts_with("locked:permission.clipboard"), "{e}");
        assert!(check_option_write(&eff, "relay-server").unwrap_err().starts_with("locked:settings.server"));
        let defaults = resolve(None, PROFILE, "dev", None);
        assert!(check_option_write(&defaults, "enable-clipboard").is_ok());
        // settings.server defaults to off.
        assert!(check_option_write(&defaults, "key").is_err());
        let mut allow = defaults.clone();
        allow.values.insert("settings.server".into(), "Y".into());
        assert!(check_option_write(&allow, "key").is_ok());
    }

    #[test]
    fn signed_bundles_verify_and_untrusted_ones_do_not() {
        let k = tether_trust::generate_key();
        let payload = serde_json::to_vec(&bundle_locking_everything()).unwrap();
        let doc = serde_json::to_vec(&envelope::sign(&payload, &k)).unwrap();
        assert_eq!(open(&doc, &[k.verifying_key()]).unwrap().serial, 3);
        assert!(open(&doc, &[tether_trust::generate_key().verifying_key()]).is_err());
    }

    /// An oversized answer is cut off after limit + 1 bytes and refused, whatever its length header says.
    #[test]
    fn oversized_response_is_refused_while_reading() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                // Chunked: no Content-Length, so only the reader can stop it.
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
                let chunk = vec![b'x'; 4096];
                for _ in 0..1024 {
                    if s.write_all(format!("{:x}\r\n", chunk.len()).as_bytes()).and_then(|_| s.write_all(&chunk)).and_then(|_| s.write_all(b"\r\n")).is_err() {
                        break;
                    }
                }
            }
        });
        let get = || reqwest::blocking::Client::builder().no_proxy().build().unwrap().get(format!("http://{addr}/")).send().unwrap();
        assert!(tether_trust::read_limited(get(), 16 * 1024).unwrap_err().contains("larger than 16384"));
        assert_eq!(tether_trust::read_limited(get().take(100), 16 * 1024).unwrap().len(), 100);
    }

    /// docs/policy.md lists every feature. `TETHER_WRITE_POLICY_DOC=1 cargo test policy_doc`
    /// regenerates it from `FEATURES`.
    #[test]
    fn policy_doc_lists_every_feature() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/policy.md");
        if std::env::var("TETHER_WRITE_POLICY_DOC").is_ok() {
            std::fs::write(&path, render_doc()).unwrap();
        }
        let doc = std::fs::read_to_string(&path).expect("docs/policy.md missing");
        for f in FEATURES {
            assert!(doc.contains(&format!("| `{}` |", f.id)), "docs/policy.md misses {}", f.id);
        }
    }

    fn render_doc() -> String {
        let mut s = String::from(
            "# Policy features\n\n\
             Generated from `tether_trust::policy::FEATURES` by `TETHER_WRITE_POLICY_DOC=1 cargo test policy_doc` \
             in `apps/desktop/src-tauri`; a test fails when a feature is missing here.\n\n\
             States per layer: `on` (user may change, `value` is the default), `off` (locked off), `locked` \
             (locked to `value`), `hidden` (locked off and not shown). Layers, later wins: defaults < profile < custom app < \
             group < machine policy; a custom app's setting is ignored for a feature the profile locks (`HKLM\\SOFTWARE\\Policies\\Tether` REG_SZ `PolicyJson`, or \
             `/Library/Managed Preferences/net.tether.app.plist` key `PolicyJson`, both a `Layer` JSON such as \
             `{\"connect.outgoing\":{\"state\":\"off\"}}`). Core options in `FLOOR` (TLS, encryption, 443-only \
             networking, no silent recording) can never be set by policy.\n\n",
        )
        // An instance build (TETHER_INSTANCE) reads its own key and domain.
        .replace("HKLM\\SOFTWARE\\Policies\\Tether", &format!("HKLM\\{MACHINE_POLICY_KEY}"))
        .replace("net.tether.app.plist", &format!("{}.plist", managed_preferences_domain()));
        s.push_str("| Feature | Area | Description | Default | Profiles | Core option |\n| --- | --- | --- | --- | --- | --- |\n");
        for f in FEATURES {
            let def = if f.default.is_empty() { "–".to_owned() } else { format!("`{}`", f.default) };
            let choices = if f.choices.is_empty() { String::new() } else { format!(" ({})", f.choices.join(", ")) };
            s.push_str(&format!(
                "| `{}` | {} | {}{} | {} | {} | {} |\n",
                f.id,
                f.area,
                f.en.replace('|', "\\|"),
                choices,
                def,
                f.profiles.join(", "),
                f.option.map(|o| format!("`{o}`")).unwrap_or_else(|| "–".into()),
            ));
        }
        // Hand-written notes after the table survive a regeneration.
        let old = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/policy.md")).unwrap_or_default();
        if let Some(i) = old.find("\n## ") {
            s.push_str(&old[i..]);
        }
        s
    }
}
