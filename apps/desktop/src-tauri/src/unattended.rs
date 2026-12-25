//! Updates on a computer that hosts with Tether's service while nobody uses the app there
//! (docs/unattended.md, "Updates"). The same signed release index, halt, staged rollout, version and
//! policy rules as the app (`update.rs`); only the last step differs, because it runs as SYSTEM or
//! root and nobody can answer a prompt.
//!
//! Who acts: on Windows the service's `--server` process (LocalSystem), on macOS the root daemon
//! (`--service`). When: a release this computer may install, no session (either direction, file
//! transfer and port forward included) and no Tether window or tray icon open anywhere on it: an
//! open app asks its user itself.
//!
//! The verified download goes into a folder only SYSTEM/Administrators or root can write (created
//! with that access, a link or a foreign owner refused) and is read back and verified there again
//! right before it is used. Windows: a copy of the running program in that folder (`--apply-update`)
//! outlives the service, runs the setup silently, checks that the new version starts and keeps
//! hosting, and otherwise puts itself, the old program, back. macOS: the new app bundle must carry
//! the same signing identity and start, then the bundles are swapped by renaming;
//! `exit_when_replaced` restarts the jobs.
//!
//! An attempt is written down before it starts (`state.json`), so neither a crash nor a restart
//! repeats it at once: retries wait 1 h, 6 h, 24 h, and after [`MAX_INSTALLS`] installs that did not
//! work the version is left alone. The new version clears it only once nothing can put the old
//! one back any more ([`last_attempt`]).

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use hbb_common::log;
use serde::{Deserialize, Serialize};
use tether_trust::release::{self, Candidate};

use crate::{agent::BACKOFF, policy, update};

/// The hidden command of the Windows helper copy.
#[cfg_attr(not(windows), allow(dead_code))]
pub const APPLY_ARG: &str = "--apply-update";
const STATE_FILE: &str = "state.json";
const MAX_INSTALLS: u32 = 3;
const POLL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    version: String,
    failures: u32,
    /// Of the failures, how many got as far as installing.
    installs: u32,
    next_try: u64,
}

impl State {
    fn failed(&mut self, now: u64) {
        self.failures += 1;
        self.next_try = now + BACKOFF[(self.failures as usize - 1).min(BACKOFF.len() - 1)];
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    /// A release is ready, but a session runs or Tether is open.
    Waiting,
    Installed,
}

/// `wait`, but not past the next try: a restarted service would else look only at the next check.
fn until_next_try(wait: Duration, st: &State, now: u64) -> Duration {
    if st.installs >= MAX_INSTALLS || st.next_try <= now {
        return wait;
    }
    wait.min(Duration::from_secs(st.next_try - now + 1))
}

/// What a round does to the computer and the network. Fakes in the tests.
trait Machine {
    /// The release this computer may install now, from a relay's answer (never only a cached one).
    fn offer(&self) -> Result<Option<Candidate>, String>;
    fn idle(&self) -> bool;
    /// The verified bytes.
    fn download(&self, c: &Candidate) -> Result<Vec<u8>, String>;
    /// Refuse new sessions while the install runs. Reaches only this process: on macOS others host,
    /// so there the install asks for sessions once more itself.
    fn hold(&self, on: bool);
    fn save(&self, st: &State) -> Result<(), String>;
    /// `Waiting`: nothing was changed, a session began or Tether was opened. Windows: returns only
    /// when it failed (a finished setup has ended this process).
    fn install(&self, c: &Candidate, bytes: &[u8]) -> Result<Step, String>;
}

fn round(m: &dyn Machine, st: &mut State, now: u64) -> Result<Step, String> {
    let Some(c) = m.offer()? else { return Ok(Step::Nothing) };
    if st.version != c.version {
        *st = State { version: c.version.clone(), ..Default::default() };
    }
    if now < st.next_try || st.installs >= MAX_INSTALLS {
        return Ok(Step::Nothing);
    }
    if !m.idle() {
        return Ok(Step::Waiting);
    }
    let bytes = match m.download(&c) {
        Ok(b) => b,
        Err(e) => {
            st.failed(now);
            m.save(st)?;
            return Err(format!("{}: {e}", c.version));
        }
    };
    // The download took a while: halted or replaced meanwhile, or a session began?
    if m.offer()?.is_none_or(|n| (&n.version, &n.sha256) != (&c.version, &c.sha256)) {
        return Ok(Step::Nothing);
    }
    m.hold(true);
    if !m.idle() {
        m.hold(false);
        return Ok(Step::Waiting);
    }
    let before = st.clone();
    st.installs += 1;
    st.failed(now);
    let r = m.save(st).and_then(|()| {
        log::info!("unattended update: installing {} over {} (attempt {})", c.version, update::VERSION, st.installs);
        m.install(&c, &bytes)
    });
    m.hold(false);
    if r == Ok(Step::Waiting) {
        *st = before; // not an attempt
        m.save(st)?;
    }
    r.map_err(|e| format!("{}: {e}", c.version))
}

static HOLD: AtomicBool = AtomicBool::new(false);

/// Why new sessions are refused for a moment (`policy::apply_incoming`). Worded so that a technician
/// app that is reconnecting goes on, also a 0.6.x one (`reconnect.ts`: not "update", but "connect").
pub fn refusal() -> Option<&'static str> {
    HOLD.load(Ordering::Relaxed).then_some("This device is installing a new release. Connect again in a few minutes.")
}

/// A Tether process with this first argument means somebody uses Tether here. The host roles do
/// not count: their sessions are asked for directly.
fn in_use(first_arg: Option<&str>) -> bool {
    !matches!(first_arg, Some("--service" | "--server" | "--cm"))
}

/// The other processes of the program `exe`: id and first argument.
fn processes(exe: &Path) -> Vec<(u32, Option<String>)> {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let name = exe.file_name().map(|n| n.to_string_lossy().to_lowercase());
    let mut sys = hbb_common::sysinfo::System::new();
    sys.refresh_processes();
    sys.processes()
        .iter()
        // An empty path could not be read: go by the name.
        .filter(|(_, p)| if p.exe().as_os_str().is_empty() { Some(p.name().to_lowercase()) == name } else { lower(p.exe()) == lower(exe) })
        .map(|(pid, p)| (pid.as_u32(), p.cmd().get(1).cloned()))
        .filter(|(pid, _)| *pid != std::process::id())
        .collect()
}

/// No other process of this installation is a window, a tray icon or a session ([`in_use`]);
/// `one_host`: nor a second `--server` (Windows keeps one alive for its port forwards).
fn app_closed(one_host: bool) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    !processes(&exe).iter().any(|(_, a)| in_use(a.as_deref()) || (one_host && a.as_deref() == Some("--server")))
}

/// `host` names the hosting process in `need` of at most `polls` looks in a row, always the same
/// one: the service starts a new one each time it dies, so "a host is there" proves nothing.
#[cfg_attr(not(windows), allow(dead_code))]
fn keeps_hosting(polls: u32, need: u32, mut host: impl FnMut(u32) -> Option<u32>) -> bool {
    let (mut last, mut seen) = (None, 0);
    for i in 0..polls {
        let pid = host(i);
        seen = if pid.is_none() { 0 } else if pid == last { seen + 1 } else { 1 };
        last = pid;
        if seen == need {
            return true;
        }
    }
    false
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `<program> --version`, which also proves that it starts at all.
fn version_of(exe: &Path) -> Result<String, String> {
    let r = crate::agent::run(exe, &["--version"], None, Duration::from_secs(60))?;
    match r.out.lines().map(str::trim).find(|l| !l.is_empty()) {
        Some(v) if r.code == 0 && release::valid_version(v) => Ok(v.to_owned()),
        _ => Err(format!("{} did not start (exit code {})", exe.display(), r.code)),
    }
}

/// `bytes` as the new file `path`; an existing one (or a link) is refused.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn place(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Empties the (secured) folder, except for the state.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn sweep(dir: &Path) -> Result<(), String> {
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let p = e.map_err(|e| e.to_string())?.path();
        if p.file_name().is_some_and(|n| n == STATE_FILE) {
            continue;
        }
        let is_dir = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir());
        if is_dir { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) }.map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// `new` in the place of `app`, which moves to `old`; put back when the second step fails.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn swap(app: &Path, new: &Path, old: &Path) -> Result<(), String> {
    let err = |what: &str, e: std::io::Error| format!("{what} {}: {e}", app.display());
    std::fs::rename(app, old).map_err(|e| err("cannot move away", e))?;
    std::fs::rename(new, app).map_err(|e| {
        let back = std::fs::rename(old, app);
        format!("{}{}", err("cannot replace", e), back.map_or_else(|b| format!("; the old app is still in {}: {b}", old.display()), |()| String::new()))
    })
}

/// The designated requirement in the output of `codesign -d -r-` ("# designated => …" when implicit).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn requirement(out: &str) -> Option<&str> {
    out.lines().find_map(|l| l.split_once("designated => ")).map(|(_, r)| r.trim()).filter(|r| !r.is_empty())
}

#[cfg(any(windows, target_os = "macos"))]
struct Real {
    key: &'static str,
}

#[cfg(any(windows, target_os = "macos"))]
impl Machine for Real {
    fn offer(&self) -> Result<Option<Candidate>, String> {
        // A switch or minimum version set a moment ago counts; offline, the cached policy does.
        if let Err(e) = policy::refresh() {
            log::info!("unattended update: policy check: {e}");
        }
        update::service_offer()
    }
    fn idle(&self) -> bool {
        os::idle()
    }
    fn download(&self, c: &Candidate) -> Result<Vec<u8>, String> {
        update::download(c, self.key)
    }
    fn hold(&self, on: bool) {
        HOLD.store(on, Ordering::Relaxed);
        policy::apply_incoming();
    }
    fn save(&self, st: &State) -> Result<(), String> {
        let dir = os::dir()?;
        os::secure(&dir)?;
        let raw = serde_json::to_vec(st).map_err(|e| e.to_string())?;
        policy::write_atomic(&dir.join(STATE_FILE), &raw).map_err(|e| format!("{STATE_FILE}: {e}"))
    }
    fn install(&self, c: &Candidate, bytes: &[u8]) -> Result<Step, String> {
        let dir = os::dir()?;
        os::secure(&dir)?;
        sweep(&dir)?;
        os::install(&dir, c, bytes, self.key)
    }
}

/// The service's update loop; does nothing in any other process or without the build's keys.
#[cfg(any(windows, target_os = "macos"))]
pub fn start() {
    // shortcut: off on a Mac in release builds, no installed Tether there has been swapped by this
    // yet; remove after a run on a real one (docs/unattended.md, "Testing the updates").
    if cfg!(all(target_os = "macos", not(debug_assertions))) {
        return;
    }
    let Some(key) = update::UPDATER_KEY.filter(|k| !k.is_empty()) else { return };
    if !os::service_process() {
        return;
    }
    // hbbs's release hint reaches the hosting process itself (none in the macOS daemon).
    update::watch_hints(|| hbb_common::config::Config::get_option(release::HINT_OPTION));
    std::thread::spawn(move || {
        update::wait_for_check(Duration::from_secs(5 + release::uniform_secs(55)));
        let mut st = resume().unwrap_or_default();
        loop {
            let mut wait = update::check_interval();
            let step = round(&Real { key }, &mut st, now()).unwrap_or_else(|e| {
                log::warn!("unattended update: {e}");
                wait = wait.min(Duration::from_secs(BACKOFF[0])); // e.g. started before the network was up
                Step::Nothing
            });
            if step == Step::Waiting {
                log::info!("unattended update: {} waits until no session runs and Tether is closed", st.version);
            }
            let end = Instant::now() + until_next_try(wait, &st, now());
            while Instant::now() < end && !update::wait_for_check(POLL) && !(step == Step::Waiting && os::idle()) {}
        }
    });
}

#[cfg(any(windows, target_os = "macos"))]
fn resume() -> Option<State> {
    let dir = os::dir().ok().filter(|d| d.exists())?;
    if let Err(e) = os::secure(&dir) {
        log::warn!("unattended update: {e}");
        return None;
    }
    last_attempt(&dir, update::VERSION, || {
        let wait = os::unfinished(&dir);
        if wait {
            std::thread::sleep(POLL);
        }
        wait
    })
}

/// What the last attempt left, read by the version `running`: its state, logged once; its files go.
/// Neither is touched while `unfinished`: the old version may still come back and must then find its
/// count, or its files are still in use.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn last_attempt(dir: &Path, running: &str, unfinished: impl Fn() -> bool) -> Option<State> {
    while unfinished() {}
    let _ = sweep(dir);
    let file = dir.join(STATE_FILE);
    let st: State = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
    if st.version == running {
        log::info!("unattended update: {} is installed", st.version);
        let _ = std::fs::remove_file(file);
        return None;
    }
    if st.installs > 0 {
        log::warn!("unattended update: {} did not get installed (attempt {} of {MAX_INSTALLS}); this is still {running}", st.version, st.installs);
    }
    Some(st)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn start() {}

// ----------------------------------------------------------------------------- Windows

#[cfg(windows)]
mod os {
    use super::*;
    use crate::agent::win::{file_trusted, open_locked, secure_dir};

    const SETUP: &str = "setup.exe";
    /// Not `tether.exe`: the setup ends every process of that name in the program folder.
    const HELPER: &str = "tether-update.exe";
    const SETUP_TIME: Duration = Duration::from_secs(600);

    pub fn service_process() -> bool {
        crate::agent::service_process()
    }

    /// In the program folder: unlike `%ProgramData%`, users cannot create it beforehand.
    pub fn dir() -> Result<PathBuf, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(exe.parent().ok_or("no program folder")?.join("update"))
    }

    pub fn secure(dir: &Path) -> Result<(), String> {
        secure_dir(dir)
    }

    pub fn idle() -> bool {
        librustdesk::ui::api::host_idle() && app_closed(true)
    }

    /// The helper has not decided yet between the new version and the old one.
    pub fn unfinished(dir: &Path) -> bool {
        !processes(&dir.join(HELPER)).is_empty()
    }

    pub fn install(dir: &Path, _c: &Candidate, bytes: &[u8], _key: &str) -> Result<Step, String> {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let (exe, helper) = (std::env::current_exe().map_err(|e| e.to_string())?, dir.join(HELPER));
        place(&dir.join(SETUP), bytes)?;
        std::fs::copy(exe, &helper).map_err(|e| format!("{}: {e}", helper.display()))?;
        let mut child = std::process::Command::new(&helper)
            .arg(APPLY_ARG)
            .current_dir(dir)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{}: {e}", helper.display()))?;
        // The setup stops this process; still here afterwards means it did not get that far.
        let s = child.wait().map_err(|e| e.to_string())?;
        Err(format!("the setup did not install it (see the apply-update log; {s})"))
    }

    fn system32(exe: &str) -> PathBuf {
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("System32").join(exe)
    }

    fn sc(verb: &str) {
        if let Err(e) = crate::agent::run(&system32("sc.exe"), &[verb, crate::APP_NAME], None, Duration::from_secs(60)) {
            log::warn!("{e}");
        }
    }

    /// The process that answers on the pipe `path`.
    pub(super) fn pipe_server(path: &str) -> Option<u32> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
        use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
        // Between two clients the pipe is busy for a moment.
        let pipe = (0..10).find_map(|_| {
            std::fs::OpenOptions::new().read(true).security_qos_flags(SECURITY_IDENTIFICATION).open(path).map_err(|_| std::thread::sleep(Duration::from_millis(50))).ok()
        })?;
        let mut pid = 0;
        (unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } != 0).then_some(pid)
    }

    /// The service's `--server` of the program `app`, once it answers on Tether's main pipe.
    fn host(app: &Path) -> Option<u32> {
        let pid = pipe_server(&hbb_common::config::Config::ipc_path(""))?;
        let ours = processes(app).iter().any(|(p, a)| *p == pid && a.as_deref() == Some("--server"));
        (ours && librustdesk::platform::is_self_service_running()).then_some(pid)
    }

    /// The service runs and one and the same process hosts for 20 s, within about 2 minutes.
    /// "The service runs" is not enough: it says so before it starts the process that hosts.
    fn hosts(app: &Path) -> bool {
        keeps_hosting(60, 11, |i| {
            if i > 0 {
                std::thread::sleep(Duration::from_secs(2));
            }
            if i % 5 == 0 && !librustdesk::platform::is_self_service_running() {
                sc("start");
            }
            host(app)
        })
    }

    /// Ends the service and every process of `app`: a host whose service died lives on.
    fn stop_all(app: &Path) {
        sc("stop");
        for i in 0..30 {
            let left = processes(app);
            if left.is_empty() {
                return;
            }
            if i >= 10 {
                for (pid, _) in left {
                    let taskkill = system32("taskkill.exe");
                    let _ = crate::agent::run(&taskkill, &["/F", "/PID", &pid.to_string()], None, Duration::from_secs(10));
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        log::warn!("some processes of {} did not end", app.display());
    }

    /// `good` in the place of `app`, which may still run (a running program can be renamed). A copy
    /// made in the program folder, so that it gets that folder's access rights, not this one's.
    pub(super) fn put_back(good: &Path, app: &Path) -> Result<(), String> {
        let (copy, bad) = (app.with_extension("restore"), app.with_extension("failed"));
        let err = |e: std::io::Error| format!("{}: {e}", app.display());
        std::fs::copy(good, &copy).map_err(err)?;
        let _ = std::fs::remove_file(&bad);
        if app.exists() {
            std::fs::rename(app, &bad).map_err(err)?;
        }
        std::fs::rename(&copy, app).map_err(|e| {
            let _ = std::fs::rename(&bad, app);
            err(e)
        })?;
        let _ = std::fs::remove_file(&bad);
        Ok(())
    }

    /// The helper copy's whole life, as SYSTEM.
    pub fn apply() -> Result<(), String> {
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = me.parent().ok_or("no folder")?;
        if !librustdesk::platform::is_root() || me.file_name().is_none_or(|n| n != HELPER) {
            return Err("only Tether's service starts this".into());
        }
        hbb_common::init_log(false, "apply-update");
        let app = dir.parent().ok_or("no program folder")?.join(format!("{}.exe", crate::APP_NAME.to_lowercase()));
        let r = setup(dir, &app);
        if let Err(e) = &r {
            log::error!("the update failed: {e}");
            // shortcut: Windows' list of apps keeps the failed version's number after this; write
            // DisplayVersion back when that confuses a software inventory.
            if version_of(&app).ok().as_deref() != Some(update::VERSION) {
                stop_all(&app);
                match put_back(&me, &app) {
                    Ok(()) => log::info!("{} is back in place", update::VERSION),
                    Err(e) => log::error!("cannot put {} back: {e}", update::VERSION),
                }
            }
            log::info!("this computer hosts again: {}", hosts(&app));
        }
        let _ = std::fs::remove_file(dir.join(SETUP));
        hbb_common::log::logger().flush();
        r
    }

    fn setup(dir: &Path, app: &Path) -> Result<(), String> {
        let key = update::UPDATER_KEY.unwrap_or_default();
        let c = update::service_cached()?.ok_or("the release index offers nothing to install")?;
        let exe = dir.join(SETUP);
        // Held (no writing, no deleting) from the check until the setup has ended.
        let (bytes, _lock) = open_locked(&exe)?;
        if !file_trusted(&exe) {
            return Err(format!("{} does not belong to SYSTEM or Administrators: refused", exe.display()));
        }
        c.verify(&bytes, key)?;
        drop(bytes);
        log::info!("verified {}, starting the setup", c.version);
        // The setup unpacks its parts into the temp folder and loads them: not one others can write.
        std::env::set_var("TEMP", dir);
        std::env::set_var("TMP", dir);
        let r = crate::agent::run(&exe, &["/S", "/UPDATE"], None, SETUP_TIME)?;
        let v = version_of(app)?;
        if r.code != 0 || v != c.version {
            return Err(format!("the setup ended with code {}, installed is {v}", r.code));
        }
        if !hosts(app) {
            return Err(format!("{v} does not keep hosting"));
        }
        log::info!("{v} is installed and hosts");
        Ok(())
    }
}

/// `--apply-update` ([`APPLY_ARG`]).
#[cfg(windows)]
pub fn apply() -> std::process::ExitCode {
    match os::apply() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

// ----------------------------------------------------------------------------- macOS

#[cfg(target_os = "macos")]
mod os {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    const PREVIOUS: &str = "previous.app";

    fn app() -> PathBuf {
        PathBuf::from(format!("/Applications/{}.app", crate::APP_NAME))
    }

    pub fn service_process() -> bool {
        std::env::args().nth(1).as_deref() == Some("--service")
            && librustdesk::platform::is_root()
            && std::env::current_exe().is_ok_and(|e| e.starts_with(app()))
    }

    /// Only root can create something in the parent folder, and it is on the volume of
    /// /Applications (the swap renames).
    pub fn dir() -> Result<PathBuf, String> {
        Ok(PathBuf::from(format!("/Library/Application Support/{}-update", crate::APP_NAME)))
    }

    pub fn secure(dir: &Path) -> Result<(), String> {
        let err = |e: std::io::Error| format!("{}: {e}", dir.display());
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(err(e)),
            _ => {}
        }
        let m = std::fs::symlink_metadata(dir).map_err(err)?;
        if !m.is_dir() || m.uid() != 0 {
            return Err(format!("{} is a link, not a folder, or not root's: refused", dir.display()));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(err)
    }

    pub fn idle() -> bool {
        // An open app hosts itself when the agent is gone, so ask for it first.
        app_closed(false) && librustdesk::ui::api::all_hosts_idle()
    }

    /// The old bundle may still have a session: its processes run from there until they are idle
    /// (`exit_when_replaced`).
    pub fn unfinished(dir: &Path) -> bool {
        dir.join(PREVIOUS).exists() && !idle()
    }

    /// Runs a system tool; its stdout.
    fn tool(exe: &str, args: &[&str]) -> Result<String, String> {
        let r = crate::agent::run(Path::new(exe), args, None, Duration::from_secs(300))?;
        if r.code != 0 {
            return Err(format!("{exe}: {} (exit code {})", r.err.trim(), r.code));
        }
        Ok(r.out)
    }

    pub fn install(dir: &Path, c: &Candidate, bytes: &[u8], key: &str) -> Result<Step, String> {
        let (app, archive, new) = (app(), dir.join("app.tar.gz"), dir.join("new"));
        let owner = std::fs::symlink_metadata(&app).map_err(|e| format!("{}: {e}", app.display()))?;
        if !owner.is_dir() {
            return Err(format!("{} is a link: refused", app.display()));
        }
        place(&archive, bytes)?;
        c.verify(&std::fs::read(&archive).map_err(|e| e.to_string())?, key)?;
        std::fs::create_dir(&new).map_err(|e| e.to_string())?;
        let text = |p: &Path| p.to_string_lossy().into_owned();
        // As root, tar would hand the files to the user ids of the build computer.
        tool("/usr/bin/tar", &["-xzf", &text(&archive), "--no-same-owner", "-C", &text(&new)])?;
        let bundle = new.join(format!("{}.app", crate::APP_NAME));
        // Screen Recording and Accessibility belong to the signing identity: another one would
        // leave a host without picture and input, which only a person at the Mac can repair.
        let old = tool("/usr/bin/codesign", &["-d", "-r-", &text(&app)])?;
        let req = requirement(&old).ok_or("the installed app has no signing identity")?;
        tool("/usr/bin/codesign", &["--verify", "--deep", "--strict", "-R", &format!("={req}"), &text(&bundle)])
            .map_err(|e| format!("not signed with the installed app's identity, install it by hand: {e}"))?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let v = version_of(&bundle.join(exe.strip_prefix(&app).map_err(|e| e.to_string())?))?;
        if v != c.version {
            return Err(format!("the archive holds {v}"));
        }
        // Same owner as before: the app's own updater keeps working for that user. Nothing in it
        // is run from here afterwards.
        tool("/usr/sbin/chown", &["-R", &format!("{}:{}", owner.uid(), owner.gid()), &text(&bundle)])?;
        // The agents host, not this process, and took sessions during the checks above.
        // shortcut: one that begins between this look and the end of the swap goes on in the old
        // bundle; let the agents refuse over IPC when that is not enough.
        if !idle() {
            sweep(dir)?;
            return Ok(Step::Waiting);
        }
        // shortcut: a version that starts but fails later is not taken back; add a watcher when it
        // ever happens (previous.app stays until the new daemon finds nothing running from it).
        swap(&app, &bundle, &dir.join(PREVIOUS))?;
        log::info!("{v} is in place, the background jobs restart");
        Ok(Step::Installed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Fake {
        offers: RefCell<Vec<Option<Candidate>>>,
        idle: RefCell<Vec<bool>>,
        bad_file: bool,
        cannot_save: bool,
        install_fails: bool,
        busy_at_the_end: bool,
        held: Cell<bool>,
        saved: RefCell<State>,
        installed: RefCell<Vec<String>>,
    }

    /// The last entry of a list stays.
    fn next<T: Clone>(l: &RefCell<Vec<T>>) -> T {
        let mut l = l.borrow_mut();
        if l.len() > 1 { l.remove(0) } else { l[0].clone() }
    }

    impl Machine for Fake {
        fn offer(&self) -> Result<Option<Candidate>, String> {
            Ok(next(&self.offers))
        }
        fn idle(&self) -> bool {
            next(&self.idle)
        }
        fn download(&self, _c: &Candidate) -> Result<Vec<u8>, String> {
            if self.bad_file { Err("sha256".into()) } else { Ok(vec![1]) }
        }
        fn hold(&self, on: bool) {
            self.held.set(on);
        }
        fn save(&self, st: &State) -> Result<(), String> {
            *self.saved.borrow_mut() = st.clone();
            if self.cannot_save { Err("disk full".into()) } else { Ok(()) }
        }
        fn install(&self, c: &Candidate, _bytes: &[u8]) -> Result<Step, String> {
            assert!(self.held.get(), "new sessions are refused meanwhile");
            let st = self.saved.borrow();
            assert!(st.version == c.version && st.installs > 0 && st.next_try > 0, "written down first");
            if self.busy_at_the_end {
                return Ok(Step::Waiting);
            }
            self.installed.borrow_mut().push(c.version.clone());
            if self.install_fails { Err("no".into()) } else { Ok(Step::Installed) }
        }
    }

    fn c(version: &str) -> Option<Candidate> {
        Some(Candidate { version: version.into(), serial: 1, ..Default::default() })
    }

    fn fake(offers: Vec<Option<Candidate>>, idle: Vec<bool>) -> Fake {
        Fake { offers: offers.into(), idle: idle.into(), ..Default::default() }
    }

    #[test]
    fn installs_only_when_idle_before_and_after_the_download() {
        let run = |f: &Fake| (round(f, &mut State::default(), 100), f.installed.borrow().len(), f.held.get());
        assert_eq!(run(&fake(vec![c("9.0.0")], vec![true])), (Ok(Step::Installed), 1, false));
        assert_eq!(run(&fake(vec![None], vec![true])), (Ok(Step::Nothing), 0, false));
        assert_eq!(run(&fake(vec![c("9.0.0")], vec![false])), (Ok(Step::Waiting), 0, false));
        assert_eq!(run(&fake(vec![c("9.0.0")], vec![true, false])), (Ok(Step::Waiting), 0, false));
        // Halted, or replaced by another release, during the download.
        assert_eq!(run(&fake(vec![c("9.0.0"), None], vec![true])), (Ok(Step::Nothing), 0, false));
        assert_eq!(run(&fake(vec![c("9.0.0"), c("9.0.1")], vec![true])), (Ok(Step::Nothing), 0, false));
        // An attempt that cannot be written down could repeat forever: not started.
        let f = Fake { cannot_save: true, ..fake(vec![c("9.0.0")], vec![true]) };
        assert!(run(&f).0.is_err() && f.installed.borrow().is_empty() && !f.held.get());
        // A session that began during the last checks is waited for and costs no attempt.
        let f = Fake { busy_at_the_end: true, ..fake(vec![c("9.0.0")], vec![true]) };
        let mut st = State::default();
        for _ in 0..10 {
            assert_eq!(round(&f, &mut st, 100), Ok(Step::Waiting));
        }
        assert_eq!((st.installs, st.next_try, f.held.get()), (0, 0, false));
        assert_eq!(*f.saved.borrow(), st);
    }

    #[test]
    fn a_host_that_dies_again_and_again_does_not_count() {
        let run = |pids: &[Option<u32>]| {
            let mut i = 0;
            let ok = keeps_hosting(pids.len() as u32, 3, |_| {
                i += 1;
                pids[i - 1]
            });
            (ok, i)
        };
        assert_eq!(run(&[None, Some(1), Some(1), Some(1), Some(1)]), (true, 4));
        // The service runs all the time and starts a new process each time one ends.
        assert_eq!(run(&[Some(1), Some(1), Some(2), Some(2), Some(3), Some(3)]), (false, 6));
        assert_eq!(run(&[Some(1), Some(1), None, Some(1), Some(1), None]), (false, 6));
        assert_eq!(run(&[None; 5]), (false, 5));
        assert_eq!(run(&[Some(1), Some(1), Some(2), Some(2), Some(2)]), (true, 5));
    }

    #[test]
    fn the_count_survives_a_new_version_that_is_taken_back() {
        let d = temp("taken-back");
        let st = State { version: "9.0.0".into(), failures: 2, installs: 2, next_try: 77 };
        let write = || std::fs::write(d.join(STATE_FILE), serde_json::to_vec(&st).unwrap()).unwrap();
        write();
        std::fs::write(d.join("setup.exe"), "x").unwrap();
        // The new version starts while the helper still checks it, and is ended by the helper.
        let new = std::panic::catch_unwind(|| {
            let looks = Cell::new(0);
            last_attempt(&d, "9.0.0", || {
                assert!(d.join("setup.exe").exists(), "still the helper's");
                looks.set(looks.get() + 1);
                if looks.get() == 3 { std::panic::resume_unwind(Box::new("ended")) }
                true
            })
        });
        assert!(new.is_err());
        // Back on the old version: no fresh start.
        assert_eq!(last_attempt(&d, "8.0.0", || false), Some(st.clone()));
        assert!(!d.join("setup.exe").exists());
        // Kept: the new version clears it.
        assert_eq!(last_attempt(&d, "9.0.0", || false), None);
        assert!(!d.join(STATE_FILE).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_bad_file_backs_off_and_a_failing_install_stops() {
        let f = Fake { bad_file: true, ..fake(vec![c("9.0.0")], vec![true]) };
        let mut st = State::default();
        assert!(round(&f, &mut st, 1000).is_err());
        assert_eq!((st.failures, st.installs, st.next_try), (1, 0, 1000 + 3600));
        assert_eq!(*f.saved.borrow(), st);
        assert_eq!(round(&f, &mut st, 1000 + 3599), Ok(Step::Nothing));
        assert!(round(&f, &mut st, 1000 + 3600).is_err());
        assert_eq!(st.next_try, 4600 + 6 * 3600);

        let f = Fake { install_fails: true, ..fake(vec![c("9.0.0")], vec![true]) };
        let mut st = State::default();
        for i in 0..10u64 {
            let _ = round(&f, &mut st, i * 100_000);
        }
        assert_eq!(f.installed.borrow().len(), MAX_INSTALLS as usize);
        assert!(!f.held.get());
        // The next release starts afresh.
        *f.offers.borrow_mut() = vec![c("9.0.1")];
        assert!(round(&f, &mut st, 0).is_err());
        assert_eq!((st.version.as_str(), st.installs), ("9.0.1", 1));
    }

    #[test]
    fn a_loaded_state_shortens_the_wait_to_its_next_try() {
        let (hours, now) = (Duration::from_secs(6 * 3600), 1000);
        let st = |installs, next_try| State { version: "9.0.0".into(), failures: 1, installs, next_try };
        // Rolled back, the old version starts again and its first round does nothing yet.
        let mut back = st(1, now + 3600);
        assert_eq!(round(&fake(vec![c("9.0.0")], vec![true]), &mut back, now), Ok(Step::Nothing));
        assert_eq!(until_next_try(hours, &back, now), Duration::from_secs(3601));
        assert_eq!(until_next_try(hours, &st(2, now + 24 * 3600), now), hours);
        assert_eq!(until_next_try(hours, &st(1, now), now), hours);
        assert_eq!(until_next_try(hours, &st(MAX_INSTALLS, now + 3600), now), hours);
    }

    #[test]
    fn windows_sessions_and_the_tray_app_count_as_in_use() {
        for a in [None, Some("--connect"), Some("--file-transfer"), Some("tether://connect/1"), Some("--forwarded-connect")] {
            assert!(in_use(a), "{a:?}");
        }
        for a in ["--service", "--server", "--cm"] {
            assert!(!in_use(Some(a)), "{a}");
        }
    }

    #[test]
    fn another_process_of_this_program_is_seen() {
        if std::env::var_os("TETHER_TEST_CHILD").is_some() {
            return std::thread::sleep(Duration::from_secs(20));
        }
        // Tests of the same program in other processes would count: none while cargo runs this one.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["another_process_of_this_program_is_seen"])
            .env("TETHER_TEST_CHILD", "1")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let seen = !app_closed(false);
        let _ = child.kill();
        let _ = child.wait();
        assert!(seen);
        assert!(app_closed(false));
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tether-unattended-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn swap_puts_the_old_app_back() {
        let d = temp("swap");
        let (app, new, old) = (d.join("Tether.app"), d.join("new.app"), d.join("previous.app"));
        for (p, t) in [(&app, "old"), (&new, "new")] {
            std::fs::create_dir(p).unwrap();
            std::fs::write(p.join("v"), t).unwrap();
        }
        let v = |p: &Path| std::fs::read_to_string(p.join("v")).unwrap_or_default();
        assert!(swap(&app, &d.join("missing.app"), &old).is_err());
        assert_eq!((v(&app).as_str(), old.exists()), ("old", false));
        swap(&app, &new, &old).unwrap();
        assert_eq!((v(&app).as_str(), v(&old).as_str()), ("new", "old"));
        // Everything but the state goes.
        std::fs::write(d.join(STATE_FILE), "{}").unwrap();
        sweep(&d).unwrap();
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        assert!(place(&d.join(STATE_FILE), b"x").is_err(), "never over an existing file");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn requirement_of_codesign_output() {
        let r = "identifier \"app.tether.desktop\" and certificate leaf = H\"ab\"";
        assert_eq!(requirement(&format!("Executable=/x\n# designated => {r}\n")), Some(r));
        assert_eq!(requirement(&format!("designated => {r}")), Some(r));
        assert_eq!(requirement("code object is not signed at all"), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_process_behind_a_pipe() {
        let name = format!("tether-unattended-{}", std::process::id());
        assert_eq!(os::pipe_server(&format!(r"\\.\pipe\{name}")), None);
        let _pipe = crate::agent_elevated::win::create_pipe(&name).unwrap();
        assert_eq!(os::pipe_server(&format!(r"\\.\pipe\{name}")), Some(std::process::id()));
    }

    #[cfg(windows)]
    #[test]
    fn the_old_program_is_put_back_while_the_new_one_runs() {
        let d = temp("back");
        let (good, app) = (d.join("tether-update.exe"), d.join("tether.exe"));
        std::fs::copy(r"C:\Windows\System32\where.exe", &good).unwrap();
        std::fs::copy(r"C:\Windows\System32\ping.exe", &app).unwrap();
        let mut running = std::process::Command::new(&app).args(["-n", "20", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        os::put_back(&good, &app).unwrap();
        assert_eq!(std::fs::read(&app).unwrap(), std::fs::read(&good).unwrap());
        assert!(good.exists() && !app.with_extension("restore").exists());
        let _ = running.kill();
        let _ = running.wait();
        os::put_back(&good, &app).unwrap();
        assert!(!app.with_extension("failed").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
