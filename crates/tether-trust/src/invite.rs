//! Invitation links (docs/invitations.md): a random code that is the link's fragment, part of the
//! downloaded file's name and what the customer can type, all in one. The relay keeps only
//! [`hash`]; TetherQS reports in with the code and a signature of its Tether ID's identity key.
//! An invitation carries no password and no right: it only saves reading out the ID.

use crate::{SigningKey, VerifyingKey};
use base64::Engine;
use ed25519_dalek::{Signature, Signer};
use rand_core::RngCore;
use sha2::{Digest, Sha256};

/// 32 characters, none that is read as another one (no I, O, 0, 1): 12 of them are 60 bits.
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const LEN: usize = 12;
/// How a TetherQS downloaded from an invitation page is called: `TetherQS-K7Q2-M9XD-4HPB.exe`.
const FILE_PREFIX: &str = "TetherQS-";

/// A fresh code, 12 characters without hyphens.
pub fn new_code() -> String {
    let mut b = [0u8; LEN];
    rand_core::OsRng.fill_bytes(&mut b);
    b.iter().map(|x| ALPHABET[(x & 31) as usize] as char).collect()
}

/// `K7Q2M9XD4HPB` → `K7Q2-M9XD-4HPB`.
pub fn shown(code: &str) -> String {
    code.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c)).collect::<Vec<_>>().join("-")
}

/// A code as typed or pasted (lower case, spaces, any hyphen, or the whole link), or `None`.
pub fn parse(s: &str) -> Option<String> {
    let s = s.rsplit('#').next().unwrap_or(s);
    if s.len() > 100 {
        return None;
    }
    let c: String = s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '\u{2010}'..='\u{2015}')).collect::<String>().to_ascii_uppercase();
    (c.len() == LEN && c.bytes().all(|b| ALPHABET.contains(&b))).then_some(c)
}

/// The code at the start of `s` in the form the page writes, and what follows it.
fn leading(s: &str) -> Option<(String, &str)> {
    let (c, rest) = (s.get(..LEN + 2)?, &s[LEN + 2..]);
    let form = c.bytes().enumerate().all(|(i, b)| (b == b'-') == (i == 4 || i == 9));
    (form && !rest.starts_with(|c: char| c.is_alphanumeric())).then(|| parse(c)).flatten().map(|c| (c, rest))
}

/// The code in a TetherQS file name or path, also with what browsers add (`… (1).exe`, `…-1.exe`).
pub fn in_file_name(path: &str) -> Option<String> {
    let name = path.rsplit(['/', '\\']).next()?;
    if !name.get(..FILE_PREFIX.len())?.eq_ignore_ascii_case(FILE_PREFIX) {
        return None;
    }
    let (code, rest) = leading(&name[FILE_PREFIX.len()..])?;
    rest.to_ascii_lowercase().ends_with(".exe").then_some(code)
}

/// `s` with every code after `TetherQS-` replaced: program paths go into logs.
pub fn mask(s: &str) -> String {
    let (mut out, mut at) = (String::with_capacity(s.len()), 0);
    for (i, p) in s.to_ascii_lowercase().match_indices("tetherqs-") {
        let code = i + p.len();
        if leading(&s[code..]).is_some() {
            out.push_str(&s[at..code]);
            out.push_str("<code>");
            at = code + LEN + 2;
        }
    }
    out + &s[at..]
}

/// What the relay stores of a code (as [`parse`] gives it): lower-case hex.
pub fn hash(code: &str) -> String {
    hex(&Sha256::new().chain_update(b"tether-invite-v1\0").chain_update(code).finalize())
}

/// A public key as the invitation's fingerprint: the whole key, lower-case hex. A session window's
/// fingerprint (`pk_to_fingerprint` in the core) is the same with spaces; `team::fingerprint` is not.
pub fn fingerprint(key: &VerifyingKey) -> String {
    hex(key.as_bytes())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What a TetherQS says about its computer when it takes an invitation.
#[derive(Debug, Clone, Copy)]
pub struct Claim<'a> {
    /// [`hash`] of the code.
    pub hash: &'a str,
    pub tether_id: &'a str,
    pub name: &'a str,
    pub os: &'a str,
    pub version: &'a str,
}

impl Claim<'_> {
    fn message(&self) -> Vec<u8> {
        let mut m = b"tether-invite-claim-v1\0".to_vec();
        for f in [self.hash, self.tether_id, self.name, self.os, self.version] {
            m.extend((f.len() as u32).to_be_bytes());
            m.extend(f.as_bytes());
        }
        m
    }

    /// Standard base64 of the signature by the identity key (`seed`: its first 32 bytes) of the
    /// Tether ID. No nonce: the hash is known to one relay only and can be claimed once.
    pub fn sign(&self, seed: &[u8; 32]) -> String {
        crate::b64().encode(SigningKey::from_bytes(seed).sign(&self.message()).to_bytes())
    }

    pub fn verify(&self, key: &VerifyingKey, proof: &str) -> bool {
        let sig = crate::b64().decode(proof).ok().and_then(|b| Signature::from_slice(&b).ok());
        sig.is_some_and(|s| key.verify_strict(&self.message(), &s).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: &str = "K7Q2M9XD4HPB";

    #[test]
    fn codes_are_read_as_people_write_them() {
        let c = new_code();
        assert_eq!(parse(&shown(&c)).as_deref(), Some(c.as_str()));
        assert_ne!(c, new_code());
        for s in ["K7Q2-M9XD-4HPB", " k7q2 m9xd 4hpb ", "K7Q2\u{2013}M9XD\u{2013}4HPB", "https://r.example/q/i#K7Q2-M9XD-4HPB"] {
            assert_eq!(parse(s).as_deref(), Some(C), "{s}");
        }
        // Too short, too long, characters no code has.
        for s in ["", "K7Q2-M9XD-4HP", "K7Q2-M9XD-4HPBB", "K7Q2-M9XD-4HP0", "K7Q2-M9XD-4HPI", "K7Q2-M9XD-4HPÄ"] {
            assert_eq!(parse(s), None, "{s}");
        }
    }

    #[test]
    fn codes_in_file_names() {
        for s in [
            "TetherQS-K7Q2-M9XD-4HPB.exe",
            r"C:\Users\Anna\Downloads\TetherQS-K7Q2-M9XD-4HPB (1).exe",
            "/home/a/tetherqs-k7q2-m9xd-4hpb-1.exe",
            "TetherQS-K7Q2-M9XD-4HPB(2).EXE",
            "TetherQS-K7Q2-M9XD-4HPB - Kopie.exe",
        ] {
            assert_eq!(in_file_name(s).as_deref(), Some(C), "{s}");
        }
        for s in [
            "TetherQS.exe",
            "TetherQS-0.7.1.exe",
            "TetherQS-0.7.1-setup-file.exe",
            "Muster-Support.exe",
            "K7Q2-M9XD-4HPB.exe",
            "TetherQS-K7Q2M9XD4HPB.exe",
            "TetherQS-K7Q2-M9XD-4HPBC.exe",
            "TetherQS-K7Q2-M9XD-4HP0.exe",
            "TetherQS-K7Q2-M9XD-4HPB.txt",
            r"C:\TetherQS-K7Q2-M9XD-4HPB\TetherQS.exe",
            "TetherQS-K7Q2-M9XD-4HÄB.exe",
            "",
        ] {
            assert_eq!(in_file_name(s), None, "{s}");
        }
    }

    #[test]
    fn log_lines_lose_the_code_and_nothing_else() {
        assert_eq!(mask(r"starting C:\D\TetherQS-K7Q2-M9XD-4HPB (1).exe, TetherQS-0.7.1.exe"), r"starting C:\D\TetherQS-<code> (1).exe, TetherQS-0.7.1.exe");
        assert_eq!(mask("tetherqs-k7q2-m9xd-4hpb.exe.old ä TetherQS-"), "tetherqs-<code>.exe.old ä TetherQS-");
        let uuid = "id 3f2a9c4e-ab2c-4d5e-9f7a-0123456789ab";
        assert_eq!(mask(uuid), uuid);
    }

    #[test]
    fn a_claim_is_bound_to_every_field_and_the_key() {
        let k = crate::generate_key();
        let h = hash(C);
        assert_eq!(h.len(), 64);
        let c = Claim { hash: &h, tether_id: "123456789", name: "ANNA-PC", os: "Windows 11", version: "0.7.1" };
        let p = c.sign(&k.to_bytes());
        assert!(c.verify(&k.verifying_key(), &p));
        assert!(!c.verify(&crate::generate_key().verifying_key(), &p));
        let other = hash("K7Q2M9XD4HPC");
        for x in [
            Claim { hash: &other, ..c },
            Claim { tether_id: "123456780", ..c },
            Claim { name: "BEN-PC", ..c },
            // The same bytes, split differently between two fields.
            Claim { name: "ANNA-PCW", os: "indows 11", ..c },
            Claim { version: "0.7.2", ..c },
        ] {
            assert!(!x.verify(&k.verifying_key(), &p), "{x:?}");
        }
        assert!(!c.verify(&k.verifying_key(), "no base64"));
    }
}
