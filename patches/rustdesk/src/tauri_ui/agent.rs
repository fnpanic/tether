//! Tether: the health monitoring agent through a session (`Misc` `TetherAgentRequest` and
//! `TetherAgentAnswer`, message.proto).
//!
//! Host (`server/connection.rs`): a request carries only an action from a closed set; it is taken
//! only from a logged-in remote session with the control permission, one at a time per
//! connection, an install or remove at most once per [`CHANGE_PACE`], and handed to the app's
//! [`Handler`] (set by the desktop app and TetherQS; without one the answer is `not-supported`) with
//! the name the viewer gave (`LoginRequest.my_name`, not verified: the app shows it as such), which is
//! waited for at most [`HOST_WAIT`] (then the answer is `running`, and the host goes on waiting for
//! the outcome without holding the connection; a later `status` shows it). An install or remove the
//! app acted on is posted to the session audit log as an alarm record naming only the action and
//! the outcome (each relay asked once, at most [`AUDIT_POST_WAIT`] in all; after a `running` record a second one with
//! the outcome follows), and, once finished, told to the host's connection window
//! (`ipc::Data::TetherAgent`, emitted there as the `cm` event `health_agent`). Before login the request never reaches this module: the core's
//! unauthorised branch has no arm for it, so it gets no answer and nothing is run or posted.
//!
//! Viewer: [`Session::ask_agent`] sends the request; the answer arrives through
//! `InvokeUiSession::tether_agent_answer` and [`deliver`], which keeps only an answer echoing the
//! action asked for. A host without this message ignores it (an unknown `Misc` variant parses to
//! none and is skipped), so the viewer bounds its own wait.

use std::{
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

pub use base::message_proto::{
    message, misc, tether_agent_request::Action, Message, Misc, TetherAgentAnswer,
    TetherAgentRequest,
};
use hbb_common::{
    protobuf::EnumOrUnknown,
    tokio::{self, sync::oneshot},
    ResultType,
};
use serde_json::{json, Value};

use super::TauriHandler;
use crate::{client::Interface, ui_session_interface::Session};

/// The app's answer to an action (runs on a blocking thread; may take minutes). The `&str` is the
/// name the viewer gave at login, as reported (not verified).
pub type Handler = fn(Action, &str) -> TetherAgentAnswer;

static HANDLER: OnceLock<Handler> = OnceLock::new();

/// Host: how long a connection waits for the app's answer.
pub const HOST_WAIT: Duration = Duration::from_secs(180);

/// Host: an install or remove at most this often per connection; a faster one is answered `busy`.
pub const CHANGE_PACE: Duration = Duration::from_secs(10);

/// Host: posting an audit record, each relay once (no retries on this path: a session member
/// could otherwise keep many posts alive).
pub const AUDIT_POST_WAIT: Duration = Duration::from_secs(10);

/// The longest `detail` that travels (characters, after control characters are removed).
pub const DETAIL_MAX: usize = 512;

/// The other text fields are short words and versions.
const FIELD_MAX: usize = 64;

/// Answer to an install or remove the app is still working on when the host stops waiting.
pub const RUNNING: &str = "still running on the remote computer; ask again for the result";

const NO_HANDLER: &str = "Tether on this computer does not manage the health monitoring agent";

/// Outcomes where nothing was done (`unchanged`: a no-op, the agent already installed or not
/// installed): no audit record, no line in the connection window.
const REFUSALS: [&str; 5] = ["not-supported", "needs-service", "not-allowed", "busy", "unchanged"];

/// `typ` of the alarm audit record (`POST /api/audit/alarm`, docs/api.md). The relay takes 0-31;
/// upstream's `AlarmAuditType` uses 0-10, so Tether's starts from the top.
pub const AUDIT_TYP: i8 = 30;

/// Set once by the app, in every process that may host a session.
pub fn set_handler(f: Handler) {
    HANDLER.set(f).ok();
}

pub(crate) fn handler() -> Option<Handler> {
    HANDLER.get().copied()
}

pub fn answer(state: &str, detail: &str) -> TetherAgentAnswer {
    TetherAgentAnswer { state: state.into(), detail: detail.into(), ..Default::default() }
}

/// Host: the action a logged-in connection may ask for, or the refusal to send back. Only called
/// from the core's authorised branch (before login the message is not handled at all).
pub fn check(r: &TetherAgentRequest, control: bool) -> Result<Action, TetherAgentAnswer> {
    let Ok(action) = r.action.enum_value() else {
        return Err(answer("not-supported", "unknown request"));
    };
    if !control {
        return Err(answer("not-allowed", "needs the control permission in this session"));
    }
    Ok(action)
}

/// Host: at most one request per connection at a time (held until its audit post is over), and an
/// install or remove at most once per [`CHANGE_PACE`].
#[derive(Default)]
pub struct InFlight {
    running: Arc<AtomicBool>,
    last_change: Option<Instant>,
}

/// Frees its [`InFlight`] when dropped.
pub struct InFlightGuard(Arc<AtomicBool>);

impl InFlight {
    /// None: answer `busy` (one is running, or an install or remove came too soon after the last).
    pub fn start(&mut self, action: Action, now: Instant) -> Option<InFlightGuard> {
        let change = action != Action::Status;
        if change && self.last_change.is_some_and(|t| now.saturating_duration_since(t) < CHANGE_PACE) {
            return None;
        }
        let guard = (!self.running.swap(true, Ordering::AcqRel)).then(|| InFlightGuard(self.running.clone()))?;
        if change {
            self.last_change = Some(now);
        }
        Some(guard)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Host: the app's answer, or `running` after `wait` (the app's action itself goes on; the app
/// answers `busy` to the next request until it is done, and `status` shows its outcome).
pub async fn host_answer(action: Action, handler: Option<Handler>, viewer: String, wait: Duration) -> TetherAgentAnswer {
    let Some(f) = handler else {
        return answer("not-supported", NO_HANDLER);
    };
    match tokio::time::timeout(wait, tokio::task::spawn_blocking(move || f(action, &viewer))).await {
        Ok(Ok(a)) => a,
        Ok(Err(_)) => answer("failed", "the action stopped unexpectedly"),
        Err(_) => answer("running", RUNNING),
    }
}

/// The app acted on an install or remove (not `status`, not refused or busy): what is audited.
fn acted(action: Action, a: &TetherAgentAnswer) -> Option<&'static str> {
    let name = match action {
        Action::Status => return None,
        Action::Install => "install",
        Action::Remove => "remove",
    };
    (!REFUSALS.contains(&a.state.as_str())).then_some(name)
}

/// Host: `info` of the audit record: the action and the resulting state, nothing else (no
/// version, path or agent output). None when nothing was done (`status`, a refusal, `busy`).
pub fn audit_info(action: Action, a: &TetherAgentAnswer) -> Option<Value> {
    Some(json!({ "agent": acted(action, a)?, "result": a.state }))
}

/// One attempt of at most `post_wait`; a failure is only logged.
async fn audit<F: Future<Output = ResultType<()>>>(post: &impl Fn(Value) -> F, info: Value, post_wait: Duration) {
    match tokio::time::timeout(post_wait, post(info)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => hbb_common::log::warn!("health agent audit post dropped: {e}"),
        Err(_) => hbb_common::log::warn!("health agent audit post dropped: no answer within {post_wait:?}"),
    }
}

/// Host: runs one accepted request. The answer goes to `send`. If the app acted, the outcome goes
/// to `cm` and the audit info to `post` (one attempt of at most `post_wait` each). `running` is held
/// until this is over, unless the app takes longer than `wait`: then the viewer gets `running`, a
/// `running` record is posted and `running` is freed (the viewer may ask `status`), and this goes
/// on waiting for the app (bounded by the app's own limits), then posts a second record with the
/// outcome and tells `cm`, also when the session has ended meanwhile.
#[allow(clippy::too_many_arguments)]
pub async fn serve<F: Future<Output = ResultType<()>>>(
    action: Action,
    handler: Option<Handler>,
    viewer: String,
    wait: Duration,
    running: InFlightGuard,
    send: impl FnOnce(Message),
    cm: impl FnOnce(&'static str, String),
    post: impl Fn(Value) -> F,
    post_wait: Duration,
) {
    let Some(f) = handler else {
        return send(answer_message(action, answer("not-supported", NO_HANDLER)));
    };
    let mut job = tokio::task::spawn_blocking(move || f(action, &viewer));
    let ended = |r: Result<TetherAgentAnswer, tokio::task::JoinError>| r.unwrap_or_else(|_| answer("failed", "the action stopped unexpectedly"));
    let a = match tokio::time::timeout(wait, &mut job).await {
        Ok(r) => ended(r),
        Err(_) => {
            let a = answer("running", RUNNING);
            let info = audit_info(action, &a);
            send(answer_message(action, a));
            let Some(info) = info else { return }; // status: nothing to follow up
            audit(&post, info, post_wait).await;
            drop(running);
            let a = ended(job.await);
            if let (Some(name), Some(info)) = (acted(action, &a), audit_info(action, &a)) {
                hbb_common::log::info!("health agent: {action:?} ended after the session's wait: {}", a.state);
                cm(name, a.state.clone());
                audit(&post, info, post_wait).await;
            }
            return;
        }
    };
    let info = audit_info(action, &a);
    if let Some(name) = acted(action, &a).filter(|_| a.state != "running") {
        cm(name, a.state.clone());
    }
    send(answer_message(action, a));
    if let Some(info) = info {
        audit(&post, info, post_wait).await;
    }
    drop(running);
}

/// Host: the alarm record, the fields `Connection::post_alarm_audit` posts.
pub fn audit_record(id: String, uuid: String, conn_id: i32, info: &Value) -> Value {
    json!({
        "id": id,
        "uuid": uuid,
        "typ": AUDIT_TYP,
        "info": info.to_string(),
        "conn_id": conn_id,
        "nonce": uuid::Uuid::new_v4().to_string(),
    })
}

fn misc_message(m: Misc) -> Message {
    let mut msg = Message::new();
    msg.set_misc(m);
    msg
}

pub fn request_message(action: Action) -> Message {
    let mut m = Misc::new();
    m.set_tether_agent_request(TetherAgentRequest { action: action.into(), ..Default::default() });
    misc_message(m)
}

/// Text fields without control characters, cut on a character boundary: `detail` to
/// [`DETAIL_MAX`], the others to a short word. Applied by the host before sending and by the
/// viewer on receipt.
pub fn clean(mut a: TetherAgentAnswer) -> TetherAgentAnswer {
    let cut = |s: &str, n: usize| s.chars().filter(|c| !c.is_control()).take(n).collect::<String>();
    a.detail = cut(&a.detail, DETAIL_MAX);
    for s in [&mut a.state, &mut a.version, &mut a.installed_by] {
        *s = cut(s, FIELD_MAX);
    }
    a
}

/// Host: the answer to a request for `action` (echoed; the raw value for an unknown action).
pub fn answer_message(action: impl Into<EnumOrUnknown<Action>>, a: TetherAgentAnswer) -> Message {
    let mut m = Misc::new();
    m.set_tether_agent_answer(TetherAgentAnswer { action: action.into(), ..clean(a) });
    misc_message(m)
}

/// Viewer: who waits for an answer, and to which action.
pub type Waiter = Arc<Mutex<Option<(Action, oneshot::Sender<TetherAgentAnswer>)>>>;

/// Viewer: hands an answer to the request waiting for its action, cleaned (the peer is not
/// trusted). An answer nobody asked for, or to another action (a late `status` answer while an
/// install is awaited), is dropped and the waiter keeps waiting.
pub fn deliver(waiter: &Waiter, a: TetherAgentAnswer) {
    let mut w = waiter.lock().unwrap();
    if w.as_ref().is_some_and(|(action, _)| a.action.enum_value() == Ok(*action)) {
        if let Some((_, tx)) = w.take() {
            tx.send(clean(a)).ok();
        }
    }
}

impl Session<TauriHandler> {
    /// Viewer: asks the host; the answer (if the host knows the message) arrives on the receiver.
    /// A newer request replaces the waiter of an older one.
    pub fn ask_agent(&self, action: Action) -> oneshot::Receiver<TetherAgentAnswer> {
        let (tx, rx) = oneshot::channel();
        *self.ui_handler.agent.lock().unwrap() = Some((action, tx));
        self.send(crate::client::Data::Message(request_message(action)));
        rx
    }
}
