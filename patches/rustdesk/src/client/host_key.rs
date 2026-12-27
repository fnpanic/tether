//! Tether: the viewer remembers the first key that answers under an ID (`PeerConfig::host_key`), before a login:
//! whoever answers falsely could take the password and then never let one succeed.
//! When another key answers under the same ID, it stops before the password or anything else is sent.
//! The new key gets in only with the first line of the fingerprint that the computer itself shows.

use super::*;
use crate::ui_session_interface::{InvokeUiSession, Session};

/// The window says it in its own language (lang.ts, `core.key.unreadable`).
pub const UNREADABLE: &str = "Tether could not read the key it knows of this computer, and stopped. Another program may be using that file.";

/// Hex digits in the first of the four lines in which the apps show a fingerprint: 64 bits.
const LINE: usize = 16;

/// `pk`: the key that answered. True, and said in the window: this ID is known with another one, or nobody can say.
pub fn changed<T: InvokeUiSession>(session: &Session<T>, pk: Option<&[u8]>) -> bool {
    let key = crate::common::pk_to_fingerprint(pk.unwrap_or_default().to_vec()).replace(' ', "");
    let lc = session.get_lch();
    let id = {
        let mut lc = lc.write().unwrap();
        lc.host_key = key.clone();
        lc.id.clone()
    };
    match PeerConfig::known_host_key(&id, &key) {
        Ok(known) if known == key => return false,
        Ok(known) => {
            log::warn!("The key of {id} has changed: known {known}, now {key}. Stopped before the login");
            session.tether_key_changed();
        }
        Err(e) => {
            log::error!("The known key of {id} cannot be read: {e}. Stopped before the login");
            session.msgbox("error", "Connection Error", UNREADABLE, "");
        }
    }
    true
}

impl LoginConfigHandler {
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
            if name == "msgbox" || name == crate::ui::KEY_CHANGED {
                SHOWN.lock().unwrap().push((session.to_owned(), serde_json::json!([name, payload])));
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

        // The first key that answers is stored, before a login; nothing else is known without one.
        assert!(!changed(&s, None));
        assert_eq!(stored(), "");
        assert!(!changed(&s, Some(&old)));
        assert_eq!(stored(), "1a".repeat(32));
        // No login followed, or one that names no system: the list of computers leaves it out and keeps the key.
        for _ in 0..2 {
            assert!(PeerConfig::peers(Some(vec![id.clone()])).is_empty());
            assert_eq!(stored(), "1a".repeat(32));
            login(&s);
        }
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
        // Not a message box: the other computer can send any of those.
        assert_eq!(shown(id), vec![serde_json::json!([crate::ui::KEY_CHANGED, null]); 3]);
        // `id@public` reaches the same computer, so it is the same one.
        let alias = window(&format!("{id}@public"));
        assert_eq!((&alias.get_id(), alias.lc.read().unwrap().other_server.is_none()), (id, true));
        assert!(changed(&alias, Some(&new)) && !changed(&alias, Some(&old)));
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
        // A window opened before does not bring the old one back.
        assert!(changed(&window(id), Some(&old)));
        assert_eq!(stored(), "2b".repeat(32));

        // Removed from the list: an unknown computer again.
        PeerConfig::remove(id);
        assert!(!changed(&s, Some(&new)));
        PeerConfig::remove(id);
    }

    /// The file is there and cannot be read (here a folder): that is no unknown computer.
    #[test]
    fn a_computer_whose_file_cannot_be_read_is_not_taken_for_an_unknown_one() {
        crate::ui::set_sink(Arc::new(Shown));
        crate::trusted_devices::tests::initialize_config();
        let id = &format!("host-key-{}", uuid::Uuid::new_v4());
        let path = Config::path(format!("peers/{id}.toml"));
        std::fs::create_dir_all(&path).unwrap();
        assert!(changed(&window(id), Some(&[0x1a; 32])));
        std::fs::remove_dir(&path).unwrap();
        let said = shown(id);
        assert_eq!((said.len(), &said[0][1]["text"], &said[0][1]["retry"]), (1, &UNREADABLE.into(), &true.into()));

        // Nor does the list of computers delete a file it cannot read.
        std::fs::write(&path, "host_key = '1a").unwrap();
        assert!(PeerConfig::peers(Some(vec![id.clone()])).is_empty());
        assert!(path.exists());
        // One without a key and a login, such as a mistyped ID that nobody answered to, goes as before.
        std::fs::write(&path, "view_style = 'original'\n").unwrap();
        assert!(PeerConfig::peers(Some(vec![id.clone()])).is_empty());
        assert!(!path.exists());
    }

    /// The file as 0.8.0 wrote it: known without a key, stored by the next connection.
    #[test]
    fn a_computer_known_to_an_older_version_is_not_stopped() {
        crate::trusted_devices::tests::initialize_config();
        let id = &format!("host-key-{}", uuid::Uuid::new_v4());
        let path = Config::path(format!("peers/{id}.toml"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "password = []\ntrusted_device_v2 = 'token'\nview_style = 'original'\n[info]\nhostname = 'PC-7'\n").unwrap();
        let s = window(id);
        assert!(!changed(&s, Some(&[0x1a; 32])));
        let (now, token) = (PeerConfig::load(id), PeerConfig::get_trusted_device_v2(id).unwrap());
        PeerConfig::remove(id);
        assert_eq!((now.host_key, now.view_style.as_str(), token.as_str()), ("1a".repeat(32), "original", "token"));
    }
}
