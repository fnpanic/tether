//! Tether: the viewer remembers the key of every computer it logged in to (`PeerConfig::host_key`).
//! When another key answers under the same ID, it stops before the password or anything else is sent.
//! The new key gets in only with the first line of the fingerprint that the computer itself shows.

use super::*;

/// The window shows its own form for exactly these texts (lang.ts, `core.title.key`, `core.key.changed`).
pub const TITLE: &str = "The key of this computer has changed";
pub const CHANGED: &str = "Tether stopped before it sent a password. This happens after Tether or the system was reinstalled there. It also happens when somebody pretends to be this computer.";

/// Hex digits in the first of the four lines in which the apps show a fingerprint: 64 bits.
const LINE: usize = 16;

/// `pk`: the key that answered. True, and said in the window: this ID is known with another one.
pub fn changed(interface: &impl Interface, pk: Option<&[u8]>) -> bool {
    let key = crate::common::pk_to_fingerprint(pk.unwrap_or_default().to_vec()).replace(' ', "");
    let lc = interface.get_lch();
    let id = {
        let mut lc = lc.write().unwrap();
        lc.host_key = key.clone();
        lc.id.clone()
    };
    let known = PeerConfig::load(&id).host_key;
    if known.is_empty() || known == key {
        return false;
    }
    log::warn!("The key of {id} has changed: known {known}, now {key}. Stopped before the login");
    // Not `on_establish_connection_error`: it hides everything while the other computer restarts.
    interface.msgbox("error", TITLE, CHANGED, "");
    true
}

impl LoginConfigHandler {
    /// After a login. Never replaces a key: only `trust_host_key` does.
    pub(super) fn remember_host_key(&self) {
        if !self.host_key.is_empty() && PeerConfig::load(&self.id).host_key.is_empty() {
            allow_err!(PeerConfig::set_host_key(&self.id, &self.host_key));
        }
    }

    /// `typed`: what the computer shows as its fingerprint, at least the first line. If the key of the
    /// last connection begins with it, that key takes the place of the known one.
    pub fn trust_host_key(&self, typed: &str) -> ResultType<bool> {
        let typed = typed.replace(|c: char| c.is_whitespace() || c == '-', "").to_lowercase();
        if typed.len() < LINE || !self.host_key.starts_with(&typed) {
            return Ok(false);
        }
        PeerConfig::set_host_key(&self.id, &self.host_key)?;
        log::info!("The new key of {} was let in by its fingerprint", self.id);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{TauriSession, UiSink};
    use serde_json::Value;

    fn window(id: &str) -> TauriSession {
        crate::ui::remote::new_session(id, id, "", "default", false)
    }

    lazy_static::lazy_static! {
        static ref SHOWN: Mutex<Vec<(String, Value)>> = Default::default();
    }
    struct Shown;
    impl UiSink for Shown {
        fn session_event(&self, session: &str, name: &str, payload: Value) {
            if name == "msgbox" {
                SHOWN.lock().unwrap().push((session.to_owned(), payload));
            }
        }
        fn video(&self, _: &str, _: Vec<u8>) {}
        fn cm_event(&self, _: &str, _: Value) {}
    }
    fn shown(id: &str) -> Vec<Value> {
        let mut all = SHOWN.lock().unwrap();
        let (mine, rest) = std::mem::take(&mut *all).into_iter().partition(|m| m.0 == id);
        *all = rest;
        mine.into_iter().map(|m| m.1).collect()
    }

    fn login(s: &TauriSession) {
        s.lc.write().unwrap().handle_peer_info(&PeerInfo::default());
    }

    #[test]
    fn a_known_computer_with_another_key_is_stopped_until_its_line_is_typed() {
        crate::ui::set_sink(Arc::new(Shown));
        crate::trusted_devices::tests::initialize_config(); // other tests change the configuration folder, once
        let id = &format!("host-key-{}", uuid::Uuid::new_v4());
        let stored = || PeerConfig::load(id).host_key;
        let (old, new) = ([0x1a; 32], [0x2b; 32]);
        let s = window(id);

        // A login stores the key; a connection alone does not.
        assert!(!changed(&s, Some(&new)));
        assert!(!changed(&s, Some(&old)));
        assert_eq!(stored(), "");
        login(&s);
        assert_eq!(stored(), "1a".repeat(32));
        assert!(!changed(&s, Some(&old)));
        assert!(shown(id).is_empty());

        // Settings saved from an older copy, also one without a key, keep it.
        let mut before = PeerConfig::load(id);
        before.host_key.clear();
        before.view_style = "original".into();
        before.store(id);
        assert_eq!((stored(), PeerConfig::load(id).view_style.as_str()), ("1a".repeat(32), "original"));

        // Another key, or none: stopped, also while the computer restarts.
        s.lc.write().unwrap().mark_restarting_remote_device();
        assert!(s.is_restarting_remote_device());
        for key in [None, Some(&new[..])] {
            assert!(changed(&window(id), key));
        }
        assert!(changed(&s, Some(&new)));
        let said = shown(id);
        assert_eq!(said.len(), 3);
        for m in said {
            assert_eq!((&m["type"], &m["title"], &m["text"], &m["retry"]), (&"error".into(), &TITLE.into(), &CHANGED.into(), &false.into()));
        }
        assert_eq!(stored(), "1a".repeat(32));

        let trust = |typed: &str| s.lc.read().unwrap().trust_host_key(typed).unwrap();
        let line = "2b2b 2b2b 2b2b 2b2b";
        for wrong in ["", "2b2b 2b2b 2b2b 2b2", "1a1a 1a1a 1a1a 1a1a", "2b2b 2b2b 2b2b 2b2c", &format!("{line} 2b2c"), &format!("{}2b", "2b".repeat(32))] {
            assert!(!trust(wrong), "{wrong}");
        }
        assert_eq!(stored(), "1a".repeat(32));
        for right in [line, "2B2B-2B2B-2B2B-2B2B", " 2b2b2b2b2b2b2b2b\n", &crate::common::pk_to_fingerprint(new.to_vec())] {
            PeerConfig::set_host_key(id, &"1a".repeat(32)).unwrap();
            assert!(trust(right), "{right}");
            assert_eq!(stored(), "2b".repeat(32));
        }
        assert!(!changed(&s, Some(&new)));
        // A window that logs in late with the key from before does not bring it back.
        let late = window(id);
        late.lc.write().unwrap().host_key = "1a".repeat(32);
        login(&late);
        assert_eq!(stored(), "2b".repeat(32));

        // Removed from the list: an unknown computer again.
        PeerConfig::remove(id);
        assert!(!changed(&s, Some(&old)));
        assert!(!Config::path(format!("peers/{id}.toml")).exists());
    }

    /// The file as 0.8.0 wrote it: known without a key, stored by the next login.
    #[test]
    fn a_computer_known_to_an_older_version_is_not_stopped() {
        crate::trusted_devices::tests::initialize_config();
        let id = &format!("host-key-{}", uuid::Uuid::new_v4());
        let path = Config::path(format!("peers/{id}.toml"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "password = []\ntrusted_device_v2 = 'token'\nview_style = 'original'\n[info]\nhostname = 'PC-7'\n").unwrap();
        let s = window(id);
        assert!(!changed(&s, Some(&[0x1a; 32])));
        login(&s);
        let (now, token) = (PeerConfig::load(id), PeerConfig::get_trusted_device_v2(id).unwrap());
        PeerConfig::remove(id);
        assert_eq!((now.host_key, now.view_style.as_str(), token.as_str()), ("1a".repeat(32), "original", "token"));
    }
}
