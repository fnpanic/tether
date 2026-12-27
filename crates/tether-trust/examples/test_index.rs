//! Test helper for updates without Tether Manage and without the real keys (docs/unattended.md,
//! "Testing the updates"): test keys and a signed release index for a local web server. Only a build
//! made with these public keys and debug assertions (`TETHER_DEV_API`) reads it.
//!
//! `cargo run --example test_index -- keys <dir>`
//!   creates `<dir>/test-admin.key` and `<dir>/test-updater.key` (no passphrase) if missing and
//!   prints the two build variables.
//! `cargo run --example test_index -- publish <dir> <platform> <file> <version> [option…]`
//!   signs `<file>` for the technician app and writes `<dir>/www/download/stable/…` with the next
//!   serial. Platform: windows-x86_64 or darwin-universal. Options: `halted`, `expired`,
//!   `ramp` (nobody reached yet), `corrupt` (the served file differs from the signed one),
//!   `quick` (for TetherQS instead of the technician app), `forced` (installs by itself).
//! `cargo run --example test_index -- access <dir> <draft.json>`
//!   prints the signed access list for this `access::Draft` (`PUT /api/admin/access`).

use std::{collections::BTreeMap, path::Path};

use tether_trust::{
    envelope, key_to_b64,
    release::{self, Entry, Index, Rollout},
    SigningKey,
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["keys", dir] => {
            let (admin, updater) = keys(Path::new(dir));
            println!("TETHER_ADMIN_PUB_KEY={}", key_to_b64(&admin.verifying_key()));
            println!("TETHER_UPDATER_PUB_KEY={}", encode(&updater.pk.to_box().unwrap().to_string()));
        }
        ["publish", dir, platform, file, version, options @ ..] => publish(Path::new(dir), platform, Path::new(file), version, options),
        ["access", dir, draft] => {
            let d: tether_trust::access::Draft = serde_json::from_slice(&std::fs::read(draft).unwrap()).unwrap();
            println!("{}", String::from_utf8(d.sign(&keys(Path::new(dir)).0).unwrap()).unwrap());
        }
        _ => {
            eprintln!("usage: test_index access <dir> <draft.json> | keys <dir> | publish <dir> <platform> <file> <version> [halted|expired|ramp|corrupt|quick|forced]");
            std::process::exit(2);
        }
    }
}

fn encode(text: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(text)
}

fn keys(dir: &Path) -> (SigningKey, minisign::KeyPair) {
    std::fs::create_dir_all(dir).unwrap();
    let (a, u) = (dir.join("test-admin.key"), dir.join("test-updater.key"));
    let admin = match std::fs::read(&a) {
        Ok(b) => SigningKey::from_bytes(&b.try_into().expect("32 bytes")),
        Err(_) => {
            let k = tether_trust::generate_key();
            std::fs::write(&a, k.to_bytes()).unwrap();
            k
        }
    };
    let updater = match std::fs::read(&u) {
        Ok(b) => {
            let sk = minisign::SecretKey::from_bytes(&b).unwrap();
            minisign::KeyPair { pk: minisign::PublicKey::from_secret_key(&sk).unwrap(), sk }
        }
        Err(_) => {
            let k = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
            std::fs::write(&u, k.sk.to_bytes()).unwrap();
            k
        }
    };
    (admin, updater)
}

fn publish(dir: &Path, platform: &str, file: &Path, version: &str, options: &[&str]) {
    let has = |o: &str| options.contains(&o);
    assert!(options.iter().all(|o| ["halted", "expired", "ramp", "corrupt", "quick", "forced"].contains(o)), "unknown option");
    let (admin, updater) = keys(dir);
    let name = match platform {
        release::WINDOWS if has("quick") => format!("TetherQS-{version}.exe"),
        release::MAC if has("quick") => format!("TetherQS-{version}-universal.zip"),
        release::WINDOWS => format!("Tether_{version}_x64-setup.exe"),
        release::MAC => format!("Tether_{version}_universal.app.tar.gz"),
        _ => panic!("unknown platform {platform}"),
    };
    let mut bytes = std::fs::read(file).expect("read the file");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let comment = format!("timestamp:{now}\tfile:{name}\tversion:{version}");
    let sig = minisign::sign(None, &updater.sk, &bytes[..], Some(&comment), None).unwrap().to_string();
    let app = format!("{}/{platform}", if has("quick") { "customer" } else { "technician" });
    let www = dir.join("www/download/stable");
    let index = www.join(release::INDEX_FILE);
    let serial = std::fs::read(&index).ok().and_then(|raw| Index::open(&raw, &[admin.verifying_key()], "stable").ok()).map_or(1, |i| i.serial + 1);
    let entry = Entry {
        version: version.into(),
        notes: "test".into(),
        file: name.clone(),
        size: bytes.len() as u64,
        sha256: release::sha256_hex(&bytes),
        signature: encode(&sig),
        urls: vec![format!("https://{{relay}}/download/stable/{app}/{name}")],
        halted: has("halted"),
        forced: has("forced"),
        rollout: if has("ramp") { Rollout { start: now + 86_400, steps: vec![(0, 100)] } } else { Rollout { start: 0, steps: release::RAMP_NOW.to_vec() } },
        ..Default::default()
    };
    let ix = Index {
        kind: release::INDEX_TYPE.into(),
        channel: "stable".into(),
        serial,
        issued: now - 7200,
        expires: if has("expired") { now - 3600 } else { now + release::EXPIRY_SECS },
        releases: BTreeMap::from([(app.clone(), entry)]),
    };
    ix.validate().expect("valid index");
    std::fs::create_dir_all(www.join(&app)).unwrap();
    if has("corrupt") {
        bytes[0] ^= 1;
    }
    std::fs::write(www.join(&app).join(&name), bytes).unwrap();
    let doc = envelope::sign(&serde_json::to_vec(&ix).unwrap(), &admin);
    std::fs::write(&index, serde_json::to_vec(&doc).unwrap()).unwrap();
    println!("serial {serial}: {name} {} in {}", options.join(" "), www.display());
}
