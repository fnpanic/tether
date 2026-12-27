//! Tether: input from a remote session never reaches Tether's own windows on this computer (the
//! incoming-connection window, TetherQS, the main window, Tether Manage). Only the person at the
//! computer can use them, so a technician cannot grant themselves permissions, approve consent
//! prompts or change settings.
//!
//! The checks run where input is injected (`input_service`, also inside the elevated portable
//! service), per event: a button press or wheel over a Tether window is dropped together with its
//! release; keys are dropped while a Tether window is in the foreground, except what is needed to
//! leave it (modifiers on their own, Alt+Tab, Win+Tab, Cmd+Tab). Pointer moves always pass. A lone
//! Alt release on a Tether window gets a masking key first, so Windows' menu mode never stalls it.
//! Local (physical) input never comes through here.

use crate::input::{MOUSE_TYPE_DOWN, MOUSE_TYPE_TRACKPAD, MOUSE_TYPE_UP, MOUSE_TYPE_WHEEL};
use base::message_proto::{key_event, ControlKey, KeyEvent, KeyboardMode};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

/// Shown to the technician (at most every few seconds) when something was dropped.
pub const NOTICE: &str =
    "The Tether window on the remote computer can only be used by the person at that computer.";

/// Buttons pressed over a Tether window; their release is dropped too.
static SWALLOWED: Mutex<i32> = Mutex::new(0);
/// Alt / Win / Cmd held by remote input (bit 0 Alt, bit 1 Win/Cmd), for Alt+Tab and friends.
static HELD: AtomicU8 = AtomicU8::new(0);

/// Whether a remote mouse event may be injected. Call right before injecting it.
pub fn mouse_allowed(evt_type: i32, buttons: i32) -> bool {
    let allowed = mouse_step(&mut SWALLOWED.lock().unwrap(), evt_type, buttons, over_own_window);
    if !allowed {
        hbb_common::log::debug!("remote mouse event on a Tether window dropped");
    }
    allowed
}

/// Alt is down and no other key reached a window since (see `alt_alone_step`).
static ALT_ALONE: AtomicBool = AtomicBool::new(false);

/// Whether a remote key event may be injected. Call right before injecting it.
pub fn key_allowed(evt: &KeyEvent) -> bool {
    let allowed = key_step(&HELD, evt, foreground_is_own);
    if alt_alone_step(&ALT_ALONE, evt, allowed, foreground_is_own) {
        os::menu_mask();
    }
    allowed
}

/// True when this Alt release ends a lone Alt press on a Tether window (e.g. Alt+F4 with F4
/// dropped). Windows would then put the window into keyboard menu mode and its WebView stalls
/// until the next key or click; a masking key right before the release prevents that.
fn alt_alone_step(alone: &AtomicBool, evt: &KeyEvent, allowed: bool, foreground_own: impl FnOnce() -> bool) -> bool {
    let down = evt.down || evt.press;
    if switch_modifier_bit(evt) == Some(1) {
        if down {
            alone.store(true, Ordering::Relaxed);
            return false;
        }
        return alone.swap(false, Ordering::Relaxed) && foreground_own();
    }
    // Any other key that reaches a window (Tab of Alt+Tab, Shift, ...) means no menu mode.
    if allowed && down {
        alone.store(false, Ordering::Relaxed);
    }
    false
}

/// Touch zoom (Ctrl+wheel) over a Tether window.
pub fn scale_allowed() -> bool {
    !over_own_window()
}

/// For the technician notice only (no state change): would this event be dropped?
pub fn would_drop_mouse(evt_type: i32) -> bool {
    if evt_type != MOUSE_TYPE_DOWN {
        return false;
    }
    // macOS injects on the main queue: look where the moves queued before this click put the pointer.
    #[cfg(target_os = "macos")]
    return super::input_service::in_input_order(over_own_window);
    #[cfg(not(target_os = "macos"))]
    over_own_window()
}

pub fn would_drop_key(evt: &KeyEvent) -> bool {
    (evt.down || evt.press) && !is_exit_key(evt, HELD.load(Ordering::Relaxed) != 0) && foreground_is_own()
}

fn mouse_step(swallowed: &mut i32, evt_type: i32, buttons: i32, over: impl FnOnce() -> bool) -> bool {
    match evt_type {
        MOUSE_TYPE_DOWN => {
            if over() {
                *swallowed |= buttons;
                false
            } else {
                *swallowed &= !buttons;
                true
            }
        }
        // A release whose press was injected always passes, so no button stays stuck.
        MOUSE_TYPE_UP => {
            let drop = *swallowed & buttons != 0;
            *swallowed &= !buttons;
            !drop
        }
        MOUSE_TYPE_WHEEL | MOUSE_TYPE_TRACKPAD => !over(),
        _ => true,
    }
}

fn key_step(held: &AtomicU8, evt: &KeyEvent, foreground_own: impl FnOnce() -> bool) -> bool {
    let down = evt.down || evt.press;
    if let Some(bit) = switch_modifier_bit(evt) {
        if down {
            held.fetch_or(bit, Ordering::Relaxed);
        } else {
            held.fetch_and(!bit, Ordering::Relaxed);
        }
    }
    is_exit_key(evt, held.load(Ordering::Relaxed) != 0) || !foreground_own()
}

/// Alt (1) or Win/Cmd (2) pressed or released by this event.
fn switch_modifier_bit(evt: &KeyEvent) -> Option<u8> {
    match &evt.union {
        Some(key_event::Union::ControlKey(ck)) => match ck.enum_value_or(ControlKey::Unknown) {
            ControlKey::Alt | ControlKey::RAlt => Some(1),
            ControlKey::Meta | ControlKey::RWin => Some(2),
            _ => None,
        },
        Some(key_event::Union::Chr(code)) if !is_legacy(evt) => {
            match crate::keyboard::keycode_to_rdev_key(*code) {
                rdev::Key::Alt | rdev::Key::AltGr => Some(1),
                rdev::Key::MetaLeft | rdev::Key::MetaRight => Some(2),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_legacy(evt: &KeyEvent) -> bool {
    evt.mode.enum_value_or(KeyboardMode::Legacy) == KeyboardMode::Legacy
}

/// Keys that may reach a Tether window: what it takes to leave it, nothing that types or
/// activates anything (Enter, Space, Esc, letters, Alt+F4, Cmd+Q are all dropped).
fn is_exit_key(evt: &KeyEvent, switch_held: bool) -> bool {
    let switch = switch_held
        || evt.modifiers.iter().any(|m| {
            matches!(
                m.enum_value_or(ControlKey::Unknown),
                ControlKey::Alt | ControlKey::RAlt | ControlKey::Meta | ControlKey::RWin
            )
        });
    match &evt.union {
        Some(key_event::Union::ControlKey(ck)) => {
            let ck = ck.enum_value_or(ControlKey::Unknown);
            match ck {
                ControlKey::Alt
                | ControlKey::RAlt
                | ControlKey::Shift
                | ControlKey::RShift
                | ControlKey::Control
                | ControlKey::RControl
                | ControlKey::Meta
                | ControlKey::RWin
                // Handled by the system, never by the window in front.
                | ControlKey::CtrlAltDel
                | ControlKey::LockScreen => true,
                ControlKey::Tab => switch,
                _ => false,
            }
        }
        Some(key_event::Union::Chr(code)) if !is_legacy(evt) => {
            match crate::keyboard::keycode_to_rdev_key(*code) {
                rdev::Key::Alt
                | rdev::Key::AltGr
                | rdev::Key::ShiftLeft
                | rdev::Key::ShiftRight
                | rdev::Key::ControlLeft
                | rdev::Key::ControlRight
                | rdev::Key::MetaLeft
                | rdev::Key::MetaRight => true,
                rdev::Key::Tab => switch,
                _ => false,
            }
        }
        _ => false,
    }
}

fn over_own_window() -> bool {
    is_own_pid(os::pid_at_cursor())
}

fn foreground_is_own() -> bool {
    is_own_pid(os::foreground_pid())
}

/// Tether process = same executable as this one, or any `tether*` executable (TetherQS next to an
/// installed Tether, Tether Manage). Cached briefly per PID: clicks and keys come in bursts.
fn is_own_pid(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    static CACHE: Mutex<Option<HashMap<u32, (bool, Instant)>>> = Mutex::new(None);
    const TTL: Duration = Duration::from_secs(2); // short: PIDs get reused
    let mut cache = CACHE.lock().unwrap();
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some((own, at)) = cache.get(&pid) {
        if at.elapsed() < TTL {
            return *own;
        }
    }
    let own = os::exe_of(pid).map_or(false, |exe| {
        is_own_exe(&exe)
            // WebView2 popups (dropdowns, context menus) belong to the browser process that the
            // Tether process started.
            || (os::is_webview_host(&exe)
                && os::parent_pid(pid)
                    .and_then(os::exe_of)
                    .map_or(false, |p| is_own_exe(&p)))
    });
    if cache.len() > 256 {
        cache.clear();
    }
    cache.insert(pid, (own, Instant::now()));
    own
}

fn is_own_exe(exe: &Path) -> bool {
    static ME: Mutex<Option<Option<PathBuf>>> = Mutex::new(None);
    let me = ME
        .lock()
        .unwrap()
        .get_or_insert_with(|| std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()))
        .clone();
    let canon = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    if me.map_or(false, |me| same_path(&me, &canon)) {
        return true;
    }
    exe.file_stem()
        .and_then(|s| s.to_str())
        .map_or(false, |s| s.to_lowercase().starts_with("tether"))
}

fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// File transfer must not read or change Tether's own configuration (ID key pair, password,
/// permissions) or installation. `path` is a peer supplied path on this computer.
pub fn is_protected_path(path: &str) -> bool {
    let Some(lower) = parts(Path::new(path)) else {
        return true;
    };
    // Config dirs: %APPDATA%\Tether*, also for the service (ServiceProfiles\LocalService\AppData\
    // Roaming\Tether) and TetherQS (Tether-QS); macOS ~/Library/Preferences/app.tether.* and
    // /var/root/Library/Preferences/...
    let config = lower
        .windows(2)
        .any(|w| (w[0] == "roaming" || w[0] == "preferences") && is_config_name(&w[1]));
    if config {
        return true;
    }
    // This process's config dir wherever it is (a redirected AppData is not called Roaming), and
    // the installation.
    [Some(own_config_root()), install_root()].into_iter().flatten().any(|root| {
        let root = parts(&root).unwrap_or_default();
        !root.is_empty() && lower.starts_with(&root)
    })
}

/// A folder with Tether's configuration (with `install`: or its installation) somewhere below it.
/// Reading it recursively would take those files along, renaming or removing it would move them.
/// Listing such a folder (the home folder, AppData) is fine and not checked with this.
pub fn holds_protected(path: &str, install: bool) -> bool {
    let Some(lower) = parts(Path::new(path)) else {
        return true;
    };
    config_roots()
        .into_iter()
        .chain(install.then(install_root).flatten())
        .any(|root| {
            let root = parts(&root).unwrap_or_default();
            root.len() > lower.len() && root.starts_with(&lower)
        })
}

fn is_config_name(lower_name: &str) -> bool {
    ["tether", "app.tether", "net.tether"].iter().any(|p| lower_name.starts_with(p))
}

/// The resolved path as lower case components, to compare whatever the spelling. None: a path
/// that reaches this computer's drives by a name that hides which folder it is (one of its own
/// shares, a device path); it cannot be checked, so the callers refuse it.
fn parts(p: &Path) -> Option<Vec<String>> {
    let full = resolve(p);
    #[cfg(windows)]
    let full = by_drive(full)?;
    Some(
        full.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect(),
    )
}

/// `\\localhost\C$\Users` is `C:\Users`: this computer's administrative drive shares become the
/// drive. Shares of other computers stay as they are.
#[cfg(windows)]
fn by_drive(full: PathBuf) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let mut rest = full.components();
    let Some(Component::Prefix(prefix)) = rest.next() else {
        return Some(full); // relative and not existing
    };
    let (server, share) = match prefix.kind() {
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => return Some(full),
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            (server.to_string_lossy().into_owned(), share.to_string_lossy().into_owned())
        }
        _ => return None,
    };
    if !is_this_computer(&server) {
        return Some(full);
    }
    let drive = match share.as_bytes() {
        [letter, b'$'] if letter.is_ascii_alphabetic() => *letter as char,
        _ => return None,
    };
    let mut local = PathBuf::from(format!("{drive}:\\"));
    local.extend(rest.filter(|c| matches!(c, Component::Normal(_))));
    by_drive(resolve(&local))
}

/// Whether a share's server name means this computer: localhost, its own names and aliases, and
/// every address it has (only an own address can be bound).
#[cfg(windows)]
fn is_this_computer(server: &str) -> bool {
    use std::net::{IpAddr, ToSocketAddrs, UdpSocket};
    let server = server.to_lowercase();
    // UNC spelling of an IPv6 address: `--1.ipv6-literal.net`, `s` for the `%` of a zone.
    let host = match server.strip_suffix(".ipv6-literal.net") {
        Some(v6) => v6.replace('-', ":").replace('s', "%"),
        None => server,
    };
    let own_name = |name: String| host.split('.').next() == Some(name.to_lowercase().as_str());
    if host == "localhost" || std::env::var("COMPUTERNAME").map_or(false, own_name) {
        return true;
    }
    // Link-local IPv6 cannot be bound without its zone: taken as own, to be on the safe side.
    let own = |ip: IpAddr| {
        ip.is_loopback()
            || matches!(ip, IpAddr::V6(a) if a.segments()[0] & 0xffc0 == 0xfe80)
            || UdpSocket::bind((ip, 0)).is_ok()
    };
    match host.split('%').next().unwrap_or_default().parse::<IpAddr>() {
        Ok(ip) => own(ip),
        Err(_) => (host.as_str(), 0).to_socket_addrs().map_or(false, |mut a| a.any(|a| own(a.ip()))),
    }
}

/// Windows: %APPDATA%\Tether (above `config`); macOS: ~/Library/Preferences/app.tether.*.
fn own_config_root() -> PathBuf {
    let mut dir = hbb_common::config::Config::path("");
    if cfg!(windows) {
        dir.pop();
    }
    dir
}

/// The installation: Program Files\Tether (installed) or the .app bundle; for a portable exe
/// (TetherQS in Downloads) only the exe itself.
fn install_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).ok()?;
    let bundle = exe.ancestors().find(|a| a.extension().map_or(false, |e| e == "app"));
    Some(match bundle {
        Some(b) => b.to_path_buf(),
        None if crate::platform::is_installed() => exe.parent().map(Path::to_path_buf).unwrap_or(exe.clone()),
        None => exe.clone(),
    })
}

/// The config folders of every account on this computer: this process's, each user's and the
/// service's (the process serving a session is not always the user whose files are asked for).
fn config_roots() -> Vec<PathBuf> {
    // (folder of the user profiles, the service's profile, from a profile to its config folders)
    #[cfg(windows)]
    let (users, service, sub) = (
        std::env::var_os("PUBLIC")
            .map(PathBuf::from)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| r"C:\Users".into()),
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
            .join(r"ServiceProfiles\LocalService"),
        r"AppData\Roaming",
    );
    #[cfg(not(windows))]
    let (users, service, sub) = (PathBuf::from("/Users"), PathBuf::from("/var/root"), "Library/Preferences");
    let mut roots = vec![own_config_root()];
    let profiles = std::fs::read_dir(users).into_iter().flatten().flatten().map(|e| e.path());
    for profile in profiles.chain([service]) {
        for e in std::fs::read_dir(profile.join(sub)).into_iter().flatten().flatten() {
            if is_config_name(&e.file_name().to_string_lossy().to_lowercase()) {
                roots.push(e.path());
            }
        }
    }
    roots
}

/// Absolute path with `..` and links resolved as far as the path exists (a file to be created
/// does not exist yet).
fn resolve(p: &Path) -> PathBuf {
    let mut lexical = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                lexical.pop();
            }
            std::path::Component::CurDir => {}
            c => lexical.push(c),
        }
    }
    let mut existing = lexical.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(c) = existing.canonicalize() {
            let mut out = c;
            for r in rest.iter().rev() {
                out.push(r);
            }
            return out;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return lexical,
        }
    }
}

#[cfg(windows)]
mod os {
    use std::path::{Path, PathBuf};
    use winapi::{
        shared::windef::{HWND, POINT},
        um::winuser::{GetAncestor, GetForegroundWindow, GetWindowThreadProcessId, WindowFromPoint, GA_ROOTOWNER},
    };

    unsafe fn pid_of(w: HWND) -> u32 {
        if w.is_null() {
            return 0;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(w, &mut pid);
        pid
    }

    pub fn pid_at_cursor() -> u32 {
        // A SYSTEM process must be on the input desktop to see its windows.
        crate::platform::windows::try_change_desktop();
        let Some((x, y)) = crate::platform::windows::get_cursor_pos() else {
            return 0;
        };
        unsafe {
            let w = WindowFromPoint(POINT { x, y });
            if w.is_null() {
                return 0;
            }
            // Parents and owners: WebView2 content windows belong to msedgewebview2.exe.
            pid_of(GetAncestor(w, GA_ROOTOWNER))
        }
    }

    pub fn foreground_pid() -> u32 {
        crate::platform::windows::try_change_desktop();
        unsafe { pid_of(GetForegroundWindow()) }
    }

    /// VK 0xE8 is unassigned: the window sees a key between Alt down and up, nothing else happens
    /// (AutoHotkey's menu mask key).
    pub fn menu_mask() {
        use winapi::um::winuser::{keybd_event, KEYEVENTF_KEYUP};
        unsafe {
            keybd_event(0xE8, 0, 0, 0);
            keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
        }
    }

    pub fn exe_of(pid: u32) -> Option<PathBuf> {
        crate::platform::windows::get_process_executable_path(pid).ok()
    }

    pub fn is_webview_host(exe: &Path) -> bool {
        exe.file_name()
            .map_or(false, |n| n.to_string_lossy().eq_ignore_ascii_case("msedgewebview2.exe"))
    }

    pub fn parent_pid(pid: u32) -> Option<u32> {
        use windows::Win32::{
            Foundation::CloseHandle,
            System::Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
        };
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let mut e = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut found = None;
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                if e.th32ProcessID == pid {
                    found = Some(e.th32ParentProcessID);
                    break;
                }
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
            found
        }
    }
}

#[cfg(target_os = "macos")]
mod os {
    use cocoa::{
        base::{id, nil},
        foundation::NSString,
    };
    use core_foundation::array::{CFArrayGetCount, CFArrayGetValueAtIndex};
    use core_graphics::{
        display::{
            kCGNullWindowID, kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly,
            CGWindowListCopyWindowInfo,
        },
        window::{kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerPID},
    };
    use objc::{class, msg_send, sel, sel_impl};
    use std::path::{Path, PathBuf};

    const DOCK: &str = "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock";

    unsafe fn num(dict: id, key: id) -> Option<f64> {
        let v: id = msg_send![dict, objectForKey: key];
        if v == nil {
            return None;
        }
        Some(msg_send![v, doubleValue])
    }

    /// Owner of the frontmost on-screen window under the pointer (CoreGraphics global
    /// coordinates, top-left origin, like the window bounds).
    pub fn pid_at_cursor() -> u32 {
        let Some((x, y)) = crate::get_cursor_pos() else {
            return 0;
        };
        let (x, y) = (x as f64, y as f64);
        unsafe {
            let list = CGWindowListCopyWindowInfo(
                kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
                kCGNullWindowID,
            );
            if list.is_null() {
                return 0;
            }
            let keys: [id; 4] = ["X", "Y", "Width", "Height"].map(|k| NSString::alloc(nil).init_str(k));
            let mut pid = 0u32;
            for i in 0..CFArrayGetCount(list) {
                let w: id = CFArrayGetValueAtIndex(list, i) as _;
                // Below normal windows (desktop) or invisible overlays: not what a click hits.
                if num(w, kCGWindowLayer as id).unwrap_or(0.) < 0. || num(w, kCGWindowAlpha as id).unwrap_or(1.) <= 0. {
                    continue;
                }
                let b: id = msg_send![w, objectForKey: kCGWindowBounds as id];
                if b == nil {
                    continue;
                }
                let (Some(bx), Some(by), Some(bw), Some(bh)) =
                    (num(b, keys[0]), num(b, keys[1]), num(b, keys[2]), num(b, keys[3]))
                else {
                    continue;
                };
                if x >= bx && x < bx + bw && y >= by && y < by + bh {
                    pid = num(w, kCGWindowOwnerPID as id).unwrap_or(0.) as u32;
                    // The Dock's window covers the whole screen above normal windows; clicks
                    // outside the Dock itself go through to the window below.
                    if exe_of(pid).map_or(false, |e| e == Path::new(DOCK)) {
                        pid = 0;
                        continue;
                    }
                    break;
                }
            }
            for k in keys {
                let _: () = msg_send![k, release];
            }
            core_foundation::base::CFRelease(list as _);
            pid
        }
    }

    pub fn foreground_pid() -> u32 {
        unsafe {
            let ws: id = msg_send![class!(NSWorkspace), sharedWorkspace];
            let app: id = msg_send![ws, frontmostApplication];
            if app == nil {
                return 0;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            let pid = pid.max(0) as u32;
            // Tether stays the active app after it minimizes its windows for a session; keys then
            // reach no Tether window and must pass.
            if pid != 0 && !has_window_on_screen(pid) {
                return 0;
            }
            pid
        }
    }

    /// An on-screen window of `pid` that takes keys: normal or floating level, not the menu-bar
    /// status item (level 25) or other system levels, visible and not a 1x1 helper.
    fn has_window_on_screen(pid: u32) -> bool {
        unsafe {
            let list = CGWindowListCopyWindowInfo(
                kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
                kCGNullWindowID,
            );
            if list.is_null() {
                return true;
            }
            let keys: [id; 2] = ["Width", "Height"].map(|k| NSString::alloc(nil).init_str(k));
            let mut found = false;
            for i in 0..CFArrayGetCount(list) {
                let w: id = CFArrayGetValueAtIndex(list, i) as _;
                if num(w, kCGWindowOwnerPID as id).unwrap_or(0.) as u32 != pid {
                    continue;
                }
                let layer = num(w, kCGWindowLayer as id).unwrap_or(0.);
                if !(0. ..20.).contains(&layer) || num(w, kCGWindowAlpha as id).unwrap_or(1.) <= 0. {
                    continue;
                }
                let b: id = msg_send![w, objectForKey: kCGWindowBounds as id];
                if b != nil && num(b, keys[0]).unwrap_or(0.) > 1. && num(b, keys[1]).unwrap_or(0.) > 1. {
                    found = true;
                    break;
                }
            }
            for k in keys {
                let _: () = msg_send![k, release];
            }
            core_foundation::base::CFRelease(list as _);
            found
        }
    }

    pub fn exe_of(pid: u32) -> Option<PathBuf> {
        use hbb_common::libc;
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid as _, buf.as_mut_ptr() as _, buf.len() as _) };
        if n <= 0 {
            return None;
        }
        buf.truncate(n as usize);
        Some(PathBuf::from(String::from_utf8_lossy(&buf).into_owned()))
    }

    pub fn is_webview_host(_exe: &Path) -> bool {
        false // WKWebView menus belong to the app process itself
    }

    pub fn menu_mask() {} // a lone Option press does nothing on macOS

    pub fn parent_pid(_pid: u32) -> Option<u32> {
        None
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod os {
    use std::path::{Path, PathBuf};
    pub fn pid_at_cursor() -> u32 {
        0
    }
    pub fn foreground_pid() -> u32 {
        0
    }
    pub fn exe_of(_pid: u32) -> Option<PathBuf> {
        None
    }
    pub fn is_webview_host(_exe: &Path) -> bool {
        false
    }
    pub fn parent_pid(_pid: u32) -> Option<u32> {
        None
    }
    pub fn menu_mask() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{MOUSE_BUTTON_LEFT, MOUSE_BUTTON_RIGHT, MOUSE_TYPE_MOVE};

    #[test]
    fn swallowed_press_drops_its_release_only() {
        let mut s = 0;
        assert!(!mouse_step(&mut s, MOUSE_TYPE_DOWN, MOUSE_BUTTON_LEFT, || true));
        assert!(mouse_step(&mut s, MOUSE_TYPE_MOVE, 0, || panic!("moves are not checked")));
        // Released elsewhere: still dropped, it was never pressed.
        assert!(!mouse_step(&mut s, MOUSE_TYPE_UP, MOUSE_BUTTON_LEFT, || false));
        assert_eq!(s, 0);
        // Pressed outside, released over Tether: passes so the button does not stick.
        assert!(mouse_step(&mut s, MOUSE_TYPE_DOWN, MOUSE_BUTTON_LEFT, || false));
        assert!(mouse_step(&mut s, MOUSE_TYPE_UP, MOUSE_BUTTON_LEFT, || true));
        // Buttons are tracked separately.
        assert!(!mouse_step(&mut s, MOUSE_TYPE_DOWN, MOUSE_BUTTON_RIGHT, || true));
        assert!(mouse_step(&mut s, MOUSE_TYPE_DOWN, MOUSE_BUTTON_LEFT, || false));
        assert!(mouse_step(&mut s, MOUSE_TYPE_UP, MOUSE_BUTTON_LEFT, || true));
        assert!(!mouse_step(&mut s, MOUSE_TYPE_UP, MOUSE_BUTTON_RIGHT, || false));
        assert!(!mouse_step(&mut s, MOUSE_TYPE_WHEEL, 0, || true));
        assert!(mouse_step(&mut s, MOUSE_TYPE_WHEEL, 0, || false));
    }

    fn ck(k: ControlKey, down: bool, mods: &[ControlKey]) -> KeyEvent {
        let mut e = KeyEvent::new();
        e.set_control_key(k);
        e.down = down;
        e.modifiers = mods.iter().map(|m| (*m).into()).collect();
        e
    }

    fn chr(c: u32, down: bool) -> KeyEvent {
        let mut e = KeyEvent::new();
        e.set_chr(c);
        e.down = down;
        e
    }

    #[test]
    fn keys_on_tether_window() {
        let held = AtomicU8::new(0);
        let own = || true;
        for k in [ControlKey::Return, ControlKey::Space, ControlKey::Escape, ControlKey::F4, ControlKey::Tab, ControlKey::Delete] {
            assert!(!key_step(&held, &ck(k, true, &[]), own), "{k:?}");
        }
        // Alt+F4 / Alt+Space would close or open the window menu.
        assert!(!key_step(&held, &ck(ControlKey::F4, true, &[ControlKey::Alt]), own));
        assert!(!key_step(&held, &ck(ControlKey::Space, true, &[ControlKey::Alt]), own));
        assert!(!key_step(&held, &chr('a' as u32, true), own));
        let mut seq = KeyEvent::new();
        seq.set_seq("hello\n".into());
        seq.press = true;
        assert!(!key_step(&held, &seq, own));
        // Leaving the window works.
        assert!(key_step(&held, &ck(ControlKey::Alt, true, &[]), own));
        assert!(key_step(&held, &ck(ControlKey::Tab, true, &[]), own), "Tab while Alt is held");
        assert!(key_step(&held, &ck(ControlKey::Alt, false, &[]), own));
        assert!(!key_step(&held, &ck(ControlKey::Tab, true, &[]), own), "Tab alone");
        assert!(key_step(&held, &ck(ControlKey::Tab, true, &[ControlKey::Meta]), own));
        assert!(key_step(&held, &ck(ControlKey::Meta, true, &[]), own));
        assert!(key_step(&held, &ck(ControlKey::CtrlAltDel, true, &[]), own));
        // Other windows get everything.
        assert!(key_step(&held, &ck(ControlKey::Return, true, &[]), || false));
        assert!(key_step(&held, &chr('a' as u32, true), || false));
    }

    #[test]
    fn lone_alt_on_tether_window_is_masked() {
        let held = AtomicU8::new(0);
        let alone = AtomicBool::new(false);
        // Runs key_step like key_allowed; returns whether the menu mask goes before this event.
        let step = |e: &KeyEvent, own: bool| {
            let allowed = key_step(&held, e, || own);
            alt_alone_step(&alone, e, allowed, || own)
        };
        let alt = |down| ck(ControlKey::Alt, down, &[]);
        // Alt+F4 on Tether: F4 dropped, so the release is masked.
        assert!(!step(&alt(true), true));
        assert!(!step(&ck(ControlKey::F4, true, &[ControlKey::Alt]), true));
        assert!(step(&alt(false), true));
        // Alt+Tab: Tab reached the system, no mask.
        assert!(!step(&alt(true), true));
        assert!(!step(&ck(ControlKey::Tab, true, &[ControlKey::Alt]), true));
        assert!(!step(&alt(false), true));
        // A lone Alt on another window keeps its normal meaning (menu bar).
        assert!(!step(&alt(true), false));
        assert!(!step(&alt(false), false));
        // Released with Tether in front after Alt+key on another window: no mask.
        assert!(!step(&alt(true), false));
        assert!(!step(&chr('d' as u32, true), false));
        assert!(!step(&alt(false), true));
    }

    #[cfg(windows)]
    #[test]
    fn map_mode_alt_tab() {
        // Map mode sends scancodes: Alt 0x38, Tab 0x0F, Enter 0x1C.
        let held = AtomicU8::new(0);
        let map = |c, down| {
            let mut e = chr(c, down);
            e.mode = KeyboardMode::Map.into();
            e
        };
        let own = || true;
        assert!(!key_step(&held, &map(0x0F, true), own));
        assert!(key_step(&held, &map(0x38, true), own));
        assert!(key_step(&held, &map(0x0F, true), own));
        assert!(!key_step(&held, &map(0x1C, true), own));
        assert!(key_step(&held, &map(0x38, false), own));
        assert!(!key_step(&held, &map(0x0F, true), own));
    }

    #[cfg(windows)]
    #[test]
    fn protected_paths() {
        let appdata = std::env::var("APPDATA").unwrap();
        assert!(is_protected_path(&format!("{appdata}\\Tether\\config\\Tether2.toml")));
        assert!(is_protected_path(&format!("{appdata}\\TETHER-QS\\config")));
        assert!(is_protected_path(&format!("{appdata}\\foo\\..\\Tether\\config\\x.toml")));
        assert!(is_protected_path(
            "C:\\Windows\\ServiceProfiles\\LocalService\\AppData\\Roaming\\Tether\\config\\Tether.toml"
        ));
        assert!(is_protected_path(std::env::current_exe().unwrap().to_str().unwrap()));
        assert!(!is_protected_path(&format!("{appdata}\\Notepad\\x.txt")));
        assert!(!is_protected_path("C:\\Users\\Public\\Documents\\tether.txt"));
        // The same folders through this computer's own shares.
        for server in own_servers() {
            assert!(is_protected_path(&unc(&server, &format!("{appdata}\\Tether\\config\\Tether.toml"))), "{server}");
            assert!(is_protected_path(&unc(&server, std::env::current_exe().unwrap().to_str().unwrap())), "{server}");
            assert!(!is_protected_path(&unc(&server, &format!("{appdata}\\Notepad\\x.txt"))), "{server}");
            // A share that is not a drive hides the folder: refused.
            assert!(is_protected_path(&format!("\\\\{server}\\Users\\Public\\x.txt")), "{server}");
        }
        assert_eq!(by_drive(PathBuf::from("\\\\?\\GLOBALROOT\\Device\\x")), None, "a device path");
        // Another computer's share is none of this (no access to it here: `resolve` would wait).
        assert!(!is_this_computer("192.0.2.1"));
        let remote = PathBuf::from("\\\\192.0.2.1\\C$\\Users");
        assert_eq!(by_drive(remote.clone()), Some(remote));
    }

    /// `C:\x` as `\\server\C$\x`.
    #[cfg(windows)]
    fn unc(server: &str, path: &str) -> String {
        format!("\\\\{server}\\{}${}", &path[..1], &path[2..])
    }

    #[cfg(windows)]
    fn own_servers() -> Vec<String> {
        let name = std::env::var("COMPUTERNAME").unwrap();
        vec!["localhost".into(), "LOCALHOST".into(), "127.0.0.1".into(), "127.9.9.9".into(), "--1.ipv6-literal.net".into(), name]
    }

    #[cfg(windows)]
    #[test]
    fn folders_above_protected_ones() {
        // This process's config dir counts whatever it and the folder above it are called.
        let own = own_config_root();
        let s = |p: &Path| p.to_str().unwrap().to_owned();
        assert!(is_protected_path(&s(&own)), "the folder itself");
        assert!(is_protected_path(&s(&own.join("config").join("x.toml"))), "a child");
        assert!(is_protected_path(&s(&own).to_uppercase()));
        let above = own.parent().unwrap();
        for dir in [above, above.parent().unwrap(), above.ancestors().last().unwrap()] {
            assert!(holds_protected(&s(dir), false), "{dir:?}");
            assert!(holds_protected(&s(dir).to_uppercase(), false), "{dir:?}");
            assert!(holds_protected(&format!("{}\\.", s(dir)), false), "{dir:?}");
            assert!(!is_protected_path(&s(dir)), "listing {dir:?} stays possible");
            for server in own_servers() {
                assert!(holds_protected(&unc(&server, &s(dir)), false), "{server} {dir:?}");
            }
        }
        assert!(holds_protected("\\\\localhost\\Users", false), "a share that is not a drive");
        // A sibling, and a file: nothing below them.
        let sibling = std::env::temp_dir();
        assert!(!holds_protected(&s(&sibling), true));
        assert!(!is_protected_path(&s(&sibling)));
        let exe = std::env::current_exe().unwrap();
        assert!(!holds_protected(&s(&exe), true));
        // The folder with the installation: only where the installation matters (rename, remove).
        let build = exe.parent().unwrap().parent().unwrap();
        assert!(holds_protected(&s(build), true));
        assert!(!holds_protected(&s(build), false));
    }
}
