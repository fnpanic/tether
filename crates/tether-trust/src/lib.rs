//! Trust primitives shared by Tether's technician app, customer module, management app and the
//! relay API (`tether-api`). See `docs/api.md` for the wire contract.
//!
//! - [`access`]: signed access list (which technician may connect to which computers), the proof.
//! - [`envelope`]: Ed25519-signed documents (policy bundles). Signed over the exact payload bytes,
//!   so no JSON canonicalisation is needed.
//! - [`reqauth`]: signed admin requests (management app → relay API).
//! - [`policy`]: policy bundle, feature registry, resolution into effective settings.
//! - [`version`]: version ordering for update enforcement.
//! - [`hostkey`]: signed reset of a host's key at hbbs (a reinstalled device gets its ID back).
//! - [`invite`]: invitation links: the code, its hash, the claim TetherQS signs.
//! - [`custom`]: signed custom TetherQS apps (trailer appended to the exe, distribution tokens).
//! - [`release`]: signed release index, rollout, artifact binding (docs/update-design.md).
//! - [`serverkeys`]: signed list of accepted server keys (server key rotation).
//! - [`status`]: device status enrollment token and report types (device-status agent → relay).
//! - [`team`]: team roster (technician keys for `/api/team/*`) and key fingerprints.

pub mod access;
pub mod custom;
pub mod envelope;
pub mod hostkey;
pub mod invite;
pub mod policy;
pub mod release;
pub mod relays;
pub mod reqauth;
pub mod serverkeys;
pub mod status;
pub mod team;
pub mod version;

pub use ed25519_dalek::{SigningKey, VerifyingKey};

use base64::{engine::general_purpose::STANDARD as B64, Engine};

/// A character that is not shown as itself: control characters, format characters (Unicode Cf:
/// bidi overrides and isolates, zero-width, soft hyphen) and line/paragraph separators (Zl, Zp).
/// Text that a person reviews before it is signed (team names, sign-in settings, policy text)
/// refuses them, so a value cannot read as another one (the policy's three prose texts allow the joiners
/// U+200C and U+200D, which some scripts need). Cf as of Unicode 15.1.
pub fn hidden_char(c: char) -> bool {
    c.is_control() || matches!(c as u32, 0xad | 0x600..=0x605 | 0x61c | 0x6dd | 0x70f | 0x890..=0x891 | 0x8e2 | 0x180e | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x2064 | 0x2066..=0x206f | 0xfeff | 0xfff9..=0xfffb | 0x110bd | 0x110cd | 0x13430..=0x1343f | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0001 | 0xe0020..=0xe007f)
}

/// Base64 (standard, padded) of a public key: the form used in env vars and documents.
pub fn key_to_b64(k: &VerifyingKey) -> String {
    B64.encode(k.as_bytes())
}

/// Parse a base64 Ed25519 public key (`TETHER_ADMIN_PUB_KEY`).
pub fn key_from_b64(s: &str) -> Result<VerifyingKey, String> {
    let raw = B64.decode(s.trim()).map_err(|e| format!("bad key encoding: {e}"))?;
    key_from_bytes(&raw)
}

/// Parse the 32 bytes of an Ed25519 public key.
pub fn key_from_bytes(raw: &[u8]) -> Result<VerifyingKey, String> {
    let arr: [u8; 32] = raw.try_into().map_err(|_| "key must be 32 bytes".to_owned())?;
    let key = VerifyingKey::from_bytes(&arr).map_err(|e| format!("bad key: {e}"))?;
    // A small-order key (the identity point …) has signatures that fit any message.
    if key.is_weak() {
        return Err("bad key: weak (small-order) key".into());
    }
    Ok(key)
}

/// A fresh random admin signing key (management app first run).
pub fn generate_key() -> SigningKey {
    SigningKey::generate(&mut rand_core::OsRng)
}

/// Read a response body of at most `limit` bytes: stops after `limit + 1` bytes and fails, so an
/// oversized (or endless) answer never ends up in memory as a whole.
pub fn read_limited(r: impl std::io::Read, limit: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut out = Vec::new();
    r.take(limit as u64 + 1).read_to_end(&mut out).map_err(|e| format!("offline: {e}"))?;
    if out.len() > limit {
        return Err(format!("the answer is larger than {limit} bytes"));
    }
    Ok(out)
}

/// Write via a per-process temp file + rename: readers (and other process roles) never see a
/// half-written file. Synced before the rename: after a power loss the name must not point at an
/// empty file.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    std::fs::File::create(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, data).and_then(|_| f.sync_all())).and_then(|_| std::fs::rename(&tmp, path))
}

pub(crate) fn b64() -> &'static base64::engine::GeneralPurpose {
    &B64
}

#[cfg(test)]
mod tests {
    #[test]
    fn weak_keys_are_refused() {
        assert!(super::key_from_b64("AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=").unwrap_err().contains("weak"));
        let k = super::generate_key().verifying_key();
        assert_eq!(super::key_from_b64(&super::key_to_b64(&k)).unwrap(), k);
    }

    #[test]
    fn read_limited_stops_after_the_limit() {
        assert_eq!(super::read_limited(&b"abcd"[..], 4).unwrap(), b"abcd");
        assert!(super::read_limited(&b"abcde"[..], 4).is_err());
        // An endless body: only limit + 1 bytes are read before the error.
        assert!(super::read_limited(std::io::repeat(b'x'), 16 * 1024).is_err());
    }
}
