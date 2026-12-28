//! Access list: which technician keys may connect to which groups of computers, and how strict
//! each kind of computer is (`GET /api/access`). Signed by the admin key like the policy, and
//! public: keys are hashed, names are encrypted for whoever has seen the person's key.
//!
//! - the host decides with its own copy: [`load`] / [`accept`] give an [`Access`], and
//!   [`Access::check`] judges a caller's proof ([`prove`], bound to one encrypted connection);
//! - the proof is an extra condition, it never replaces the password or Accept;
//! - without a list the mode is `off`. Once a host has had a list, a missing, damaged or older one
//!   leaves its last mode in force with nobody listed, until a valid list arrives;
//! - serials only go up. No date decides anything.
//!
//! Readers ignore unknown fields, so later fields break nothing. An unknown mode is `required`.

use crate::team::{pattern_matches, text_ok};
use crate::{b64, envelope, policy};
use base64::Engine;
use chacha20poly1305::{aead::Aead, KeyInit, XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The `kind` of the document: another document signed by the admin key is never an access list.
pub const KIND: &str = "tether-access";
/// Most entries of one list.
pub const MAX_STAFF: usize = 2000;
/// Largest signed document (the envelope as served and stored): room for MAX_STAFF with ordinary
/// names, each with the terminal right.
pub const MAX_DOC: usize = 288 << 10;
/// Largest signed document a technician app hands to a host at login (128 KiB is the core's
/// limit for a message before login). Tether Manage warns above it.
pub const MAX_ATTACHED: usize = 96 << 10;
/// Longest organisation or person name, in characters.
pub const MAX_NAME: usize = 64;

/// What a kind of computer asks of a caller. Ordered by strictness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub enum Mode {
    /// As without a list; a listed caller is shown as verified.
    #[default]
    Off,
    /// Listed staff in their area as today; everybody else needs a click on Accept.
    Accept,
    /// Only listed staff in their area.
    Required,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Accept => "accept",
            Mode::Required => "required",
        }
    }
}

impl From<&str> for Mode {
    /// An unknown (newer) mode is the strictest one.
    fn from(s: &str) -> Self {
        match s {
            "off" => Mode::Off,
            "accept" => Mode::Accept,
            _ => Mode::Required,
        }
    }
}

impl From<String> for Mode {
    fn from(s: String) -> Self {
        s.as_str().into()
    }
}

impl From<Mode> for &'static str {
    fn from(m: Mode) -> Self {
        m.as_str()
    }
}

/// The signed document's payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccessList {
    /// [`KIND`].
    pub kind: String,
    /// Rises with every list, at least 1.
    pub serial: u64,
    /// Unix seconds, for display only.
    pub issued_at: u64,
    /// The organisation shown on the Accept card.
    pub org: String,
    /// Base64 of 16 random bytes, new in every list: each name key encrypts one text only.
    pub salt: String,
    /// Group patterns (`*`, a group name, a prefix with `*`), referred to by [`Staff::s`].
    pub scopes: Vec<Vec<String>>,
    pub staff: Vec<Staff>,
    /// The first rule that fits a computer counts; none: `off`.
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Staff {
    /// [`key_hash`] of the person's `team-key`.
    pub k: String,
    /// The name, encrypted (base64).
    pub n: String,
    /// Index into [`AccessList::scopes`].
    pub s: usize,
    /// May open a terminal on the computers in their area, where the policy allows it. Left out
    /// when not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub t: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// The computer's profile: `technician` or `customer`.
    pub profile: String,
    /// Group patterns; a computer without a group fits only `*`.
    pub groups: Vec<String>,
    pub mode: Mode,
}

fn key_digest(key: &VerifyingKey) -> [u8; 16] {
    let d = Sha256::new().chain_update(b"tether-access-key\n").chain_update(key.as_bytes()).finalize();
    std::array::from_fn(|i| d[i])
}

/// How a list names a key ([`Staff::k`]): base64 of the first 16 bytes of
/// SHA-256("tether-access-key\n" ‖ public key).
pub fn key_hash(key: &VerifyingKey) -> String {
    b64().encode(key_digest(key))
}

fn name_cipher(salt: &[u8], key: &VerifyingKey) -> XChaCha20Poly1305 {
    let k = Sha256::new().chain_update(b"tether-access-name\n").chain_update(salt).chain_update(key.as_bytes()).finalize();
    XChaCha20Poly1305::new(&k)
}

/// Zero: the key is used for one text only (new salt per list, a person's key once per list).
fn name_nonce() -> XNonce {
    XNonce::default()
}

fn covers(patterns: &[String], group: Option<&str>) -> bool {
    patterns.iter().any(|p| pattern_matches(p, group))
}

impl AccessList {
    pub fn validate(&self) -> Result<(), String> {
        if self.kind != KIND {
            return Err("not an access list".into());
        }
        if self.serial == 0 {
            return Err("serial must be at least 1".into());
        }
        text_ok("organisation", &self.org, MAX_NAME, crate::hidden_char)?;
        if !b64().decode(&self.salt).is_ok_and(|s| s.len() == 16) {
            return Err("salt must be 16 bytes in base64".into());
        }
        if self.staff.len() > MAX_STAFF {
            return Err(format!("at most {MAX_STAFF} entries"));
        }
        let mut seen = HashSet::new();
        for (i, e) in self.staff.iter().enumerate() {
            let i = i + 1;
            // The decoder takes the canonical form only, so equal keys are equal strings.
            if !b64().decode(&e.k).is_ok_and(|k| k.len() == 16) {
                return Err(format!("entry {i}: k must be 16 bytes in base64"));
            }
            if !seen.insert(&e.k) {
                return Err(format!("entry {i}: this key is listed twice"));
            }
            if !b64().decode(&e.n).is_ok_and(|n| n.len() > 16) {
                return Err(format!("entry {i}: n is not an encrypted name"));
            }
            if e.s >= self.scopes.len() {
                return Err(format!("entry {i}: there is no scope {}", e.s));
            }
        }
        Ok(())
    }

    pub fn from_json(payload: &[u8]) -> Result<Self, String> {
        let l: AccessList = serde_json::from_slice(payload).map_err(|e| format!("invalid access list: {e}"))?;
        l.validate()?;
        Ok(l)
    }

    /// Verify a signed document against the admin keys and parse it.
    pub fn open(raw: &[u8], admin: &[VerifyingKey]) -> Result<Self, String> {
        if raw.len() > MAX_DOC {
            return Err(format!("an access list is at most {} KiB", MAX_DOC >> 10));
        }
        Self::from_json(&envelope::open_json(raw, admin)?)
    }

    /// How strict a computer with this profile and policy group is.
    pub fn mode(&self, profile: &str, group: Option<&str>) -> Mode {
        self.rules.iter().find(|r| r.profile == profile && covers(&r.groups, group)).map_or(Mode::Off, |r| r.mode)
    }

    fn entry(&self, key: &VerifyingKey) -> Option<&Staff> {
        let k = key_hash(key);
        self.staff.iter().find(|e| e.k == k)
    }

    /// The groups this key may connect to; `None`: not listed.
    pub fn scope_of(&self, key: &VerifyingKey) -> Option<&[String]> {
        self.scopes.get(self.entry(key)?.s).map(Vec::as_slice)
    }

    /// Whether this key's entry has the terminal right.
    pub fn terminal_of(&self, key: &VerifyingKey) -> bool {
        self.entry(key).is_some_and(|e| e.t)
    }

    /// The name of this key's entry; `None`: not listed, or the name cannot be read or shown.
    pub fn name_of(&self, key: &VerifyingKey) -> Option<String> {
        let ct = b64().decode(&self.entry(key)?.n).ok()?;
        let plain = name_cipher(&b64().decode(&self.salt).ok()?, key).decrypt(&name_nonce(), ct.as_slice()).ok()?;
        String::from_utf8(plain).ok().filter(|n| text_ok("name", n, MAX_NAME, crate::hidden_char).is_ok())
    }
}

/// What Tether Manage signs: keys and names in clear, scopes written out per person.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub serial: u64,
    pub issued_at: u64,
    pub org: String,
    pub staff: Vec<DraftStaff>,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftStaff {
    /// Base64 public key, as in the team document. The names need the key itself, so an entry
    /// known only by its [`key_hash`] cannot be carried over into a new list.
    pub key: String,
    pub name: String,
    /// Group patterns.
    pub scope: Vec<String>,
    /// [`Staff::t`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminal: bool,
}

impl Draft {
    /// The signed document (`PUT /api/admin/access`), with a new salt. Stricter than
    /// [`AccessList::validate`]: what would silently do nothing is an error here.
    pub fn sign(&self, admin: &SigningKey) -> Result<Vec<u8>, String> {
        let patterns = |what: &str, v: &[String]| v.iter().try_for_each(|p| text_ok(&format!("{what}: group pattern"), p, 65, crate::hidden_char));
        for (i, r) in self.rules.iter().enumerate() {
            let what = format!("rule {}", i + 1);
            if ![policy::PROFILE_TECHNICIAN, policy::PROFILE_CUSTOMER].contains(&r.profile.as_str()) {
                return Err(format!("{what}: unknown profile {:?}", r.profile));
            }
            if r.groups.is_empty() {
                return Err(format!("{what}: no groups"));
            }
            patterns(&what, &r.groups)?;
        }
        let mut salt = [0u8; 16];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut salt);
        let mut scopes: Vec<Vec<String>> = Vec::new();
        let mut staff = Vec::with_capacity(self.staff.len());
        for p in &self.staff {
            text_ok("name", &p.name, MAX_NAME, crate::hidden_char)?;
            let key = crate::key_from_b64(&p.key).map_err(|e| format!("{}: {e}", p.name))?;
            patterns(&p.name, &p.scope)?;
            let s = scopes.iter().position(|s| *s == p.scope).unwrap_or_else(|| {
                scopes.push(p.scope.clone());
                scopes.len() - 1
            });
            let n = name_cipher(&salt, &key).encrypt(&name_nonce(), p.name.as_bytes()).map_err(|e| e.to_string())?;
            staff.push(Staff { k: key_hash(&key), n: b64().encode(n), s, t: p.terminal });
        }
        let list = AccessList {
            kind: KIND.into(),
            serial: self.serial,
            issued_at: self.issued_at,
            org: self.org.clone(),
            salt: b64().encode(salt),
            scopes,
            staff,
            rules: self.rules.clone(),
        };
        let signed = envelope::sign(&serde_json::to_vec(&list).map_err(|e| e.to_string())?, admin);
        let raw = serde_json::to_vec(&signed).map_err(|e| e.to_string())?;
        // As every reader will: limits, duplicate keys.
        AccessList::open(&raw, &[admin.verifying_key()])?;
        Ok(raw)
    }
}

fn proof_message(binding: &[u8; 32]) -> Vec<u8> {
    [b"tether-connect-v1\n".as_slice(), binding].concat()
}

/// The technician app's proof for one encrypted connection (`binding`: digest of its handshake).
pub fn prove(key: &SigningKey, binding: &[u8; 32]) -> [u8; 64] {
    key.sign(&proof_message(binding)).to_bytes()
}

/// The key of a proof that fits this connection.
pub fn verify_proof(key: &[u8], sig: &[u8], binding: &[u8; 32]) -> Option<VerifyingKey> {
    let key = crate::key_from_bytes(key).ok()?;
    key.verify_strict(&proof_message(binding), &Signature::from_slice(sig).ok()?).ok()?;
    Some(key)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Listed, and this computer is in the person's area.
    Valid { name: String, org: String },
    /// Listed for other computers.
    OutOfArea { name: String, org: String },
    /// No proof, a wrong one, or not listed: like any stranger.
    None,
}

/// A computer's access list together with what it means for this computer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Access {
    /// `None`: no usable list, nobody is listed.
    pub list: Option<AccessList>,
    pub mode: Mode,
    group: Option<String>,
}

impl Access {
    fn new(list: AccessList, profile: &str, group: Option<&str>) -> Self {
        Access { mode: list.mode(profile, group), list: Some(list), group: group.map(Into::into) }
    }

    /// [`load`] for a process that already holds this one, read with the same admin keys: a file
    /// that is locked, damaged or gone does not take a list away that is in force here. Only one
    /// that is not older, or a floor above this list, does. Also whether the file holds the result.
    pub fn reload(&self, path: &Path, admin: &[VerifyingKey], profile: &str, group: Option<&str>) -> (Self, bool) {
        let new = load(path, admin, profile, group);
        let min = floor(path, admin).map_or(0, |f| f.serial).max(new.list.as_ref().map_or(0, |l| l.serial));
        match &self.list {
            Some(l) if l.serial > min || (l.serial == min && new.list.is_none()) => (Access::new(l.clone(), profile, group), false),
            _ => {
                let stored = new.list.is_some();
                (new, stored)
            }
        }
    }

    /// Judges a caller's proof for this connection.
    pub fn check(&self, key: &[u8], sig: &[u8], binding: &[u8; 32]) -> Verdict {
        verify_proof(key, sig, binding).map_or(Verdict::None, |k| self.verdict(&k))
    }

    /// Judges a key that has already proved itself on this connection (running sessions, after a
    /// new list or policy).
    pub fn verdict(&self, key: &VerifyingKey) -> Verdict {
        let Some(l) = &self.list else { return Verdict::None };
        let (Some(scope), Some(name)) = (l.scope_of(key), l.name_of(key)) else { return Verdict::None };
        let org = l.org.clone();
        if covers(scope, self.group.as_deref()) {
            Verdict::Valid { name, org }
        } else {
            Verdict::OutOfArea { name, org }
        }
    }

    /// Whether this key may open a terminal here: listed for this computer, with that right.
    pub fn terminal(&self, key: &VerifyingKey) -> bool {
        matches!(self.verdict(key), Verdict::Valid { .. }) && self.list.as_ref().is_some_and(|l| l.terminal_of(key))
    }
}

/// Beside the cache (`access.floor`): "<serial> <signing admin key> <mode>" of the last list. The
/// serial keeps older lists out while that admin key is trusted; the mode stays in force when the
/// list cannot be used, whoever signed it.
fn floor_path(path: &Path) -> PathBuf {
    path.with_extension("floor")
}

struct Floor {
    text: String,
    serial: u64,
    mode: Mode,
}

/// `None`: there is none. One that cannot be read counts as `required`, like an unknown mode.
fn floor(path: &Path, admin: &[VerifyingKey]) -> Option<Floor> {
    let text = match std::fs::read_to_string(floor_path(path)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        r => r.unwrap_or_default(),
    };
    let mut parts = text.split_whitespace();
    let serial = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let trusted = parts.next().and_then(|k| crate::key_from_b64(k).ok()).is_some_and(|k| admin.contains(&k));
    let mode = parts.next().unwrap_or_default().into();
    Some(Floor { serial: if trusted { serial } else { 0 }, mode, text })
}

/// The cached list with its signer, if still valid and not below the floor.
fn cached(path: &Path, admin: &[VerifyingKey], floor: &Option<Floor>) -> Option<(AccessList, String)> {
    let raw = crate::read_limited(std::fs::File::open(path).ok()?, MAX_DOC).ok()?;
    let list = AccessList::open(&raw, admin).ok()?;
    let signer = serde_json::from_slice::<envelope::Signed>(&raw).ok()?.key;
    (list.serial >= floor.as_ref().map_or(0, |f| f.serial)).then_some((list, signer))
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    crate::write_atomic(path, data).map_err(|e| format!("cannot cache the access list: {e}"))
}

/// Logins hand over lists while the policy loop stores fetched ones.
/// shortcut: one process only; two processes storing at the same moment can leave the older list
/// until the next check, use a lock file when that matters.
static STORE: Mutex<()> = Mutex::new(());

/// The cached list for a computer with this profile and policy group. Call it at the start and
/// whenever a policy was applied: a changed group also changes the mode kept for a damaged list.
pub fn load(path: &Path, admin: &[VerifyingKey], profile: &str, group: Option<&str>) -> Access {
    let _lock = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let floor = floor(path, admin);
    if let Some((list, signer)) = cached(path, admin, &floor) {
        let a = Access::new(list, profile, group);
        let text = floor_text(&a, &signer);
        if floor.is_none_or(|f| f.text != text) {
            // The list itself counts now; a process that may not write here leaves it to the one that may.
            let _ = write(&floor_path(path), text.as_bytes());
        }
        return a;
    }
    // A list without its floor was there: its mode is unknown.
    let gone = matches!(std::fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    let mode = floor.map_or(if gone { Mode::Off } else { Mode::Required }, |f| f.mode);
    Access { list: None, mode, group: group.map(Into::into) }
}

fn floor_text(a: &Access, signer: &str) -> String {
    format!("{} {signer} {}", a.list.as_ref().map_or(0, |l| l.serial), a.mode.as_str())
}

/// A list from a relay or a caller: verified, validated and stored at `path` when its serial is
/// higher than the cached one. `Ok(None)`: same serial as the cache, nothing changed. A serial
/// below the cached one or the floor is an error. The inner result: whether it could be stored. The
/// list counts either way, or a full disk would keep somebody in whom it removes.
pub fn accept(path: &Path, raw: &[u8], admin: &[VerifyingKey], profile: &str, group: Option<&str>) -> Result<Option<(Access, Result<(), String>)>, String> {
    let list = AccessList::open(raw, admin)?;
    let _lock = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let floor = floor(path, admin);
    let cached = cached(path, admin, &floor).map(|(l, _)| l.serial);
    let min = floor.map_or(0, |f| f.serial).max(cached.unwrap_or(0));
    if list.serial < min {
        return Err(format!("access list serial {} is older than the accepted {min}", list.serial));
    }
    if cached == Some(list.serial) {
        return Ok(None);
    }
    let signer = serde_json::from_slice::<envelope::Signed>(raw).map_err(|e| e.to_string())?.key;
    let a = Access::new(list, profile, group);
    let stored = write(path, raw).and_then(|()| write(&floor_path(path), floor_text(&a, &signer).as_bytes()));
    Ok(Some((a, stored)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{generate_key, key_to_b64};

    const T: &str = policy::PROFILE_TECHNICIAN;
    const C: &str = policy::PROFILE_CUSTOMER;

    fn v(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }
    fn person(key: &SigningKey, name: &str, scope: &[&str]) -> DraftStaff {
        DraftStaff { key: key_to_b64(&key.verifying_key()), name: name.into(), scope: v(scope), terminal: false }
    }
    fn rule(profile: &str, groups: &[&str], mode: Mode) -> Rule {
        Rule { profile: profile.into(), groups: v(groups), mode }
    }
    fn draft(serial: u64, staff: Vec<DraftStaff>, rules: Vec<Rule>) -> Draft {
        Draft { serial, issued_at: 1, org: "Example IT".into(), staff, rules }
    }
    /// A signed document with a changed payload.
    fn altered(raw: &[u8], admin: &SigningKey, change: impl Fn(&mut serde_json::Value)) -> Vec<u8> {
        let payload = envelope::open_json(raw, &[admin.verifying_key()]).unwrap();
        let mut j = serde_json::from_slice(&payload).unwrap();
        change(&mut j);
        serde_json::to_vec(&envelope::sign(&serde_json::to_vec(&j).unwrap(), admin)).unwrap()
    }
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> (Self, PathBuf) {
            let d = std::env::temp_dir().join(format!("tether-access-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            let p = d.join("access.json");
            (Dir(d), p)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn signature_kind_and_contents() {
        let (admin, other, anna, ben) = (generate_key(), generate_key(), generate_key(), generate_key());
        let trusted = [admin.verifying_key()];
        let d = draft(3, vec![person(&anna, "Anna Berg", &["*"]), person(&ben, "Ben", &["acme*", "beta-office"])], vec![rule(T, &["*"], Mode::Accept)]);
        let raw = d.sign(&admin).unwrap();
        let l = AccessList::open(&raw, &trusted).unwrap();
        assert_eq!((l.serial, l.org.as_str(), l.staff.len(), l.scopes.len()), (3, "Example IT", 2, 2));
        assert!(AccessList::open(&d.sign(&other).unwrap(), &trusted).unwrap_err().contains("untrusted"));
        type Change = fn(&mut serde_json::Value);
        let bad: [(&str, Change); 12] = [
            ("kind", |j| j["kind"] = "tether-team".into()),
            ("no kind", |j| drop(j.as_object_mut().unwrap().remove("kind"))),
            ("serial", |j| j["serial"] = 0.into()),
            ("org empty", |j| j["org"] = "".into()),
            ("org hidden", |j| j["org"] = "Example\u{202e}IT".into()),
            ("org long", |j| j["org"] = "x".repeat(65).into()),
            ("salt", |j| j["salt"] = "AAAA".into()),
            ("twice", |j| j["staff"][1]["k"] = j["staff"][0]["k"].clone()),
            ("k", |j| j["staff"][0]["k"] = "AAAA".into()),
            ("n", |j| j["staff"][0]["n"] = "AAAA".into()),
            ("index", |j| j["staff"][1]["s"] = 2.into()),
            ("mode", |j| j["rules"][0]["mode"] = 1.into()),
        ];
        for (what, f) in bad {
            assert!(AccessList::open(&altered(&raw, &admin, f), &trusted).is_err(), "{what} accepted");
        }
        // Later fields break nothing, a later mode is the strictest one.
        let later = altered(&raw, &admin, |j| {
            j["new"] = 1.into();
            j["staff"][0]["new"] = 1.into();
            j["rules"][0]["new"] = 1.into();
            j["rules"][0]["mode"] = "two-people".into();
        });
        let later = AccessList::open(&later, &trusted).unwrap();
        assert_eq!((later.mode(T, None), later.staff.clone()), (Mode::Required, l.staff));
        // Another document of the admin key is no access list, and an access list is no policy.
        let policy = serde_json::to_vec(&envelope::sign(br#"{"serial":9,"issued_at":1,"profiles":{},"groups":{},"assignments":{}}"#, &admin)).unwrap();
        assert!(AccessList::open(&policy, &trusted).is_err());
        assert!(policy::Bundle::from_json(&envelope::open_json(&raw, &trusted).unwrap()).is_err());
    }

    #[test]
    fn the_terminal_right_is_an_extra_of_an_entry() {
        let (admin, anna, ben) = (generate_key(), generate_key(), generate_key());
        let trusted = [admin.verifying_key()];
        let payload = |raw: &[u8]| String::from_utf8(envelope::open_json(raw, &trusted).unwrap()).unwrap();
        let mut d = draft(1, vec![person(&anna, "Anna", &["*"]), person(&ben, "Ben", &["*"])], vec![]);
        // Without a tick an entry is written as before there was one, and reads as "no".
        let raw = d.sign(&admin).unwrap();
        let l = AccessList::open(&raw, &trusted).unwrap();
        let entry = |e: &Staff| format!(r#"{{"k":"{}","n":"{}","s":0}}"#, e.k, e.n);
        assert!(payload(&raw).contains(&format!(r#""staff":[{},{}],"#, entry(&l.staff[0]), entry(&l.staff[1]))), "{}", payload(&raw));
        assert!(l.staff.iter().all(|e| !e.t));
        // With one, only that entry has it.
        d.staff[1].terminal = true;
        let raw = d.sign(&admin).unwrap();
        assert_eq!(payload(&raw).matches(r#""t":"#).count(), 1);
        let l = AccessList::open(&raw, &trusted).unwrap();
        assert_eq!(l.staff.iter().map(|e| e.t).collect::<Vec<_>>(), [false, true]);
        // What Tether Manage hands over does not need the field.
        let d: DraftStaff = serde_json::from_str(r#"{"key":"k","name":"n","scope":[]}"#).unwrap();
        assert!(!d.terminal && !serde_json::to_string(&d).unwrap().contains("terminal"));
    }

    #[test]
    fn drafts_refuse_what_would_do_nothing() {
        let (admin, a) = (generate_key(), generate_key());
        let ok = || draft(1, vec![person(&a, "Anna", &["*"])], vec![rule(C, &["*"], Mode::Off)]);
        ok().sign(&admin).unwrap();
        for (what, d) in [
            ("same key twice", Draft { staff: vec![person(&a, "Anna", &["*"]), person(&a, "Ben", &["*"])], ..ok() }),
            ("no name", Draft { staff: vec![person(&a, "", &["*"])], ..ok() }),
            ("hidden character in a name", Draft { staff: vec![person(&a, "An\u{200b}na", &["*"])], ..ok() }),
            ("bad key", Draft { staff: vec![DraftStaff { key: "x".into(), name: "Anna".into(), scope: v(&["*"]), terminal: false }], ..ok() }),
            ("empty pattern", Draft { staff: vec![person(&a, "Anna", &[""])], ..ok() }),
            ("unknown profile", Draft { rules: vec![rule("technican", &["*"], Mode::Required)], ..ok() }),
            ("rule without groups", Draft { rules: vec![rule(T, &[], Mode::Required)], ..ok() }),
        ] {
            assert!(d.sign(&admin).is_err(), "{what} accepted");
        }
    }

    #[test]
    fn largest_list() {
        let admin = generate_key();
        let staff = |n: u32, name: &str, terminal: bool| {
            let one = |i: u32| {
                let mut seed = [7u8; 32];
                seed[..4].copy_from_slice(&i.to_le_bytes());
                DraftStaff { terminal, ..person(&SigningKey::from_bytes(&seed), name, &["*"]) }
            };
            draft(1, (0..n).map(one).collect(), vec![])
        };
        let raw = staff(2000, "Anna-Maria Bergmann", true).sign(&admin).unwrap();
        assert!(raw.len() <= MAX_DOC, "{}", raw.len());
        assert_eq!(AccessList::open(&raw, &[admin.verifying_key()]).unwrap().staff.len(), 2000);
        assert!(staff(2001, "A", false).sign(&admin).unwrap_err().contains("2000 entries"));
        assert!(staff(2000, &"x".repeat(64), false).sign(&admin).unwrap_err().contains("288 KiB"));
        // What a caller may hand over holds several hundred entries.
        assert!(staff(700, "Anna-Maria Bergmann", false).sign(&admin).unwrap().len() <= MAX_ATTACHED);
    }

    #[test]
    fn a_name_is_readable_only_with_the_key() {
        let (admin, anna, ben) = (generate_key(), generate_key(), generate_key());
        let trusted = [admin.verifying_key()];
        let d = draft(1, vec![person(&anna, "Anna Berg", &["*"])], vec![]);
        let raw = d.sign(&admin).unwrap();
        let l = AccessList::open(&raw, &trusted).unwrap();
        assert_eq!(l.name_of(&anna.verifying_key()).unwrap(), "Anna Berg");
        assert_eq!(l.name_of(&ben.verifying_key()), None);
        let payload = String::from_utf8(envelope::open_json(&raw, &trusted).unwrap()).unwrap();
        assert!(!payload.contains("Anna") && !payload.contains(&key_to_b64(&anna.verifying_key())));
        // Ben's key does not open Anna's text even under his own entry; nothing readable: not valid.
        let moved = altered(&raw, &admin, |j| j["staff"][0]["k"] = key_hash(&ben.verifying_key()).into());
        let moved = Access::new(AccessList::open(&moved, &trusted).unwrap(), T, None);
        assert_eq!(moved.verdict(&ben.verifying_key()), Verdict::None);
        // The same list again: new salt, new text.
        let again = AccessList::open(&d.sign(&admin).unwrap(), &trusted).unwrap();
        assert!(again.salt != l.salt && again.staff[0].n != l.staff[0].n && again.staff[0].k == l.staff[0].k);
    }

    #[test]
    fn key_hash_vector() {
        // Key bytes 0..32, as in team.rs `fingerprint_vector`.
        let raw: [u8; 32] = std::array::from_fn(|i| i as u8);
        assert_eq!(key_hash(&VerifyingKey::from_bytes(&raw).unwrap()), "JkAmALQoL0zyvotyySHMUg==");
    }

    #[test]
    fn rules_and_scopes() {
        let (admin, anna, ben, carl) = (generate_key(), generate_key(), generate_key(), generate_key());
        let staff = vec![person(&anna, "Anna", &["*"]), person(&ben, "Ben", &["acme*", "beta (north)"]), person(&carl, "Carl", &[])];
        let rules = vec![rule(T, &["servers*"], Mode::Required), rule(T, &["servers-test", "*"], Mode::Accept), rule(C, &["acme"], Mode::Required)];
        let l = AccessList::open(&draft(1, staff, rules).sign(&admin).unwrap(), &[admin.verifying_key()]).unwrap();
        for (profile, group, mode) in [
            (T, Some("servers-test"), Mode::Required),
            (T, Some("office"), Mode::Accept),
            (T, None, Mode::Accept),
            (C, Some("acme"), Mode::Required),
            (C, Some("acmex"), Mode::Off),
            (C, None, Mode::Off),
        ] {
            assert_eq!(l.mode(profile, group), mode, "{profile} {group:?}");
        }
        let judge = |k: &SigningKey, group| match Access::new(l.clone(), T, group).verdict(&k.verifying_key()) {
            Verdict::Valid { name, org } => format!("valid {name}, {org}"),
            Verdict::OutOfArea { name, org } => format!("outside {name}, {org}"),
            Verdict::None => "none".into(),
        };
        assert_eq!(judge(&anna, None), "valid Anna, Example IT");
        assert_eq!(judge(&anna, Some("acme")), "valid Anna, Example IT");
        assert_eq!(judge(&ben, Some("acmex")), "valid Ben, Example IT");
        assert_eq!(judge(&ben, Some("beta (north)")), "valid Ben, Example IT");
        assert_eq!(judge(&ben, Some("beta (north) 2")), "outside Ben, Example IT");
        assert_eq!(judge(&ben, None), "outside Ben, Example IT");
        assert_eq!(judge(&carl, Some("acme")), "outside Carl, Example IT");
        assert_eq!(judge(&generate_key(), None), "none");
    }

    #[test]
    fn a_proof_fits_one_connection_and_one_key() {
        let (admin, anna, ben) = (generate_key(), generate_key(), generate_key());
        let l = AccessList::open(&draft(1, vec![person(&anna, "Anna", &["*"])], vec![]).sign(&admin).unwrap(), &[admin.verifying_key()]).unwrap();
        let a = Access::new(l, T, None);
        let (key, binding) = (anna.verifying_key(), [5u8; 32]);
        let sig = prove(&anna, &binding);
        assert!(matches!(a.check(key.as_bytes(), &sig, &binding), Verdict::Valid { .. }));
        // The wire format, which both sides rely on.
        assert_eq!(sig, anna.sign(&[b"tether-connect-v1\n".as_slice(), &binding].concat()).to_bytes());
        assert_eq!(a.check(key.as_bytes(), &sig, &[6u8; 32]), Verdict::None, "another connection");
        assert_eq!(a.check(key.as_bytes(), &prove(&ben, &binding), &binding), Verdict::None, "another key's signature");
        assert_eq!(a.check(key.as_bytes(), &anna.sign(&binding).to_bytes(), &binding), Verdict::None, "without the prefix");
        assert_eq!(a.check(&[], &[], &binding), Verdict::None);
        assert_eq!(a.check(key.as_bytes(), &sig[..63], &binding), Verdict::None);
        // A weak key's fixed signature fits any message.
        let (mut id, mut s) = ([0u8; 32], [0u8; 64]);
        (id[0], s[0]) = (1, 1);
        assert!(verify_proof(&id, &s, &binding).is_none());
    }

    #[test]
    fn cache_floor_and_older_lists() {
        let (admin, second, other, anna) = (generate_key(), generate_key(), generate_key(), generate_key());
        let trusted = [admin.verifying_key(), second.verifying_key()];
        let (_dir, path) = Dir::new("cache");
        let doc = |serial, mode, by: &SigningKey| draft(serial, vec![person(&anna, "Anna", &["*"])], vec![rule(T, &["*"], mode)]).sign(by).unwrap();
        let load = || load(&path, &trusted, T, None);
        let accept = |raw: &[u8]| {
            accept(&path, raw, &trusted, T, None).map(|a| {
                a.map(|(a, stored)| {
                    stored.unwrap();
                    a
                })
            })
        };
        let floor = || std::fs::read_to_string(path.with_extension("floor")).unwrap();
        assert_eq!(load(), Access { list: None, mode: Mode::Off, group: None }, "never had a list");
        let a = accept(&doc(4, Mode::Accept, &admin)).unwrap().unwrap();
        assert_eq!((a.mode, load()), (Mode::Accept, a.clone()));
        assert_eq!(floor(), format!("4 {} accept", key_to_b64(&admin.verifying_key())));
        assert_eq!(accept(&doc(4, Mode::Off, &admin)).unwrap(), None);
        assert!(accept(&doc(3, Mode::Off, &admin)).is_err());
        assert!(accept(&doc(9, Mode::Off, &other)).is_err());
        assert_eq!(load(), a);
        // The other admin key signs the next one; its floor holds against the first key too.
        accept(&doc(5, Mode::Required, &second)).unwrap().unwrap();
        assert!(accept(&doc(4, Mode::Accept, &admin)).is_err());
        // An older, validly signed list copied over the cache: refused, mode kept, nobody listed.
        std::fs::write(&path, doc(4, Mode::Off, &admin)).unwrap();
        assert_eq!(load(), Access { list: None, mode: Mode::Required, group: None });
        // The next contact brings the same serial back.
        assert_eq!(accept(&doc(5, Mode::Required, &second)).unwrap().unwrap().mode, Mode::Required);
        assert!(load().list.is_some());
    }

    #[test]
    fn a_damaged_list_keeps_the_mode_with_nobody_listed() {
        let (admin, anna) = (generate_key(), generate_key());
        let trusted = [admin.verifying_key()];
        let (_dir, path) = Dir::new("damaged");
        let raw = draft(4, vec![person(&anna, "Anna", &["*"])], vec![rule(T, &["servers"], Mode::Required), rule(T, &["*"], Mode::Accept)]).sign(&admin).unwrap();
        let closed = |a: &Access, mode| a.list.is_none() && a.mode == mode && a.verdict(&anna.verifying_key()) == Verdict::None;
        accept(&path, &raw, &trusted, T, None).unwrap().unwrap();
        // The computer moved to a stricter group: the kept mode follows.
        assert_eq!(load(&path, &trusted, T, Some("servers")).mode, Mode::Required);
        for damage in [b"".as_slice(), b"{", &raw[..raw.len() / 2]] {
            std::fs::write(&path, damage).unwrap();
            assert!(closed(&load(&path, &trusted, T, Some("servers")), Mode::Required));
        }
        std::fs::remove_file(&path).unwrap();
        assert!(closed(&load(&path, &trusted, T, None), Mode::Required));
        // Healed by the same list.
        assert!(accept(&path, &raw, &trusted, T, None).unwrap().unwrap().0.list.is_some());
        assert_eq!(load(&path, &trusted, T, None).mode, Mode::Accept);
        // A build that no longer trusts the signer: mode kept, a lower serial of its own key counts.
        let new = generate_key();
        let now = [new.verifying_key()];
        assert!(closed(&load(&path, &now, T, None), Mode::Accept));
        let first = draft(1, vec![person(&anna, "Anna", &["*"])], vec![]).sign(&new).unwrap();
        assert_eq!(accept(&path, &first, &now, T, None).unwrap().unwrap().0.mode, Mode::Off);
        // An unreadable floor does not matter beside a good list, which writes it again.
        let floor = path.with_extension("floor");
        std::fs::write(&floor, b"\xff").unwrap();
        assert_eq!(load(&path, &now, T, None).mode, Mode::Off);
        assert!(std::fs::read_to_string(&floor).unwrap().ends_with(" off"));
        // Without a good list the mode is unknown, so the strictest.
        std::fs::write(&path, b"x").unwrap();
        for damage in [b"".as_slice(), b"\xff", b"1 key newer"] {
            std::fs::write(&floor, damage).unwrap();
            assert!(closed(&load(&path, &now, T, None), Mode::Required));
        }
        std::fs::remove_file(&floor).unwrap();
        assert!(closed(&load(&path, &now, T, None), Mode::Required));
    }

    /// A backup or a virus scanner holds the files for a moment, or somebody deletes them.
    #[test]
    fn a_list_in_force_outlasts_its_file() {
        let (admin, anna) = (generate_key(), generate_key());
        let trusted = [admin.verifying_key()];
        let (_dir, path) = Dir::new("reload");
        let floor = path.with_extension("floor");
        let doc = |serial, mode| draft(serial, vec![person(&anna, "Anna", &["*"])], vec![rule(T, &["servers"], Mode::Required), rule(T, &["*"], mode)]).sign(&admin).unwrap();
        let held = accept(&path, &doc(4, Mode::Off), &trusted, T, None).unwrap().unwrap().0;
        assert_eq!(held.reload(&path, &trusted, T, None), (held.clone(), true));
        let kept = || {
            assert_eq!(held.reload(&path, &trusted, T, None), (held.clone(), false));
            assert_eq!(held.reload(&path, &trusted, T, Some("servers")).0.mode, Mode::Required, "the new group counts");
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let hold = |p: &Path| std::fs::OpenOptions::new().read(true).share_mode(0).open(p).unwrap();
            let _list = hold(&path);
            kept();
            let _floor = hold(&floor);
            kept();
        }
        let old = std::fs::read(&floor).unwrap();
        std::fs::write(&path, b"damaged").unwrap();
        kept();
        std::fs::remove_file(&path).unwrap();
        kept();
        // The same list from a relay is stored again.
        assert!(accept(&path, &doc(4, Mode::Off), &trusted, T, None).unwrap().is_some());
        // Another process stored a newer one, which this one cannot read: the damaged-file rule.
        accept(&path, &doc(5, Mode::Accept), &trusted, T, None).unwrap().unwrap();
        assert_eq!(held.reload(&path, &trusted, T, None).0.list.unwrap().serial, 5);
        std::fs::write(&path, b"damaged").unwrap();
        assert_eq!(held.reload(&path, &trusted, T, None), (Access { list: None, mode: Mode::Accept, group: None }, false));
        // An older one put in its place does not come back while a newer one is held.
        std::fs::write(&path, doc(3, Mode::Off)).unwrap();
        std::fs::write(&floor, old).unwrap();
        assert_eq!(held.reload(&path, &trusted, T, None), (held.clone(), false));
        std::fs::remove_file(&floor).unwrap();
        assert_eq!(held.reload(&path, &trusted, T, None), (held.clone(), false));
    }
}
