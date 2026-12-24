include!("../../build_common.rs");

fn main() {
    system_dlls_only();
    source_link();
    tauri_build::build()
}
