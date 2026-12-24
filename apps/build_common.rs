// Included by the build scripts of Tether, TetherQS and Tether Manage.

/// Windows: the DLLs the exe is linked to come from System32 only, never from the exe's own
/// folder (TetherQS runs from Downloads). Those loaded later by name: `system_dlls_only` in main.rs.
fn system_dlls_only() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}

/// AGPL: everyone who gets a build can get its source. Sets `TETHER_SOURCE_LINK` for the crate: the
/// repository at the commit being built, or the repository alone when git cannot name the commit. Build variables: `TETHER_SOURCE_URL` (your
/// own repository, for changed code), `TETHER_SOURCE_COMMIT` (source trees packed without git).
fn source_link() {
    let var = |name: &str| {
        println!("cargo:rerun-if-env-changed={name}");
        std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
    };
    // A source archive unpacked inside another repository: that one's commit is not ours.
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default().replace('\\', "/");
    let ours = |prefix: &str| prefix.starts_with("apps/") && dir.ends_with(prefix.trim_end_matches('/'));
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").args(args).output().ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&o.stdout).trim().to_owned()).filter(|s| !s.is_empty())
    };
    let url = var("TETHER_SOURCE_URL").unwrap_or_else(|| "https://github.com/fnpanic/tether".into());
    assert!(url.starts_with("https://"), "TETHER_SOURCE_URL must be an https:// address");
    let in_repo = git(&["rev-parse", "--show-prefix"]).is_some_and(|p| ours(&p));
    // Changes with every commit and checkout.
    if let Some(log) = git(&["rev-parse", "--git-path", "logs/HEAD"]).filter(|_| in_repo) {
        println!("cargo:rerun-if-changed={log}");
    }
    let link = match var("TETHER_SOURCE_COMMIT").or_else(|| git(&["rev-parse", "HEAD"]).filter(|_| in_repo)) {
        Some(commit) => format!("{}/tree/{commit}", url.trim_end_matches('/')),
        None => url,
    };
    println!("cargo:rustc-env=TETHER_SOURCE_LINK={link}");
}
