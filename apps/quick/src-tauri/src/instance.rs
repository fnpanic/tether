//! Several Windows users signed in to one PC (terminal server, fast user switching) each run their
//! own TetherQS: own pipe names (`IPC_SCOPE`), own ID, one running copy per user
//! (docs/quick-support.md "Several users on one PC").

use std::time::{Duration, Instant};

use hbb_common::config::{Config, APP_NAME, IPC_SCOPE, IPC_SCOPE_ARG};

use crate::{agent_elevated::win::user_sid, lang::both};

/// `base` mixed with the user: a TetherQS without a stored ID gets one of its own per Windows user.
fn user_salt(base: u64, sid: &str) -> u64 {
    sid.bytes().fold(base, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)) | 1
}

/// The user a helper process works for: the core's elevated helper runs as SYSTEM and is told.
fn scope_from(args: impl Iterator<Item = String>) -> Option<String> {
    args.filter_map(|a| a.strip_prefix(IPC_SCOPE_ARG).map(str::to_owned)).find(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// Every process role, before the config is read: pipe names for this user. Returns the ID salt.
pub fn scope(base_salt: u64) -> u64 {
    match scope_from(std::env::args()).map(Ok).unwrap_or_else(user_sid) {
        Ok(sid) => {
            let salt = user_salt(base_salt, &sid);
            *IPC_SCOPE.write().unwrap() = sid;
            salt
        }
        // The names of one computer, as before.
        Err(_) => base_salt,
    }
}

/// Take `name` for as long as this process lives; false: another process has it.
fn claim(name: &str) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, SetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS},
        System::Threading::CreateMutexW,
    };
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        SetLastError(0); // CreateMutexW does not clear it
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        match GetLastError() {
            ERROR_ALREADY_EXISTS => {
                CloseHandle(h); // else the name would outlive its owner
                false
            }
            // Another user's: this one may not open it.
            ERROR_ACCESS_DENIED => false,
            _ => true,
        }
    }
}

/// Asks until `ready` or for `limit`; whether it got ready.
fn until(limit: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    loop {
        if ready() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The hidden window of tauri-plugin-single-instance in this Windows session: a start from now on is
/// passed on to its process. The names are the plugin's, from `identifier` in tauri.conf.json.
fn window_open() -> bool {
    use windows_sys::{w, Win32::UI::WindowsAndMessaging::FindWindowW};
    unsafe { !FindWindowW(w!("net.tether.quick-sic"), w!("net.tether.quick-siw")).is_null() }
}

/// The window's process, before the core starts. False: this user's TetherQS already runs in another
/// Windows session, and the user was told. `relaunch`: after an update or for admin access, see
/// [`moves`]. The second value: the ID it moved away from.
pub fn start(relaunch: bool) -> (bool, Option<String>) {
    let app = APP_NAME.read().unwrap().clone();
    let user = IPC_SCOPE.read().unwrap().clone();
    let (here, of_user) = (format!(r"Local\{app}"), format!(r"Global\{app}-user-{user}"));
    // Started twice at once: this one waits until the other has the window the single-instance plugin
    // looks for. Else the plugin could end the one that holds these names and keep this one, without them.
    // shortcut: when the other hangs before its window, this one goes on without the names, as before.
    let mut first_here = claim(&here);
    if !first_here {
        until(Duration::from_secs(20), || {
            first_here = claim(&here); // it ended meanwhile
            first_here || window_open()
        });
    }
    // One that is just ending gives its names back one after the other.
    if !claim(&of_user) && !(first_here && until(Duration::from_secs(1), || claim(&of_user))) {
        // In this session: the single-instance plugin shows the window that is open.
        if first_here {
            crate::message_box(&both!(
                "TetherQS is already running in another Windows session of this user. Close it there first.",
                "TetherQS läuft bereits in einer anderen Windows-Sitzung dieses Benutzers. Bitte schließen Sie es dort zuerst.",
            ));
        }
        return (!first_here, None);
    }
    // Up to 0.7.0 every user of one PC got the same ID: who starts second moves to an own one.
    // shortcut: a 0.7.0 or older running for the other user is not seen, until it has updated.
    let taken = !claim(&format!(r"Global\{app}-id-{}", Config::get_id()));
    let old = moves(relaunch, taken).then(|| Config::separate_auto_id(taken)).flatten();
    if old.is_some() {
        claim(&format!(r"Global\{app}-id-{}", Config::get_id())); // the new one is this user's now
    }
    if relaunch && old.is_some() {
        let id = Config::get_id();
        // Beside the start: the new ID must also work when nobody is there to close the message.
        std::thread::spawn(move || {
            crate::message_box(&both!(
                "Your TetherQS ID has changed to {id}, because another user of this computer has the old one. Please give your technician the new ID.",
                "Ihre TetherQS-ID ist jetzt {id}, weil ein anderer Benutzer dieses Computers die alte hat. Bitte geben Sie Ihrem Techniker die neue ID.",
                id = id,
            ))
        });
    }
    (true, old)
}

/// A relaunch keeps the ID the customer already gave out, unless another user's TetherQS runs with
/// it: then it reaches either of them.
fn moves(relaunch: bool, taken: bool) -> bool {
    !relaunch || taken
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: u64 = u64::from_le_bytes(*b"TetherQS");

    /// Two users on one PC: each a stable ID of its own, none the one shared up to 0.7.0.
    #[test]
    fn every_user_has_an_id_of_its_own() {
        let mac = [0x00, 0x1c, 0x42, 0x9a, 0x3b, 0x7f];
        let id = |sid: &str| Config::auto_id_from_mac(&mac, user_salt(SALT, sid));
        let (a, b) = ("S-1-5-21-1111111111-2222222222-3333333333-1001", "S-1-5-21-1111111111-2222222222-3333333333-1002");
        assert_ne!(id(a), id(b));
        assert!(![id(a), id(b)].contains(&Config::auto_id_from_mac(&mac, SALT)));
        // Pinned: another derivation would give every TetherQS without a stored ID a new one.
        assert_eq!(user_salt(SALT, a), 0xd6dc_7df8_c58c_ff3f);
        let shared = Config::auto_id_from_mac(&mac, SALT).to_string();
        // Both stored the shared one: the second to start moves, the first keeps it.
        assert_eq!(Config::separated_id(&shared, &[shared.clone()], &mac, user_salt(SALT, b)), Some(id(b).to_string()));
        assert_eq!(Config::separated_id(&shared, &[], &mac, user_salt(SALT, a)), None);
    }

    /// The second of two starts at once takes the name over only when the first one gives it back.
    #[test]
    fn a_name_is_free_again_when_its_owner_ends() {
        let name = format!(r"Local\tether-test-{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let owner = unsafe { windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) } as isize;
        assert!(!until(Duration::from_millis(120), || claim(&name)));
        let ends = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            unsafe { windows_sys::Win32::Foundation::CloseHandle(owner as _) };
        });
        assert!(until(Duration::from_secs(5), || claim(&name)));
        ends.join().unwrap();
    }

    /// `window_open` looks for the names the plugin makes from the identifier.
    #[test]
    fn the_window_has_the_name_of_the_identifier() {
        assert!(include_str!("../tauri.conf.json").contains("\"identifier\": \"net.tether.quick\""));
    }

    #[test]
    fn a_relaunch_moves_only_from_an_id_in_use() {
        assert!(!moves(true, false), "the ID given out stays");
        assert!(moves(true, true), "two users updated from 0.7.0 with one ID");
        assert!(moves(false, false) && moves(false, true));
    }

    #[test]
    fn the_helper_is_told_whose_pipe_to_use() {
        let got = |a: &[&str]| scope_from(a.iter().map(|s| (*s).to_owned()));
        assert_eq!(got(&["TetherQS.exe", "--run-as-system", "--ipc-scope=S-1-5-21-1-1001"]).as_deref(), Some("S-1-5-21-1-1001"));
        assert_eq!(got(&["TetherQS.exe"]), None);
        assert_eq!(got(&[r"--ipc-scope=x\..\y"]), None);
        assert!(user_sid().unwrap().starts_with("S-1-"));
    }

    #[test]
    fn a_name_is_held_once() {
        let n = format!(r"Local\tetherqs-test-{}", std::process::id());
        assert!(claim(&n));
        assert!(!claim(&n) && !claim(&n));
    }
}
