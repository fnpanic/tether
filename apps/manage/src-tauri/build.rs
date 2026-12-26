include!("../../build_common.rs");

/// The page files of the service (`npm run build:service`: apps/manage/dist-service) as a table in
/// the program. A release build without them, or without the licence page they link to, fails.
fn pages() {
    let root = std::path::Path::new("../dist-service").to_path_buf();
    println!("cargo:rerun-if-changed=../dist-service");
    println!("cargo:rerun-if-changed=build.rs");
    let release = std::env::var("PROFILE").is_ok_and(|p| p == "release");
    for f in ["index.html", "third-party.html"] {
        assert!(!release || root.join(f).is_file(), "the service's pages are missing (dist-service/{f}): run npm run build:service in apps/manage first");
    }
    let (mut folders, mut files) = (vec![root.clone()], Vec::new());
    while let Some(d) = folders.pop() {
        for p in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() { folders.push(p) } else { files.push(p) }
        }
    }
    files.sort();
    let mut table = String::from("pub const PAGES: &[(&str, &[u8])] = &[\n");
    for p in files {
        let name = p.strip_prefix(&root).unwrap().to_str().expect("a page file's name").replace('\\', "/");
        let full = p.canonicalize().unwrap();
        table += &format!("    ({:?}, include_bytes!({:?})),\n", format!("/{name}"), full);
    }
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("pages.rs"), table + "];\n").unwrap();
}

fn main() {
    // The desktop's sign-in module (src/oidc.rs, included with #[path]) builds its Manage variant.
    println!("cargo:rustc-check-cfg=cfg(tether_manage)");
    println!("cargo:rustc-cfg=tether_manage");
    // Sources shared with other programs cannot see this crate's features.
    println!("cargo:rustc-check-cfg=cfg(tether_service)");
    assert!(cfg!(feature = "desktop") != cfg!(feature = "service"), "build either the desktop app (default) or the service: --no-default-features --features service");
    if cfg!(feature = "service") {
        // Processes, Landlock and the log's file functions are Linux's.
        assert_eq!(std::env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("linux"), "the service runs on Linux only");
        println!("cargo:rustc-cfg=tether_service");
        pages();
    }
    system_dlls_only();
    source_link();
    #[cfg(feature = "desktop")]
    tauri_build::build()
}
