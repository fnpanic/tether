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
    path: PathBuf,
    keys: Vec<VerifyingKey>,
    profile: &'static str,
    group: Option<String>,
}

impl Held {
    fn load(path: PathBuf, keys: Vec<VerifyingKey>, profile: &'static str, group: Option<String>) -> Self {
        Held { access: access::load(&path, &keys, profile, group.as_deref()), path, keys, profile, group }
    }

    /// A list somebody offers: stored and used when it is valid and newer. Whether it changed anything.
    fn offer(&mut self, raw: &[u8]) -> bool {
        let new = match access::accept(&self.path, raw, &self.keys, self.profile, self.group.as_deref()) {
            Ok(Some(a)) => a,
            other => {
                if let Err(e) = other {
                    log::info!("access list not taken: {e}");
                }
                // Another process of this app may have stored it, or only the floor could not be written.
                access::load(&self.path, &self.keys, self.profile, self.group.as_deref())
            }
        };
        let differs = new != self.access;
        self.access = new;
        differs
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
        }
    }
}

/// None until the first policy was applied: nobody is let in.
static HELD: RwLock<Option<Held>> = RwLock::new(None);

/// After every applied policy, also the cached one at the start: the group decides which rule of
/// the list counts here. Picks up what another process of this app stored, too.
pub fn load(path: PathBuf, keys: Vec<VerifyingKey>, profile: &'static str, group: Option<String>) {
    let mut held = HELD.write().unwrap();
    let new = Held::load(path, keys, profile, group);
    let differs = held.as_ref().is_none_or(|h| h.access != new.access);
    *held = Some(new);
    drop(held);
    if differs {
        changed();
    }
}

/// The core's question about a caller (`librustdesk::ui::access::Check`).
pub fn check(proof: Option<&Proof>, attached: &[u8]) -> Decision {
    if !attached.is_empty() {
        let mut held = HELD.write().unwrap();
        if held.as_mut().is_some_and(|h| h.offer(attached)) {
            log::info!("access list of a caller taken");
            changed();
        }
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
        let person = |(k, scope): &(&SigningKey, &str)| DraftStaff { key: key_to_b64(&k.verifying_key()), name: "Anna Berg".into(), scope: vec![scope.to_string()] };
        let rules = vec![Rule { profile: "technician".into(), groups: vec!["*".into()], mode }];
        Draft { serial, issued_at: 1, org: "Example IT".into(), staff: staff.iter().map(person).collect(), rules }.sign(admin).unwrap()
    }

    fn proof(k: &SigningKey, signed: [u8; 32], binding: [u8; 32]) -> Proof {
        Proof { key: k.verifying_key().to_bytes().to_vec(), sig: prove(k, &signed).to_vec(), binding }
    }

    #[test]
    fn the_viewers_window_knows_the_cores_words() {
        let texts = include_str!("../../src/lib/lang.ts");
        for s in [librustdesk::ui::access::REFUSED, librustdesk::ui::access::ENDED] {
            assert!(texts.contains(&format!("en: \"{s}\"")), "{s}");
        }
    }

    #[test]
    fn a_callers_list_is_taken_and_judges_them() {
        let dir = std::env::temp_dir().join(format!("tether-app-access-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("access.json");
        let (admin, anna, ben, stranger) = (generate_key(), generate_key(), generate_key(), generate_key());
        let load = || Held::load(path.clone(), vec![admin.verifying_key()], "technician", Some("acme".into()));
        let who = |k: &SigningKey| Some(proof(k, [1; 32], [1; 32]));

        let mut h = load();
        let d = h.judge(None);
        assert_eq!((d.mode, &d.verdict, d.proved), (Mode::Off, &Verdict::None, false));
        assert!(d.lets_in(false), "without a list nothing changes");
        assert!(h.judge(who(&anna).as_ref()).proved, "a key that is not listed is still the same caller");

        assert!(!h.offer(b"garbage"));
        assert!(!h.offer(&list(1, &stranger, &[(&stranger, "*")], access::Mode::Off)), "not our administrator's");
        assert!(h.offer(&list(2, &admin, &[(&anna, "ac*"), (&ben, "beta")], access::Mode::Required)));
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}
