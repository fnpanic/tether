//! Command line and `tether://connect/<id>` links. Everything not listed here (`--server`, `--cm`,
//! `--service`, `--install-service`, `--password`, …) is left to the core's `core_main`.

use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{Mutex, OnceLock},
};

use crate::{diag, policy, security, update};

const HELP: &str = "\
Usage: tether [command]

  (no command)                      start Tether
  --connect <id> [password]         open a session to <id> (a positional or --password <pw>
                                    value is visible in the process list: prefer the next two)
      --password-stdin              read the password from the first line of stdin
      --password-env <VAR>          read the password from environment variable VAR
      --file-transfer               open file transfer instead of the remote screen
  --terminal <id> [options]         open a terminal (command line) on <id>, where you and the
                                    computer are allowed one; options as for --connect
      --view-only                   do not send mouse or keyboard input
      --relay                       accepted for compatibility, no effect
      --fullscreen                  open the session window in full screen
  tether://connect/<id>             same as --connect <id> (links never carry passwords)
  --get-id                          print this device's ID
  --version                         print the version
  --check-update                    check for an update and print the result
  --policy-refresh                  fetch the organisation policy now
  --set-password                    set the permanent password of this computer to the first line of
                                    stdin (scripts, as administrator)
  --diagnostics <out.zip>           write a diagnostics archive (logs, settings without secrets)
  --diag-upload <code>              send the diagnostics to support with a ticket code (as Settings ›
                                    Diagnostics › Send to support)
  --help, -h, /?                    show this help

Exit codes: 0 ok, 1 error, 2 bad arguments, 3 offline, 4 policy signature rejected,
5 not allowed by policy, 6 update required, 7 password too weak, 8 administrator rights needed,
9 Tether does not run on this computer.";

#[derive(Debug, Clone, PartialEq)]
pub enum Password {
    Stdin,
    Env(String),
    Value(String),
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Connect {
    pub peer: String,
    /// `default`, `file-transfer` or `terminal`.
    pub conn: String,
    #[serde(skip)]
    pub password: Option<Password>,
    pub view_only: bool,
    pub relay: bool,
    pub fullscreen: bool,
    /// Opened from an invitation: the key fingerprint the other computer must have (invites.rs).
    #[serde(skip)]
    pub fingerprint: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Connect(Connect),
    GetId,
    Version,
    Help,
    Diagnostics(PathBuf),
    DiagUpload(String),
    CheckUpdate,
    PolicyRefresh,
    SetPassword,
}

/// `--help`: an instance build names its own binary and link scheme (`tether-<i>`).
pub fn help() -> String {
    let bin = crate::APP_NAME.to_lowercase();
    HELP.replace("Usage: tether ", &format!("Usage: {bin} ")).replace("  tether://", &format!("  {}", uri_prefix()))
}

/// `tether://`, `tether-<i>://` for an instance build (its deep-link scheme, scripts/instance-config.sh).
fn uri_prefix() -> String {
    format!("{}://", crate::APP_NAME.to_lowercase())
}

fn is_link(arg: &str) -> bool {
    let prefix = uri_prefix();
    arg.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
}

/// `tether://connect/<id>` (optional trailing `/`). Nothing else: no query, no password.
pub fn parse_uri(uri: &str) -> Result<Connect, String> {
    let prefix = uri_prefix();
    let rest = uri
        .get(..prefix.len())
        .filter(|p| p.eq_ignore_ascii_case(&prefix))
        .map(|_| &uri[prefix.len()..])
        .ok_or_else(|| format!("not a {prefix} link"))?;
    let peer = rest
        .strip_prefix("connect/")
        .map(|p| p.strip_suffix('/').unwrap_or(p))
        .ok_or_else(|| format!("only {prefix}connect/<id> links are supported"))?;
    security::check_peer_id(peer)?;
    Ok(Connect { peer: peer.to_owned(), conn: "default".into(), ..Default::default() })
}

/// `None`: not a Tether command, the core handles it.
pub fn parse(args: &[String]) -> Option<Result<Cmd, String>> {
    let first = args.first()?;
    if is_link(first) {
        if args.len() > 1 {
            return Some(Err(format!("a {} link takes no other arguments", uri_prefix())));
        }
        return Some(parse_uri(first).map(Cmd::Connect));
    }
    let simple = match first.as_str() {
        "--get-id" => Some(Cmd::GetId),
        "--version" => Some(Cmd::Version),
        "--help" | "-h" | "/?" => Some(Cmd::Help),
        "--check-update" => Some(Cmd::CheckUpdate),
        "--policy-refresh" => Some(Cmd::PolicyRefresh),
        "--set-password" => Some(Cmd::SetPassword),
        _ => None,
    };
    if let Some(cmd) = simple {
        return Some(if args.len() == 1 { Ok(cmd) } else { Err(format!("{first} takes no arguments")) });
    }
    match first.as_str() {
        "--diagnostics" => Some(match args {
            [_, out] if !out.starts_with("--") => Ok(Cmd::Diagnostics(PathBuf::from(out))),
            _ => Err("usage: --diagnostics <out.zip>".into()),
        }),
        "--diag-upload" => Some(match args {
            [_, code] if !code.starts_with("--") => Ok(Cmd::DiagUpload(code.clone())),
            _ => Err("usage: --diag-upload <code>".into()),
        }),
        "--connect" | "--file-transfer" | "--terminal" => Some(parse_connect(args).map(Cmd::Connect)),
        // RustDesk's: passed on to the core it would open the remote screen instead.
        "--view-camera" => Some(Err(format!("{first}: Tether has no camera view"))),
        // The core's setter: shows the password in the process list, takes any, always exits 0.
        _ if args.iter().any(|a| a == "--password") => Some(Err("use --set-password: it reads the password from standard input".into())),
        _ => None,
    }
}

fn parse_connect(args: &[String]) -> Result<Connect, String> {
    let peer = args.get(1).filter(|p| !p.starts_with("--")).ok_or("usage: --connect <id> [options]")?;
    let peer = peer.replace(' ', "");
    security::check_peer_id(&peer)?;
    let mut c = Connect { peer, conn: args[0].trim_start_matches("--").replace("connect", "default"), ..Default::default() };
    let mut it = args[2..].iter();
    fn set_pw(c: &mut Connect, p: Password) -> Result<(), String> {
        match c.password.replace(p) {
            Some(_) => Err("give the password only once".to_owned()),
            None => Ok(()),
        }
    }
    while let Some(a) = it.next() {
        match a.as_str() {
            "--password-stdin" => set_pw(&mut c, Password::Stdin)?,
            "--password-env" => {
                let var = it.next().filter(|v| !v.starts_with("--")).ok_or("--password-env needs a variable name")?;
                set_pw(&mut c, Password::Env(var.clone()))?
            }
            // RustDesk spelling, kept for compatibility.
            "--password" => {
                let pw = it.next().ok_or("--password needs a value")?;
                set_pw(&mut c, Password::Value(pw.clone()))?
            }
            "--file-transfer" => c.conn = "file-transfer".into(),
            "--view-only" => c.view_only = true,
            "--relay" => c.relay = true,
            "--fullscreen" => c.fullscreen = true,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            pw => set_pw(&mut c, Password::Value(pw.to_owned()))?,
        }
    }
    Ok(c)
}

/// The first line without its end and without the byte order mark PowerShell may send first.
fn first_line(mut r: impl std::io::BufRead) -> Result<String, String> {
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(line.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\n']).to_owned())
}

/// `--set-password`: the same rules as Settings, for an administrator's script. `send` hands it to
/// the process that hosts here (it also refuses what the policy locks), tried for `tries` seconds.
/// `check` gets the policy first: right after an install nobody here has it yet.
fn set_password(admin: bool, input: impl std::io::BufRead, check: impl Fn() -> Result<(), String>, tries: u32, send: impl Fn(&str) -> Result<bool, String>) -> Result<String, String> {
    if !admin {
        return Err("admin: run this as administrator (macOS: with sudo).".into());
    }
    let pw = first_line(input)?;
    if pw.is_empty() {
        return Err("usage: pass the password as the first line of standard input.".into());
    }
    check().map_err(|e| format!("{e}\nThe password was not set: your organisation's policy could not be checked."))?;
    policy::require("security.permanent-password", "Your organisation does not allow a permanent password.")?;
    security::check_password_strength(&pw).map_err(|e| format!("weak: {e}"))?;
    // Right after an install the service may still be starting.
    let mut last = String::new();
    for i in 0..tries {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        match send(&pw) {
            Ok(true) => return Ok("password set".into()),
            Ok(false) => return Err("The password could not be saved.".into()),
            Err(e) if e == librustdesk::ipc::PASSWORD_LOCKED => return Err("locked:security.permanent-password: Your organisation does not allow a permanent password.".into()),
            Err(e) => last = e,
        }
    }
    Err(format!("no-host: Tether does not run on this computer: {last}"))
}

/// What the host goes by: a locked policy value, else its own option (the policy only sets the
/// default there), else (no answer, or no policy there yet) the policy value.
fn in_use(locked: bool, policy: String, host: Option<&String>) -> String {
    host.filter(|v| !locked && !v.is_empty()).cloned().unwrap_or(policy)
}

/// The host's `approve-mode` and `verification-method` under which it keeps a permanent password
/// but accepts nobody with it.
fn password_unused(approve: &str, verify: &str) -> Option<&'static str> {
    match (approve, verify) {
        ("click", _) => Some("warning: \"How others get in\" is \"Accept only\" here (security.approve-mode = click): this computer does not accept passwords, somebody there must click Accept."),
        (_, "use-temporary-password") => Some("warning: \"Accepted passwords\" is \"One-time\" here (security.verification-method = use-temporary-password): this computer does not accept the permanent password."),
        _ => None,
    }
}

fn read_password(p: &Password) -> Result<String, String> {
    let pw = match p {
        Password::Value(v) => v.clone(),
        Password::Env(var) => std::env::var(var).map_err(|_| format!("environment variable {var} is not set"))?,
        Password::Stdin => first_line(std::io::stdin().lock())?,
    };
    if pw.len() > 128 {
        return Err("password too long".into());
    }
    Ok(pw)
}

/// The session requested on the command line, with its password, for `app.rs`.
static CONNECT: OnceLock<Mutex<Option<(Connect, Option<String>)>>> = OnceLock::new();

pub fn take_connect() -> Option<(Connect, Option<String>)> {
    CONNECT.get()?.lock().unwrap().take()
}

/// Set (to a code of `refusal_text`) for the Tether that a refused link or shortcut starts to say why (`app.rs`).
pub const REFUSED_ENV: &str = "TETHER_REFUSED";

/// The code to show in a window for the refusal `e`. None: only on the console, for scripts. A
/// session to the own ID always gets one.
fn refusal_code(args: &[String], shortcut: bool, e: &str) -> Option<&'static str> {
    if e == security::SELF_REFUSED {
        return Some("own-id");
    }
    let link = args.first().is_some_and(|a| is_link(a));
    (shortcut || link).then_some(match e {
        _ if e.starts_with("locked:") => "not-now",
        _ if e.starts_with("password:") => "password",
        _ if link => "invalid-link",
        _ => "invalid-shortcut",
    })
}

/// Only these texts reach the main window, whatever another local process sends as the code.
pub fn refusal_text(code: &str) -> Option<String> {
    match code {
        "own-id" => Some(security::SELF_REFUSED.to_owned()),
        "password" => Some("The password for this shortcut could not be read, so no session was opened. The environment variable it names may not be set, or the password is too long.".to_owned()),
        "invalid-shortcut" => Some("This shortcut is not valid, so no session was opened. Check the ID and the options after --connect in its target.".to_owned()),
        "invalid-link" => Some(format!("This link is not valid, so no session was opened. A link looks like {}connect/123456789.", uri_prefix())),
        // The reason itself (policy, update required), which this process knows too.
        "not-now" => Some(policy::check_outgoing().err().unwrap_or_else(|| "The link or shortcut was refused a moment ago. Open it again.".to_owned())),
        _ => None,
    }
}

/// Windows started this process from a shortcut (.lnk): nobody reads its error output.
fn from_shortcut() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetStartupInfoW, STARTF_TITLEISLINKNAME, STARTUPINFOW};
        let mut i: STARTUPINFOW = std::mem::zeroed();
        GetStartupInfoW(&mut i);
        i.dwFlags & STARTF_TITLEISLINKNAME != 0
    }
    #[cfg(not(windows))]
    false
}

/// Says on the console why the start was refused; a link or shortcut has none, so a Tether started
/// for it shows the reason in the main window, or hands it to the running one (app.rs).
fn refuse(args: &[String], e: &str) {
    console();
    eprintln!("{e}");
    let Some(code) = refusal_code(args, from_shortcut(), e) else { return };
    hbb_common::log::warn!("link or shortcut refused: {e}");
    if let Ok(exe) = std::env::current_exe() {
        use std::process::{Command, Stdio};
        let child = Command::new(exe).env(REFUSED_ENV, code).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Err(err) = child {
            hbb_common::log::warn!("refusal notice: {err}");
        }
    }
}

/// argv[1] of a session request a second process hands to the running instance (`app.rs`).
pub const FORWARD_ARG: &str = "--forwarded-connect";

/// Session request + password as one hex token: survives the single-instance channel's `|`
/// separators and never appears on a command line (it travels in a local window message).
pub fn encode_forward(c: &Connect, password: Option<&str>) -> String {
    let json = serde_json::json!({ "c": c, "pw": password }).to_string();
    json.bytes().map(|b| format!("{b:02x}")).collect()
}

/// Inverse of [`encode_forward`], with the same checks as the command line.
pub fn decode_forward(hex: &str) -> Result<(Connect, Option<String>), String> {
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| hex.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok()))
        .collect::<Option<Vec<u8>>>()
        .ok_or("bad forwarded request")?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let c: Connect = serde_json::from_value(v["c"].clone()).map_err(|e| e.to_string())?;
    security::check_peer_id(&c.peer)?;
    if !matches!(c.conn.as_str(), "default" | "file-transfer" | "terminal") {
        return Err("unsupported connection type".into());
    }
    let pw = v["pw"].as_str().map(str::to_owned);
    if pw.as_ref().is_some_and(|p| p.len() > 128) {
        return Err("password too long".into());
    }
    Ok((c, pw))
}

/// Windows release builds have no console; print into the one we were started from.
fn console() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

fn exit_for(err: &str) -> u8 {
    if err.starts_with("offline:") {
        3
    } else if err.contains("untrusted key") || err.contains("signature") {
        4
    } else if err.starts_with("locked:update-required") {
        6
    } else if err.starts_with("locked:") {
        5
    } else if err.starts_with("weak:") {
        7
    } else if err.starts_with("admin:") {
        8
    } else if err.starts_with("no-host:") {
        9
    } else if err.starts_with("usage:") {
        2
    } else {
        1
    }
}

/// Runs Tether's own commands before the core starts. `Some(code)`: exit now.
pub fn run(args: &[String]) -> Option<ExitCode> {
    let cmd = match parse(args)? {
        Ok(c) => c,
        Err(e) => {
            refuse(args, &e);
            eprintln!("\n{}", help());
            return Some(ExitCode::from(2));
        }
    };
    if !matches!(cmd, Cmd::Connect(_)) {
        console();
    }
    let result: Result<String, String> = match cmd {
        Cmd::Help => Ok(help()),
        Cmd::Version => Ok(update::VERSION.into()),
        Cmd::GetId => Ok(librustdesk::ipc::get_id()),
        Cmd::Diagnostics(out) => diag::export_to(&out).map(|_| format!("wrote {}", out.display())),
        Cmd::DiagUpload(code) => diag::upload(&code).map(|()| "sent".to_owned()),
        Cmd::SetPassword => set_password(librustdesk::ui::api::is_admin(), std::io::stdin().lock(), policy::refresh_or_cached, 20, librustdesk::ui::api::set_host_password).inspect(|_| {
            let (eff, host) = (policy::effective(), librustdesk::ui::api::host_options().unwrap_or_default());
            let used = |id: &str, option: &str| in_use(eff.is_locked(id), eff.get(id).to_owned(), host.get(option));
            if let Some(w) = password_unused(&used("security.approve-mode", "approve-mode"), &used("security.verification-method", "verification-method")) {
                eprintln!("{w}");
            }
        }),
        Cmd::PolicyRefresh => policy::refresh().map(|_| {
            let e = policy::effective();
            format!("policy serial {} ({})", e.serial, e.sources.join(", "))
        }),
        Cmd::CheckUpdate => update::check().and_then(|s| {
            let line = match s["version"].as_str() {
                Some(v) => format!("update {v} available (installed {})", update::VERSION),
                None => format!("{} is up to date", update::VERSION),
            };
            if update::blocked() {
                Err(format!("locked:update-required: {line}; this version may not be used for sessions"))
            } else {
                Ok(line)
            }
        }),
        Cmd::Connect(c) => {
            let checked = security::check_not_self(&c.peer)
                .and_then(|_| policy::check_outgoing())
                .and_then(|_| c.password.as_ref().map(read_password).transpose().map_err(|e| format!("password: {e}")));
            return match checked {
                Ok(pw) => {
                    let _ = CONNECT.set(Mutex::new(Some((c, pw))));
                    None
                }
                Err(e) => {
                    refuse(args, &e);
                    Some(ExitCode::from(if e.starts_with("locked:") { exit_for(&e) } else { 2 }))
                }
            };
        }
    };
    Some(match result {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(exit_for(&e))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Option<Result<Cmd, String>> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn connect(s: &str) -> Connect {
        match p(s) {
            Some(Ok(Cmd::Connect(c))) => c,
            other => panic!("{s}: {other:?}"),
        }
    }

    #[test]
    fn connect_forms() {
        let c = connect("--connect 123456789");
        assert_eq!((c.peer.as_str(), c.conn.as_str(), c.password), ("123456789", "default", None));
        assert_eq!(connect("--connect 123456789 hunter2").password, Some(Password::Value("hunter2".into())));
        assert_eq!(connect("--connect 123456789 --password-stdin").password, Some(Password::Stdin));
        assert_eq!(connect("--connect 1234567 --password-env PW").password, Some(Password::Env("PW".into())));
        let c = connect("--connect 123456789 --file-transfer --view-only --relay --fullscreen");
        assert!(c.view_only && c.relay && c.fullscreen);
        assert_eq!(c.conn, "file-transfer");
        // Old form: the connection type as the command.
        assert_eq!(connect("--file-transfer 123456789 pw").conn, "file-transfer");
        let c = connect("--terminal 123456789 --password-stdin");
        assert_eq!((c.conn.as_str(), &c.password), ("terminal", &Some(Password::Stdin)));
        assert_eq!(decode_forward(&encode_forward(&c, None)).unwrap().0.conn, "terminal");
    }

    #[test]
    fn bad_args_are_errors() {
        for s in [
            "--connect",
            "--connect --view-only",
            "--connect 12;3",
            "--connect 123456789 --bogus",
            "--connect 123456789 a b",
            "--connect 123456789 --password-stdin pw",
            "--connect 123456789 --password-env",
            "--get-id extra",
            "--diagnostics",
            "--diag-upload",
            "--set-password Correct-horse-42",
            "--password Secret-1234",
            "--no-server --password Secret-1234",
            "--view-camera 123456789",
            "--terminal",
        ] {
            assert!(matches!(p(s), Some(Err(_))), "{s} accepted");
        }
    }

    #[test]
    fn simple_commands_and_core_passthrough() {
        assert_eq!(p("--get-id"), Some(Ok(Cmd::GetId)));
        assert_eq!(p("--version"), Some(Ok(Cmd::Version)));
        assert_eq!(p("--check-update"), Some(Ok(Cmd::CheckUpdate)));
        assert_eq!(p("--policy-refresh"), Some(Ok(Cmd::PolicyRefresh)));
        assert_eq!(p("--diagnostics out.zip"), Some(Ok(Cmd::Diagnostics("out.zip".into()))));
        assert_eq!(p("--set-password"), Some(Ok(Cmd::SetPassword)));
        assert_eq!(p("--diag-upload K7Q2M9XD"), Some(Ok(Cmd::DiagUpload("K7Q2M9XD".into()))));
        for core in ["--server", "--cm", "--service", "--install-service", "--tray", "--terminal-helper"] {
            assert_eq!(p(core), None, "{core}");
        }
        assert_eq!(p(""), None);
    }

    #[test]
    fn set_password_codes() {
        let run = |admin, input: &str, send: fn(&str) -> Result<bool, String>| match set_password(admin, input.as_bytes(), || Ok(()), 1, send) {
            Ok(_) => 0,
            Err(e) => exit_for(&e),
        };
        let sent: fn(&str) -> Result<bool, String> = |p| if p == "Correct-horse-42" { Ok(true) } else { panic!("sent {p:?}") };
        let never: fn(&str) -> Result<bool, String> = |p| panic!("sent {p:?}");
        assert_eq!(run(true, "Correct-horse-42", sent), 0);
        assert_eq!(run(true, "\u{feff}Correct-horse-42\r\nsecond line\n", sent), 0);
        assert_eq!(run(true, "weak\n", never), 7);
        assert_eq!(run(true, "", never), 2);
        assert_eq!(run(false, "Correct-horse-42", never), 8);
        assert_eq!(run(true, "Correct-horse-42", |_| Err(librustdesk::ipc::PASSWORD_LOCKED.into())), 5);
        assert_eq!(run(true, "Correct-horse-42", |_| Err("no pipe".into())), 9);
        assert_eq!(run(true, "Correct-horse-42", |_| Ok(false)), 1);
        // No relay answers and no policy is known: nothing is sent.
        let e = set_password(true, "Correct-horse-42".as_bytes(), || Err("offline: no route".into()), 1, never).unwrap_err();
        assert_eq!(exit_for(&e), 3);
    }

    #[test]
    fn a_password_nobody_gets_in_with_is_warned_about() {
        assert!(password_unused("click", "both").unwrap().contains("security.approve-mode"));
        assert!(password_unused("both", "use-temporary-password").unwrap().contains("security.verification-method"));
        assert_eq!(password_unused("both", "both").or(password_unused("password", "use-permanent-password")), None);
        let (click, both, empty) = ("click".to_owned(), "both".to_owned(), String::new());
        assert_eq!(in_use(false, click.clone(), Some(&both)), "both", "the user's choice beats an unlocked policy value");
        assert_eq!(in_use(false, both.clone(), Some(&click)), "click");
        assert_eq!(in_use(true, click.clone(), Some(&both)), "click", "the host does not have the new policy yet");
        assert_eq!((in_use(false, click.clone(), None), in_use(false, click.clone(), Some(&empty))), (click.clone(), click));
    }

    /// In a process of its own: the pipe's name comes from the app name, which is global.
    #[cfg(windows)]
    #[test]
    fn a_password_the_host_saved_counts_without_the_local_copy() {
        use hbb_common::tokio;
        use librustdesk::ipc::{new_listener, Connection, Data};
        const CHILD: &str = "TETHER_TEST_PASSWORD_HOST";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["a_password_the_host_saved_counts_without_the_local_copy", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return;
        }
        *hbb_common::config::APP_NAME.write().unwrap() = format!("TetherTest{}", std::process::id());
        let (ready, started) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(async move {
                let mut incoming = new_listener("").await.unwrap();
                ready.send(()).unwrap();
                while let Some(Ok(s)) = incoming.next().await {
                    let mut s = Connection::new(s);
                    match s.next().await {
                        // Saves the password, then ends before it hands out its configuration.
                        Ok(Some(Data::Config((name, Some(_))))) => s.send(&Data::Config((name, Some("Y".into())))).await.unwrap(),
                        Ok(Some(Data::Options(None))) => s.send(&Data::Options(Some([("approve-mode".to_owned(), "click".to_owned())].into()))).await.unwrap(),
                        _ => {}
                    }
                }
            })
        });
        started.recv().unwrap();
        assert_eq!(librustdesk::ui::api::set_host_password("Correct-horse-42"), Ok(true));
        assert_eq!(librustdesk::ui::api::host_options().unwrap()["approve-mode"], "click");
    }

    #[test]
    fn a_refused_link_or_shortcut_is_shown_in_a_window() {
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let link = args(&format!("{}connect/123456789", uri_prefix()));
        let script = args("--connect 123456789");
        let locked = "locked:connect.outgoing: Your organisation does not allow connecting to other devices.";
        assert_eq!(refusal_code(&link, false, locked), Some("not-now"));
        assert_eq!(refusal_code(&link, false, "invalid ID"), Some("invalid-link"));
        assert_eq!(refusal_code(&script, true, "unknown option --x"), Some("invalid-shortcut"));
        assert_eq!(refusal_code(&script, true, "password: environment variable X is not set"), Some("password"));
        assert_eq!(refusal_code(&script, true, locked), Some("not-now"));
        assert_eq!(refusal_code(&script, false, locked), None, "a script reads its console");
        assert_eq!(refusal_code(&script, false, security::SELF_REFUSED), Some("own-id"));
        for code in ["not-now", "password", "invalid-link", "invalid-shortcut", "own-id"] {
            assert!(refusal_text(code).is_some_and(|t| !t.is_empty()), "{code}");
        }
        assert_eq!(refusal_text("Call 0900 now"), None);
    }

    #[test]
    fn forward_round_trip() {
        let c = connect("--connect 123456789 --file-transfer --view-only");
        let hex = encode_forward(&c, Some("a|b c\"é"));
        assert!(hex.chars().all(|ch| ch.is_ascii_hexdigit()));
        let (d, pw) = decode_forward(&hex).unwrap();
        assert_eq!((d.peer.as_str(), d.conn.as_str(), d.view_only, pw.as_deref()), ("123456789", "file-transfer", true, Some("a|b c\"é")));
        assert_eq!(decode_forward(&encode_forward(&c, None)).unwrap().1, None);
        let bad = Connect { peer: "1;2".into(), conn: "default".into(), ..Default::default() };
        assert!(decode_forward(&encode_forward(&bad, None)).is_err());
        let bad = Connect { conn: "port-forward".into(), ..c.clone() };
        assert!(decode_forward(&encode_forward(&bad, None)).is_err());
        assert!(decode_forward(&encode_forward(&c, Some(&"x".repeat(129)))).is_err());
        assert!(decode_forward("zz").is_err());
    }

    #[test]
    fn uri_prefix_follows_the_app_name() {
        assert_eq!(uri_prefix(), format!("{}://", crate::APP_NAME.to_lowercase()));
        if env!("TETHER_INSTANCE").is_empty() {
            assert_eq!(uri_prefix(), "tether://");
            assert_eq!(help(), HELP);
        } else {
            let i = env!("TETHER_INSTANCE");
            assert!(help().starts_with(&format!("Usage: tether-{i} [command]\n")));
            assert!(help().contains(&format!("\n  tether-{i}://connect/<id>   ")));
            assert!(!help().contains(" tether://"));
        }
    }

    #[test]
    fn uris() {
        let u = |rest: &str| format!("{}{rest}", uri_prefix());
        assert_eq!(connect(&u("connect/123456789")).peer, "123456789");
        assert_eq!(connect(&format!("{}connect/123456789/", uri_prefix().to_uppercase())).peer, "123456789");
        for bad in [
            u("connect/123456789?password=x"),
            u("connect/123456789/x"),
            u("file-transfer/123456789"),
            u("terminal/123456789"),
            u("connect/"),
            u("connect/1@2#3"),
        ] {
            assert!(matches!(p(&bad), Some(Err(_))), "{bad} accepted");
        }
        assert!(matches!(p(&u("connect/123456789 pw")), Some(Err(_))));
        // Another build's scheme is not this app's link.
        let other = if env!("TETHER_INSTANCE").is_empty() { "tether-north://" } else { "tether://" };
        assert!(parse_uri(&format!("{other}connect/123456789")).is_err());
    }
}
