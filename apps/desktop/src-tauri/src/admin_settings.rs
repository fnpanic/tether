//! Protected settings of the installed Windows service, changed from a window without
//! administrator rights: the service refuses such a window (core ipc/gate.rs), so it asks Windows
//! once for an administrator and hands the change to a helper (`--apply-settings`) over a one-shot
//! pipe. Everywhere else the window changes them itself.

use hbb_common::log;
use librustdesk::ui::api;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Password(String),
    Option { key: String, value: String },
}

const UNCHANGED: &str = "This change needs an administrator. Nothing was changed.";

/// Both ends check: the helper cannot trust the window.
fn check(req: &Request) -> Result<(), String> {
    match req {
        Request::Password(pw) => crate::security::check_password_strength(pw),
        Request::Option { key, value } if key == "2fa" => (value.len() <= 2048).then_some(()).ok_or_else(|| "value too long".to_owned()),
        Request::Option { key, value } => {
            crate::security::check_option(key)?;
            if value.len() > 512 {
                return Err("value too long".to_owned());
            }
            Ok(())
        }
    }
}

fn send(req: &Request, set_option: fn(&str, &str) -> Result<(), String>) -> Result<(), String> {
    match req {
        Request::Password(pw) => match api::set_host_password(pw) {
            Ok(true) => Ok(()),
            Ok(false) => Err("The password could not be saved.".to_owned()),
            Err(e) if e == librustdesk::ipc::PASSWORD_LOCKED => Err("locked:security.permanent-password: Your organisation does not allow a permanent password.".to_owned()),
            Err(e) => Err(e),
        },
        Request::Option { key, value } => set_option(key, value),
    }
}

/// From the window. The hosting process decides whether this needs an administrator.
pub fn change(req: Request) -> Result<(), String> {
    check(&req)?;
    // Every change sends all options: two at once would undo each other.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    match send(&req, api::try_set_option) {
        #[cfg(windows)]
        Err(e) if e == librustdesk::ipc::gate::NEEDS_ADMIN => {
            let r = win::ask_administrator(&req);
            api::refresh_options();
            r
        }
        Err(e) if api::is_service_registered() && api::host_options().is_none() => {
            log::warn!("setting not changed: {e}");
            Err("Tether's service is not running. Nothing was changed.".to_owned())
        }
        r => r,
    }
}

/// Windows would ask for an administrator now (the hint in Settings).
pub fn needs_administrator() -> bool {
    #[cfg(windows)]
    return api::is_service_registered() && !api::is_admin() && !librustdesk::ipc::gate::user_may_change();
    #[cfg(not(windows))]
    false
}

#[cfg(windows)]
pub mod win {
    use super::*;
    use crate::agent_elevated::{is_pipe_name, win as elevated, Child, Launch, Pipe};
    use std::{
        any::Any,
        io::{BufRead, BufReader, Read, Write},
        process::ExitCode,
        time::Duration,
    };
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{SendInput, INPUT},
        WindowsAndMessaging::{MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, SW_SHOWNORMAL},
    };

    pub const ARG: &str = "--apply-settings";
    const PIPE: &str = "tether-settings-";
    const UNCONFIRMED: &str = "The change was not confirmed. Check the setting below.";
    const REQUEST_MAX: u64 = 4096;

    pub(super) fn ask_administrator(req: &Request) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let (_, locked) = elevated::open_locked(&exe)?;
        let name = elevated::pipe_name(PIPE)?;
        let pipe = elevated::create_pipe(&name)?;
        ask(pipe, locked.as_ref(), || elevated::launch(&exe, &[ARG, &format!("pipe:{name}")], crate::app::front_main_window(), SW_SHOWNORMAL), req)
    }

    fn ask(mut pipe: Box<dyn Pipe>, locked: &dyn Any, launch: impl FnOnce() -> Result<Box<dyn Child>, Launch>, req: &Request) -> Result<(), String> {
        let mut child = launch().map_err(|e| match e {
            Launch::Declined => UNCHANGED.to_owned(),
            Launch::Failed(e) => e,
        })?;
        let pid = pipe.accept(child.as_mut(), Duration::from_secs(30)).map_err(|e| format!("{e}. Nothing was changed."))?;
        if pid != child.pid() || !child.runs(locked) {
            return Err("Windows started another program. Nothing was changed.".to_owned());
        }
        let line = serde_json::to_string(req).map_err(|e| e.to_string())? + "\n";
        // From here on the helper may have made the change. It may also ask a question first.
        let answer = pipe.write_all(line.as_bytes(), Duration::from_secs(10)).and_then(|_| pipe.read_line(1024, Duration::from_secs(120)));
        match answer {
            Ok(a) if a == "ok" => Ok(()),
            Ok(a) => Err(a),
            Err(e) => {
                log::warn!("settings helper: {e}");
                Err(UNCONFIRMED.to_owned())
            }
        }
    }

    /// `--apply-settings pipe:<name>`, started by the prompt.
    pub fn helper(args: &[String]) -> ExitCode {
        let r = match args {
            [name] => name.strip_prefix("pipe:").filter(|n| is_pipe_name(n, PIPE)).ok_or_else(|| "bad pipe name".to_owned()),
            _ => Err("bad arguments".to_owned()),
        }
        .and_then(|name| if api::is_admin() { Ok(name) } else { Err("not an administrator".to_owned()) })
        .and_then(|name| librustdesk::ipc::connect_own_window(name).map_err(|e| e.to_string()))
        .and_then(|(pipe, same_user)| serve(pipe, |q| same_user || confirmed(q), |req| send(req, api::set_host_option)));
        match r {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                log::warn!("settings helper: {e}");
                ExitCode::FAILURE
            }
        }
    }

    /// One request, one answer line. No policy request: this administrator may have no cached
    /// policy and no relay may answer. The service enforces the policy itself.
    fn serve(mut pipe: impl Read + Write, confirm: impl FnOnce(&str) -> bool, send: impl FnOnce(&Request) -> Result<(), String>) -> Result<(), String> {
        let mut line = String::new();
        BufReader::new((&mut pipe).take(REQUEST_MAX)).read_line(&mut line).map_err(|e| e.to_string())?;
        let result = line
            .strip_suffix('\n')
            .and_then(|l| serde_json::from_str::<Request>(l).ok())
            .ok_or_else(|| "The request was not understood. Nothing was changed.".to_owned())
            .and_then(|req| {
                check(&req)?;
                // A standard user controls the window and may have asked for one thing and sent another.
                if !confirm(&question(&req, crate::lang::german())) {
                    return Err(UNCHANGED.to_owned());
                }
                send(&req)
            });
        let answer = result.as_ref().map_or_else(|e| e.replace(['\r', '\n'], " "), |_| "ok".to_owned());
        pipe.write_all(format!("{answer}\n").as_bytes()).and_then(|_| pipe.flush()).map_err(|e| e.to_string())?;
        result
    }

    fn question(req: &Request, german: bool) -> String {
        match req {
            Request::Password(_) if german => "Neues dauerhaftes Passwort für diesen Computer festlegen?".to_owned(),
            Request::Password(_) => "Set a new permanent password for this computer?".to_owned(),
            Request::Option { key, .. } if key == "2fa" && german => "Zwei-Faktor-Authentifizierung für diesen Computer ändern?".to_owned(),
            Request::Option { key, .. } if key == "2fa" => "Change two-factor sign-in for this computer?".to_owned(),
            Request::Option { key, value } => {
                // Nothing in the value may rearrange the question.
                let value: String = value.chars().map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '?' }).collect();
                if german {
                    format!("'{key}' für diesen Computer auf '{value}' ändern?")
                } else {
                    format!("Change '{key}' to '{value}' for this computer?")
                }
            }
        }
    }

    fn confirmed(question: &str) -> bool {
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (text, title) = (w(question), w(crate::APP_NAME));
        unsafe {
            // When another window took the focus meanwhile, only the process with the last input may come to the front:
            // an empty mouse event (all zero, it moves nothing) counts. Without the focus no key reaches the question.
            SendInput(1, &std::mem::zeroed::<INPUT>(), size_of::<INPUT>() as i32);
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND) == IDYES
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{cell::RefCell, io::Cursor, rc::Rc};

        const PW: &str = "Correct-horse-42";

        struct Helper {
            same_file: bool,
        }

        impl Child for Helper {
            fn pid(&self) -> u32 {
                7
            }
            fn runs(&self, _: &dyn Any) -> bool {
                self.same_file
            }
            fn wait(&mut self, _: Duration) -> Option<u32> {
                None
            }
        }

        struct FakePipe {
            client: u32,
            answer: Option<&'static str>,
            sent: Rc<RefCell<String>>,
        }

        impl Pipe for FakePipe {
            fn accept(&mut self, _: &mut dyn Child, _: Duration) -> Result<u32, String> {
                Ok(self.client)
            }
            fn read_line(&mut self, _: usize, _: Duration) -> Result<String, String> {
                self.answer.map(str::to_owned).ok_or_else(|| "no answer in time".to_owned())
            }
            fn write_all(&mut self, bytes: &[u8], _: Duration) -> Result<(), String> {
                self.sent.borrow_mut().push_str(std::str::from_utf8(bytes).unwrap());
                Ok(())
            }
        }

        /// The window's result and what the helper got.
        fn window(client: u32, same_file: bool, answer: Option<&'static str>, launch: Option<Launch>) -> (Result<(), String>, String) {
            let sent = Rc::new(RefCell::new(String::new()));
            let pipe = Box::new(FakePipe { client, answer, sent: sent.clone() });
            let r = ask(pipe, &(), || launch.map_or_else(|| Ok(Box::new(Helper { same_file }) as Box<dyn Child>), Err), &Request::Password(PW.into()));
            let sent = sent.borrow().clone();
            (r, sent)
        }

        #[test]
        fn only_the_started_helper_gets_the_change() {
            let (r, sent) = window(7, true, Some("ok"), None);
            assert_eq!((r, sent), (Ok(()), format!("{{\"password\":\"{PW}\"}}\n")));
            for (client, same_file) in [(8, true), (7, false)] {
                let (r, sent) = window(client, same_file, Some("ok"), None);
                assert!(r.unwrap_err().contains("Nothing was changed") && sent.is_empty());
            }
            assert_eq!(window(7, true, None, Some(Launch::Declined)), (Err(UNCHANGED.into()), String::new()));
            // No answer: it may have been changed all the same.
            assert_eq!(window(7, true, None, None).0, Err(UNCONFIRMED.into()));
            assert_eq!(window(7, true, Some("locked:x: no"), None).0, Err("locked:x: no".into()));
        }

        struct Duplex(Cursor<Vec<u8>>, Rc<RefCell<Vec<u8>>>);
        impl Read for Duplex {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(b)
            }
        }
        impl Write for Duplex {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1.borrow_mut().write(b)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        /// The helper's answer line, the question it asked and the change it sent.
        fn helper_gets(line: &str, yes: bool) -> (String, String, Option<Request>) {
            let (out, asked, sent) = (Rc::new(RefCell::new(Vec::new())), RefCell::new(String::new()), RefCell::new(None));
            let _ = serve(
                Duplex(Cursor::new(line.as_bytes().to_vec()), out.clone()),
                |q| {
                    *asked.borrow_mut() = q.to_owned();
                    yes
                },
                |r| {
                    *sent.borrow_mut() = Some(r.clone());
                    Ok(())
                },
            );
            let answer = String::from_utf8(out.borrow().clone()).unwrap();
            (answer, asked.into_inner(), sent.into_inner())
        }

        #[test]
        fn the_helper_checks_and_asks_before_it_changes_anything() {
            let option = |key: &str, value: &str| Request::Option { key: key.into(), value: value.into() };
            let line = |r: &Request| serde_json::to_string(r).unwrap() + "\n";

            let good = option("approve-mode", "click");
            let ask = |r: &Request| question(r, crate::lang::german());
            assert_eq!(helper_gets(&line(&good), true), ("ok\n".into(), ask(&good), Some(good.clone())));
            assert_eq!(question(&good, false), "Change 'approve-mode' to 'click' for this computer?");
            assert_eq!(question(&good, true), "'approve-mode' für diesen Computer auf 'click' ändern?");
            let (answer, _, sent) = helper_gets(&line(&good), false);
            assert!(answer.contains("Nothing was changed") && sent.is_none());

            let pw = Request::Password(PW.into());
            let (_, asked, _) = helper_gets(&line(&pw), true);
            assert!(asked == ask(&pw) && !asked.contains(PW));
            let tfa = option("2fa", "secret");
            let (_, asked, _) = helper_gets(&line(&tfa), true);
            assert!(asked == ask(&tfa) && !asked.contains("secret"));
            let (_, asked, _) = helper_gets(&line(&option("key", "a\n\u{202e}b")), true);
            assert!(asked.contains("'a??b'"), "{asked}");

            let long = line(&option("2fa", &"x".repeat(5000)));
            for bad in [
                line(&Request::Password("weak".into())),
                line(&option("tether-install-uuid", "x")),
                line(&option("stop-service", "Y")),
                line(&option("approve-mode", &"x".repeat(513))),
                long,
                "{}\n".into(),
                "no json\n".into(),
                serde_json::to_string(&good).unwrap(), // cut off
            ] {
                let (answer, asked, sent) = helper_gets(&bad, true);
                assert!(answer != "ok\n" && asked.is_empty() && sent.is_none(), "{bad}");
            }
        }

        /// The real pipe with this process at both ends: same program, same session, same user.
        #[test]
        fn the_helper_finds_the_window_behind_the_pipe() {
            let name = elevated::pipe_name(PIPE).unwrap();
            assert!(is_pipe_name(&name, PIPE));
            let _server = elevated::create_pipe(&name).unwrap();
            let (_, same_user) = librustdesk::ipc::connect_own_window(&name).unwrap();
            assert!(same_user);
        }
    }
}
