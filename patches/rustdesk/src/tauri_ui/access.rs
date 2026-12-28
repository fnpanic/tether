//! Tether: who may connect to this computer (the organisation's signed access list).
//!
//! The core knows neither the list nor its format: the app hosting a session sets [`Check`]
//! (without one every session is refused), the technician's app sets [`Sign`] (without one no proof
//! is sent). Both are bound to one encrypted connection by [`binding`], so a proof is worth nothing
//! on any other.
//!
//! Host (`server/connection.rs`): the login request is judged before anybody is asked or a password
//! is looked at, again right before the only line that lets a connection in, and once more in every
//! open connection after [`changed`]. The proof never replaces the password or Accept.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    RwLock,
};

use base::message_proto::PublicKey;
pub use base::message_proto::TetherStaff;
use hbb_common::sha2::{Digest, Sha256};
use serde_derive::{Deserialize, Serialize};

/// The answer to a caller who may not connect here, also for old viewers (the viewer's window has it
/// in its own language: lang.ts, `core.access.refused`).
pub const REFUSED: &str = "This computer accepts only listed staff of its organisation. Ask your administrator and give them the fingerprint that Tether shows under Team.";
/// A terminal needs a right of its own in the list, and the policy of the computer (lang.ts,
/// `core.terminal.*`). The viewer's terminal window does not come back by itself.
pub const NO_TERMINAL_RIGHT: &str = "You may not open a terminal on this computer. Ask your administrator.";
pub const NO_TERMINAL_HERE: &str = "No permission of terminal";
pub const KEYBOARD_OFF: &str = "A terminal is not allowed: your keyboard control is switched off for this session on the other computer";
/// The same where somebody can still accept it; the viewer goes on waiting.
pub const KEYBOARD_OFF_ASKS: &str = "The user switched off your keyboard control. They have to accept the terminal.";
/// Without UAC, or as the built-in Administrator, the signed-in user's programs all have full rights.
pub const USER_HAS_FULL_RIGHTS: &str = "Who is signed in there has full administrator rights. For a terminal, sign in with a Windows administrator of that computer.";
/// Windows or the shell itself failed; the host's log says why.
pub const NO_TERMINAL: &str = "The terminal could not be opened on the other computer.";
pub const NOBODY_ON_MAC: &str = "Nobody is signed in on this Mac. A terminal opens only for a signed-in user.";
/// Upstream's words.
pub const NOBODY_SIGNED_IN: &str = "No active console user logged on, please connect and logon first.";
/// Ends an open session. A viewer does not come back by itself after "not allowed" (`check_if_retry`).
pub const ENDED: &str = "The session was ended because your access to this computer is not allowed any more.";

/// How strict this computer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// As without an access list.
    Off,
    /// Listed staff in their area as today; everybody else needs a person's click on Accept.
    Accept,
    /// Only listed staff in their area.
    Required,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Listed, and this computer is in the person's area.
    Valid { name: String, org: String },
    /// Listed for other computers.
    OutOfArea { name: String, org: String },
    /// No proof, a wrong one, or not listed.
    None,
}

/// A listed caller, as the connection window shows them (`ipc::Data::Login`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    pub name: String,
    pub org: String,
    /// This computer is one of those the person may connect to.
    pub in_area: bool,
}

impl Verdict {
    pub(crate) fn verified(&self) -> Option<Verified> {
        let (name, org, in_area) = match self {
            Verdict::Valid { name, org } => (name, org, true),
            Verdict::OutOfArea { name, org } => (name, org, false),
            Verdict::None => return None,
        };
        Some(Verified { name: name.clone(), org: org.clone(), in_area })
    }
}

/// What a caller showed: a key and its signature over "tether-connect-v1\n" and `binding`.
/// Nothing of it is checked yet; `binding` is this computer's own value for the connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    pub key: Vec<u8>,
    pub sig: Vec<u8>,
    pub binding: [u8; 32],
}

/// The app's answer about one caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub mode: Mode,
    pub verdict: Verdict,
    /// The signature fits the key and the connection, whether or not the key is listed.
    pub proved: bool,
    /// The person may open a terminal on this computer: valid, in the area, and with that right.
    pub terminal: bool,
}

impl Decision {
    /// Refuses everybody: also the answer while the app has set no [`Check`].
    pub const REFUSE: Decision = Decision { mode: Mode::Required, verdict: Verdict::None, proved: false, terminal: false };

    /// `clicked`: a person at this computer clicked Accept for this session.
    pub fn lets_in(&self, clicked: bool) -> bool {
        match (self.mode, &self.verdict) {
            (Mode::Off, _) | (_, Verdict::Valid { .. }) => true,
            (Mode::Accept, _) => clicked,
            (Mode::Required, _) => false,
        }
    }
}

/// Host: judges a caller (`None`: it showed no proof) by the list in force now. The bytes are a
/// signed list the caller brought along, empty if none, at most once per connection: to be stored
/// first if it is valid and newer. Called at login, before a session starts and after [`changed`],
/// on the connection's own task: it must not wait for the network.
pub type Check = fn(Option<&Proof>, &[u8]) -> Decision;

/// Viewer: the proof for the connection with this binding, and the signed list in `access` if it is
/// small enough to hand over (96 KiB). `None`: this app holds no list, or has no key.
pub type Sign = fn(&[u8; 32]) -> Option<TetherStaff>;

static CHECK: RwLock<Option<Check>> = RwLock::new(None);
static SIGN: RwLock<Option<Sign>> = RwLock::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Set by the app at the start of every process that may host a session.
pub fn set_check(f: Check) {
    *CHECK.write().unwrap() = Some(f);
}

/// Set by the technician's app.
pub fn set_sign(f: Sign) {
    *SIGN.write().unwrap() = Some(f);
}

/// The app calls it after what [`Check`] answers from has changed (list, mode, group): open
/// connections are judged again within a second.
pub fn changed() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

pub(crate) fn check(proof: Option<&Proof>, attached: &[u8]) -> Decision {
    let f = *CHECK.read().unwrap();
    match f {
        Some(f) => f(proof, attached),
        None => {
            hbb_common::log::error!("access: this process has no check, so every session is refused");
            Decision::REFUSE
        }
    }
}

pub(crate) async fn sign(binding: [u8; 32]) -> Option<TetherStaff> {
    let f = (*SIGN.read().unwrap())?;
    // It reads the key file.
    hbb_common::tokio::task::spawn_blocking(move || f(&binding)).await.ok().flatten()
}

/// Names one encrypted connection, the same on both ends: the host's signed identity (its key for
/// this connection, and the DTLS certificate on WebRTC) and the controller's answer to it.
pub(crate) fn binding(signed_id: &[u8], answer: &PublicKey) -> [u8; 32] {
    // `asymmetric_value` has a fixed length (both sides check it), so the fields cannot run together.
    let answer = Sha256::new()
        .chain_update(&answer.asymmetric_value)
        .chain_update(&answer.symmetric_value)
        .chain_update(answer.kx_version.to_le_bytes())
        .finalize();
    Sha256::new().chain_update(Sha256::digest(signed_id)).chain_update(answer).finalize().into()
}

/// An app for tests: real signatures, a list of keys instead of a signed document. Tests that use
/// it hold `server::SETTINGS_TESTS`.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use hbb_common::sodiumoxide::crypto::sign as ed25519;
    use std::sync::Mutex;

    pub struct State {
        pub mode: Mode,
        pub listed: Vec<([u8; 32], Verdict)>,
        /// What callers brought along.
        pub attached: Vec<Vec<u8>>,
    }
    pub static STATE: Mutex<State> = Mutex::new(State { mode: Mode::Off, listed: Vec::new(), attached: Vec::new() });

    /// The signed list this app would hand over.
    pub const LIST: &[u8] = b"the signed list";
    /// Everybody listed for this computer has the right to a terminal.
    pub static TERMINAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static ME: Mutex<Option<(ed25519::PublicKey, ed25519::SecretKey)>> = Mutex::new(None);

    /// Like an app without a list.
    pub fn reset() {
        set(Mode::Off, Vec::new());
        TERMINAL.store(false, Ordering::SeqCst);
        set_check(check);
        *ME.lock().unwrap() = None;
        set_sign(|binding| ME.lock().unwrap().as_ref().map(|k| TetherStaff { access: LIST.to_vec().into(), ..prove(k, binding) }));
    }

    pub fn sign_as(key: &(ed25519::PublicKey, ed25519::SecretKey)) {
        *ME.lock().unwrap() = Some(key.clone());
    }

    pub fn set(mode: Mode, listed: Vec<([u8; 32], Verdict)>) {
        *STATE.lock().unwrap() = State { mode, listed, attached: Vec::new() };
        changed();
    }

    pub fn unset_check() {
        *CHECK.write().unwrap() = None;
    }

    fn check(proof: Option<&Proof>, attached: &[u8]) -> Decision {
        let mut s = STATE.lock().unwrap();
        if !attached.is_empty() {
            s.attached.push(attached.to_vec());
        }
        let proved = proof.filter(|p| verifies(p));
        let verdict = proved.and_then(|p| s.listed.iter().find(|(k, _)| p.key == k)).map_or(Verdict::None, |(_, v)| v.clone());
        let terminal = matches!(verdict, Verdict::Valid { .. }) && TERMINAL.load(Ordering::SeqCst);
        Decision { mode: s.mode, verdict, proved: proved.is_some(), terminal }
    }

    fn text(binding: &[u8; 32]) -> Vec<u8> {
        [b"tether-connect-v1\n".as_slice(), binding].concat()
    }

    pub fn verifies(p: &Proof) -> bool {
        let (Some(key), Ok(sig)) = (ed25519::PublicKey::from_slice(&p.key), ed25519::Signature::from_bytes(&p.sig)) else { return false };
        ed25519::verify_detached(&sig, &text(&p.binding), &key)
    }

    pub fn prove(key: &(ed25519::PublicKey, ed25519::SecretKey), binding: &[u8; 32]) -> TetherStaff {
        TetherStaff {
            key: key.0 .0.to_vec().into(),
            sig: ed25519::sign_detached(&text(binding), &key.1).to_bytes().to_vec().into(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_is_let_in() {
        let (name, org) = ("Anna Berg".to_owned(), "Example IT".to_owned());
        let valid = Verdict::Valid { name: name.clone(), org: org.clone() };
        let out = Verdict::OutOfArea { name, org };
        for (mode, verdict, clicked, expected) in [
            (Mode::Off, &Verdict::None, false, true),
            (Mode::Off, &out, false, true),
            (Mode::Off, &valid, false, true),
            (Mode::Accept, &Verdict::None, false, false),
            (Mode::Accept, &Verdict::None, true, true),
            (Mode::Accept, &out, false, false),
            (Mode::Accept, &out, true, true),
            (Mode::Accept, &valid, false, true),
            (Mode::Required, &Verdict::None, true, false),
            (Mode::Required, &out, true, false),
            (Mode::Required, &valid, false, true),
        ] {
            let d = Decision { mode, verdict: verdict.clone(), proved: true, terminal: false };
            assert_eq!(d.lets_in(clicked), expected, "{d:?} {clicked}");
        }
        assert!(!Decision::REFUSE.lets_in(true));
    }

    #[test]
    fn the_binding_covers_every_byte_of_the_handshake() {
        let answer = PublicKey { asymmetric_value: vec![1; 32].into(), symmetric_value: vec![2; 48].into(), kx_version: 1, ..Default::default() };
        let b = binding(b"signed", &answer);
        assert_eq!(b, binding(b"signed", &answer));
        assert_ne!(b, binding(b"signeD", &answer));
        for f in [
            (|a: &mut PublicKey| a.asymmetric_value = vec![3; 32].into()) as fn(&mut PublicKey),
            |a| a.symmetric_value = vec![3; 48].into(),
            |a| a.kx_version = 0,
        ] {
            let mut a = answer.clone();
            f(&mut a);
            assert_ne!(b, binding(b"signed", &a));
        }
    }

    #[test]
    fn the_viewer_does_not_come_back_by_itself() {
        assert!(!crate::client::check_if_retry("error", "Connection Error", ENDED, true));
        assert!(!crate::client::check_if_retry("error", "Login Error", REFUSED, true));
    }
}
