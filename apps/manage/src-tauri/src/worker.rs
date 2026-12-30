//! One process per signed-in person: this program started as `worker`, talked to in JSON lines
//! (`{"id","cmd","args"}` in, `{"id","ok"|"err"}` out, and `{"event":…}` on its own account). It alone
//! holds the person's key and runs the commands of the desktop app's code as that one person. It
//! shuts itself in first ([`isolate`]): the person's folder, the service's log and the system's own
//! files, nothing of other people. It asks the relays who the person is at the start, every
//! `Times::check` and after every refused request, and ends itself when they no longer agree.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Value};
use zeroize::Zeroize;

use crate::shell::{async_runtime::block_on, State};
use crate::{accounts, err, service, signin, App, R};

/// What a worker may allocate. Measured: 75 MB at the sign-in (the password calculation takes 64 MiB),
/// 18 MB after it, most of that the program file all workers share.
const MEMORY: u64 = 256 << 20;
/// Beyond so many threads of the service's user a worker starts none. The unit allows the service
/// more (`TasksMax`), so that the front has its own whatever a worker does.
const THREADS: u64 = 2000;
/// Characters of a worker's reason for ending: it goes to the log and to the page.
const WHY: usize = 500;
/// The front trusts no worker to behave: one that says more than this in a line, or does not take a
/// line within this time, is ended.
// shortcut: several workers taken over at once can still fill the front's memory with answers; count them together if more people work here.
const LINE: u64 = if cfg!(test) { 1 << 16 } else { 32 << 20 };
const TAKE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The first line a worker gets.
#[derive(Serialize, Deserialize, Default)]
pub struct Start {
    /// `open` an account and serve its person, `seal` a new one, or `probe` what the kernel offers.
    pub what: String,
    /// The person's folder; none for a name nobody has.
    pub dir: Option<PathBuf>,
    pub audit: PathBuf,
    /// How long the service keeps its log.
    pub days: u64,
    pub relays: String,
    pub admin_keys: String,
    pub sealed: Value,
    pub password: String,
    pub code: String,
    /// `seal`: the authenticator's secret.
    pub secret: Vec<u8>,
}

// ---- the worker itself ----

/// A relay refused a request signed with the person's key (api.rs).
pub static REFUSED: AtomicBool = AtomicBool::new(false);

fn say(v: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}").and_then(|_| out.flush());
}

/// Ends the session: the front reads why, the process is gone.
fn end(why: &str) -> ! {
    say(&json!({"event": "ended", "why": why}));
    std::process::exit(0)
}

/// Readable by every program anyway: host names, certificates, shared libraries.
const SYSTEM: [&str; 9] = ["/etc", "/usr", "/lib", "/lib64", "/run/systemd/resolve", "/run/NetworkManager", "/run/resolvconf", "/dev/null", "/dev/urandom"];

/// Where a worker connects to: the ports of the relays and of the proxy, and names asked over TCP.
fn ports(relays: &str) -> Vec<u16> {
    let proxy = ["HTTPS_PROXY", "https_proxy"].iter().filter_map(|k| std::env::var(k).ok()).map(|p| if p.contains("://") { p } else { format!("http://{p}") });
    relays.split(',').map(str::to_owned).chain(proxy).filter_map(|u| url::Url::parse(u.trim()).ok()?.port_or_known_default()).chain([53]).collect()
}

/// From here on this thread, and those it starts, can open only `dir` (read and write), `audit` and
/// [`SYSTEM`] (read), connect only to `ports`, start no program and signal no other process, as far
/// as this kernel's Landlock goes: `full`, `partial` (before Linux 6.12: files are kept apart, but it
/// can signal the service's other processes, and before 6.7 connect to any port), `weak` (before 6.2:
/// it can also empty any file of the service's user, though neither read nor write it) or `none`.
pub fn isolate(dir: Option<&Path>, audit: &Path, ports: &[u16]) -> R<&'static str> {
    use landlock::{path_beneath_rules, Access, AccessFs, AccessNet, CompatLevel, Compatible, NetPort, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetError, RulesetStatus, Scope, ABI};
    let abi = ABI::V6;
    let read = AccessFs::ReadFile | AccessFs::ReadDir;
    let own = read | AccessFs::WriteFile | AccessFs::Truncate | AccessFs::MakeReg | AccessFs::MakeDir | AccessFs::RemoveFile | AccessFs::RemoveDir;
    let done = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))
        .and_then(|r| r.handle_access(AccessNet::from_all(abi)))
        .and_then(|r| r.scope(Scope::from_all(abi)))
        .and_then(|r| r.create())
        .and_then(|r| r.add_rules(path_beneath_rules(SYSTEM, read)))
        .and_then(|r| r.add_rules(path_beneath_rules([audit], read)))
        .and_then(|r| r.add_rules(path_beneath_rules(dir, own)))
        .and_then(|r| r.add_rules(ports.iter().map(|p| Ok::<_, RulesetError>(NetPort::new(*p, AccessNet::ConnectTcp)))))
        .and_then(|r| r.restrict_self())
        .map_err(|e| format!("Landlock: {e}"))?;
    // Above, what this kernel does not know is left out without a word.
    let truncate = Ruleset::default().set_compatibility(CompatLevel::HardRequirement).handle_access(AccessFs::Truncate).is_ok();
    Ok(match done.ruleset {
        RulesetStatus::FullyEnforced => "full",
        RulesetStatus::PartiallyEnforced if truncate => "partial",
        RulesetStatus::PartiallyEnforced => "weak",
        RulesetStatus::NotEnforced => "none",
    })
}

/// No other process of the same user reads this one's memory, and none is written to a core file.
pub fn not_dumpable() -> R<()> {
    // SAFETY: plain system calls without pointers into our memory, but for one valid struct.
    let ok = unsafe {
        let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) == 0 && libc::setrlimit(libc::RLIMIT_CORE, &none) == 0
    };
    if ok { Ok(()) } else { Err(format!("prctl: {}", std::io::Error::last_os_error())) }
}

fn limits() -> R<()> {
    for (what, max) in [(libc::RLIMIT_DATA, MEMORY), (libc::RLIMIT_NPROC, THREADS)] {
        let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: a valid struct.
        let ok = unsafe {
            libc::getrlimit(what, &mut l) == 0 && {
                let max = l.rlim_max.min(max);
                libc::setrlimit(what, &libc::rlimit { rlim_cur: max, rlim_max: max }) == 0
            }
        };
        if !ok {
            return Err(format!("setrlimit: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xC000_00B7;

/// From here on this thread, and those it starts, make threads but no copy of the process, which
/// would keep the person's key when the front ends this one; and they change no limits of another
/// process: the front has the same user.
fn no_copies() -> R<()> {
    let op = |code: u32, k: u32, no: u8| libc::sock_filter { code: code as u16, jt: 0, jf: no, k };
    // Words of `struct seccomp_data`; both processors are little-endian.
    let load = |at: u32| op(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, at, 0);
    let (number, arch, first) = (load(0), load(4), load(16));
    // Goes on with the next instruction, or leaves out `no` of them.
    let is = |k: u32, no: u8| op(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, k, no);
    let end = |k: u32| op(libc::BPF_RET | libc::BPF_K, k, 0);
    let (allow, refuse) = (end(libc::SECCOMP_RET_ALLOW), end(libc::SECCOMP_RET_ERRNO | libc::EPERM as u32));
    let mut f = vec![arch, libc::sock_filter { jt: 1, ..is(ARCH, 0) }, end(libc::SECCOMP_RET_KILL_PROCESS), number];
    // The other numbers of x86_64 (x32).
    f.extend([op(libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K, 0x4000_0000, 1), refuse]);
    #[cfg(target_arch = "x86_64")]
    f.extend([is(libc::SYS_fork as u32, 1), refuse, is(libc::SYS_vfork as u32, 1), refuse]);
    // Its flags are out of reach here; the C library then takes `clone`.
    f.extend([is(libc::SYS_clone3 as u32, 1), end(libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32)]);
    f.extend([is(libc::SYS_clone as u32, 4), first, op(libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K, libc::CLONE_THREAD as u32, 1), allow, refuse]);
    f.extend([is(libc::SYS_prlimit64 as u32, 4), first, is(0, 1), allow, refuse]);
    f.push(allow);
    let p = libc::sock_fprog { len: f.len() as u16, filter: f.as_mut_ptr() };
    // SAFETY: `p` and the filter it points to live through the call, which copies them.
    let ok = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0 && libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &p) == 0 };
    if ok { Ok(()) } else { Err(format!("seccomp: {}", std::io::Error::last_os_error())) }
}

pub fn run() -> R<()> {
    not_dumpable()?;
    limits()?;
    no_copies()?;
    let mut lines = std::io::stdin().lines();
    let mut next = || lines.next().and_then(Result::ok);
    let mut line = next().ok_or("this is started by the service itself")?;
    let mut s: Start = serde_json::from_str(&line).map_err(err)?;
    line.zeroize();
    // Before any thread, so that every later one is shut in too.
    let isolation = isolate(s.dir.as_deref(), &s.audit, &ports(&s.relays))?;
    match s.what.as_str() {
        "probe" => say(&json!({"isolation": isolation})),
        "seal" => {
            let (sealed, key) = accounts::seal(&s.password, &s.secret)?;
            say(&json!({"sealed": sealed, "key": key}));
        }
        _ => {
            let opened = accounts::open(&s.sealed, &s.password, &s.code)?;
            s.password.zeroize();
            let Some((key, step)) = opened.filter(|_| s.dir.is_some()) else {
                say(&json!({"isolation": isolation}));
                return Ok(());
            };
            let dir = s.dir.take().unwrap_or_default();
            let _ = signin::GIVEN.set(key);
            let _ = service::CONFIG.set(service::Config { dir: dir.clone(), relays: s.relays, admin_keys: s.admin_keys, audit: s.audit, days: s.days });
            let app: &'static App = Box::leak(Box::new(App { dir, keys: Mutex::new(None), diag: Mutex::new(None) }));
            say(&json!({"isolation": isolation, "step": step}));
            while let Some(line) = next() {
                std::thread::spawn(move || answer(app, &line));
            }
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Ask {
    id: u64,
    cmd: String,
    args: Value,
}

fn answer(app: &App, line: &str) {
    let Ok(q) = serde_json::from_str::<Ask>(line) else { return };
    let r = match q.cmd.as_str() {
        "confirm" => confirm(),
        _ => {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| block_on(command(app, &q.cmd, &q.args)))).unwrap_or_else(|_| Err("This failed inside the service; its log on the server says more.".into()));
            // At once, and before the answer: the request is not repeated by anybody.
            if REFUSED.swap(false, Ordering::SeqCst) {
                check();
            }
            r.map_err(|e| json!({"err": e}))
        }
    };
    let mut v = match r {
        Ok(v) => json!({"ok": v}),
        Err(e) => e,
    };
    v["id"] = q.id.into();
    say(&v);
}

/// The commands of service::COMMANDS, with the argument names the desktop app's pages send.
async fn command(app: &App, cmd: &str, args: &Value) -> R<Value> {
    fn a<T: DeserializeOwned>(args: &Value, name: &str) -> R<T> {
        serde_json::from_value(args[name].clone()).map_err(|e| format!("{name}: {e}"))
    }
    fn j(v: impl Serialize) -> R<Value> {
        serde_json::to_value(v).map_err(err)
    }
    macro_rules! run {
        ($f:path $(, $arg:literal)*) => { j($f(State(app) $(, a(args, $arg)?)*).await?) };
    }
    match cmd {
        "state" => Ok(crate::state(State(app))),
        "features" => Ok(crate::features()),
        "relays_check" => run!(crate::relays_check),
        "devices_all" => run!(crate::devices_all),
        "audit_all" => run!(crate::audit_all, "since", "limit"),
        "session_report" => run!(crate::report::session_report, "since", "until"),
        "policy_draft" => run!(crate::policy_draft, "live"),
        "policy_save_draft" => j(crate::policy_save_draft(State(app), a(args, "bundle")?, a(args, "base")?)?),
        "policy_check" => j(crate::policy_check(State(app), a(args, "bundle")?)?),
        "policy_preview" => j(crate::policy_preview(a(args, "bundle")?, a(args, "profile")?, a(args, "device")?)),
        "policy_live" => run!(crate::policy_live),
        "policy_diff" => j(crate::policy_diff(a(args, "from")?, a(args, "to")?)),
        "policy_minimum_check" => run!(crate::policy_minimum_check, "bundle"),
        "policy_history" => run!(crate::policy_history),
        "policy_local" => run!(crate::policy_local, "serial"),
        "release_index" => run!(crate::release_index, "channel"),
        "releases_overview" => run!(crate::releases_overview),
        "team_load" => run!(crate::team_load),
        "team_check" => j(crate::team_check(a(args, "doc")?)?),
        "access_load" => run!(crate::access::access_load, "keys"),
        "proposal_put" => run!(crate::proposals::proposal_put, "kind", "doc", "note", "base"),
        "proposals_list" => run!(crate::proposals::proposals_list, "kind"),
        "proposal_delete" => run!(crate::proposals::proposal_delete, "kind", "ids"),
        "team_activity" => run!(crate::activity::team_activity, "filter", "deep"),
        "team_activity_accept" => run!(crate::activity::team_activity_accept, "server"),
        "audit_export" => run!(crate::activity::audit_export, "what", "rows"),
        "diag_open" => run!(crate::diag_open, "ticket", "relay"),
        "diag_list" => run!(crate::diag_list, "archived"),
        "diag_close" => run!(crate::diag_close, "ticket"),
        "diag_delete" => run!(crate::diag_delete, "ticket"),
        "admin" => run!(crate::admin, "method", "path", "body"),
        "diag_zip" => {
            use base64::Engine;
            let zip = app.diag.lock().unwrap().clone().ok_or("Open a diagnostics upload first.")?;
            Ok(json!({"zip": base64::engine::general_purpose::STANDARD.encode(zip)}))
        }
        // The front's own, not in the table: the head of the service's log for every relay.
        "service_log" => {
            let sent = app.fan_out("POST", "/api/admin/audit-event", args.to_string().into_bytes(), "application/json").await;
            crate::none_ok(&sent).map_or(Ok(Value::Null), Err)
        }
        _ => Err("This is not offered here.".into()),
    }
}

// ---- who the relays say the person is ----

/// What the relays answer together.
#[derive(Debug, PartialEq)]
enum Who {
    Is(Value),
    /// Refused for good. `pending`: no relay knows the key (yet).
    No { pending: bool, why: String },
    /// No relay answered; why.
    Unknown(String),
}

const DISAGREE: &str = "The relays name different people or roles for this account. Publish the team document to every relay again.";

/// At least one relay confirms the person, none refuses for good, and all who confirm say the same.
fn judge(answers: &[(String, R<(u16, Vec<u8>)>)]) -> Who {
    let (mut is, mut no, mut unknown, mut new) = (Vec::new(), Vec::new(), Vec::new(), true);
    for (relay, a) in answers {
        match a {
            Ok((200, b)) => {
                new = false;
                let v: Value = serde_json::from_slice(b).unwrap_or_default();
                let mut roles: Vec<String> = serde_json::from_value(v["manage"].clone()).unwrap_or_default();
                roles.sort();
                if roles.is_empty() {
                    no.push(format!("{relay} gives this account no Tether Manage role."));
                } else {
                    is.push(json!({"name": v["name"], "oid": v["oid"], "manage": roles}));
                }
            }
            Ok((code @ (401 | 403 | 404), b)) => {
                let b = String::from_utf8_lossy(b).into_owned();
                new &= *code == 401 && (b.contains("not a team member") || b.contains("team access disabled"));
                no.push(format!("{relay}: {}", signin::team::error_text(*code, &b)));
            }
            Ok((code, b)) => unknown.push(format!("{relay}: {}", signin::team::error_text(*code, &String::from_utf8_lossy(b)))),
            Err(e) => unknown.push(format!("{relay}: {e}")),
        }
    }
    if !no.is_empty() {
        return Who::No { pending: new, why: no.join(" ") };
    }
    if is.windows(2).any(|w| w[0] != w[1]) {
        return Who::No { pending: false, why: DISAGREE.into() };
    }
    is.pop().map_or_else(|| Who::Unknown(unknown.join("; ")), Who::Is)
}

/// `at_once`: the first refusal decides, whatever the relays that have not answered yet would say.
fn who(at_once: bool) -> Who {
    let (tx, answers) = channel();
    for (_, relay) in signin::policy::relay_bases() {
        let tx = tx.clone();
        std::thread::spawn(move || tx.send((relay.clone(), signin::me_at(&relay))));
    }
    drop(tx);
    let mut all = Vec::new();
    for a in answers {
        all.push(a);
        if at_once && matches!(judge(&all), Who::No { .. }) {
            break;
        }
    }
    judge(&all)
}

/// When a relay last confirmed the person. Held while asking: one check at a time.
static CONFIRMED: Mutex<Option<Instant>> = Mutex::new(None);

fn known(p: &Value) {
    *lock(&signin::PERSON) = Some(p.clone());
    say(&json!({"event": "person", "person": p}));
}

/// The front's first question. Only after it the person has any right here.
fn confirm() -> Result<Value, Value> {
    let mut at = lock(&CONFIRMED);
    match who(false) {
        Who::Is(p) => {
            known(&p);
            *at = Some(Instant::now());
            std::thread::spawn(|| {
                let mut begun = Instant::now();
                loop {
                    // From start to start: a relay that does not answer must not put the next question off.
                    std::thread::sleep(Duration::from_secs(service::TIMES.check).saturating_sub(begun.elapsed()));
                    begun = Instant::now();
                    check();
                }
            });
            Ok(p)
        }
        Who::No { pending, why } => Err(json!({"err": why, "pending": pending, "refused": true})),
        Who::Unknown(why) => Err(json!({"err": why})),
    }
}

fn check() {
    let mut at = lock(&CONFIRMED);
    match who(true) {
        Who::Is(p) => {
            *at = Some(Instant::now());
            if signin::person().as_ref() != Some(&p) {
                known(&p);
            }
        }
        Who::No { why, .. } => end(&format!("You are signed out: this account is no longer accepted. {why}")),
        Who::Unknown(why) if at.is_some_and(|t| t.elapsed().as_secs() >= service::TIMES.unconfirmed) => end(&format!("You are signed out: no relay has confirmed this account for ten minutes. {why}")),
        Who::Unknown(_) => {}
    }
}

// ---- the front's side ----

pub enum Failed {
    /// The command's own error (`err`, and for `confirm` more).
    Said(Value),
    /// No answer: the worker is gone, or took too long.
    Silent,
}

#[derive(Deserialize)]
struct Line {
    id: Option<u64>,
    /// `null` (a command without a value) reads as none.
    ok: Option<Box<RawValue>>,
    err: Option<String>,
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    refused: bool,
    event: Option<String>,
    why: Option<String>,
    person: Option<Value>,
}

struct Shared {
    child: Mutex<Child>,
    waiting: Mutex<HashMap<u64, SyncSender<Line>>>,
    over: Mutex<Option<String>>,
    person: Mutex<Value>,
}

pub struct Worker {
    shared: Arc<Shared>,
    /// What the worker is told, each with where to say that it took it.
    lines: Sender<(String, SyncSender<()>)>,
    next: AtomicU64,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.kill();
    }
}

impl Worker {
    /// Starts a worker with `s` (its password is wiped here) and reads its first answer.
    pub fn start(mut s: Start) -> R<(Worker, Value)> {
        // This very file, also after an update has replaced it on the disk.
        let mut cmd = Command::new("/proc/self/exe");
        cmd.arg("worker").env_clear();
        for k in ["HTTPS_PROXY", "https_proxy", "NO_PROXY", "no_proxy", "SSL_CERT_FILE", "SSL_CERT_DIR", "TEST_TIMES"] {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        let mut line = serde_json::to_string(&s).map_err(err)?;
        s.password.zeroize();
        let w = Worker::with(cmd, &line);
        line.zeroize();
        w
    }

    fn with(mut cmd: Command, first: &str) -> R<(Worker, Value)> {
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| format!("a worker could not be started: {e}"))?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { return Err("a worker without pipes".into()) };
        let (lines, told) = channel::<(String, SyncSender<()>)>();
        let shared = Arc::new(Shared { child: Mutex::new(child), waiting: Mutex::default(), over: Mutex::default(), person: Mutex::default() });
        let w = Worker { shared: shared.clone(), lines, next: AtomicU64::new(1) };
        writeln!(stdin, "{first}").map_err(err)?;
        // A worker that does not read holds this thread, not one that serves requests.
        let thread = |e| format!("no thread for a worker: {e}");
        std::thread::Builder::new().spawn(move || {
            for (line, taken) in told {
                if writeln!(stdin, "{line}").is_err() {
                    break;
                }
                let _ = taken.send(());
            }
        }).map_err(thread)?;
        let (tx, rx) = sync_channel(1);
        std::thread::Builder::new().spawn(move || listen(BufReader::new(stdout), &shared, tx)).map_err(thread)?;
        let hello = rx.recv_timeout(Duration::from_secs(30)).map_err(|_| "a worker did not start; the lines above say why".to_owned())?;
        Ok((w, hello))
    }

    /// Ends the process, whatever it is doing; who waits for an answer gets none.
    pub fn kill(&self) {
        self.shared.kill();
    }

    /// Why the person's session is over, once the worker has ended.
    pub fn over(&self) -> Option<String> {
        lock(&self.shared.over).clone()
    }

    /// Who the relays say the person is.
    pub fn person(&self) -> Value {
        lock(&self.shared.person).clone()
    }

    /// The command's value as JSON text.
    pub fn call(&self, cmd: &str, args: &Value, wait: Duration) -> Result<String, Failed> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = sync_channel(1);
        lock(&self.shared.waiting).insert(id, tx);
        let line = json!({"id": id, "cmd": cmd, "args": args}).to_string();
        let (taken, took) = sync_channel(1);
        let sent = self.over().is_none() && self.lines.send((line, taken)).is_ok();
        if sent && took.recv_timeout(TAKE) == Err(RecvTimeoutError::Timeout) {
            self.kill();
        }
        let got = if sent { rx.recv_timeout(wait).ok() } else { None };
        lock(&self.shared.waiting).remove(&id);
        match got {
            None => Err(Failed::Silent),
            Some(Line { err: Some(e), pending, refused, .. }) => Err(Failed::Said(json!({"err": e, "pending": pending, "refused": refused}))),
            Some(l) => Ok(l.ok.map_or_else(|| "null".into(), |v| Box::<str>::from(v).into_string())),
        }
    }
}

impl Shared {
    /// Without waiting for the end of the worker's pipe: whoever else holds it could keep it open.
    fn kill(&self) {
        lock(&self.over).get_or_insert_with(|| "You are signed out: the part of the service that worked for you has stopped. Sign in again.".into());
        lock(&self.waiting).clear();
        let mut c = lock(&self.child);
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Reads what a worker says until it ends, or says too much; then nobody waits for it any longer.
fn listen(mut out: impl BufRead, s: &Shared, hello: SyncSender<Value>) {
    let mut hello = Some(hello);
    loop {
        let mut text = String::new();
        if out.by_ref().take(LINE).read_line(&mut text).is_err() || !text.ends_with('\n') {
            break;
        }
        if let Some(h) = hello.take() {
            let _ = h.send(serde_json::from_str(&text).unwrap_or_default());
        } else if let Ok(l) = serde_json::from_str::<Line>(&text) {
            match (l.id, l.event.as_deref()) {
                (Some(id), _) => {
                    if let Some(tx) = lock(&s.waiting).remove(&id) {
                        let _ = tx.send(l);
                    }
                }
                (_, Some("person")) => *lock(&s.person) = l.person.unwrap_or_default(),
                (_, Some("ended")) => *lock(&s.over) = Some(l.why.unwrap_or_default().chars().filter(|c| !c.is_control()).take(WHY).collect()),
                _ => {}
            }
        }
    }
    s.kill();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_relays_must_agree_on_the_person() {
        let me = |name: &str, roles: &[&str]| Ok((200, json!({"name": name, "manage": roles}).to_string().into_bytes()));
        let no = |code: u16, text: &str| Ok((code, text.as_bytes().to_vec()));
        let offline = || Err("offline: x".to_owned());
        let j = |a: Vec<R<(u16, Vec<u8>)>>| judge(&a.into_iter().enumerate().map(|(i, a)| (format!("https://r{i}"), a)).collect::<Vec<_>>());
        let refused = |w: Who| if let Who::No { pending, .. } = w { Some(pending) } else { None };
        let kim = json!({"name": "Kim", "oid": null, "manage": ["auditor", "operator"]});
        assert_eq!(j(vec![me("Kim", &["operator", "auditor"]), me("Kim", &["auditor", "operator"]), offline(), no(429, "busy")]), Who::Is(kim));
        // Nobody knows the key: waiting for a key holder. One relay does: not waiting, but not accepted either.
        assert_eq!(refused(j(vec![no(401, "not a team member"), no(401, "team access disabled"), offline()])), Some(true));
        assert_eq!(refused(j(vec![me("Kim", &["auditor"]), no(401, "not a team member")])), Some(false));
        assert_eq!(refused(j(vec![no(401, "session expired")])), Some(false));
        assert_eq!(refused(j(vec![me("Kim", &[])])), Some(false), "a technician's key");
        assert_eq!(refused(j(vec![me("Kim", &["auditor"]), me("Kim", &["operator"])])), Some(false));
        assert_eq!(refused(j(vec![me("Kim", &["auditor"]), me("Tom", &["auditor"])])), Some(false));
        assert!(matches!(j(vec![offline(), no(503, "x")]), Who::Unknown(_)));
    }

    /// The front goes on whatever a worker does with its pipes.
    #[test]
    fn a_worker_that_does_not_play_along_is_ended() {
        let start = |script: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            Worker::with(c, "{}").unwrap().0
        };
        // Reads nothing after its first line: more than a pipe holds.
        let (w, t) = (start("read l; echo {}; exec sleep 60"), Instant::now());
        let big = json!("x".repeat(300_000));
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| assert!(matches!(w.call("x", &big, Duration::from_secs(60)), Err(Failed::Silent))));
            }
        });
        assert!(t.elapsed() < Duration::from_secs(10) && w.over().is_some());
        // Never ends its line.
        let (w, t) = (start("read l; echo {}; exec cat /dev/zero"), Instant::now());
        while w.over().is_none() {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
        // Its reason goes to the log.
        let w = start(r#"read l; echo {}; printf '{"event":"ended","why":"a\\nb%0900d"}\n' 0; exec sleep 60"#);
        while w.over().is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(w.over(), Some(format!("ab{}", "0".repeat(WHY - 2))));
        // Never answers, and a copy keeps its pipes: until somebody ends it.
        let (w, t) = (start("read l; echo {}; sleep 9 2>/dev/null & exec sleep 60"), Instant::now());
        std::thread::scope(|s| {
            let call = s.spawn(|| w.call("x", &Value::Null, Duration::from_secs(60)));
            std::thread::sleep(Duration::from_millis(200));
            assert!(!call.is_finished());
            w.kill();
            assert!(matches!(call.join().unwrap(), Err(Failed::Silent)));
        });
        assert!(t.elapsed() < Duration::from_secs(5) && w.over().is_some(), "{:?}", t.elapsed());
    }

    #[test]
    fn a_worker_makes_threads_and_no_copy_of_itself() {
        // Holds for the thread that asks for it, not the other tests'.
        std::thread::spawn(|| {
            no_copies().unwrap();
            // SAFETY: a copy would end itself at once.
            let copy = unsafe {
                let p = libc::fork();
                if p == 0 {
                    libc::_exit(0);
                }
                p
            };
            assert_eq!((copy, std::io::Error::last_os_error().raw_os_error()), (-1, Some(libc::EPERM)));
            assert!(Command::new("/bin/true").status().is_err());
            assert_eq!(std::thread::spawn(|| 7).join().unwrap(), 7);
            let limits = |pid: i32| {
                let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                // SAFETY: a valid struct, only written to.
                unsafe { libc::prlimit(pid, libc::RLIMIT_NPROC, std::ptr::null(), &mut l) }
            };
            assert_eq!((limits(0), limits(std::os::unix::process::parent_id() as i32)), (0, -1));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_worker_connects_to_the_relays_only() {
        assert_eq!(ports("https://a.example,http://127.0.0.1:8080"), [443, 8080, 53]);
        let [relay, front] = [(); 2].map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        let (relay, front) = (relay.local_addr().unwrap(), front.local_addr().unwrap());
        std::thread::spawn(move || {
            isolate(None, Path::new("/usr"), &[relay.port()]).unwrap();
            let to = |a| std::net::TcpStream::connect(a).map_err(|e| e.kind());
            to(relay).unwrap();
            assert_eq!(to(front).unwrap_err(), std::io::ErrorKind::PermissionDenied, "or this kernel is older than 6.7");
        })
        .join()
        .unwrap();
    }

    /// The kernel itself refuses: another person's folder, the accounts, a link into them.
    #[test]
    fn a_shut_in_worker_reaches_only_its_own_folder() {
        let root = std::env::temp_dir().join(format!("tether-manage-landlock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["people/a", "people/b", "audit", "accounts"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("f"), "x").unwrap();
        }
        std::os::unix::fs::symlink(root.join("people/b/f"), root.join("people/a/link")).unwrap();
        let r = root.clone();
        // Landlock holds for the thread that asks for it: this one, not the other tests'.
        std::thread::spawn(move || {
            let how = isolate(Some(&r.join("people/a")), &r.join("audit"), &[]).unwrap();
            assert!(matches!(how, "full" | "partial"), "{how}: this kernel's Landlock is missing or too old for this test");
            let denied = |e: std::io::Result<()>| e.unwrap_err().kind() == std::io::ErrorKind::PermissionDenied;
            let read = |p: &str| std::fs::read(r.join(p)).map(|_| ());
            read("people/a/f").unwrap();
            read("audit/f").unwrap();
            std::fs::write(r.join("people/a/g"), "y").unwrap();
            std::fs::rename(r.join("people/a/g"), r.join("people/a/f")).unwrap();
            for p in ["people/b/f", "accounts/f", "people/a/link"] {
                assert!(denied(read(p)), "{p}");
            }
            assert!(denied(std::fs::read_dir(r.join("people")).map(|_| ())));
            for p in ["people/b/g", "audit/f", "accounts/g"] {
                assert!(denied(std::fs::write(r.join(p), "y")), "{p}");
            }
            // Emptying needs no right to write: a right of its own.
            use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
            for p in ["people/b/f", "audit/f", "accounts/f"] {
                assert!(denied(std::fs::OpenOptions::new().read(true).custom_flags(libc::O_TRUNC).open(r.join(p)).map(|_| ())), "{p}");
                let path = std::ffi::CString::new(r.join(p).as_os_str().as_bytes()).unwrap();
                // SAFETY: a valid C string.
                assert_eq!(unsafe { libc::truncate(path.as_ptr(), 0) }, -1, "{p}");
            }
            assert!(std::fs::rename(r.join("people/a/f"), r.join("people/b/f")).is_err());
            assert!(Command::new("/bin/true").status().is_err(), "starts no program");
            assert!(std::fs::read("/proc/1/environ").is_err());
        })
        .join()
        .unwrap();
        for p in ["people/b/f", "audit/f", "accounts/f"] {
            assert_eq!(std::fs::read(root.join(p)).unwrap(), b"x", "{p}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
