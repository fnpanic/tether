#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]
//! TetherQS: portable customer module. Same core as the technician app, incoming sessions only,
//! no installation, no service, no tray. The host server and the connection manager both run in
//! this one process (see app.rs).

#[path = "../../../desktop/src-tauri/src/access.rs"]
mod access;
#[cfg(windows)]
mod after_restart;
mod agent;
#[path = "../../../desktop/src-tauri/src/agent_elevated.rs"]
mod agent_elevated;
mod app;
mod commands;
mod custom;
mod diag;
#[path = "../../../desktop/src-tauri/src/diag_bundle.rs"]
mod diag_bundle;
#[path = "../../../desktop/src-tauri/src/documents.rs"]
mod documents;
#[cfg(windows)]
mod instance;
mod invite;
mod lang;
#[path = "../../../desktop/src-tauri/src/mac_menu.rs"]
mod mac_menu;
#[path = "../../../desktop/src-tauri/src/netpolicy.rs"]
mod netpolicy;
mod policy;
#[path = "../../../desktop/src-tauri/src/proxy.rs"]
mod proxy;
mod security;
mod sink;
mod update;

use std::{
    path::Path,
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

use hbb_common::config::{Config, LocalConfig};
use librustdesk::core_main::{core_main, CoreMainAction};

use lang::{both, Both};

/// Config, logs and IPC names live under this name: `%APPDATA%\Tether-QS`, separate from an
/// installed technician app.
pub const APP_NAME: &str = "Tether-QS";
/// Windows inbound firewall rule an administrator creates by hand to let TetherQS accept LAN
/// connections (docs/policy.md `network.direct`); without it TetherQS stays relay-only and never
/// prompts. Never change it.
const FIREWALL_RULE: &str = "Tether QS";
/// macOS config folder prefix (`~/Library/Preferences/app.tether.Tether-QS`), as in the technician app.
#[cfg(target_os = "macos")]
const ORG: &str = "app.tether";
const HANDOFF: &str = "handoff.json";
/// Read by the core at startup: start the elevated portable service (UAC prompt).
const PRE_ELEVATE: &str = "pre-elevate-service";
/// Mixed into the MAC-derived ID (hbb_common `Config::auto_id_from_mac`), on Windows together with the
/// user (instance.rs); never change it.
const ID_SALT: u64 = u64::from_le_bytes(*b"TetherQS");

/// Windows: libraries loaded later by name also come from System32 only, not from the folder of the
/// exe or the current one (those it is linked to: apps/build_common.rs). The core does the same,
/// but later and in release builds only.
#[cfg(windows)]
fn system_dlls_only() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetDefaultDllDirectories(flags: u32) -> i32;
    }
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

fn main() -> ExitCode {
    #[cfg(windows)]
    system_dlls_only();
    #[cfg(windows)]
    if let Some(code) = after_restart::signed_in() {
        return code;
    }
    *hbb_common::config::APP_NAME.write().unwrap() = APP_NAME.to_owned();
    // Debug builds: a separate identity (config, logs, IPC) for tests, as the technician app's TETHER_PROFILE.
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var("TETHER_PROFILE").ok().filter(|p| !p.is_empty()) {
        *hbb_common::config::APP_NAME.write().unwrap() = format!("{APP_NAME}-{p}");
    }
    #[cfg(target_os = "macos")]
    {
        *hbb_common::config::ORG.write().unwrap() = ORG.to_owned();
    }
    // Its own ID: the technician app on the same machine derives the same one from the MAC address,
    // and two apps registering one ID take it from each other (docs/quick-support.md).
    #[cfg(windows)]
    let salt = instance::scope(ID_SALT);
    // shortcut: two users of one Mac still get the same ID, as before; mix in the user there too when
    // somebody runs TetherQS in two accounts at once.
    #[cfg(not(windows))]
    let salt = ID_SALT;
    hbb_common::config::AUTO_ID_SALT.store(salt, std::sync::atomic::Ordering::Relaxed);
    custom::load();
    if std::env::args().nth(1).as_deref() == Some("--print-custom-profile") {
        return if custom::print_status() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    security::apply_policy();
    netpolicy::apply(|| policy::base_url().unwrap_or_else(|| "https://example.com".into()) + "/", false);
    policy::load_cached();
    // Who may connect here. Without it the core refuses every session.
    librustdesk::ui::access::set_check(access::check);
    update::load_cached();
    // A technician's health agent request in a session: the elevated path (spec 11). Without a
    // handler the core answers "not-supported".
    if agent_elevated::BUILD {
        librustdesk::ui::agent::set_handler(agent::host_agent);
    }
    if std::env::args().nth(1).as_deref() == Some("--diagnostics") {
        // Same archive as the technician app's `--diagnostics` (docs/troubleshooting.md).
        let Some(out) = std::env::args().nth(2) else {
            eprintln!("usage: TetherQS --diagnostics <out.zip>");
            return ExitCode::FAILURE;
        };
        return match diag::export_to(Path::new(&out)) {
            Ok(()) => {
                println!("wrote {out}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("diagnostics: {e}");
                ExitCode::FAILURE
            }
        };
    }

    if std::env::args().nth(1).as_deref() == Some("--diag-upload") {
        // Help › Send to support without the window (docs/troubleshooting.md).
        let Some(code) = std::env::args().nth(2) else {
            eprintln!("usage: TetherQS --diag-upload <code>");
            return ExitCode::FAILURE;
        };
        return match diag::upload(&code) {
            Ok(()) => {
                println!("sent");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("diagnostics: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let mut moved_from = None;
    let mut invitation = None;
    if std::env::args().len() == 1 {
        #[cfg(windows)]
        if tauri::webview_version().is_err() {
            webview2_missing();
            return ExitCode::FAILURE;
        }
        // Not on a relaunch (update, admin access): that one promises the ID the customer already
        // gave out, unless another user has it too. The next plain start moves it.
        let relaunched = Config::path(HANDOFF).exists();
        invitation = take_handoff();
        #[cfg(windows)]
        {
            let (go, old) = instance::start(relaunched);
            if !go {
                return ExitCode::FAILURE;
            }
            moved_from = old;
            after_restart::ready();
        }
        #[cfg(not(windows))]
        if !relaunched {
            moved_from = Config::separate_auto_id(false);
        }
    }

    let code = match core_main() {
        Some(CoreMainAction::StartUi(args)) => {
            if let Some(old) = moved_from {
                hbb_common::log::info!("id {old} is the technician app's or another user's on this machine, moved to {}", Config::get_id());
            }
            // The core has read it; a later normal start must not prompt for UAC again.
            if LocalConfig::get_option(PRE_ELEVATE) == "Y" {
                LocalConfig::set_option(PRE_ELEVATE.into(), String::new());
            }
            match invitation {
                Some(code) => invite::taken_over(&code),
                None => invite::from_file(&std::env::current_exe().unwrap_or_default().to_string_lossy()),
            }
            app::run(args);
            ExitCode::SUCCESS
        }
        Some(CoreMainAction::ExitFailure(err)) => {
            hbb_common::log::error!("Command failed: {err}");
            ExitCode::FAILURE
        }
        None => ExitCode::SUCCESS,
    };
    librustdesk::common::global_clean();
    code
}

/// One restart at a time (update, admin access), held from the file swap until it is undone.
static RELAUNCH: Mutex<()> = Mutex::new(());
/// The window is closing: no restart begins, and one that waits for the new program gives up.
static LEAVING: AtomicBool = AtomicBool::new(false);

pub fn one_relaunch() -> Result<MutexGuard<'static, ()>, Both> {
    RELAUNCH.try_lock().ok().filter(|_| !LEAVING.load(SeqCst)).ok_or_else(|| both!("TetherQS is already restarting.", "TetherQS startet bereits neu."))
}

/// Before this process ends (window closed, Windows signs off): a restart that still waits for the new
/// program is undone, so the customer keeps the program that works.
/// shortcut: a killed process or a power cut in these seconds leaves the working one as `.old`, record the swap on disk when that happens in practice.
pub fn leave() {
    LEAVING.store(true, SeqCst);
    drop(RELAUNCH.lock());
    #[cfg(windows)]
    after_restart::leaving();
}

/// Start a new instance of `exe` that takes over from this one (same one-time password, so the
/// technician reconnects with what they have), optionally elevating via the core's portable
/// service. Exits this process once the new one took over; until then this one keeps running, so a
/// program that is blocked, damaged or crashes at its start leaves the customer with a working one.
/// `_one`: from [`one_relaunch`].
pub fn relaunch(exe: &Path, elevate: bool, _one: &MutexGuard<()>) -> Result<(), Both> {
    let handoff = Config::path(HANDOFF);
    let h = serde_json::json!({
        "pid": std::process::id(),
        "password": hbb_common::password_security::temporary_password(),
        "at": unix_now(),
        "invitation": invite::hand_over(),
    });
    std::fs::write(&handoff, h.to_string()).map_err(|e| e.to_string())?;
    if elevate {
        LocalConfig::set_option(PRE_ELEVATE.into(), "Y".into());
    }
    let started = std::process::Command::new(exe).spawn().map_err(|e| Both::from(e.to_string())).and_then(|c| took_over(c, &handoff, TAKE_OVER, &LEAVING));
    if let Err(e) = started {
        let _ = std::fs::remove_file(&handoff);
        LocalConfig::set_option(PRE_ELEVATE.into(), String::new());
        return Err(both!("could not restart: {e}", "TetherQS konnte nicht neu starten: {e}", e = e));
    }
    std::process::exit(0);
}

/// A virus scanner may hold a new exe back for a while. Below the 60 s a hand-over is valid.
const TAKE_OVER: Duration = Duration::from_secs(45);

/// Wait until `child` took the hand-over: [`take_handoff`] of every version deletes the file first,
/// before it waits for this process to end. One that ends or hangs before that is stopped, also when
/// this process is `leaving`.
fn took_over(mut child: std::process::Child, handoff: &Path, limit: Duration, leaving: &AtomicBool) -> Result<(), Both> {
    let end = Instant::now() + limit;
    loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(both!("the program ended at once ({s})", "das Programm wurde sofort wieder beendet ({s})", s = s));
        }
        if !handoff.exists() {
            return Ok(());
        }
        let left = leaving.load(SeqCst);
        if left || Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            if left {
                return Err(both!("TetherQS was closed", "TetherQS wurde geschlossen"));
            }
            return Err(both!("no answer within {n} s", "keine Antwort innerhalb von {n} s", n = limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Second half of [`relaunch`]: wait for the old process to release the IPC names, keep its password.
/// The code of the invitation it worked with, if any.
fn take_handoff() -> Option<String> {
    let path = Config::path(HANDOFF);
    let raw = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let h = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
    if unix_now().saturating_sub(h["at"].as_u64().unwrap_or(0)) > 60 {
        return None;
    }
    if let Some(pid) = h["pid"].as_u64() {
        wait_for_exit(pid as u32);
    }
    if let Some(pw) = h["password"].as_str().filter(|p| !p.is_empty() && p.len() <= 64) {
        *hbb_common::password_security::TEMPORARY_PASSWORD.write().unwrap() = pw.to_owned();
    }
    h["invitation"].as_str().map(str::to_owned)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(windows)]
fn wait_for_exit(pid: u32) {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, 15_000);
            CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
fn wait_for_exit(_pid: u32) {
    std::thread::sleep(std::time::Duration::from_secs(2));
}

/// Before there is a window, or when it cannot go on.
#[cfg(windows)]
pub fn message_box(text: &Both) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_SETFOREGROUND};
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    unsafe { MessageBoxW(std::ptr::null_mut(), w(text.shown()).as_ptr(), w("TetherQS").as_ptr(), MB_ICONWARNING | MB_SETFOREGROUND) };
}

/// Portable exe, no installer to bring the runtime: explain instead of crashing.
#[cfg(windows)]
fn webview2_missing() {
    use windows_sys::Win32::UI::{
        Shell::ShellExecuteW,
        WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONWARNING, MB_YESNO, SW_SHOWNORMAL},
    };
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let text = both!(
        "TetherQS needs the Microsoft Edge WebView2 Runtime, which is not installed on this computer.\n\n\
        Open the download page now? Install the \"Evergreen Bootstrapper\", then start TetherQS again.\n\n\
        https://go.microsoft.com/fwlink/p/?LinkId=2124703",
        "TetherQS braucht die Microsoft Edge WebView2 Runtime. Sie ist auf diesem Computer nicht installiert.\n\n\
        Möchten Sie jetzt die Download-Seite öffnen? Installieren Sie dort den „Evergreen Bootstrapper“ und starten Sie TetherQS dann erneut.\n\n\
        https://go.microsoft.com/fwlink/p/?LinkId=2124703",
    );
    let text = w(text.shown());
    let title = w("TetherQS");
    unsafe {
        if MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING) == IDYES {
            let url = w("https://go.microsoft.com/fwlink/p/?LinkId=2124703");
            ShellExecuteW(std::ptr::null_mut(), w("open").as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// The new program must take the hand-over; one that ends or hangs before is reported and stopped.
    #[test]
    fn a_new_program_that_does_not_take_over_is_reported() {
        let file = std::env::temp_dir().join(format!("tetherqs-handoff-test-{}", std::process::id()));
        std::fs::write(&file, b"{}").unwrap();
        let cmd = |args: &[&str]| std::process::Command::new("cmd").arg("/c").args(args).stdout(std::process::Stdio::null()).spawn().unwrap();
        let (stay, leaving) = (AtomicBool::new(false), AtomicBool::new(true));
        let e = took_over(cmd(&["exit", "3"]), &file, Duration::from_secs(20), &stay).unwrap_err();
        assert!(e.en.contains("ended at once"), "{e}");
        let t = Instant::now();
        let e = took_over(cmd(&["ping", "-n", "5", "127.0.0.1"]), &file, Duration::from_millis(300), &stay).unwrap_err();
        assert!(e.en.contains("no answer") && t.elapsed() < Duration::from_secs(10), "{e}");
        let t = Instant::now();
        let e = took_over(cmd(&["ping", "-n", "30", "127.0.0.1"]), &file, Duration::from_secs(25), &leaving).unwrap_err();
        assert!(e.en.contains("was closed") && t.elapsed() < Duration::from_secs(10), "{e}");
        std::fs::remove_file(&file).unwrap();
        let mut c = cmd(&["ping", "-n", "3", "127.0.0.1"]);
        assert!(c.try_wait().unwrap().is_none());
        assert_eq!(took_over(c, &file, Duration::from_secs(20), &stay), Ok(()));
    }

    /// A second click starts no second program, and the end of this one waits until a restart is undone.
    #[test]
    fn one_restart_at_a_time_and_none_while_closing() {
        let one = one_relaunch().unwrap();
        assert!(one_relaunch().is_err());
        let end = std::thread::spawn(leave);
        std::thread::sleep(Duration::from_millis(300));
        assert!(LEAVING.load(SeqCst) && !end.is_finished());
        drop(one);
        end.join().unwrap();
        assert!(one_relaunch().is_err());
        LEAVING.store(false, SeqCst);
        assert!(one_relaunch().is_ok());
    }
}
