//! The service build (a Linux server with several users, no signing keys): which commands it offers
//! and how its log records them, what a worker is configured with, and the program's command line.
//! The server is front.rs, a signed-in person's process worker.rs, local accounts accounts.rs.

#[cfg(feature = "service")]
use std::path::{Path, PathBuf};

#[cfg(feature = "service")]
use serde_json::{json, Value};
#[cfg(feature = "service")]
use tether_trust::{envelope, SigningKey, VerifyingKey};

#[cfg(feature = "service")]
use crate::{err, teamaudit, R};

/// How the service's log records a command.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Logged {
    /// Not at all: it reads what every role may see, or only computes.
    No,
    /// A read, folded into one record per person and hour.
    Folded,
    /// A read, each one.
    Each,
    /// It changes something: recorded before it is sent and again with its result, and refused when
    /// the log cannot be written.
    Change,
    /// The person's own draft: as a change, but folded.
    Draft,
}
use Logged::*;

/// The commands the service offers, and the event each is recorded as. A command that is not here
/// does not exist there (404). `admin` is limited further, to [`ADMIN`].
pub const COMMANDS: &[(&str, Logged, &str)] = &[
    ("state", No, ""),
    ("features", No, ""),
    ("relays_check", No, ""),
    ("devices_all", Folded, "device-list"),
    ("audit_all", Folded, "session-audit-read"),
    ("session_report", Folded, "session-audit-read"),
    ("policy_draft", No, ""),
    ("policy_save_draft", Draft, "draft-saved"),
    ("policy_check", No, ""),
    ("policy_preview", No, ""),
    ("policy_live", No, ""),
    ("policy_diff", No, ""),
    ("policy_minimum_check", No, ""),
    ("policy_history", No, ""),
    ("policy_local", No, ""),
    ("release_index", No, ""),
    ("releases_overview", No, ""),
    ("team_load", Folded, "team-read"),
    ("team_check", No, ""),
    ("access_load", No, ""),
    ("proposal_put", Change, "proposal-put"),
    ("proposals_list", Folded, "proposal-list"),
    ("proposal_delete", Change, "proposal-delete"),
    ("team_activity", Folded, "team-audit-read"),
    ("team_activity_accept", Change, "chain-accepted"),
    ("audit_export", Each, "export"),
    ("diag_open", Each, "diag-open"),
    ("diag_list", Folded, "diag-list"),
    ("diag_close", Change, "diag-close"),
    ("diag_delete", Change, "diag-delete"),
    ("admin", Change, "diag-ticket"),
];

/// Offered by the service alone (worker.rs): the opened support file as a download.
#[cfg(feature = "service")]
pub const DIAG_ZIP: (&str, Logged, &str) = ("diag_zip", Each, "diag-download");

/// The only requests the general `admin` command sends in the service build, compared as a whole.
#[cfg(feature = "service")]
pub const ADMIN: [(&str, &str); 2] = [("POST", "/api/admin/diag-ticket"), ("GET", "/api/admin/releases")];

/// Where the service build gets what the desktop app has built in or keeps in its settings.
#[cfg(feature = "service")]
pub struct Config {
    /// The person's data folder.
    pub dir: PathBuf,
    /// Every relay, comma-separated.
    pub relays: String,
    /// The admin public key live documents are checked with (comma-separated during a rotation).
    pub admin_keys: String,
    /// The folder of the service's own log, and the days it is kept.
    pub audit: PathBuf,
    pub days: u64,
}

/// Set once at start, before anything else runs. There is no default.
#[cfg(feature = "service")]
pub static CONFIG: std::sync::OnceLock<Config> = std::sync::OnceLock::new();

#[cfg(feature = "service")]
pub fn config() -> &'static Config {
    #[cfg(test)]
    return CONFIG.get_or_init(tests::config);
    #[cfg(not(test))]
    CONFIG.get().expect("the service's configuration was not set")
}

/// The service's time limits, in seconds.
#[cfg(feature = "service")]
pub struct Times {
    /// A session without use.
    pub idle: u64,
    /// A session at all.
    pub longest: u64,
    /// Between two signed heads of the log, while somebody is signed in.
    pub head: u64,
    /// Between two questions to the relays who a person is: a removed entry ends the session within a minute.
    pub check: u64,
    /// Without any relay's answer the person then counts as no longer confirmed.
    pub unconfirmed: u64,
}

#[cfg(feature = "service")]
pub static TIMES: std::sync::LazyLock<Times> = std::sync::LazyLock::new(|| {
    let [idle, longest, head, check, unconfirmed] = short_times().unwrap_or([15 * 60, 10 * 3600, 3600, 50, 600]);
    Times { idle, longest, head, check, unconfirmed }
});

/// Tests do not wait for hours: `TEST_TIMES`, five numbers. Not in a release build.
#[cfg(all(feature = "service", debug_assertions))]
fn short_times() -> Option<[u64; 5]> {
    std::env::var("TEST_TIMES").ok()?.split(',').map(|n| n.parse().expect("TEST_TIMES")).collect::<Vec<_>>().try_into().ok()
}
#[cfg(all(feature = "service", not(debug_assertions)))]
fn short_times() -> Option<[u64; 5]> {
    None
}

/// The service's own log among the relays' in Team activity.
#[cfg(feature = "service")]
pub const SOURCE: &str = "This service";

/// A page of the service's own log, as a relay answers `GET /api/admin/team-audit?<q>`.
#[cfg(feature = "service")]
pub fn own_log(q: &str) -> R<Vec<u8>> {
    let dir = &config().audit;
    // Read before the lines: they then hold it.
    let head = std::fs::read_to_string(dir.join("head")).map_err(|e| format!("the service's log could not be read: {e}"))?;
    let mut out = Vec::new();
    teamaudit::read(dir, &teamaudit::Query::parse(&format!("?{q}"))?, head.trim(), &mut out).map_err(err)?;
    Ok(out)
}

/// The folder systemd makes for the service (`StateDirectory=`, `RuntimeDirectory=`), else the default.
#[cfg(feature = "service")]
pub fn folder(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var).filter(|v| !v.is_empty()).map_or_else(|| default.into(), PathBuf::from)
}

#[cfg(feature = "service")]
pub fn state_dir() -> PathBuf {
    folder("STATE_DIRECTORY", "/var/lib/tether-manage")
}

#[cfg(feature = "service")]
pub fn read_log_key(state: &Path) -> R<SigningKey> {
    use base64::Engine;
    let p = state.join("log.key");
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let raw = base64::engine::general_purpose::STANDARD.decode(text.trim()).ok().and_then(|b| <[u8; 32]>::try_from(b).ok());
    Ok(SigningKey::from_bytes(&raw.ok_or_else(|| format!("{} is damaged", p.display()))?))
}

/// What the log key signs of a head; nothing else signed with any key reads like it.
#[cfg(feature = "service")]
fn head_text(head: &str) -> Vec<u8> {
    format!("tether-manage-log-v1\n{head}").into_bytes()
}

#[cfg(feature = "service")]
pub fn sign_head(key: &SigningKey, head: &str) -> Value {
    json!({"event": "service-log", "key": tether_trust::team::key_id(&key.verifying_key()), "head": head, "sig": envelope::sign(&head_text(head), key).sig})
}

#[cfg(feature = "service")]
const USAGE: &str = "usage: tether-manage-server run | user add|reset|remove <name> | user list | log-key | audit-check <folder> --key <public log key> --heads <CSV of Team activity> [--days <AUDIT_DAYS, if not 90>] | --version";

#[cfg(feature = "service")]
pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = || {
        eprintln!("{USAGE}");
        2
    };
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["run"] => crate::front::run(),
        ["worker"] => crate::worker::run(),
        ["user", "list"] => crate::accounts::ask("list", ""),
        ["user", what @ ("add" | "reset" | "remove"), name] => crate::accounts::ask(what, name),
        ["log-key"] => read_log_key(&state_dir()).map(|k| println!("{}", tether_trust::key_to_b64(&k.verifying_key()))).map_err(|e| format!("{e}\nThe service makes the key when it first starts; run this as root.")),
        ["audit-check", folder, ref more @ ..] => match options(more) {
            Some((key, csv, days)) => audit_check(folder, key, csv, days),
            None => return usage(),
        },
        ["--version"] => {
            println!("tether-manage-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => return usage(),
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

// ---- audit-check: a copied log against the heads the relays keep ----

/// `--key`, `--heads` and `--days` of audit-check.
#[cfg(feature = "service")]
fn options<'a>(args: &[&'a str]) -> Option<(&'a str, &'a str, u64)> {
    let (mut key, mut csv, mut days) = (None, None, 90);
    for p in args.chunks(2) {
        match p {
            ["--key", v] => key = Some(*v),
            ["--heads", v] => csv = Some(*v),
            ["--days", v] => days = v.parse().ok()?,
            _ => return None,
        }
    }
    Some((key?, csv?, days))
}

#[cfg(feature = "service")]
fn audit_check(folder: &str, key: &str, csv: &str, days: u64) -> R<()> {
    let key = tether_trust::key_from_b64(key).map_err(|e| format!("--key: {e}"))?;
    let heads = std::fs::read_to_string(csv).map_err(|e| format!("{csv}: {e}"))?;
    let (notes, faults) = checked(Path::new(folder), &key, &heads, days)?;
    for n in &notes {
        println!("{n}");
    }
    if faults.is_empty() {
        println!("From the first line of this copy up to that head no line was changed, removed or inserted.");
        return Ok(());
    }
    Err(format!("NOT INTACT\n{}", faults.join("\n")))
}

/// Every line of the log in `folder` against the one before it, and against the signed heads
/// (`service-log`) in `csv`, the export of Team activity: what there is to say, and what is wrong.
/// A head from before the first line is wrong too while the service, which keeps `keep` days, would
/// still have its line.
#[cfg(feature = "service")]
fn checked(folder: &Path, key: &VerifyingKey, csv: &str, keep: u64) -> R<(Vec<String>, Vec<String>)> {
    let (mut notes, mut faults) = (Vec::new(), Vec::new());
    let mut days: Vec<PathBuf> = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect();
    days.sort();
    // Each line's hash: its number, and the time of the first line kept.
    let (mut lines, mut first, mut last) = (std::collections::HashMap::new(), None, None::<String>);
    for p in &days {
        let day = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let text = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        for (i, l) in text.strip_suffix(b"\n").unwrap_or(&text).split(|b| *b == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
            let at = format!("{day}, line {}", i + 1);
            let v: Value = serde_json::from_slice(l).unwrap_or_default();
            let prev = v["prev"].as_str().unwrap_or("");
            match &last {
                _ if v.is_null() => faults.push(format!("{at}: not readable")),
                Some(h) if h != prev => faults.push(format!("{at}: does not follow the line before it (a line was changed, removed or inserted there)")),
                None if prev != teamaudit::ZERO => notes.push(format!("This copy starts at {at}; there were lines before it.")),
                _ => {}
            }
            if matches!(v["event"].as_str(), Some("dropped" | "chain-gap")) {
                notes.push(format!("{at}: the service itself noted {} {}", v["event"], v["detail"]));
            }
            first.get_or_insert_with(|| crate::release::rfc3339(v["ts"].as_u64().unwrap_or(0)));
            let h = crate::proposals::sha256_hex(l);
            lines.insert(h.clone(), lines.len() + 1);
            last = Some(h);
        }
    }
    let id = tether_trust::team::key_id(key);
    let (mut proven, mut when) = (0, String::new());
    // When the relays got the heads: of all, and of those from before the first line.
    let (mut newest, mut before) = (String::new(), Vec::new());
    for row in csv_rows(csv).into_iter().filter(|r| r.get(4).is_some_and(|e| e == "service-log")) {
        let d: Value = row.get(6).and_then(|d| serde_json::from_str(d).ok()).unwrap_or_default();
        if d["key"] != id.as_str() {
            continue;
        }
        let head = d["head"].as_str().unwrap_or("");
        let whence = format!("the head {} kept on {}", row[0], row[1]);
        let signed = envelope::Signed { payload: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, head_text(head)), sig: d["sig"].as_str().unwrap_or("").to_owned(), key: tether_trust::key_to_b64(key) };
        if envelope::open(&signed, &[*key]).is_err() {
            faults.push(format!("{whence}: wrong signature, so not from this service's log key"));
            continue;
        }
        newest = newest.max(row[0].clone());
        if let Some(n) = lines.get(head) {
            if *n > proven {
                (proven, when) = (*n, row[0].clone());
            }
        } else if first.as_deref().is_some_and(|f| row[0].get(..19) < f.get(..19)) {
            before.push(row[0].clone());
        } else {
            faults.push(format!("{whence}: no line of this log has that hash (lines were removed or the log was replaced)"));
        }
    }
    // The first day the service still has, by the relays' clock; it removes whole days.
    let day = |n: u64| crate::audit::date(n * 86_400);
    let today = (0..100_000).find(|n| newest.get(..10) == Some(&day(*n))).unwrap_or(0);
    let first_day = day(today.saturating_sub(keep));
    let (expired, mut gone): (Vec<_>, Vec<_>) = before.into_iter().partition(|t| t.get(..10) <= Some(&first_day));
    if !expired.is_empty() {
        notes.push(format!("{} heads are from days the service no longer keeps ({keep} days).", expired.len()));
    }
    gone.sort();
    if let (Some(a), Some(b)) = (gone.first(), gone.last()) {
        faults.push(format!("{} heads kept on the relays from {a} to {b} are from before the first line of this copy, though the service keeps {keep} days: older days were removed. That is no fault only if AUDIT_DAYS is smaller (then give it with --days), if the size limit AUDIT_MB removed them (the system journal says so), or if the CSV is older than this copy.", gone.len()));
    }
    if proven == 0 {
        faults.push(format!("The CSV holds no head of the log key {id} that this log reaches, so nothing proves the log. Export Team activity for the whole period with service-log as the event."));
    } else {
        notes.push(format!("{} lines; line {proven} is the newest one with a signed head on a relay ({when}). The {} after it are not proven.", lines.len(), lines.len() - proven));
    }
    Ok((notes, faults))
}

#[cfg(feature = "service")]
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => cell.extend(chars.next()),
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            c => cell.push(c),
        }
    }
    rows
}

/// Tests: the relays of the apps they make, by data folder (one process, many of them).
#[cfg(all(test, feature = "service"))]
pub static TEST_RELAYS: std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, String>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Commands of the desktop app the service must not offer: they need the vault, sign, publish,
    /// sync or prune, take a file path, or belong to the custom apps, download page and CDN.
    const NEVER: &[&str] = &[
        "signin_status",
        "signin_start",
        "signin_cancel",
        "signin_out",
        "keys_create",
        "keys_unlock",
        "keys_lock",
        "keys_passphrase",
        "keys_export",
        "keys_import_check",
        "keys_import",
        "settings_set",
        "host_keys_all",
        "host_key_reset",
        "host_keys_send",
        "text_save",
        "serverkeys_generate",
        "serverkeys_live",
        "serverkeys_rotation_set",
        "serverkeys_publish",
        "serverkeys_save_files",
        "serverkeys_delete_files",
        "policy_publish",
        "policy_sync",
        "grant_create",
        "grant_revoke",
        "grants_info",
        "grants_revoke_pending",
        "release_publish",
        "file_hashes",
        "release_cancel",
        "release_control",
        "release_index_refresh",
        "cdn_state",
        "cdn_configure",
        "release_sync",
        "release_prune_plan",
        "release_prune",
        "release_scan",
        "page_render",
        "page_publish",
        "page_data",
        "page_template_save",
        "page_template_list",
        "page_template_read",
        "page_template_delete",
        "custom_save",
        "custom_list",
        "custom_sync",
        "custom_delete",
        "team_publish",
        "access_check",
        "access_publish",
        "access_key_use",
        "diag_save",
    ];

    /// A new command of the desktop app is offered by the service only when somebody decided so.
    #[test]
    fn every_command_is_offered_by_the_service_or_never() {
        let (_, handler) = include_str!("main.rs").split_once("tauri::generate_handler![").unwrap();
        let handler: Vec<&str> = handler.split_once(']').unwrap().0.split(',').map(|c| c.trim().rsplit("::").next().unwrap()).filter(|c| !c.is_empty()).collect();
        let decided: Vec<&str> = COMMANDS.iter().map(|c| c.0).chain(NEVER.iter().copied()).collect();
        let set = |v: &[&'static str]| v.iter().copied().collect::<BTreeSet<_>>();
        let undecided: Vec<_> = handler.iter().filter(|c| !decided.contains(c)).collect();
        assert!(undecided.is_empty(), "put these into service::COMMANDS or NEVER: {undecided:?}");
        assert_eq!(set(&decided), set(&handler), "commands that no longer exist");
        assert_eq!(decided.len(), set(&decided).len(), "in both lists, or twice in one");
    }

    #[cfg(feature = "service")]
    const KEY: &str = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";

    #[cfg(feature = "service")]
    pub fn config() -> Config {
        let dir = std::env::temp_dir().join(format!("tether-manage-service-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Config { audit: dir.join("audit"), days: 90, dir, relays: "https://a.example, https://b.example/".into(), admin_keys: KEY.into() }
    }

    /// Relays and admin key come from the configuration only: not from settings, a vault or a
    /// remembered key in the data folder, nor from this build (TETHER_SERVER, TETHER_ADMIN_PUB_KEY).
    #[cfg(feature = "service")]
    #[test]
    fn relays_and_admin_key_come_from_the_configuration_only() {
        use crate::signin::policy;
        let dir = super::config().dir.clone();
        let app = crate::App { dir: dir.clone(), keys: Default::default(), diag: Default::default() };
        let other = tether_trust::key_to_b64(&tether_trust::generate_key().verifying_key());
        let relays = ["https://a.example", "https://b.example"];
        // No settings at all, another list in them, and a damaged file, always beside a vault.
        for settings in [None, Some(&br#"{"server":"https://other.example"}"#[..]), Some(b"{")] {
            std::fs::write(dir.join("keys.json"), b"{}").unwrap();
            std::fs::write(dir.join("admin-key.pub"), &other).unwrap();
            let _ = std::fs::remove_file(dir.join("settings.json"));
            if let Some(b) = settings {
                std::fs::write(dir.join("settings.json"), b).unwrap();
            }
            assert_eq!(app.servers(), relays);
            assert_eq!(app.relays().unwrap(), relays);
            // No vault to unlock and no folder named, though a key file lies there; nothing signs.
            let state = crate::state(crate::shell::State(&app));
            assert!(state["settings_error"].is_null() && state["data_dir"].is_null() && state["exists"] == false, "{state}");
            assert!(app.admin_key().is_err() && app.request_key().is_err());
            assert_eq!(app.settings()["server"], relays.join(","));
            assert_eq!(policy::relay_bases().into_iter().map(|(_, b)| b).collect::<Vec<_>>(), relays);
            assert_eq!(app.verify_keys(), [tether_trust::key_from_b64(KEY).unwrap()]);
            assert_eq!(policy::admin_keys(), app.verify_keys());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The general command sends exactly the two requests the pages need.
    #[cfg(feature = "service")]
    #[test]
    fn admin_sends_only_its_two_requests() {
        use crate::shell::{async_runtime::block_on, State};
        let app = crate::App { dir: std::env::temp_dir().join("tether-manage-service-admin"), keys: Default::default(), diag: Default::default() };
        let (relay, seen) = crate::api::tests::fake_relay(|_, _, _| (200, b"{}".to_vec()));
        crate::set_relays(&app, &relay);
        *app.keys.lock().unwrap() = Some(crate::Keys::generate().unwrap());
        let send = |method: &str, path: &str| block_on(crate::admin(State(&app), method.into(), path.into(), None));
        for (method, path) in [("PUT", "/api/admin/policy"), ("DELETE", "/api/admin/releases"), ("POST", "/api/admin/diag-ticket?x"), ("GET", "/api/admin/releases/"), ("get", "/api/admin/releases"), ("GET", "/api/admin/status")] {
            assert_eq!(send(method, path).unwrap_err(), "only admin endpoints", "{method} {path}");
        }
        assert!(seen.lock().unwrap().is_empty());
        for (method, path) in ADMIN {
            send(method, path).unwrap();
        }
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    /// audit-check: an untouched log passes; a changed, removed or inserted line, a wholly replaced
    /// log, a head with a wrong signature and a CSV without a head of this log do not.
    #[cfg(feature = "service")]
    #[test]
    fn a_copied_log_is_checked_against_the_heads_on_the_relays() {
        use crate::teamaudit::{Log, Rec, Target};
        let dir = std::env::temp_dir().join(format!("tether-manage-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let write = |dir: &Path, n: usize, who: &str| {
            let log = Log::start(dir.to_owned(), 90, 1 << 20, false).unwrap();
            for i in 0..n {
                assert!(log.record(Rec::new("sign-in", None, None, Target::default(), json!({"account": format!("{who}{i}")}))));
            }
            log.head()
        };
        let (key, other) = (tether_trust::generate_key(), tether_trust::generate_key());
        const HEAD: &str = "time (UTC),relay,person,oid,event,target,detail,result,self-reported,ip\r\n";
        let row = |t: &str, d: &Value| format!("{},https://a,\"Kim, B\",,service-log,,\"{}\",204,yes,\r\n", t, d.to_string().replace('"', "\"\""));
        let csv = |d: &Value| HEAD.to_owned() + &row("2126-01-01T00:00:00.000Z", d);
        let checked = |dir: &Path, key: &VerifyingKey, csv: &str| super::checked(dir, key, csv, 90);
        let head = write(&dir, 4, "p");
        let good = csv(&sign_head(&key, &head));
        let pk = key.verifying_key();
        let (notes, faults) = checked(&dir, &pk, &good).unwrap();
        assert!(faults.is_empty(), "{faults:?}");
        assert!(notes[0].contains("line 4 is the newest one") && notes[0].contains("The 0 after it"), "{notes:?}");

        let mut forged = sign_head(&key, &head);
        forged["sig"] = sign_head(&other, &head)["sig"].clone();
        assert!(checked(&dir, &pk, &csv(&forged)).unwrap().1[0].contains("wrong signature"));
        assert!(checked(&dir, &pk, &csv(&sign_head(&other, &head))).unwrap().1[0].contains("nothing proves"));

        let day = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "jsonl")).unwrap();
        let text = std::fs::read_to_string(&day).unwrap();
        let l: Vec<&str> = text.lines().collect();
        for (what, lines) in [("changed", vec![l[0].to_owned(), l[1].replace("p1", "p9"), l[2].into(), l[3].into()]), ("removed", vec![l[0].into(), l[2].into(), l[3].into()]), ("inserted", vec![l[0].into(), l[1].into(), l[1].into(), l[2].into(), l[3].into()])] {
            std::fs::write(&day, lines.join("\n") + "\n").unwrap();
            let f = checked(&dir, &pk, &good).unwrap().1;
            assert!(f.len() == 1 && f[0].contains("does not follow"), "{what}: {f:?}");
        }
        // Older days gone, their heads on a relay: a fault while the service would still have them.
        std::fs::write(&day, l[2..].join("\n") + "\n").unwrap();
        let ago = |days: u64| row(&crate::release::rfc3339(crate::api::now() - days * 86_400).replace('Z', ".000Z"), &sign_head(&key, &crate::proposals::sha256_hex(l[1].as_bytes())));
        let last = row(&crate::release::rfc3339(crate::api::now() + 60).replace('Z', ".000Z"), &sign_head(&key, &head));
        let both = |days, keep| super::checked(&dir, &pk, &format!("{HEAD}{}{last}", ago(days)), keep).unwrap();
        let (_, f) = both(20, 90);
        assert!(f.len() == 1 && f[0].contains("older days were removed"), "{f:?}");
        for (days, keep) in [(95, 90), (20, 10)] {
            let (notes, f) = both(days, keep);
            assert!(f.is_empty() && notes.iter().any(|n| n.contains("no longer keeps")), "{notes:?} {f:?}");
        }
        assert_eq!(options(&["--heads", "h", "--key", "k"]), Some(("k", "h", 90)));
        assert_eq!(options(&["--key", "k", "--days", "30", "--heads", "h"]), Some(("k", "h", 30)));
        assert_eq!((options(&["--key", "k"]), options(&["--key", "k", "--heads"]), options(&["--key", "k", "--heads", "h", "--days", "x"])), (None, None, None));
        std::fs::remove_dir_all(&dir).unwrap();
        write(&dir, 6, "q");
        assert!(checked(&dir, &pk, &good).unwrap().1[0].contains("the log was replaced"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
