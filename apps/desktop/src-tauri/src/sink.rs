use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use librustdesk::ui::UiSink;
use serde::Serialize;
use serde_json::Value;
use tauri::{
    ipc::{Channel, InvokeResponseBody},
    AppHandle, Emitter, EventTarget, Manager,
};

#[derive(Serialize, Clone)]
struct Evt<'a> {
    name: &'a str,
    payload: Value,
}

pub struct TauriSink {
    app: AppHandle,
    video: Mutex<HashMap<String, Channel<InvokeResponseBody>>>,
    /// Current incoming connections, so a CM window that loads after the first event still
    /// shows the pending request.
    cm_clients: Mutex<Vec<Value>>,
    /// Passwords given on the command line, consumed once by `session_start`.
    pending_passwords: Mutex<HashMap<String, String>>,
    /// New session key -> live session key whose login it reuses, consumed by `session_start`.
    pending_logins: Mutex<HashMap<String, String>>,
    /// Session key and monitor -> when the last natively decoded (RGBA) picture was sent and not yet drawn.
    rgba_in_flight: Mutex<HashMap<(String, u8), Instant>>,
}

static SINK: OnceLock<Arc<TauriSink>> = OnceLock::new();

pub fn install(app: AppHandle) -> Arc<TauriSink> {
    let sink = SINK
        .get_or_init(|| {
            Arc::new(TauriSink {
                app,
                video: Default::default(),
                cm_clients: Default::default(),
                pending_passwords: Default::default(),
                pending_logins: Default::default(),
                rgba_in_flight: Default::default(),
            })
        })
        .clone();
    librustdesk::ui::set_sink(sink.clone());
    sink
}

pub fn get() -> Option<Arc<TauriSink>> {
    SINK.get().cloned()
}

pub fn session_label(key: &str) -> String {
    format!("s-{key}")
}

impl TauriSink {
    pub fn attach_video(&self, key: &str, ch: Channel<InvokeResponseBody>) {
        self.video.lock().unwrap().insert(key.to_owned(), ch);
    }

    pub fn detach_video(&self, key: &str) {
        self.video.lock().unwrap().remove(key);
        self.rgba_in_flight.lock().unwrap().retain(|(k, _), _| k != key);
    }

    /// The webview drew the last RGBA picture of this monitor: the next one may be sent.
    pub fn rgba_drawn(&self, key: &str, display: u8) {
        self.rgba_in_flight.lock().unwrap().remove(&(key.to_owned(), display));
    }

    pub fn app(&self) -> &AppHandle {
        &self.app
    }

    /// A `session` event for one window.
    pub fn tell(&self, label: &str, name: &str, payload: Value) {
        let _ = self.app.emit_to(EventTarget::webview_window(label), "session", Evt { name, payload });
    }

    pub fn set_pending_password(&self, key: &str, pw: String) {
        self.pending_passwords.lock().unwrap().insert(key.to_owned(), pw);
    }

    pub fn take_pending_password(&self, key: &str) -> Option<String> {
        self.pending_passwords.lock().unwrap().remove(key)
    }

    pub fn set_pending_login(&self, key: &str, from: String) {
        self.pending_logins.lock().unwrap().insert(key.to_owned(), from);
    }

    pub fn take_pending_login(&self, key: &str) -> Option<String> {
        self.pending_logins.lock().unwrap().remove(key)
    }

    pub fn cm_clients(&self) -> Vec<Value> {
        self.cm_clients.lock().unwrap().clone()
    }

    /// The core does not re-announce a client after `switch_permission`: mirror it here.
    pub fn cm_set_field(&self, id: i32, key: &str, value: bool) {
        for c in self.cm_clients.lock().unwrap().iter_mut().filter(|c| c["id"] == id) {
            c[key] = Value::Bool(value);
        }
    }
}

impl UiSink for TauriSink {
    fn session_event(&self, session: &str, name: &str, payload: Value) {
        if name == "chat" && !crate::policy::on("connect.chat") {
            return;
        }
        if name == "fingerprint" && !crate::invites::is_expected(session, payload["fingerprint"].as_str().unwrap_or_default()) {
            hbb_common::log::warn!("session closed: not the computer that used the invitation");
            let key = session.to_owned();
            // Not from inside the core's callback.
            std::thread::spawn(move || librustdesk::ui::session_close(&key));
            let payload = serde_json::json!({ "type": "error", "title": "Connection closed", "text": crate::invites::OTHER_COMPUTER, "retry": false });
            // Twice: the first ends a running reconnect series, after which the window offers "Try
            // again"; the second does not, as this session is gone.
            for _ in 0..2 {
                let _ = self.app.emit_to(EventTarget::webview_window(session_label(session)), "session", Evt { name: "msgbox", payload: payload.clone() });
            }
            return;
        }
        // Sent after a login only.
        if name == "peer_info" {
            crate::note::logged_in(session);
        }
        // Own thread: it can wait for the recordings folder.
        if name == "record_status" && payload["start"] == true {
            std::thread::spawn(crate::recording::started);
        }
        for label in crate::second::windows(session, name, &payload) {
            self.tell(&label, name, payload.clone());
        }
    }

    fn video(&self, session: &str, packet: Vec<u8>) {
        let first = self.video.lock().unwrap().get(session).cloned();
        let Some(ch) = crate::second::channel(session, packet.get(3), first) else { return };
        // A native picture is several MB and the IPC channel has no backpressure: send it only
        // when the webview drew the previous one, else the queue (and the delay) grows without
        // bound. Encoded packets always pass: the decoder needs every one of them.
        if packet.first() == Some(&librustdesk::ui::PKT_RGBA) {
            let monitor = (session.to_owned(), packet.get(3).copied().unwrap_or_default());
            if !admit_rgba(&mut self.rgba_in_flight.lock().unwrap(), monitor, Instant::now()) {
                return;
            }
        }
        let _ = ch.send(InvokeResponseBody::Raw(packet));
    }

    fn password_changed(&self) {
        let _ = self.app.emit_to(EventTarget::webview_window("main"), "password", Evt { name: "changed", payload: Value::Null });
    }

    fn cm_event(&self, name: &str, mut payload: Value) {
        if name == "chat" && !crate::policy::on("connect.chat") {
            return;
        }
        // Evaluated for each connection: this process outlives policy and update changes. The
        // server role refuses most of these before they get here (policy::apply_incoming).
        if name == "add_connection" {
            crate::update::reload();
            if let (Some(why), Some(id)) = (crate::policy::incoming_refusal(crate::policy::on("connect.incoming"), crate::update::blocked()), payload["id"].as_i64()) {
                hbb_common::log::warn!("closing incoming connection {id}: {why}");
                // Not from inside the core's callback (it may hold its client lock).
                std::thread::spawn(move || librustdesk::ui::cm::close(id as i32));
                return;
            }
            // Also here, not only when policy changes: a resumed connection brings its old
            // permissions back, whatever policy locked while the link was down.
            revoke_locked(&mut payload);
        }
        let id = payload.get("id").cloned();
        let (action, ended) = {
            let mut c = self.cm_clients.lock().unwrap();
            let was_authorized = c.iter().any(|x| x.get("id") == id.as_ref() && x["authorized"] == true);
            let action = window_action(name, was_authorized, &payload);
            match name {
                "add_connection" => {
                    c.retain(|x| x.get("id") != id.as_ref());
                    c.push(payload.clone());
                }
                "remove_connection" => c.retain(|x| x.get("id") != id.as_ref()),
                _ => {}
            }
            (action, was_authorized && name == "remove_connection" && !c.iter().any(|x| x["authorized"] == true))
        };
        let _ = self
            .app
            .emit_to(EventTarget::webview_window("cm"), "cm", Evt { name, payload });
        if action != WindowAction::None {
            hbb_common::log::info!("cm {name}: {action:?}");
        }
        if let Some(w) = self.app.get_webview_window("cm") {
            apply(&w, action);
        }
        // Like the connection window, the main window (another process) gets out of the way.
        if action == WindowAction::Minimize {
            crate::app::minimize_main(&self.app);
        }
        if ended {
            crate::app::host_session_ended_in_cm(&self.app);
        }
    }
}

impl TauriSink {
    /// The core does not re-announce a client after `authorize`: mirror it, so the window shows
    /// the session and minimizes like for a client that logged in with the password.
    pub fn cm_authorized(&self, id: i32) {
        let client = {
            let c = self.cm_clients.lock().unwrap();
            c.iter().find(|x| x["id"] == id).cloned()
        };
        if let Some(mut client) = client {
            client["authorized"] = Value::Bool(true);
            self.cm_event("add_connection", client);
        }
    }
}

/// `--cm` process, policy changed: a permission policy now keeps off is taken from the running
/// connections too (the core applies its options only when a session logs in).
pub fn enforce_permission_locks() {
    let Some(s) = get() else { return };
    let off = crate::commands::perms_locked_off(&crate::policy::effective());
    for c in s.cm_clients() {
        if !held(&off, &c).is_empty() {
            // The re-announce revokes (`revoke_locked`) and shows it in the window; it does not
            // come back here, and the revoked client holds nothing to revoke a second time.
            s.cm_event("add_connection", c);
        }
    }
}

/// Of the permissions policy keeps off, those this client holds.
fn held(off: &[&'static str], client: &Value) -> Vec<&'static str> {
    off.iter().copied().filter(|n| client[*n] == true).collect()
}

/// A file-transfer connection does not check the `file` switch while it runs: it is closed.
fn must_close(revoked: &[&str], client: &Value) -> bool {
    revoked.contains(&"file") && client["is_file_transfer"] == true
}

/// The person switched `name` off on client `id`: what to close, as neither checks the switch while
/// it runs. `file`: the file transfers, `keyboard`: the terminals. That client if it is one; for a
/// remote session, the accepted ones of the same peer (its companions, which TetherQS shows under
/// it and closes too) or of the same listed person: the peer's id is what the viewer says.
pub fn off_closes(clients: &[Value], id: i32, name: &str) -> Vec<i32> {
    let kind = match name {
        "file" => "is_file_transfer",
        "keyboard" => "is_terminal",
        _ => return vec![],
    };
    let Some(c) = clients.iter().find(|c| c["id"] == id) else { return vec![] };
    if c[kind] == true {
        // One still waiting is left to Accept or Dismiss.
        return if c["authorized"] == true { vec![id] } else { vec![] };
    }
    let person = |x: &Value| c["verified"].is_object() && ["name", "org"].iter().all(|k| x["verified"][k] == c["verified"][k]);
    let same = |x: &Value| x["peer_id"] == c["peer_id"] || person(x);
    let companion = |x: &&Value| x[kind] == true && x["authorized"] == true && same(x);
    clients.iter().filter(companion).filter_map(|x| x["id"].as_i64().map(|i| i as i32)).collect()
}

/// Takes from `client` what policy keeps off: in the announced state and in the core.
fn revoke_locked(client: &mut Value) {
    let Some(id) = client["id"].as_i64().map(|i| i as i32) else { return };
    let revoked = held(&crate::commands::perms_locked_off(&crate::policy::effective()), client);
    if revoked.is_empty() {
        return;
    }
    let close = must_close(&revoked, client);
    let clients = get().map(|s| s.cm_clients()).unwrap_or_default();
    for name in &revoked {
        hbb_common::log::info!("policy: permission {name} taken from connection {id}");
        client[*name] = Value::Bool(false);
    }
    // Not from inside the core's callback.
    std::thread::spawn(move || {
        for name in &revoked {
            librustdesk::ui::cm::switch_permission(id, (*name).to_owned(), false);
        }
        // Its terminals hold no permission of their own that could be locked.
        if revoked.contains(&"keyboard") {
            off_closes(&clients, id, "keyboard").into_iter().for_each(librustdesk::ui::cm::close);
        }
        if close {
            librustdesk::ui::cm::close(id);
        }
    });
}

/// What the host window does on a CM event. Same rules as TetherQS (`apps/quick/src-tauri/src/sink.rs`).
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum WindowAction {
    None,
    /// A session just started: out of the way, but on the taskbar (not hidden, not in the tray).
    Minimize,
    /// Something needs an answer (new request, recording consent): restore and focus.
    Prompt,
    /// A chat message: restore and flash the taskbar, never take the focus mid-session.
    Notify,
}

pub fn window_action(name: &str, was_authorized: bool, payload: &Value) -> WindowAction {
    match name {
        // Once per session: a re-announce of an authorized client (privacy-mode rollback) does nothing.
        "add_connection" if payload["authorized"] == true => {
            if was_authorized { WindowAction::None } else { WindowAction::Minimize }
        }
        "add_connection" | "record_consent_request" => WindowAction::Prompt,
        "chat" => WindowAction::Notify,
        _ => WindowAction::None,
    }
}

fn apply(w: &tauri::WebviewWindow, action: WindowAction) {
    match action {
        WindowAction::None => {}
        WindowAction::Minimize => {
            // Already minimized (a second session): show() would restore it on macOS and the
            // minimize after it gets lost in the restore animation.
            if w.is_minimized().unwrap_or(false) {
                return;
            }
            if !w.is_visible().unwrap_or(true) {
                let _ = w.show();
            }
            let _ = w.minimize();
        }
        WindowAction::Prompt | WindowAction::Notify => {
            // Only when minimized: restoring a visible window would activate it.
            if w.is_minimized().unwrap_or(false) {
                let _ = w.unminimize();
            }
            let _ = w.show();
            if action == WindowAction::Prompt {
                let _ = w.set_focus();
            } else {
                let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn window_follows_the_session() {
        let pending = json!({ "id": 1, "authorized": false });
        let active = json!({ "id": 1, "authorized": true });
        assert_eq!(window_action("add_connection", false, &pending), WindowAction::Prompt);
        assert_eq!(window_action("add_connection", false, &active), WindowAction::Minimize);
        assert_eq!(window_action("add_connection", true, &active), WindowAction::None);
        assert_eq!(window_action("record_consent_request", true, &json!({ "conn_id": 1 })), WindowAction::Prompt);
        assert_eq!(window_action("chat", true, &json!({ "id": 1, "text": "hi" })), WindowAction::Notify);
        assert_eq!(window_action("remove_connection", true, &json!({ "id": 1 })), WindowAction::None);
    }

    #[test]
    fn locked_permissions_are_taken_and_a_file_transfer_is_closed() {
        let off = ["clipboard", "file"];
        let session = json!({ "id": 1, "clipboard": true, "file": true, "audio": true, "is_file_transfer": false });
        assert_eq!(held(&off, &session), ["clipboard", "file"]);
        assert!(!must_close(&held(&off, &session), &session));
        let transfer = json!({ "id": 2, "clipboard": false, "file": true, "is_file_transfer": true });
        assert_eq!(held(&off, &transfer), ["file"]);
        assert!(must_close(&held(&off, &transfer), &transfer));
        // Only clipboard locked: a file transfer goes on.
        assert!(!must_close(&held(&["clipboard"], &transfer), &transfer));
        // Nothing held (already revoked): nothing to do, so the re-announce cannot loop.
        assert!(held(&off, &json!({ "id": 3, "clipboard": false, "file": false })).is_empty());
    }

    #[test]
    fn files_off_closes_the_running_file_transfers() {
        let c = [
            json!({ "id": 1, "peer_id": "111", "authorized": true, "is_file_transfer": false }),
            json!({ "id": 2, "peer_id": "111", "authorized": true, "is_file_transfer": true }),
            json!({ "id": 3, "peer_id": "111", "authorized": false, "is_file_transfer": true }),
            json!({ "id": 4, "peer_id": "222", "authorized": true, "is_file_transfer": true }),
        ];
        // On the remote session's card: the file transfers its peer opened (a request still waiting is left to Accept or Dismiss).
        assert_eq!(off_closes(&c, 1, "file"), [2]);
        // On a file transfer's own card: that one.
        assert_eq!(off_closes(&c, 4, "file"), [4]);
        assert!(off_closes(&c, 3, "file").is_empty());
        assert!(off_closes(&c, 9, "file").is_empty());
        assert!(off_closes(&c, 1, "keyboard").is_empty() && off_closes(&c, 1, "clipboard").is_empty());
    }

    #[test]
    fn keyboard_off_closes_the_technicians_terminals() {
        let c = [
            json!({ "id": 1, "peer_id": "111", "authorized": true, "is_terminal": false, "is_file_transfer": false }),
            json!({ "id": 2, "peer_id": "111", "authorized": true, "is_terminal": true, "is_file_transfer": false }),
            json!({ "id": 3, "peer_id": "111", "authorized": false, "is_terminal": true, "is_file_transfer": false }),
            json!({ "id": 4, "peer_id": "222", "authorized": true, "is_terminal": true, "is_file_transfer": false }),
        ];
        assert_eq!(off_closes(&c, 1, "keyboard"), [2], "not the one of another technician");
        assert!(off_closes(&c, 1, "file").is_empty());
        // The same person under another id, and somebody else.
        let listed = |id: i32, terminal: bool, name: &str| json!({ "id": id, "peer_id": id.to_string(), "authorized": true, "is_terminal": terminal, "verified": { "name": name, "org": "Example IT", "in_area": true } });
        let c = [listed(1, false, "Anna"), listed(2, true, "Anna"), listed(3, true, "Ben")];
        assert_eq!(off_closes(&c, 1, "keyboard"), [2]);
    }
}

/// Longest wait for the webview's "drawn" before the next native picture is sent anyway (a lost
/// acknowledgement must not freeze the picture).
const RGBA_ACK_TIMEOUT: Duration = Duration::from_secs(1);

fn admit_rgba(in_flight: &mut HashMap<(String, u8), Instant>, monitor: (String, u8), now: Instant) -> bool {
    let free = in_flight.get(&monitor).map_or(true, |t| now.duration_since(*t) >= RGBA_ACK_TIMEOUT);
    if free {
        in_flight.insert(monitor, now);
    }
    free
}

#[cfg(test)]
mod rgba_tests {
    use super::*;

    #[test]
    fn native_pictures_wait_for_the_previous_one() {
        let (t, mut f) = (Instant::now(), HashMap::new());
        let mut admit = |display, at| admit_rgba(&mut f, ("k".to_owned(), display), at);
        assert!(admit(0, t));
        assert!(!admit(0, t + Duration::from_millis(200)));
        assert!(admit(1, t + Duration::from_millis(200)), "the monitor in the other window does not wait for this one");
        assert!(admit(0, t + RGBA_ACK_TIMEOUT));
    }
}

#[cfg(test)]
mod windows_session_tests {
    use super::*;
    use base::message_proto::{PeerInfo, WindowsSession, WindowsSessions};
    use librustdesk::ui::{InvokeUiSession, TauriHandler};

    #[derive(Default)]
    struct Events(Mutex<Vec<(String, Value)>>);
    impl UiSink for Events {
        fn session_event(&self, _: &str, name: &str, payload: Value) {
            self.0.lock().unwrap().push((name.to_owned(), payload));
        }
        fn video(&self, _: &str, _: Vec<u8>) {}
        fn cm_event(&self, _: &str, _: Value) {}
    }

    #[test]
    fn what_the_core_tells_the_window() {
        let events = Arc::new(Events::default());
        librustdesk::ui::set_sink(events.clone());
        let ui = TauriHandler::default();
        let windows = |sessions: Vec<(u32, String)>, current_sid| {
            let sessions = sessions.into_iter().map(|(sid, name)| WindowsSession { sid, name, ..Default::default() }).collect();
            ui.set_peer_info(&PeerInfo {
                windows_sessions: Some(WindowsSessions { sessions, current_sid, ..Default::default() }).into(),
                ..Default::default()
            });
            let (name, mut payload) = events.0.lock().unwrap().pop().unwrap();
            assert_eq!(name, "peer_info");
            payload["windows"].take()
        };
        assert_eq!(
            windows(vec![(1, "Console: anna".into()), (3, "RDP: ben (running)".into())], 3),
            serde_json::json!({
                "sessions": [{ "sid": 1, "name": "Console: anna" }, { "sid": 3, "name": "RDP: ben (running)" }],
                "current": 3,
            })
        );
        assert_eq!(windows(vec![], 2), serde_json::json!({ "sessions": [], "current": 2 }), "not asked");
        // A host that sends too much.
        let w = windows((0..1000).map(|i| (i, "\u{e9}".repeat(1000))).collect(), 0);
        assert_eq!(w["sessions"].as_array().unwrap().len(), 64);
        assert_eq!(w["sessions"][0]["name"].as_str().unwrap().chars().count(), 128);

        // A reconnect lifts the "control is off" notice (here: one sink per process, one test).
        // Nothing listens there; only what is told before connecting counts.
        librustdesk::ui::session_start("c0de", "127.0.0.1:1", "", "default", false, None, None);
        librustdesk::ui::session_close("c0de");
        let on = ("permission".to_owned(), serde_json::json!({ "name": "keyboard", "value": true }));
        assert!(events.0.lock().unwrap().contains(&on));
    }
}
