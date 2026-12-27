//! Local accounts of the service: `accounts/<name>.json`. An administrator of the server makes one
//! and hands over its one-time link; the person sets a password and an authenticator (RFC 6238). The
//! account's key and the authenticator's secret are sealed with that password and opened only in the
//! person's worker, so nobody else's password, and no copy of the disk without it, gives the key.
//! The key does nothing until a key holder puts it into the signed team document.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tether_trust::SigningKey;
use zeroize::Zeroize;

use crate::api::now;
use crate::{err, keys, service, R};

const AAD: &[u8] = b"tether-manage-account-v1";
const LINK_FOR: u64 = 24 * 3600;
const PASSWORD_MIN: usize = 14;
const PASSWORD_MAX: usize = 256;
/// Seconds an authenticator code is for; the one before and the one after are taken too (clocks).
const STEP: u64 = 30;

#[derive(Serialize, Deserialize, Clone)]
pub struct Account {
    /// The person's data folder is made from it: a new account of the same name gets another one.
    pub id: String,
    created: u64,
    link: Link,
    /// `keys::Sealed` of [`Plain`]; none until the link was used.
    pub sealed: Option<Value>,
    /// Public key (base64) of the sealed one.
    pub key: Option<String>,
    /// The time step of the newest code used: that one and older ones are not taken again.
    step: u64,
}

#[derive(Serialize, Deserialize, Clone)]
struct Link {
    /// SHA-256 of the token; the token itself is only in the link.
    hash: String,
    expires: u64,
    used: bool,
}

#[derive(Serialize, Deserialize)]
struct Plain {
    key: String,
    code: String,
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::getrandom(&mut b).expect("the system's random numbers");
    b
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---- authenticator codes (RFC 6238 with SHA-1, 6 digits: what every authenticator app takes) ----

fn code_at(secret: &[u8], step: u64) -> String {
    let mac = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret), &step.to_be_bytes());
    let m = mac.as_ref();
    let at = (m[19] & 15) as usize;
    let n = u32::from_be_bytes([m[at] & 0x7f, m[at + 1], m[at + 2], m[at + 3]]);
    format!("{:06}", n % 1_000_000)
}

/// The time step `code` is of, if it is a current one.
fn step_of(secret: &[u8], code: &str, t: u64) -> Option<u64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    (t / STEP - 1..=t / STEP + 1).find(|s| code_at(secret, *s) == code)
}

fn base32(b: &[u8]) -> String {
    b.chunks(5)
        .flat_map(|c| {
            let n = c.iter().chain(std::iter::repeat(&0)).take(5).fold(0u64, |n, x| n << 8 | *x as u64);
            (0..(c.len() * 8).div_ceil(5)).map(move |i| b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[(n >> (35 - 5 * i)) as usize & 31] as char)
        })
        .collect()
}

// ---- in the worker: the only place where the key and the secret are in clear ----

/// A new key, sealed with `password` together with the authenticator's secret: the sealed text and the public key.
pub fn seal(password: &str, secret: &[u8]) -> R<(Value, String)> {
    let key = tether_trust::generate_key();
    let mut plain = Plain { key: B64.encode(key.to_bytes()), code: B64.encode(secret) };
    let sealed = keys::seal(1, AAD, serde_json::to_vec(&plain).map_err(err)?, password)?;
    plain.key.zeroize();
    Ok((serde_json::from_slice(&sealed).map_err(err)?, tether_trust::key_to_b64(&key.verifying_key())))
}

/// The account's key and the time step of `code`; `None`: the password or the code is wrong.
pub fn open(sealed: &Value, password: &str, code: &str) -> R<Option<(SigningKey, u64)>> {
    let sealed: keys::Sealed = serde_json::from_value(sealed.clone()).map_err(err)?;
    let Some(mut raw) = keys::unseal(&sealed, AAD, password)? else { return Ok(None) };
    let plain = serde_json::from_slice::<Plain>(&raw);
    raw.zeroize();
    let mut plain = plain.map_err(|_| "the account file is damaged".to_owned())?;
    let key = B64.decode(&plain.key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok());
    plain.key.zeroize();
    let (key, secret) = key.zip(B64.decode(&plain.code).ok()).ok_or("the account file is damaged")?;
    Ok(step_of(&secret, code, now()).map(|s| (SigningKey::from_bytes(&key), s)))
}

/// Opens with no password, after the same work: for names nobody has.
pub fn nobody() -> Value {
    json!({"v": 1, "kdf": "argon2id", "m_kib": 64 * 1024, "t": 3, "p": 1, "salt": B64.encode(random::<16>()), "nonce": B64.encode(random::<24>()), "ct": B64.encode(random::<110>())})
}

// ---- in the front: the files ----

/// A refusal: the HTTP status and the text shown.
pub type No = (u16, String);

pub struct Accounts {
    dir: PathBuf,
    /// The authenticator secrets of links opened and not finished, by the hash of their token. The
    /// lock also keeps the files' changes apart.
    open: Mutex<HashMap<String, Vec<u8>>>,
}

pub fn name_ok(name: &str) -> bool {
    (1..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b)) && !name.starts_with(|c: char| !c.is_ascii_alphanumeric())
}

impl Accounts {
    pub fn new(dir: PathBuf) -> Accounts {
        Accounts { dir, open: Mutex::default() }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Vec<u8>>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    /// `Ok(None)`: there is no such account.
    pub fn get(&self, name: &str) -> R<Option<Account>> {
        if !name_ok(name) {
            return Ok(None);
        }
        match std::fs::read(self.path(name)) {
            Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| format!("the account file of {name} is damaged ({e})")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("the account file of {name}: {e}")),
        }
    }

    fn put(&self, name: &str, a: &Account) -> R<()> {
        tether_trust::write_atomic(&self.path(name), &serde_json::to_vec_pretty(a).map_err(err)?).map_err(|e| format!("the account file of {name}: {e}"))
    }

    fn all(&self) -> Vec<(String, Account)> {
        let mut v: Vec<_> = std::fs::read_dir(&self.dir).into_iter().flatten().flatten().filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".json")?.to_owned())).filter_map(|n| self.get(&n).ok().flatten().map(|a| (n, a))).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// A new account, or with `reset` an existing one without its key, password and authenticator:
    /// the token of its link.
    pub fn link(&self, name: &str, reset: bool) -> R<String> {
        if !name_ok(name) {
            return Err("A name is 1 to 32 small letters, digits, dots, dashes or underscores, and starts with a letter or digit.".into());
        }
        let _files = self.lock();
        let id = match (self.get(name)?, reset) {
            (Some(a), true) => a.id,
            (None, false) => hex(&random::<16>()),
            (Some(_), false) => return Err(format!("There is an account {name} already. For a new link: user reset {name}")),
            (None, true) => return Err(format!("There is no account {name}.")),
        };
        let token = hex(&random::<32>());
        let link = Link { hash: hash(&token), expires: now() + LINK_FOR, used: false };
        self.put(name, &Account { id, created: now(), link, sealed: None, key: None, step: 0 })?;
        Ok(token)
    }

    pub fn remove(&self, name: &str) -> R<()> {
        let _files = self.lock();
        if !name_ok(name) || !self.path(name).exists() {
            return Err(format!("There is no account {name}."));
        }
        std::fs::remove_file(self.path(name)).map_err(err)
    }

    pub fn list(&self) -> String {
        let line = |(name, a): (String, Account)| {
            let what = match &a.key {
                Some(k) => format!("key {}", fingerprint(k)),
                None if now() < a.link.expires => "its link was not used yet".into(),
                None => "its link has expired: user reset".into(),
            };
            format!("{name}\tmade {}\t{what}", &crate::release::rfc3339(a.created)[..10])
        };
        self.all().into_iter().map(line).collect::<Vec<_>>().join("\n")
    }

    fn linked(&self, hash: &str) -> Result<(String, Account), No> {
        let (name, a) = self.all().into_iter().find(|(_, a)| a.link.hash == hash).ok_or((404, "This link is not known here. Ask for a new one.".to_owned()))?;
        match (a.link.used, now() < a.link.expires) {
            (false, true) => Ok((name, a)),
            (true, _) => Err((410, "This link was used already. If that was not you, tell the administrator at once.".into())),
            _ => Err((410, "This link has expired. Ask for a new one.".into())),
        }
    }

    /// The page behind a link: the account's name and a new authenticator secret.
    pub fn begin(&self, token: &str) -> Result<Value, No> {
        let hash = hash(token);
        let mut open = self.lock();
        let (name, _) = self.linked(&hash)?;
        let secret = random::<20>();
        open.insert(hash, secret.to_vec());
        let s = base32(&secret);
        Ok(json!({"name": name, "secret": s, "otpauth": format!("otpauth://totp/Tether%20Manage:{name}?secret={s}&issuer=Tether%20Manage")}))
    }

    /// Password and first code of a link: the account gets its key from `seal` (a worker) and the
    /// link is used up. The account's name and public key.
    pub fn finish(&self, token: &str, password: &str, code: &str, seal: impl FnOnce(&str, &[u8]) -> R<(Value, String)>) -> Result<(String, String), No> {
        let hash = hash(token);
        let mut open = self.lock();
        let (name, mut a) = self.linked(&hash)?;
        if !(PASSWORD_MIN..=PASSWORD_MAX).contains(&password.chars().count()) {
            return Err((400, format!("Use a password of at least {PASSWORD_MIN} characters (at most {PASSWORD_MAX}).")));
        }
        let secret = open.get(&hash).ok_or((400, "Open the link again and add the new code to your authenticator app.".to_owned()))?;
        let step = step_of(secret, code, now()).ok_or((400, "This code is not right. Enter the one your authenticator app shows now; its clock must be right.".to_owned()))?;
        let failed = |e: String| {
            eprintln!("error: enrolment of {name}: {e}");
            (500, "The account could not be saved. Try again, or tell the administrator.".to_owned())
        };
        let (sealed, key) = seal(&name, secret).map_err(failed)?;
        (a.sealed, a.key, a.step, a.link.used) = (Some(sealed), Some(key.clone()), step, true);
        self.put(&name, &a).map_err(failed)?;
        open.remove(&hash);
        Ok((name, key))
    }

    /// Marks the code of `step` as used; false when it, or a newer one, was used before, or when
    /// the account is another one now.
    pub fn use_code(&self, name: &str, key: &str, step: u64) -> R<bool> {
        let _files = self.lock();
        match self.get(name)? {
            Some(mut a) if a.key.as_deref() == Some(key) && step > a.step => {
                a.step = step;
                self.put(name, &a).map(|_| true)
            }
            _ => Ok(false),
        }
    }
}

fn hash(token: &str) -> String {
    crate::proposals::sha256_hex(token.as_bytes())
}

/// As the Team page of the desktop app shows a key.
pub fn fingerprint(key: &str) -> String {
    tether_trust::key_from_b64(key).map(|k| tether_trust::team::fingerprint(&k)).unwrap_or_default()
}

// ---- the command line: asks the running service, so that only it changes accounts and writes the log ----

pub fn run_dir() -> PathBuf {
    service::folder("RUNTIME_DIRECTORY", "/run/tether-manage")
}

pub fn ask(what: &str, name: &str) -> R<()> {
    let dir = run_dir();
    let no = |e: std::io::Error| format!("The service does not answer ({}: {e}). Is it running, and are you root?", dir.display());
    let key = std::fs::read_to_string(dir.join("admin.key")).map_err(no)?;
    let mut s = std::os::unix::net::UnixStream::connect(dir.join("admin.sock")).map_err(no)?;
    writeln!(s, "{}", json!({"key": key, "do": what, "name": name})).map_err(no)?;
    // Longer than one waits for a password that is being calculated.
    s.set_read_timeout(Some(std::time::Duration::from_secs(60))).map_err(no)?;
    let mut line = String::new();
    BufReader::new(s.take(1 << 20)).read_line(&mut line).map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock => "The service did not answer within a minute. Restarting it (systemctl restart tether-manage) signs everybody out; then try again.".into(),
        _ => no(e),
    })?;
    let v: Value = serde_json::from_str(&line).map_err(|_| "The service sent no answer.".to_owned())?;
    match v["error"].as_str() {
        Some(e) => Err(e.to_owned()),
        None => {
            println!("{}", v["text"].as_str().unwrap_or(""));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 appendix B (SHA-1), its last six digits; RFC 4648 base32.
    #[test]
    fn codes_and_secrets_are_what_authenticator_apps_expect() {
        let secret = b"12345678901234567890";
        for (t, code) in [(59, "287082"), (1_111_111_109, "081804"), (1_111_111_111, "050471"), (1_234_567_890, "005924"), (2_000_000_000, "279037"), (20_000_000_000, "353130")] {
            assert_eq!(code_at(secret, t / STEP), code);
            assert_eq!(step_of(secret, &format!("{} {}", &code[..3], &code[3..]), t), Some(t / STEP));
            assert_eq!(step_of(secret, code, t + 60), None, "one step late at most");
        }
        assert_eq!((base32(b"foobar"), base32(b"foob"), base32(secret).len()), ("MZXW6YTBOI".into(), "MZXW6YQ".into(), 32));
    }

    #[test]
    fn links_and_codes_are_for_one_use() {
        let dir = std::env::temp_dir().join(format!("tether-manage-accounts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = Accounts::new(dir.clone());
        for bad in ["", "Anna", "../x", ".x", "a b", &"a".repeat(33)] {
            assert!(a.link(bad, false).is_err(), "{bad}");
        }
        assert!(a.link("anna", true).is_err(), "nothing to reset");
        let token = a.link("anna", false).unwrap();
        assert!(a.link("anna", false).is_err());
        assert_eq!(a.begin("x").unwrap_err().0, 404);
        assert_eq!(a.finish(&token, "a long password", "000000", |_, _| unreachable!()).unwrap_err().0, 400, "the link was not opened");
        let secret = a.begin(&token).unwrap()["secret"].as_str().unwrap().to_owned();
        let raw = a.lock().values().next().unwrap().clone();
        assert_eq!(base32(&raw), secret);
        let code = code_at(&raw, now() / STEP);
        assert_eq!(a.finish(&token, "short", &code, |_, _| unreachable!()).unwrap_err().0, 400);
        let (name, key) = a.finish(&token, "a long password", &code, |_, s| seal("a long password", s)).unwrap();
        assert_eq!(name, "anna");
        for r in [a.begin(&token).unwrap_err(), a.finish(&token, "a long password", &code, |_, _| unreachable!()).unwrap_err()] {
            assert_eq!(r.0, 410, "used");
        }

        let acc = a.get("anna").unwrap().unwrap();
        let sealed = acc.sealed.clone().unwrap();
        assert!(open(&sealed, "another password", &code).unwrap().is_none());
        assert!(open(&nobody(), "a long password", &code).unwrap().is_none());
        let next = now() / STEP + 1;
        let (k, step) = open(&sealed, "a long password", &code_at(&raw, next)).unwrap().unwrap();
        assert_eq!((tether_trust::key_to_b64(&k.verifying_key()), step), (key.clone(), next));
        assert!(!a.use_code("anna", &key, acc.step).unwrap(), "the code of the enrolment");
        assert!(a.use_code("anna", &key, next).unwrap());
        assert!(!a.use_code("anna", &key, next).unwrap(), "twice");
        // Neither the key, the secret, the password nor the token is in the file.
        let file = std::fs::read_to_string(dir.join("anna.json")).unwrap();
        for s in [B64.encode(k.to_bytes()), B64.encode(&raw), secret, "a long password".into(), token] {
            assert!(!file.contains(&s));
        }

        // A reset takes the key away at once and keeps the folder; a link lives 24 hours.
        let token = a.link("anna", true).unwrap();
        let mut again = a.get("anna").unwrap().unwrap();
        assert!(again.sealed.is_none() && again.key.is_none() && again.id == acc.id);
        assert!(!a.use_code("anna", &key, next + 9).unwrap());
        again.link.expires = now();
        a.put("anna", &again).unwrap();
        assert_eq!(a.begin(&token).unwrap_err().0, 410);
        a.remove("anna").unwrap();
        assert!(a.remove("anna").is_err() && a.get("anna").unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
