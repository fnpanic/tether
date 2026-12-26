include!("../../build_common.rs");

fn main() {
    // The desktop's sign-in module (src/oidc.rs, included with #[path]) builds its Manage variant.
    println!("cargo:rustc-check-cfg=cfg(tether_manage)");
    println!("cargo:rustc-cfg=tether_manage");
    // Sources shared with other programs cannot see this crate's features.
    println!("cargo:rustc-check-cfg=cfg(tether_service)");
    assert!(cfg!(feature = "desktop") != cfg!(feature = "service"), "build either the desktop app (default) or the service: --no-default-features --features service");
    if cfg!(feature = "service") {
        println!("cargo:rustc-cfg=tether_service");
    }
    system_dlls_only();
    source_link();
    #[cfg(feature = "desktop")]
    tauri_build::build()
}
