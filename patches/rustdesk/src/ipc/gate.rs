//! What an ordinary user's process may ask of the installed service on the main pipe (Windows).
//! The service answers for the whole PC, so changes and secrets need an administrator there.

use super::{Data, PASSWORD_ADMIN, PASSWORD_LOCKED};
use base::config::keys::IPC_PRESERVED_KEYS;
use hbb_common::config::{self, Config, Socks5Server};
use std::collections::HashMap;

pub const NEEDS_ADMIN: &str = "Changing this needs an administrator";

/// Stands for a stored secret in answers to ordinary users; sent back it means "keep it".
pub const MARKER: &str = "set";
pub(super) const SECRETS: [&str; 4] = [
    "2fa",
    "bot",
    config::keys::OPTION_PROXY_PASSWORD,
    // May carry a password in itself.
    config::keys::OPTION_PROXY_URL,
];
/// Options that do not weaken the PC.
pub const HARMLESS: [&str; 3] = ["image-quality", "codec-preference", "audio-input"];
/// Selects the policy group, so an ordinary user must never choose it.
const INSTALL_UUID: &str = "tether-install-uuid";
/// Published by the policy (`security.user-settings`).
pub const USER_SETTINGS: &str = "tether-user-settings";

pub fn user_may_change() -> bool {
    config::BUILTIN_SETTINGS
        .read()
        .unwrap()
        .get(USER_SETTINGS)
        .is_some_and(|v| v == "Y")
}

/// The answer to a message an ordinary user may not send; `None` lets it pass. Everything that is
/// not named here is refused, also what a later core version adds.
pub(super) fn refusal(data: &Data, may_change: bool) -> Option<Data> {
    let allowed = match data {
        Data::OnlineStatus(_)
        | Data::MouseMoveTime(_)
        | Data::NatType(_)
        | Data::SyncWinCpuUsage(None)
        | Data::ControlledSessionCount(_)
        | Data::PortForwardSessionCount(None)
        | Data::ControlPermissionsRemoteModify(_)
        | Data::FileTransferEnabledState(_)
        | Data::CheckHwcodec
        | Data::HwCodecConfig(None)
        | Data::TestRendezvousServer
        | Data::Options(_)
        | Data::Socks(None)
        | Data::SocksWs(None) => true,
        Data::Config((name, None)) => matches!(
            name.as_str(),
            "id" | "temporary-password"
                | "permanent-password-set"
                | "permanent-password-is-preset"
                | "salt"
                | "rendezvous_server"
                | "rendezvous_servers"
                | "fingerprint"
                | "hide_cm"
                | "voice-call-input"
        ),
        Data::Config((name, Some(_))) => match name.as_str() {
            "temporary-password" | "voice-call-input" => true,
            "permanent-password" => may_change,
            _ => false,
        },
        _ => false,
    };
    if allowed {
        return None;
    }
    Some(match data {
        Data::Config((name, None)) => Data::Config((name.clone(), None)),
        Data::Config((name, Some(_))) if name == "permanent-password" => {
            let why = if Config::is_disable_change_permanent_password() {
                PASSWORD_LOCKED
            } else {
                PASSWORD_ADMIN
            };
            Data::Config((name.clone(), Some(why.to_owned())))
        }
        Data::ConfirmedKey(_) => Data::ConfirmedKey(None),
        _ => Data::SecurityConfigError(NEEDS_ADMIN.to_owned()),
    })
}

/// The name of the message without its content.
pub(super) fn kind(data: &Data) -> String {
    let mut name = format!("{data:?}");
    let end = name
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(name.len());
    name.truncate(end);
    name
}

/// The host's options after a change request, and whether a part of the request was refused.
pub(super) fn merge_options(
    current: &HashMap<String, String>,
    mut incoming: HashMap<String, String>,
    privileged: bool,
    may_change: bool,
) -> (HashMap<String, String>, bool) {
    for key in SECRETS {
        if incoming.get(key).is_some_and(|v| v == MARKER) {
            keep(current, &mut incoming, key);
        }
    }
    // The host's own record of a display change: never sent to a window, so never missing by its wish.
    for key in IPC_PRESERVED_KEYS {
        keep(current, &mut incoming, key);
    }
    if privileged {
        return (incoming, false);
    }
    keep(current, &mut incoming, INSTALL_UUID);
    if may_change {
        return (incoming, false);
    }
    let mut merged = current.clone();
    for key in HARMLESS {
        keep(&incoming, &mut merged, key);
    }
    let refused = merged != incoming;
    (merged, refused)
}

fn keep(from: &HashMap<String, String>, to: &mut HashMap<String, String>, key: &str) {
    match from.get(key) {
        Some(value) => to.insert(key.to_owned(), value.clone()),
        None => to.remove(key),
    };
}

pub(super) fn redact_options(options: &mut HashMap<String, String>) {
    for key in SECRETS {
        if let Some(value) = options.get_mut(key).filter(|v| !v.is_empty()) {
            *value = MARKER.to_owned();
        }
    }
}

pub(super) fn redact_socks(socks: Option<Socks5Server>) -> Option<Socks5Server> {
    socks.map(|s| Socks5Server {
        proxy: match (s.proxy.split_once("://"), s.proxy.rsplit_once('@')) {
            (Some((scheme, _)), Some((_, host))) => format!("{scheme}://{host}"),
            (None, Some((_, host))) => host.to_owned(),
            _ => s.proxy,
        },
        password: String::new(),
        ..s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn read(name: &str) -> Data {
        Data::Config((name.to_owned(), None))
    }

    fn write(name: &str) -> Data {
        Data::Config((name.to_owned(), Some("x".to_owned())))
    }

    #[test]
    fn an_ordinary_user_reads_status_but_no_secret() {
        for data in [
            Data::OnlineStatus(None),
            Data::NatType(None),
            Data::Options(None),
            Data::Socks(None),
            Data::SocksWs(None),
            Data::HwCodecConfig(None),
            read("id"),
            read("temporary-password"),
            read("salt"),
            read("fingerprint"),
            write("temporary-password"),
            write("voice-call-input"),
        ] {
            assert!(refusal(&data, false).is_none(), "{}", kind(&data));
        }
        for name in [
            "permanent-password-storage-and-salt",
            "unlock-pin",
            "added-later",
        ] {
            // Also with the switch on: it opens changes, not secrets.
            for may_change in [false, true] {
                assert!(matches!(
                    refusal(&read(name), may_change),
                    Some(Data::Config((n, None))) if n == name
                ));
                assert!(matches!(
                    refusal(&write(name), may_change),
                    Some(Data::SecurityConfigError(_))
                ));
            }
        }
        assert!(matches!(
            refusal(&Data::ConfirmedKey(None), true),
            Some(Data::ConfirmedKey(None))
        ));
        for data in [
            Data::SyncConfig(None),
            Data::Socks(Some(Default::default())),
            Data::HwCodecConfig(Some(String::new())),
            Data::InstallOption(Some(Default::default())),
            Data::WaylandScreencastRestoreToken(Default::default()),
            Data::SystemInfo(None),
            Data::Deployed,
            Data::Close,
            write("id"),
            write("salt"),
        ] {
            assert!(
                matches!(refusal(&data, true), Some(Data::SecurityConfigError(e)) if e == NEEDS_ADMIN),
                "{}",
                kind(&data)
            );
        }
    }

    #[test]
    fn the_password_needs_an_administrator_or_the_switch() {
        assert!(matches!(
            refusal(&write("permanent-password"), false),
            Some(Data::Config((_, Some(why)))) if why == PASSWORD_ADMIN
        ));
        assert!(refusal(&write("permanent-password"), true).is_none());
    }

    #[test]
    fn the_log_names_no_value() {
        assert_eq!(kind(&write("permanent-password")), "Config");
        assert_eq!(kind(&Data::Close), "Close");
    }

    #[test]
    fn protected_options_keep_the_hosts_value() {
        let host = map(&[("2fa", "secret"), ("approve-mode", "click"), ("audio-input", "a")]);
        let ask = |incoming| merge_options(&host, incoming, false, false);
        let shown = map(&[("2fa", MARKER), ("approve-mode", "click"), ("audio-input", "a")]);

        assert_eq!(ask(shown.clone()), (host.clone(), false));

        let mut harmless = shown.clone();
        harmless.insert("audio-input".into(), "b".into());
        harmless.insert("image-quality".into(), "best".into());
        let (merged, refused) = ask(harmless.clone());
        assert!(!refused);
        assert_eq!(merged["audio-input"], "b");
        assert_eq!(merged["image-quality"], "best");
        assert_eq!(merged["2fa"], "secret");

        // Changed, removed and added, together with a harmless change that still counts.
        for (key, value) in [
            ("approve-mode", Some("password")),
            ("approve-mode", None),
            ("custom-rendezvous-server", Some("other")),
            ("privacy-mode-impl-key", Some("other")),
            ("2fa", None),
        ] {
            let mut bad = harmless.clone();
            match value {
                Some(v) => bad.insert(key.into(), v.into()),
                None => bad.remove(key),
            };
            assert_eq!(ask(bad), (merged.clone(), true), "{key}");
        }
    }

    #[test]
    fn administrators_and_the_switch_change_everything_but_the_group() {
        let host = map(&[("2fa", "secret"), ("tether-install-uuid", "host")]);
        let wish = map(&[("tether-install-uuid", "mine"), ("approve-mode", "click")]);
        assert_eq!(
            merge_options(&host, wish.clone(), true, false),
            (wish.clone(), false)
        );
        assert_eq!(
            merge_options(&host, wish.clone(), false, true),
            (
                map(&[("tether-install-uuid", "host"), ("approve-mode", "click")]),
                false
            )
        );
        // Older windows send their own ID with every change: no error for that alone.
        for current in [host, map(&[("2fa", "secret")])] {
            let mut own = current.clone();
            own.insert("tether-install-uuid".into(), "mine".into());
            assert_eq!(
                merge_options(&current, own, false, false),
                (current, false)
            );
        }
    }

    #[test]
    fn the_hosts_display_record_is_no_change_by_the_user() {
        let host = map(&[("reg_recovery", "record"), ("audio-input", "a")]);
        // The answer to a window leaves it out (`remove_preserved_keys`).
        for shown in [map(&[("audio-input", "a")]), map(&[("audio-input", "a"), ("reg_recovery", "x")])] {
            for (privileged, may_change) in [(false, false), (false, true), (true, false)] {
                assert_eq!(
                    merge_options(&host, shown.clone(), privileged, may_change),
                    (host.clone(), false)
                );
            }
        }
    }

    #[test]
    fn answers_hide_the_secrets() {
        let mut options = map(&[
            ("2fa", "secret"),
            ("bot", ""),
            ("proxy-password", "secret"),
            ("proxy-url", "http://u:secret@p"),
            ("lang", "de"),
        ]);
        redact_options(&mut options);
        assert_eq!(
            options,
            map(&[
                ("2fa", MARKER),
                ("bot", ""),
                ("proxy-password", MARKER),
                ("proxy-url", MARKER),
                ("lang", "de")
            ])
        );
        let socks = redact_socks(Some(Socks5Server {
            proxy: "http://u:secret@p:1".into(),
            username: "u".into(),
            password: "secret".into(),
        }));
        assert!(socks.is_some_and(|s| s.proxy == "http://p:1" && s.password.is_empty()));
    }
}
