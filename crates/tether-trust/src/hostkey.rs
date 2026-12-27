//! Admin-signed reset of a host's key at hbbs: lets one device take the ID of a known one
//! (docs/encryption.md, W8). Signed like the policy ([`envelope`]), posted to every relay
//! (`POST /api/admin/host-keys`); hbbs verifies it itself. It fits one key on one machine, so it
//! needs no expiry; the newest `at` per ID wins, which also closes the way back for the older one.

use crate::envelope;
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

pub const KIND: &str = "host-key-reset";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostKeyReset {
    pub kind: String,
    /// Tether ID, by hbbs's rule: 6 to 16 of `A-Z a-z 0-9 _ -`.
    pub id: String,
    /// The device code (`hbb_common::device_code`: SHA-256 over key and machine uuid), lowercase hex.
    pub device: String,
    /// Unix seconds of the signature.
    pub at: u64,
}

impl HostKeyReset {
    pub fn new(id: &str, device: &str, at: u64) -> Result<Self, String> {
        let r = Self { kind: KIND.into(), id: id.into(), device: device.into(), at };
        r.validate()?;
        Ok(r)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.kind != KIND {
            return Err("not a host key reset".into());
        }
        if !(6..=16).contains(&self.id.len()) || !self.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err("bad id".into());
        }
        if self.device.len() != 64 || !self.device.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err("bad device code".into());
        }
        if self.at == 0 {
            return Err("bad time".into());
        }
        Ok(())
    }

    /// Verify a signed document against the admin keys and parse it.
    pub fn open(raw: &[u8], admin: &[VerifyingKey]) -> Result<Self, String> {
        let r: Self = serde_json::from_slice(&envelope::open_json(raw, admin)?).map_err(|e| format!("invalid host key reset: {e}"))?;
        r.validate()?;
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The document hbbs opens in its own test (vendor/rustdesk-server/src/host_keys.rs).
    const SIGNED: &str = r#"{"payload":"eyJraW5kIjoiaG9zdC1rZXktcmVzZXQiLCJpZCI6IjEyMzQ1Njc4OSIsImRldmljZSI6ImM2Y2E3OGQ1MzBlZWQ1Y2JiMDVlZGI3YzZlNjM4MzcxOWUyNzdhOTllNWI1MWEwMzg0MDJmMjMwZTI3YzhiOWYiLCJhdCI6MTgwMDAwMDAwMH0=","sig":"883Y2yFlTFH0zm7kR1IvCGEGwF1EUtFIyb7E8fcGrYInq8HVrLqTJgc7X6vukLlmwYfZzIRcqc0r9pifYRKnCA==","key":"6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw="}"#;

    #[test]
    fn signed_reset_opens_and_nothing_else_does() {
        let k = crate::SigningKey::from_bytes(&[7; 32]);
        let code = "c6ca78d530eed5cbb05edb7c6e6383719e277a99e5b51a038402f230e27c8b9f";
        let r = HostKeyReset::new("123456789", code, 1_800_000_000).unwrap();
        let open = |payload: &str| HostKeyReset::open(&serde_json::to_vec(&envelope::sign(payload.as_bytes(), &k)).unwrap(), &[k.verifying_key()]);
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::to_string(&envelope::sign(json.as_bytes(), &k)).unwrap(), SIGNED);
        assert_eq!(open(&json).unwrap(), r);
        assert!(HostKeyReset::open(SIGNED.as_bytes(), &[crate::generate_key().verifying_key()]).is_err());
        for (from, to) in [("host-key-reset", "policy"), ("123456789", "12345"), ("123456789", "1234 6789"), ("c6ca", "C6CA"), ("c6ca", "c6c"), ("1800000000", "0"), ("}", r#","x":1}"#)] {
            assert!(open(&json.replace(from, to)).is_err(), "{to}");
        }
    }
}
