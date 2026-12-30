//! Host-side connection manager: incoming connection requests, permissions, chat.

use serde_json::{json, Value};

use crate::ui_cm_interface::{start_ipc, Client, ConnectionManager, InvokeUiCM};

#[derive(Clone, Default)]
pub struct TauriCmHandler;

fn emit(name: &str, payload: Value) {
    if let Some(s) = super::sink() {
        s.cm_event(name, payload);
    }
}

impl InvokeUiCM for TauriCmHandler {
    fn add_connection(&self, client: &Client) {
        emit("add_connection", serde_json::to_value(client).unwrap_or(Value::Null));
    }

    fn remove_connection(&self, id: i32, close: bool) {
        emit("remove_connection", json!({ "id": id, "close": close }));
    }

    fn new_message(&self, id: i32, text: String) {
        emit("chat", json!({ "id": id, "text": text }));
    }

    fn change_theme(&self, dark: String) {
        emit("theme", json!({ "dark": dark }));
    }

    fn change_language(&self) {}

    fn show_elevation(&self, show: bool) {
        emit("elevation", json!({ "show": show }));
    }

    fn update_voice_call_state(&self, client: &Client) {
        emit("voice_call", serde_json::to_value(client).unwrap_or(Value::Null));
    }

    fn file_transfer_log(&self, action: &str, log: &str) {
        emit("file_log", json!({ "action": action, "log": log }));
    }
}

/// The `_cm` listener could not start; the process ends when this returns.
pub(crate) fn listener_failed(error: &str) {
    emit("listener_failed", json!({ "error": error }));
}

/// Start listening for connections from the local `--server` process. Call once in `--cm` mode.
pub fn start() {
    #[cfg(target_os = "linux")]
    std::thread::spawn(crate::ipc::start_pa);
    let cm = ConnectionManager {
        ui_handler: TauriCmHandler,
    };
    std::thread::spawn(move || start_ipc(cm));
}

pub use crate::ui_cm_interface::{
    authorize, can_elevate, close, elevate_portable, send_chat, switch_permission,
};

lazy_static::lazy_static! {
    static ref RECORD_CONSENT_TEXT: std::sync::RwLock<String> =
        std::sync::RwLock::new("The technician wants to record this session. Allow?".to_owned());
}

/// Question shown to the local user when a viewer wants to record (policy `recording.consent-text`).
pub fn set_record_consent_text(text: String) {
    if !text.trim().is_empty() {
        *RECORD_CONSENT_TEXT.write().unwrap() = text;
    }
}

/// Tether: the technician's health agent `action` (`install` | `remove`) in connection `id` ended
/// with `outcome` (the agent state, e.g. `installed`, `removed-by-tether`, `failed`), for the line
/// in the connection window (design 7.3).
pub(crate) fn agent_done(id: i32, action: String, outcome: String) {
    if let Some(payload) = agent_event(id, &action, &outcome) {
        emit("health_agent", payload);
    }
}

/// Tether: the agent states an install or remove can end in (desktop agent.rs).
const AGENT_OUTCOMES: [&str; 6] = ["installed", "installed-by-hand", "not-installed", "removed-locally", "removed-by-tether", "failed"];

/// Tether: the `health_agent` payload, or None for anything but a known action and outcome (the
/// ipc message can come from any process of the logged-in user).
pub fn agent_event(id: i32, action: &str, outcome: &str) -> Option<Value> {
    (matches!(action, "install" | "remove") && AGENT_OUTCOMES.contains(&outcome)).then(|| json!({ "id": id, "action": action, "outcome": outcome }))
}

/// Tether: called around a restart the viewer of a connection asked for: `(id, true)` right before
/// it, `(id, false)` when the system refused it.
pub type RestartHook = fn(i32, bool);
static RESTART_HOOK: std::sync::OnceLock<RestartHook> = std::sync::OnceLock::new();

pub fn on_restart(f: RestartHook) {
    RESTART_HOOK.set(f).ok();
}

pub(crate) fn restarting(id: i32, begins: bool) {
    if let Some(f) = RESTART_HOOK.get() {
        f(id, begins);
    }
}

/// Tether: called with `(old, new)` when a dropped session goes on as another connection.
pub type ResumeHook = fn(i32, i32);
static RESUME_HOOK: std::sync::OnceLock<ResumeHook> = std::sync::OnceLock::new();

pub fn on_resume(f: ResumeHook) {
    RESUME_HOOK.set(f).ok();
}

#[cfg(windows)]
pub(crate) fn resumed(old: i32, new: i32) {
    if let Some(f) = RESUME_HOOK.get() {
        f(old, new);
    }
}

/// A viewer asked to record connection `conn_id`; it may only once the user allows it.
pub(crate) fn record_consent_request(conn_id: i32, peer_name: String) {
    let text = RECORD_CONSENT_TEXT.read().unwrap().clone();
    emit(
        "record_consent_request",
        json!({ "conn_id": conn_id, "peer_name": peer_name, "text": text }),
    );
}

/// The user's answer. Allow grants the connection's `recording` permission (the viewer then starts
/// its recorder); deny re-sends it as off, which the viewer reports as declined.
pub fn record_consent(conn_id: i32, allow: bool) {
    switch_permission(conn_id, "recording".to_owned(), allow);
}
