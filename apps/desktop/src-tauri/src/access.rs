//! Who may connect to this computer: the organisation's signed access list (`access.json`, format
//! and rules in crates/tether-trust/src/access.rs) as the core asks for it (`ui::access`).
//! Shared: TetherQS includes this file with `#[path]`.

use std::{path::PathBuf, sync::RwLock};

use hbb_common::log;
use librustdesk::ui::access::{changed, Decision, Mode, Proof, Verdict};
use tether_trust::{
    access::{self, Access},
    VerifyingKey,
};

struct Held {
    access: Access,
    /// `access.json` holds that list; else it is only in memory, and a relay's is stored again.
    stored: bool,
    path: PathBuf,
    keys: Vec<VerifyingKey>,
    profile: &'static str,
    group: Option<String>,
}

impl Held {
    /// `old`: what this process held until now.
    fn load(old: Option<Self>, path: PathBuf, keys: Vec<VerifyingKey>, profile: &'static str, group: Option<String>) -> Self {
        let old = old.filter(|h| h.keys == keys).map(|h| h.access).unwrap_or_default();
        let (access, stored) = old.reload(&path, &keys, profile, group.as_deref());
        Held { access, stored, path, keys, profile, group }
    }

    /// A list somebody offers: used, and stored if possible, when it is valid and newer. Whether it changed anything.
    fn offer(&mut self, raw: &[u8]) -> bool {
        let (new, stored) = match access::accept(&self.path, raw, &self.keys, self.profile, self.group.as_deref()) {
            // With both files unreadable `accept` knows no lowest serial; what is held here does.
            Ok(Some((a, stored))) if a.list.as_ref().map(|l| l.serial) >= self.access.list.as_ref().map(|l| l.serial) => {
                if let Err(e) = &stored {
                    log::warn!("access list used, but only until this process ends: {e}");
                }
                (a, stored.is_ok())
            }
            other => {
                if let Err(e) = other {
                    log::info!("access list not taken: {e}");
                }
                // Another process of this app may have stored it.
                self.access.reload(&self.path, &self.keys, self.profile, self.group.as_deref())
            }
        };
        let differs = new != self.access;
        (self.access, self.stored) = (new, stored);
        differs
    }

    fn applied(&self) -> Option<(u64, &'static str)> {
        let a = &self.access;
        let had = a.list.is_some() || a.mode != access::Mode::Off || self.path.exists();
        had.then(|| (a.list.as_ref().map_or(0, |l| l.serial), a.mode.as_str()))
    }

    fn serial(&self) -> Option<u64> {
        self.access.list.as_ref().filter(|_| self.stored).map(|l| l.serial)
    }

    fn judge(&self, proof: Option<&Proof>) -> Decision {
        let key = proof.and_then(|p| access::verify_proof(&p.key, &p.sig, &p.binding));
        Decision {
            mode: match self.access.mode {
                access::Mode::Off => Mode::Off,
                access::Mode::Accept => Mode::Accept,
                access::Mode::Required => Mode::Required,
            },
            verdict: match key.as_ref().map(|k| self.access.verdict(k)) {
                Some(access::Verdict::Valid { name, org }) => Verdict::Valid { name, org },
                Some(access::Verdict::OutOfArea { name, org }) => Verdict::OutOfArea { name, org },
                Some(access::Verdict::None) | None => Verdict::None,
            },
            proved: key.is_some(),
            terminal: key.is_some_and(|k| self.access.terminal(&k)),
        }
    }
}

/// None until the first policy was applied: nobody is let in.
static HELD: RwLock<Option<Held>> = RwLock::new(None);

/// After every applied policy, also the cached one at the start: the group decides which rule of
/// the list counts here. Picks up what another process of this app stored, too.
pub fn load(path: PathBuf, keys: Vec<VerifyingKey>, profile: &'static str, group: Option<String>) {
    let mut held = HELD.write().unwrap();
    let was = held.as_ref().map(|h| h.access.clone());
    let new = Held::load(held.take(), path, keys, profile, group);
    let differs = was.as_ref() != Some(&new.access);
    *held = Some(new);
    drop(held);
    if differs {
        changed();
    }
}

/// A signed list of a relay or a caller (`from`).
pub fn offer(from: &str, raw: &[u8]) {
    let mut held = HELD.write().unwrap();
    if held.as_mut().is_some_and(|h| h.offer(raw)) {
        drop(held);
        log::info!("access list of {from} taken");
        changed();
    }
}

/// What this computer applies: the list's serial (0: none it can use) and how strict it is.
/// `None` as long as it never had a list.
pub fn applied() -> Option<(u64, &'static str)> {
    HELD.read().unwrap().as_ref()?.applied()
}

/// The serial of the stored list; `None`: a relay's current one is wanted, whatever its serial.
pub fn serial() -> Option<u64> {
    HELD.read().unwrap().as_ref()?.serial()
}

/// Where this app's own key may connect to, for its user: `{org, scope, terminal}` with group
/// patterns, `scope` null when the key is not listed. `None` without a list.
#[allow(dead_code)] // TetherQS connects to nothing.
pub fn area(key: &VerifyingKey) -> Option<serde_json::Value> {
    let held = HELD.read().unwrap();
    let list = held.as_ref()?.access.list.as_ref()?;
    Some(serde_json::json!({ "org": list.org, "scope": list.scope_of(key), "terminal": list.terminal_of(key) }))
}

/// The core's question about a caller (`librustdesk::ui::access::Check`).
pub fn check(proof: Option<&Proof>, attached: &[u8]) -> Decision {
    if !attached.is_empty() {
        offer("a caller", attached);
    }
    HELD.read().unwrap().as_ref().map_or(Decision::REFUSE, |h| h.judge(proof))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_trust::{
        access::{prove, Draft, DraftStaff, Rule},
        generate_key, key_to_b64, SigningKey,
    };

    fn list(serial: u64, admin: &SigningKey, staff: &[(&SigningKey, &str)], mode: access::Mode) -> Vec<u8> {
        let person = |(k, scope): &(&SigningKey, &str)| DraftStaff { key: key_to_b64(&k.verifying_key()), name: "Anna Berg".into(), scope: vec![scope.to_string()], terminal: false };
        let rules = vec![Rule { profile: "technician".into(), groups: vec!["*".into()], mode }];
        Draft { serial, issued_at: 1, org: "Example IT".into(), staff: staff.iter().map(person).collect(), rules }.sign(admin).unwrap()
    }

    #[test]
    fn a_terminal_needs_the_right_in_the_area() {
        let dir = std::env::temp_dir().join(format!("tether-app-access-term-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (admin, stranger) = (generate_key(), generate_key());
        let keys: Vec<_> = (0..4).map(|_| generate_key()).collect();
        let staff = [("acme", true), ("acme", false), ("beta", true), ("beta", false)];
        for (i, mode) in [access::Mode::Off, access::Mode::Accept, access::Mode::Required].into_iter().enumerate() {
            let staff = keys.iter().zip(staff).map(|(k, (scope, terminal))| DraftStaff { key: key_to_b64(&k.verifying_key()), name: "Anna Berg".into(), scope: vec![scope.into()], terminal }).collect();
            let rules = vec![Rule { profile: "technician".into(), groups: vec!["*".into()], mode }];
            let list = Draft { serial: i as u64 + 1, issued_at: 1, org: "Example IT".into(), staff, rules }.sign(&admin).unwrap();
            let mut h = Held::load(None, dir.join("access.json"), vec![admin.verifying_key()], "technician", Some("acme".into()));
            assert!(!h.judge(Some(&proof(&stranger, [1; 32], [1; 32]))).terminal);
            assert!(h.offer(&list));
            let right = |k: &SigningKey| h.judge(Some(&proof(k, [1; 32], [1; 32]))).terminal;
            assert_eq!(keys.iter().map(right).collect::<Vec<_>>(), [true, false, false, false], "{mode:?}");
            assert!(!right(&stranger) && !h.judge(None).terminal);
            assert!(!h.judge(Some(&proof(&keys[0], [2; 32], [1; 32]))).terminal, "signed for another connection");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn proof(k: &SigningKey, signed: [u8; 32], binding: [u8; 32]) -> Proof {
        Proof { key: k.verifying_key().to_bytes().to_vec(), sig: prove(k, &signed).to_vec(), binding }
    }

    #[test]
    fn the_viewers_window_knows_the_cores_words() {
        let texts = include_str!("../../src/lib/lang.ts");
        use librustdesk::ui::access::{ENDED, KEYBOARD_OFF, KEYBOARD_OFF_ASKS, NOBODY_ON_MAC, NOBODY_SIGNED_IN, NO_TERMINAL_HERE, NO_TERMINAL_RIGHT, REFUSED};
        let terminal = [NO_TERMINAL_RIGHT, NO_TERMINAL_HERE, KEYBOARD_OFF, KEYBOARD_OFF_ASKS, NOBODY_ON_MAC, NOBODY_SIGNED_IN, #[cfg(windows)] librustdesk::TERMINAL_OS_LOGIN_FAILED_MSG, librustdesk::terminal_service::INPUT_REFUSED];
        for s in [REFUSED, ENDED, librustdesk::ui::KEY_UNREADABLE].into_iter().chain(terminal) {
            assert!(texts.contains(&format!("en: \"{s}\"")), "{s}");
        }
        for page in [include_str!("../../src/pages/Session.tsx"), include_str!("../../src/pages/FileTransfer.tsx"), include_str!("../../src/pages/Terminal.tsx")] {
            assert!(page.contains(&format!("case \"{}\":", librustdesk::ui::KEY_CHANGED)));
        }
    }

    /// The disk is full, or another program holds the file.
    #[test]
    fn a_newer_list_counts_although_it_cannot_be_stored() {
        let dir = std::env::temp_dir().join(format!("tether-app-access-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("access.json");
        let (admin, anna, ben) = (generate_key(), generate_key(), generate_key());
        let load = |old| Held::load(old, path.clone(), vec![admin.verifying_key()], "technician", None);
        let lets_in = |h: &Held, k: &SigningKey| h.judge(Some(&proof(k, [1; 32], [1; 32]))).lets_in(false);
        let mut h = load(None);
        assert!(h.offer(&list(4, &admin, &[(&anna, "*"), (&ben, "*")], access::Mode::Required)));

        // A folder where the new file is written first.
        let blocked = dir.join(format!("access.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&blocked).unwrap();
        let newer = list(5, &admin, &[(&ben, "*")], access::Mode::Required);
        assert!(h.offer(&newer), "open sessions are judged again");
        assert!(!lets_in(&h, &anna) && lets_in(&h, &ben));
        assert_eq!((h.applied(), h.serial()), (Some((5, "required")), None), "a relay's is wanted, to store it");
        assert!(!h.offer(&newer));
        assert!(!h.offer(&list(4, &admin, &[(&anna, "*")], access::Mode::Off)));
        h = load(Some(h));
        assert!(!lets_in(&h, &anna) && lets_in(&h, &ben), "the old file does not come back with a policy");

        std::fs::remove_dir(&blocked).unwrap();
        assert!(!h.offer(&newer), "nothing new, but stored now");
        assert_eq!((h.serial(), load(None).applied()), (Some(5), Some((5, "required"))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_callers_list_is_taken_and_judges_them() {
        let dir = std::env::temp_dir().join(format!("tether-app-access-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("access.json");
        let (admin, anna, ben, stranger) = (generate_key(), generate_key(), generate_key(), generate_key());
        let load = || Held::load(None, path.clone(), vec![admin.verifying_key()], "technician", Some("acme".into()));
        let who = |k: &SigningKey| Some(proof(k, [1; 32], [1; 32]));

        let mut h = load();
        let d = h.judge(None);
        assert_eq!((d.mode, &d.verdict, d.proved), (Mode::Off, &Verdict::None, false));
        assert!(d.lets_in(false), "without a list nothing changes");
        assert_eq!(h.applied(), None, "and nothing is reported");
        assert!(h.judge(who(&anna).as_ref()).proved, "a key that is not listed is still the same caller");

        assert!(!h.offer(b"garbage"));
        assert!(!h.offer(&list(1, &stranger, &[(&stranger, "*")], access::Mode::Off)), "not our administrator's");
        assert!(h.offer(&list(2, &admin, &[(&anna, "ac*"), (&ben, "beta")], access::Mode::Required)));
        assert_eq!(h.applied(), Some((2, "required")));
        let (name, org) = ("Anna Berg".to_owned(), "Example IT".to_owned());
        assert_eq!(h.judge(who(&anna).as_ref()).verdict, Verdict::Valid { name: name.clone(), org: org.clone() });
        assert_eq!(h.judge(who(&ben).as_ref()).verdict, Verdict::OutOfArea { name, org });
        assert!(!h.judge(who(&stranger).as_ref()).lets_in(true));
        let stolen = h.judge(Some(&proof(&anna, [2; 32], [1; 32])));
        assert!(!stolen.proved && !stolen.lets_in(true), "signed for another connection");

        // The other process of this app stores a newer one; a caller then offers the same.
        let newer = list(3, &admin, &[(&ben, "*")], access::Mode::Required);
        assert!(load().offer(&newer));
        assert!(h.offer(&newer));
        assert!(!h.judge(who(&anna).as_ref()).lets_in(true), "removed");
        assert!(!h.offer(&list(2, &admin, &[(&anna, "*")], access::Mode::Off)), "an older one does not come back");
        assert!(h.judge(who(&ben).as_ref()).lets_in(false));
        std::fs::write(&path, b"damaged").unwrap();
        assert!(!h.offer(b"garbage"), "a stranger's list does not make this process forget its own");
        assert!(h.judge(who(&ben).as_ref()).lets_in(false));
        assert_eq!((h.applied(), h.serial()), (Some((3, "required")), None), "and any relay's list is stored again");
        h = Held::load(Some(h), path.clone(), vec![admin.verifying_key()], "technician", Some("acme".into()));
        assert!(h.judge(who(&ben).as_ref()).lets_in(false), "nor does a policy");
        let floor = std::fs::read(path.with_extension("floor")).unwrap();
        std::fs::remove_file(path.with_extension("floor")).unwrap();
        assert!(!h.offer(&list(2, &admin, &[(&anna, "*")], access::Mode::Off)), "an older one does not use the gap");
        std::fs::write(path.with_extension("floor"), floor).unwrap();
        std::fs::write(&path, b"damaged").unwrap();
        assert_eq!(load().applied(), Some((0, "required")), "the last mode stays, and any relay's list is wanted");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
