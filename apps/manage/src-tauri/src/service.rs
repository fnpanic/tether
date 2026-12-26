//! The service build (a Linux server with several users, no signing keys): what it is configured
//! with and which commands it offers. The server itself follows.

/// The commands the service offers. A command that is not here does not exist there (404).
/// `admin` is limited further, to [`ADMIN`].
pub const COMMANDS: &[&str] = &[
    "state",
    "features",
    "relays_check",
    "devices_all",
    "audit_all",
    "policy_draft",
    "policy_save_draft",
    "policy_check",
    "policy_preview",
    "policy_live",
    "policy_diff",
    "policy_minimum_check",
    "policy_history",
    "policy_local",
    "release_index",
    "releases_overview",
    "team_load",
    "team_check",
    "proposal_put",
    "proposals_list",
    "proposal_delete",
    "team_activity",
    "team_activity_accept",
    "audit_export",
    "diag_open",
    "diag_list",
    "diag_close",
    "diag_delete",
    "admin",
];

/// The only requests the general `admin` command sends in the service build, compared as a whole.
#[cfg(feature = "service")]
pub const ADMIN: [(&str, &str); 2] = [("POST", "/api/admin/diag-ticket"), ("GET", "/api/admin/releases")];

/// Where the service build gets what the desktop app has built in or keeps in its settings.
#[cfg(feature = "service")]
pub struct Config {
    /// The data folder.
    pub dir: std::path::PathBuf,
    /// Every relay, comma-separated.
    pub relays: String,
    /// The admin public key live documents are checked with (comma-separated during a rotation).
    pub admin_keys: String,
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
        "diag_save",
    ];

    /// A new command of the desktop app is offered by the service only when somebody decided so.
    #[test]
    fn every_command_is_offered_by_the_service_or_never() {
        let (_, handler) = include_str!("main.rs").split_once("tauri::generate_handler![").unwrap();
        let handler: Vec<&str> = handler.split_once(']').unwrap().0.split(',').map(|c| c.trim().rsplit("::").next().unwrap()).filter(|c| !c.is_empty()).collect();
        let decided: Vec<&str> = COMMANDS.iter().chain(NEVER).copied().collect();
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
        Config { dir, relays: "https://a.example, https://b.example/".into(), admin_keys: KEY.into() }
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
            assert!(crate::state(crate::shell::State(&app))["settings_error"].is_null());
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
}
