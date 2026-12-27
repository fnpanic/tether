//! TetherQS opens once more after a restart the technician started, when the customer switched that
//! on for the connection (docs/quick-support.md). Windows' own once-only list (`RunOnce` of this
//! user) starts it: Windows takes an entry off the list before it runs it. The entry is written only
//! as the restart begins, and says when: a sign-in without a restart, or long after it, opens nothing.
//! Nothing else is kept: a new one-time password, a new question, no admin access.

use std::{
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use hbb_common::{config::APP_NAME, log};
use serde_json::Value;
use windows_sys::Win32::{
    System::{
        Registry::{RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ},
        SystemInformation::GetTickCount64,
    },
    UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN},
};

use crate::{policy, unix_now};

const RUN_ONCE: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const ARG: &str = "--after-restart";
/// The person signs in again within this time, or has moved on.
const VALID: u64 = 3600;
/// A restart that has not ended this process by then does not come (another program or person stopped it).
const RESTART_MAX: Duration = Duration::from_secs(60);
/// Windows ends the session this soon after it accepted the restart, or this program closes for another reason.
const ENDS_WITHIN: Duration = Duration::from_secs(5);

/// The connections the customer switched it on for. Not in the window's list: the core announces a
/// connection again when its password comes after the request.
static AGREED: Mutex<Vec<i32>> = Mutex::new(Vec::new());
/// An entry was written and not removed.
static WRITTEN: AtomicBool = AtomicBool::new(false);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// What Windows runs at the next sign-in. It takes at most 260 characters.
fn command(exe: &str, mark: u64) -> Option<String> {
    let c = format!("\"{exe}\" {ARG} {mark}");
    (c.encode_utf16().count() <= 260).then_some(c)
}

/// The time the entry carries: only a start of the computer after it is the restart. Up to a minute before
/// the restart, as the clock may be set right in between, but well after the start `up` seconds ago.
fn mark(now: u64, up: u64) -> u64 {
    now.saturating_sub((up / 2).min(60))
}

/// The computer started after `mark`, and that is not long ago.
fn due(mark: u64, now: u64, up: u64) -> bool {
    now.saturating_sub(up) >= mark && now.saturating_sub(mark) <= VALID
}

fn uptime() -> u64 {
    unsafe { GetTickCount64() / 1000 }
}

/// Started by Windows from the list: open TetherQS if a restart was due. None: any other start.
pub fn signed_in() -> Option<ExitCode> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(ARG) {
        return None;
    }
    let at = args.next().and_then(|a| a.parse().ok()).unwrap_or(0);
    if due(at, unix_now(), uptime()) {
        // A plain start: the window opens only without arguments.
        let _ = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn());
    }
    Some(ExitCode::SUCCESS)
}

/// A start by hand: an entry of a restart that never came goes, and the core tells about new ones.
pub fn ready() {
    remove();
    librustdesk::ui::cm::on_restart(restarting);
    librustdesk::ui::cm::on_resume(resumed);
}

/// The customer's answer for connection `id`.
pub fn agree(id: i32, on: bool) {
    let mut a = AGREED.lock().unwrap();
    a.retain(|x| *x != id);
    if on {
        a.push(id);
    }
}

fn agreed(id: i32) -> bool {
    AGREED.lock().unwrap().contains(&id)
}

/// A session that dropped goes on as connection `new`: the answer stays, like its permissions.
fn resumed(old: i32, new: i32) {
    agree(new, agreed(old));
}

/// The core announces a connection, maybe not for the first time.
pub fn announced(client: &mut Value) {
    client["after_restart"] = client["id"].as_i64().is_some_and(|id| agreed(id as i32)).into();
}

/// This program closes: without the restart its entry would open it at some later sign-in.
pub fn leaving() {
    if WRITTEN.load(SeqCst) && !within(ENDS_WITHIN, || unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0) {
        remove();
    }
}

fn within(limit: Duration, done: impl Fn() -> bool) -> bool {
    let end = Instant::now() + limit;
    while !done() {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// Not when TetherQS runs as another user than the one signed in (`Run as administrator` with an
/// administrator's name): the entry would wait in that user's list.
pub fn possible() -> bool {
    static POSSIBLE: OnceLock<bool> = OnceLock::new();
    *POSSIBLE.get_or_init(|| {
        let user = librustdesk::platform::get_active_username();
        user.eq_ignore_ascii_case(&librustdesk::common::username()) && std::env::current_exe().is_ok_and(|e| command(&e.to_string_lossy(), unix_now()).is_some())
    })
}

/// From the core, for a connection that may restart this computer.
fn restarting(id: i32, begins: bool) {
    if !begins {
        return remove();
    }
    if !agreed(id) || !possible() || !policy::current().on("permission.restart") {
        return;
    }
    let Some(cmd) = std::env::current_exe().ok().and_then(|e| command(&e.to_string_lossy(), mark(unix_now(), uptime()))) else { return };
    match write(&cmd) {
        Ok(()) => log::info!("TetherQS opens once after this restart, as the customer asked"),
        Err(e) => return log::warn!("TetherQS cannot open after this restart: {e}"),
    }
    std::thread::spawn(|| {
        std::thread::sleep(RESTART_MAX);
        remove();
    });
}

fn write(cmd: &str) -> std::io::Result<()> {
    let (key, name, data) = (wide(RUN_ONCE), wide(&APP_NAME.read().unwrap()), wide(cmd));
    match unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, data.as_ptr().cast(), data.len() as u32 * 2) } {
        0 => Ok(WRITTEN.store(true, SeqCst)),
        e => Err(std::io::Error::from_raw_os_error(e as i32)),
    }
}

fn remove() {
    WRITTEN.store(false, SeqCst);
    let (key, name) = (wide(RUN_ONCE), wide(&APP_NAME.read().unwrap()));
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_after_the_restart_it_was_written_for() {
        let now = 1_800_000_000;
        let at = mark(now, 80_000);
        assert!(due(at, now + 90, 40), "restarted, signed in a moment later");
        assert!(due(at, now + 60, 100), "the clock was set back 40 s in between");
        assert!(due(at, at + 3000, 2950), "signed in later");
        assert!(!due(at, at + 90, 80_000), "signed out and in, no restart");
        assert!(!due(at, at + 90_000, 200), "the next day");
        assert!(!due(0, at, 100), "no time given");
        // Asked for soon after the computer started.
        for up in [10, 47, 90, 130] {
            let at = mark(now, up);
            assert!(!due(at, now + 70, up + 70), "signed out and in, no restart, {up}");
            assert!(due(at, now + 40, 30), "restarted, {up}");
        }
    }

    #[test]
    fn the_answer_stays_with_the_session() {
        let request = || serde_json::json!({ "id": 7001, "authorized": false });
        let mut c = request();
        announced(&mut c);
        assert_eq!(c["after_restart"], false);
        agree(7001, true);
        // The password after the request: the core announces the connection again.
        c = request();
        announced(&mut c);
        assert_eq!(c["after_restart"], true);
        // The network dropped: the session goes on as another connection. A new session starts without.
        resumed(7001, 7002);
        assert!(agreed(7002) && !agreed(7003));
        agree(7002, false);
        resumed(7002, 7004);
        assert!(!agreed(7004));
    }

    #[test]
    fn closing_waits_for_windows_only_so_long() {
        let t = Instant::now();
        assert!(!within(Duration::from_millis(250), || false));
        assert!(within(Duration::from_secs(5), || t.elapsed() > Duration::from_millis(400)));
        assert!(t.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn the_command_fits_the_list() {
        assert_eq!(command(r"C:\Users\Anna Berg\Downloads\TetherQS.exe", 1_800_000_000).unwrap(), r#""C:\Users\Anna Berg\Downloads\TetherQS.exe" --after-restart 1800000000"#);
        assert!(command(&"x".repeat(240), 1_800_000_000).is_none());
    }
}
