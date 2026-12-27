//! Tether: this program's own file and its other processes, for a TetherQS that gets admin rights.

use super::{get_current_process_session_id, is_elevated};
use hbb_common::{anyhow::Context, bail, ResultType};
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        GetFinalPathNameByHandleW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_NAME_OPENED, FILE_SHARE_READ, GETFINALPATHNAMEBYHANDLE_FLAGS, VOLUME_NAME_DOS,
        VOLUME_NAME_NT,
    },
    System::{
        ProcessStatus::GetMappedFileNameW,
        RemoteDesktop::{WTSEnumerateProcessesW, WTSFreeMemory, WTS_PROCESS_INFOW},
        Threading::GetCurrentProcess,
    },
};

/// The file name this process was started from, in lower case.
pub fn own_exe_name() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.file_name()?.to_string_lossy().to_lowercase())
}

/// ID and lower-case name of the processes in this Windows session, those of SYSTEM too
/// (`ProcessIdToSessionId` is refused for them).
pub fn session_processes() -> Vec<(u32, String)> {
    let Some(session) = get_current_process_session_id() else {
        return vec![];
    };
    let mut list: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
    let mut count = 0;
    unsafe {
        if WTSEnumerateProcessesW(None, 0, 1, &mut list, &mut count).is_err() || list.is_null() {
            return vec![];
        }
        let all = std::slice::from_raw_parts(list, count as usize);
        let mine = all
            .iter()
            .filter(|p| p.SessionId == session)
            .map(|p| {
                let name = if p.pProcessName.is_null() {
                    String::new()
                } else {
                    p.pProcessName.to_string().unwrap_or_default().to_lowercase()
                };
                (p.ProcessId, name)
            })
            .collect();
        WTSFreeMemory(list as _);
        mine
    }
}

/// Another process of this program in this session is elevated. The helper runs as SYSTEM: its
/// token cannot even be opened from here, which also means elevated.
pub fn has_elevated_copy() -> bool {
    has_copy(|pid| is_elevated(Some(pid)).unwrap_or(true))
}

fn has_copy(wanted: impl Fn(u32) -> bool) -> bool {
    let Some(name) = own_exe_name() else {
        return false;
    };
    let me = std::process::id();
    // Another user's copy on this PC runs in another session.
    session_processes()
        .iter()
        .any(|(pid, n)| *pid != me && *n == name && wanted(*pid))
}

/// This program's file, which nobody can write, rename or delete while this value lives.
pub(super) struct LockedExe {
    /// To start it with; no link in it can be redirected.
    pub path: String,
    _file: File,
}

impl LockedExe {
    /// Refuses when the file at this program's path is not the one this process runs.
    pub fn own() -> ResultType<Self> {
        let locked = Self::open(&std::env::current_exe()?)?;
        // After the lock: from here on the running file cannot take the locked one's name.
        let running = running_image()?;
        if ![FILE_NAME_OPENED.0, 0]
            .into_iter()
            .filter_map(|names| final_path(&locked._file, VOLUME_NAME_NT.0 | names).ok())
            .any(|path| path.eq_ignore_ascii_case(&running))
        {
            bail!("The program file was replaced after it was started");
        }
        Ok(locked)
    }

    fn open(path: &Path) -> ResultType<Self> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
            .context("Failed to lock the program file")?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            bail!("The program file is a link");
        }
        Ok(Self {
            path: start_path(&final_path(&file, VOLUME_NAME_DOS.0)?),
            _file: file,
        })
    }
}

/// `\\?\C:\x` as `C:\x`, `\\?\UNC\server\x` as `\\server\x`: what a command line takes.
fn start_path(path: &str) -> String {
    match path.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    }
}

fn final_path(file: &File, flags: u32) -> ResultType<String> {
    let mut buf = vec![0u16; 32 * 1024];
    let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(flags);
    let n = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buf, flags) };
    if n == 0 || n as usize >= buf.len() {
        bail!("Failed to resolve the program file: {}", std::io::Error::last_os_error());
    }
    Ok(String::from_utf16_lossy(&buf[..n as usize]))
}

/// The present name of the file this process runs, also when it was renamed since.
fn running_image() -> ResultType<String> {
    let mut buf = vec![0u16; 32 * 1024];
    let here = running_image as *const c_void;
    let n = unsafe { GetMappedFileNameW(GetCurrentProcess(), here, &mut buf) };
    if n == 0 {
        bail!("Failed to resolve the running file: {}", std::io::Error::last_os_error());
    }
    Ok(String::from_utf16_lossy(&buf[..n as usize]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, process::Command};

    const CHILD: &str = "TETHER_TEST_OWN_EXE";

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("tether-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The child is a copy of this test program: its own file is locked, then replaced.
    #[test]
    fn a_replaced_program_file_is_refused() {
        if std::env::var_os(CHILD).is_some() {
            let exe = std::env::current_exe().unwrap();
            let moved = exe.with_file_name("moved.exe");
            let locked = LockedExe::own().unwrap();
            assert!(Path::new(&locked.path).is_absolute() && !locked.path.starts_with(r"\\?\"));
            assert!(std::fs::rename(&exe, &moved).is_err(), "renamed under the lock");
            assert!(OpenOptions::new().write(true).open(&exe).is_err(), "written under the lock");
            // It can still be started.
            assert!(Command::new(&locked.path).arg("--list").output().unwrap().status.success());
            drop(locked);
            std::fs::rename(&exe, &moved).unwrap();
            std::fs::copy(&moved, &exe).unwrap();
            let error = LockedExe::own().err().expect("another file at the path").to_string();
            assert!(error.contains("replaced"), "{error}");
            return;
        }
        let dir = TempDir::new("own-exe");
        let copy = dir.0.join("Tether QS copy.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
        let out = Command::new(&copy)
            .args(["a_replaced_program_file_is_refused", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
    }

    #[test]
    fn the_start_path_is_a_dos_path() {
        assert_eq!(start_path(r"\\?\C:\a b\x.exe"), r"C:\a b\x.exe");
        assert_eq!(start_path(r"\\?\UNC\server\share\x.exe"), r"\\server\share\x.exe");
        // A path through a junction is started by its target.
        let dir = TempDir::new("junction");
        let (real, link) = (dir.0.join("real"), dir.0.join("link"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("x.exe"), b"x").unwrap();
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &real])
            .output()
            .unwrap();
        assert!(made.status.success());
        let locked = LockedExe::open(&link.join("x.exe")).unwrap();
        assert!(locked.path.ends_with(r"\real\x.exe"), "{}", locked.path);
        drop(locked);
        assert!(LockedExe::open(&link).is_err(), "a link itself");
        std::fs::remove_dir(&link).unwrap();
    }

    /// The elevated helper is a SYSTEM process of this session, which this process may not open.
    #[test]
    fn sees_system_processes_of_this_session() {
        let all = session_processes();
        assert!(all.iter().any(|(pid, _)| *pid == std::process::id()));
        // winlogon.exe: a user's session, services.exe: the services' session.
        assert!(
            all.iter().any(|(_, n)| n == "winlogon.exe" || n == "services.exe"),
            "{all:?}"
        );
    }
}
