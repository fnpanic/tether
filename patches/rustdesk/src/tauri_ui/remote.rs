use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU8, AtomicUsize, Ordering::SeqCst},
        Arc, Mutex, RwLock,
    },
};

use base::message_proto::*;
use hbb_common::{log, protobuf::Enum, rendezvous_proto::ConnType};
use scrap::record::{Recorder, RecorderContext};
use serde_json::{json, Value};

use super::{emit, encode_video_header, quality_json, sink, PKT_RGBA, TERMINAL_ADMIN};
use crate::{
    client::QualityStatus,
    ui_session_interface::{InvokeUiSession, Session},
};

#[derive(Clone, Default)]
pub struct TauriHandler {
    key: Arc<RwLock<String>>,
    /// Bitmask of codec ids decoded by the webview (see `super::CODEC_*`).
    pub passthrough: Arc<AtomicU8>,
    /// Passthrough frames never reach the core's video threads, so they are recorded here.
    rec: Arc<Mutex<PassthroughRecording>>,
    /// Bytes of terminal output the window has not written yet.
    terminal_waits: Arc<AtomicUsize>,
    /// Waiter for the host's answer about its health agent (`super::agent`).
    pub(super) agent: super::agent::Waiter,
}

#[derive(Default)]
struct PassthroughRecording {
    on: bool,
    peer_id: String,
    /// Display sizes from peer info; the recorder needs them for the container header.
    sizes: Vec<(usize, usize)>,
    recorders: HashMap<usize, Recorder>,
}

impl TauriHandler {
    pub fn key(&self) -> String {
        self.key.read().unwrap().clone()
    }

    /// The window wrote this much terminal output.
    pub(super) fn terminal_written(&self, bytes: usize) {
        self.terminal_waits.fetch_update(SeqCst, SeqCst, |n| Some(n.saturating_sub(bytes))).ok();
    }

    /// The host lists this monitor.
    pub(super) fn lists(&self, display: i32) -> bool {
        usize::try_from(display).is_ok_and(|d| d < self.rec.lock().unwrap().sizes.len())
    }

    pub(super) fn record_passthrough(&self, display: usize, frame: &video_frame::Union) {
        let mut r = self.rec.lock().unwrap();
        if !r.on {
            return;
        }
        let (w, h) = r.sizes.get(display).copied().unwrap_or((0, 0));
        if !r.recorders.contains_key(&display) {
            let ctx = RecorderContext {
                server: false,
                id: r.peer_id.clone(),
                dir: crate::ui_interface::video_save_directory(false),
                display_idx: display,
                camera: false,
                tx: None,
            };
            match Recorder::new(ctx) {
                Ok(rec) => {
                    r.recorders.insert(display, rec);
                }
                Err(e) => {
                    log::error!("recorder for display {display}: {e}");
                    r.on = false;
                    return;
                }
            }
        }
        if let Some(rec) = r.recorders.get_mut(&display) {
            // Frames before the first key frame are rejected; that only skips them.
            if rec.write_frame(frame, w, h).is_err() {
                if let Some(e) = rec.take_error() {
                    r.on = false;
                    drop(r);
                    self.record_failed(e);
                }
            }
        }
    }

    fn emit(&self, name: &str, payload: Value) {
        emit(&self.key(), name, payload);
    }
}

const CODEC: &str = "codec-preference";

pub(crate) fn new_session(
    key: &str,
    peer_id: &str,
    password: &str,
    conn_type: &str,
    force_relay: bool,
) -> Session<TauriHandler> {
    let handler = TauriHandler::default();
    *handler.key.write().unwrap() = key.to_owned();
    handler.rec.lock().unwrap().peer_id = peer_id.to_owned();
    let session: Session<TauriHandler> = Session {
        password: password.to_owned(),
        server_keyboard_enabled: Arc::new(RwLock::new(true)),
        server_file_transfer_enabled: Arc::new(RwLock::new(true)),
        server_clipboard_enabled: Arc::new(RwLock::new(true)),
        reconnect_count: Arc::new(AtomicUsize::new(0)),
        ui_handler: handler,
        ..Default::default()
    };
    session.lc.write().unwrap().initialize(
        peer_id.to_owned(),
        super::conn_type_from_str(conn_type),
        None,
        force_relay,
        None,
        None,
        None,
        "", // login method: the default, a password login (not "request approval")
    );
    // The core then asks for a Windows administrator before it logs in (`handle_hash`).
    session.lc.write().unwrap().is_terminal_admin = conn_type == TERMINAL_ADMIN;
    // Up to 0.7.0 one stalled picture chose the codec for good; Tether has no other switch for it.
    session.lc.write().unwrap().set_option(
        CODEC.to_owned(),
        hbb_common::config::UserDefaultConfig::load().get(CODEC),
    );
    session
}

/// The host is not trusted with the length of its list.
fn display_sizes(displays: &[DisplayInfo]) -> Vec<(usize, usize)> {
    displays.iter().take(64).map(|d| (d.width as usize, d.height as usize)).collect()
}

/// Debug builds: TETHER_DEV_SECOND_MONITOR lists the host's last monitor once more, to the right of it, for tests
/// of the second window at a computer with one monitor. No picture of it ever comes.
fn dev_displays(displays: &[DisplayInfo]) -> Vec<DisplayInfo> {
    let mut all = displays.to_vec();
    if cfg!(debug_assertions) && std::env::var_os("TETHER_DEV_SECOND_MONITOR").is_some() {
        if let Some(mut d) = all.last().cloned() {
            d.x += d.width;
            all.push(d);
        }
    }
    all
}

fn displays_json(displays: &[DisplayInfo]) -> Value {
    Value::Array(
        displays
            .iter()
            .map(|d| {
                json!({
                    "x": d.x, "y": d.y, "width": d.width, "height": d.height,
                    "name": d.name, "online": d.online,
                    "cursor_embedded": d.cursor_embedded, "scale": d.scale,
                })
            })
            .collect(),
    )
}

/// The host's question which Windows session to show (`sessions` empty: it does not ask) and the
/// session it runs in (0: a host that does not say). The host is not trusted with sizes.
fn windows_json(w: &WindowsSessions) -> Value {
    let list: Vec<Value> = w
        .sessions
        .iter()
        .take(64)
        .map(|s| json!({ "sid": s.sid, "name": s.name.chars().take(128).collect::<String>() }))
        .collect();
    json!({ "sessions": list, "current": w.current_sid })
}

fn entries_json(entries: &[FileEntry]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|e| {
                json!({
                    "name": e.name,
                    "type": e.entry_type.value(),
                    "is_hidden": e.is_hidden,
                    "size": e.size,
                    "modified": e.modified_time,
                })
            })
            .collect(),
    )
}

impl InvokeUiSession for TauriHandler {
    fn set_cursor_data(&self, cd: CursorData) {
        let colors: Vec<u8> = cd.colors.into();
        let mut png = Vec::new();
        if repng::encode(&mut png, cd.width as _, cd.height as _, &colors).is_ok() {
            use hbb_common::base64::{engine::general_purpose::STANDARD, Engine};
            self.emit(
                "cursor_data",
                json!({
                    "id": cd.id.to_string(), "hotx": cd.hotx, "hoty": cd.hoty,
                    "width": cd.width, "height": cd.height,
                    "png": STANDARD.encode(&png),
                }),
            );
        }
    }

    fn set_cursor_id(&self, id: String) {
        self.emit("cursor_id", json!({ "id": id }));
    }

    fn set_cursor_position(&self, cp: CursorPosition) {
        self.emit("cursor_position", json!({ "x": cp.x, "y": cp.y }));
    }

    fn set_display(&self, x: i32, y: i32, w: i32, h: i32, cursor_embedded: bool, scale: f64) {
        self.emit(
            "display",
            json!({ "x": x, "y": y, "width": w, "height": h,
                    "cursor_embedded": cursor_embedded, "scale": scale }),
        );
    }

    fn switch_display(&self, d: &SwitchDisplay) {
        self.emit(
            "switch_display",
            json!({ "display": d.display, "x": d.x, "y": d.y, "width": d.width,
                    "height": d.height, "cursor_embedded": d.cursor_embedded }),
        );
    }

    fn set_peer_info(&self, pi: &PeerInfo) {
        let additions = serde_json::from_str::<Value>(&pi.platform_additions).unwrap_or_default();
        let displays = dev_displays(&pi.displays);
        self.rec.lock().unwrap().sizes = display_sizes(&displays);
        self.emit(
            "peer_info",
            json!({
                "username": pi.username, "hostname": pi.hostname, "platform": pi.platform,
                "version": pi.version, "sas_enabled": pi.sas_enabled,
                "current_display": pi.current_display,
                "displays": displays_json(&displays),
                "windows": windows_json(&pi.windows_sessions),
                "can_block_input": additions["tether_block_input"] == true,
                "can_terminal": additions["tether_terminal"] == true,
            }),
        );
    }

    fn set_displays(&self, displays: &Vec<DisplayInfo>) {
        let displays = dev_displays(displays);
        self.rec.lock().unwrap().sizes = display_sizes(&displays);
        self.emit("displays", json!({ "displays": displays_json(&displays) }));
    }

    fn set_platform_additions(&self, data: &str) {
        self.emit("platform_additions", json!({ "data": data }));
    }

    fn on_connected(&self, conn_type: ConnType) {
        self.emit("connected", json!({ "conn_type": conn_type.value() }));
    }

    fn update_privacy_mode(&self) {
        self.emit("privacy_mode", json!({}));
    }

    fn set_permission(&self, name: &str, value: bool) {
        self.emit("permission", json!({ "name": name, "value": value }));
    }

    fn close_success(&self) {
        self.emit("close_success", json!({}));
    }

    fn update_quality_status(&self, qs: QualityStatus) {
        self.emit("quality", quality_json(&qs));
    }

    fn set_connection_type(&self, is_secured: bool, direct: bool, stream_type: &str) {
        self.emit(
            "connection_type",
            json!({ "secured": is_secured, "direct": direct, "stream_type": stream_type }),
        );
    }

    fn set_fingerprint(&self, fingerprint: String) {
        self.emit("fingerprint", json!({ "fingerprint": fingerprint }));
    }

    fn job_error(&self, id: i32, err: String, file_num: i32) {
        self.emit("job_error", json!({ "id": id, "err": err, "file_num": file_num }));
    }

    fn job_done(&self, id: i32, file_num: i32) {
        self.emit("job_done", json!({ "id": id, "file_num": file_num }));
    }

    fn clear_all_jobs(&self) {
        self.emit("clear_jobs", json!({}));
    }

    fn new_message(&self, msg: String) {
        self.emit("chat", json!({ "text": msg }));
    }

    fn update_transfer_list(&self) {
        self.emit("transfer_list", json!({}));
    }

    fn load_last_job(&self, _cnt: i32, _job_json: &str, _auto_start: bool) {}

    fn update_folder_files(
        &self,
        id: i32,
        entries: &Vec<FileEntry>,
        path: String,
        is_local: bool,
        only_count: bool,
    ) {
        let total: u64 = entries.iter().map(|e| e.size).sum();
        self.emit(
            "folder_files",
            json!({
                "id": id, "path": path, "is_local": is_local, "only_count": only_count,
                "num_entries": entries.len(), "total_size": total,
                "entries": if only_count { Value::Null } else { entries_json(entries) },
            }),
        );
    }

    fn confirm_delete_files(&self, id: i32, i: i32, name: String) {
        self.emit("confirm_delete", json!({ "id": id, "file_num": i, "name": name }));
    }

    fn override_file_confirm(
        &self,
        id: i32,
        file_num: i32,
        to: String,
        is_upload: bool,
        is_identical: bool,
    ) {
        self.emit(
            "override_file",
            json!({ "id": id, "file_num": file_num, "to": to,
                    "is_upload": is_upload, "is_identical": is_identical }),
        );
    }

    fn update_block_input_state(&self, on: bool) {
        self.emit("block_input", json!({ "on": on }));
    }

    fn job_progress(&self, id: i32, file_num: i32, speed: f64, finished_size: f64) {
        self.emit(
            "job_progress",
            json!({ "id": id, "file_num": file_num, "speed": speed, "finished_size": finished_size }),
        );
    }

    fn adapt_size(&self) {}

    fn on_rgba(&self, display: usize, rgba: &mut scrap::ImageRgb) {
        // Native-decode fallback path: ship the decoded picture to the webview.
        let Some(sink) = sink() else { return };
        let bgra = matches!(rgba.fmt, scrap::ImageFormat::ARGB);
        let mut pkt = encode_video_header(
            PKT_RGBA,
            0,
            if bgra { 2 } else { 0 },
            display,
            rgba.w as u32,
            rgba.h as u32,
            0,
            rgba.raw.len(),
        );
        pkt.extend_from_slice(&rgba.raw);
        sink.video(&self.key(), pkt);
    }

    fn msgbox(&self, msgtype: &str, title: &str, text: &str, link: &str, retry: bool) {
        self.emit(
            "msgbox",
            json!({ "type": msgtype, "title": title, "text": text, "link": link, "retry": retry }),
        );
    }

    fn cancel_msgbox(&self, tag: &str) {
        self.emit("cancel_msgbox", json!({ "tag": tag }));
    }

    fn switch_back(&self, id: &str) {
        self.emit("switch_back", json!({ "id": id }));
    }

    fn portable_service_running(&self, running: bool) {
        self.emit("portable_service", json!({ "running": running }));
    }

    fn on_voice_call_started(&self) {
        self.emit("voice_call", json!({ "state": "started" }));
    }

    fn on_voice_call_closed(&self, reason: &str) {
        self.emit("voice_call", json!({ "state": "closed", "reason": reason }));
    }

    fn on_voice_call_waiting(&self) {
        self.emit("voice_call", json!({ "state": "waiting" }));
    }

    fn on_voice_call_incoming(&self) {
        self.emit("voice_call", json!({ "state": "incoming" }));
    }

    fn get_rgba(&self, _display: usize) -> *const u8 {
        std::ptr::null()
    }

    fn next_rgba(&self, _display: usize) {}

    /// Part of `peer_info`, so the window never takes the connection for ready in between.
    fn set_multiple_windows_session(&self, _sessions: Vec<WindowsSession>) {}

    fn set_current_display(&self, disp_idx: i32) {
        self.emit("current_display", json!({ "display": disp_idx }));
    }

    fn update_record_status(&self, start: bool) {
        let mut r = self.rec.lock().unwrap();
        r.on = start;
        // Dropping a recorder finalises its file.
        r.recorders.clear();
        drop(r);
        self.emit("record_status", json!({ "start": start }));
    }

    /// The window says why, then the recording stops like with the Record button.
    fn record_failed(&self, error: String) {
        log::error!("recording stopped: {error}");
        self.emit("record_error", json!({ "text": error }));
        if let Some(s) = super::session(&self.key()) {
            s.record_screen(false);
        }
    }

    fn printer_request(&self, _id: i32, _path: String) {}

    fn handle_screenshot_resp(&self, _sid: String, _msg: String) {}

    fn handle_terminal_response(&self, response: TerminalResponse) {
        if let Some(payload) = terminal_payload(response, &self.terminal_waits) {
            self.emit("terminal", payload);
        }
    }

    fn tether_agent_answer(&self, answer: TetherAgentAnswer) {
        // Only an asked question is answered, cleaned; an unasked answer is dropped.
        super::agent::deliver(&self.agent, answer);
    }

    fn tether_key_changed(&self) {
        self.emit(super::KEY_CHANGED, Value::Null);
    }
}

/// Largest piece of terminal output: the host reads 4 KB at a time.
const TERMINAL_PIECE: usize = 64 * 1024;
/// Most terminal output that may wait for its window. xterm.js holds up to 50 MB.
const TERMINAL_WAITS: usize = 32 << 20;

/// What the terminal's window is told. The host is not trusted: neither a small message that unpacks
/// to much nor output faster than the window writes it may fill this program's memory.
fn terminal_payload(response: TerminalResponse, waits: &AtomicUsize) -> Option<Value> {
    use terminal_response::Union;
    Some(match response.union? {
        Union::Opened(o) => json!({ "type": "opened", "success": o.success, "message": o.message }),
        Union::Data(d) => {
            use hbb_common::base64::{engine::general_purpose::STANDARD, Engine};
            let raw = if d.compressed {
                hbb_common::compress::decompress_with_limit(&d.data, TERMINAL_PIECE).unwrap_or_default()
            } else {
                d.data.to_vec()
            };
            // shortcut: what does not fit is left out, and the window says so; the host could be made to
            // wait instead, if real output ever is that fast.
            let before = waits.load(SeqCst);
            if before >= TERMINAL_WAITS {
                return None;
            }
            waits.fetch_add(raw.len(), SeqCst);
            let lost = before + raw.len() >= TERMINAL_WAITS;
            json!({ "type": "data", "data": STANDARD.encode(raw), "lost": lost })
        }
        Union::Closed(c) => json!({ "type": "closed", "exit_code": c.exit_code }),
        Union::Error(e) => json!({ "type": "error", "message": e.message }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Waits for a session's thread. It asks a service in this process, which another test may be, for its
    /// settings and stores them again: a test that connects holds `server::SETTINGS_TESTS` until here.
    fn ended(s: Session<TauriHandler>) {
        let thread = s.thread.lock().unwrap().take();
        thread.unwrap().join().unwrap();
    }

    #[test]
    fn terminal_output_fills_no_memory() {
        let data = |data: Vec<u8>, compressed| {
            let mut r = TerminalResponse::new();
            r.set_data(TerminalData { data: data.into(), compressed, ..Default::default() });
            r
        };
        let handler = TauriHandler::default();
        let waits = &handler.terminal_waits;
        let bomb = hbb_common::compress::compress(&vec![0; 100 << 20]);
        assert!(bomb.len() < 100_000);
        assert_eq!(terminal_payload(data(bomb, true), waits).unwrap()["data"], "");
        let real = hbb_common::compress::compress(&[b'x'; 4096]);
        assert_eq!(terminal_payload(data(real, true), waits).unwrap()["data"].as_str().unwrap().len(), 5464);
        // Nothing is written meanwhile: the last piece that fits says that some is left out.
        let shown: Vec<_> = (0..600).filter_map(|_| terminal_payload(data(vec![b'x'; 64 << 10], false), waits)).collect();
        assert_eq!(shown.len(), 512);
        assert!(shown[511]["lost"] == true && shown[510]["lost"] == false);
        // Nor makes the host room by saying again that the shell is open.
        let mut opened = TerminalResponse::new();
        opened.set_opened(TerminalOpened { success: true, ..Default::default() });
        assert_eq!(terminal_payload(opened, waits).unwrap()["type"], "opened");
        assert!(terminal_payload(data(vec![b'x'], false), waits).is_none());
        handler.terminal_written(1 << 20);
        assert!(terminal_payload(data(vec![b'x'], false), waits).is_some());
        handler.terminal_written(usize::MAX);
        assert_eq!(waits.load(SeqCst), 0);
    }

    #[test]
    fn a_reconnect_starts_with_everything_allowed() {
        let _guard = crate::server::SETTINGS_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // Nothing listens there; only the state set before connecting counts.
        let s = new_session("reconnect-test", "127.0.0.1:1", "", "default", false);
        let flags = [&s.server_keyboard_enabled, &s.server_file_transfer_enabled, &s.server_clipboard_enabled];
        flags.iter().for_each(|f| *f.write().unwrap() = false);
        s.reconnect(false);
        assert!(flags.iter().all(|f| *f.read().unwrap()));
        ended(s);
    }

    #[test]
    fn a_terminal_from_a_session_has_its_number_and_keeps_no_shell() {
        let _guard = crate::server::SETTINGS_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let peer = "127.0.0.1:2";
        let lc = |key: &str| crate::ui::session(key).unwrap().lc.clone();
        let start = |key: &str, conn: &str| crate::ui::session_start(key, peer, "", conn, false, None, None);
        start("term-main", "default");
        start("term-user", "terminal");
        start("term-admin", "terminal-admin");
        let number = lc("term-main").read().unwrap().session_id;
        for (key, admin) in [("term-user", false), ("term-admin", true)] {
            let lc = lc(key);
            // As a viewer before this one, or the settings of another program, may have left it.
            lc.write().unwrap().set_option("terminal-service-id".to_owned(), "ts_old".to_owned());
            let lc = lc.read().unwrap();
            assert!(lc.conn_type == ConnType::TERMINAL && lc.is_terminal_admin == admin, "{key}");
            assert_eq!(lc.session_id, number, "one question for a note");
            let m = lc.create_login_msg(String::new(), String::new(), vec![]);
            assert!(m.login_request().has_terminal() && m.login_request().terminal().service_id.is_empty());
        }
        for key in ["term-main", "term-user", "term-admin"] {
            let s = crate::ui::session(key).unwrap();
            crate::ui::session_close(key);
            ended(s);
        }
        hbb_common::config::PeerConfig::remove(peer);
    }

    #[test]
    fn another_codec_lasts_for_the_session_only() {
        use supported_decoding::PreferCodec::*;
        let peer = "codec-test-peer";
        let wanted = |s: &Session<TauriHandler>| s.lc.read().unwrap().get_supported_decoding().prefer.unwrap();
        let s = new_session("codec-test", peer, "", "default", false);
        assert_eq!(wanted(&s), Auto);
        s.prefer_codec("vp9");
        assert_eq!(wanted(&s), VP9);
        // The next session, also after a version that saved it.
        assert_eq!(wanted(&new_session("codec-test", peer, "", "default", false)), Auto);
        s.lc.write().unwrap().set_option(CODEC.to_owned(), "vp8".to_owned());
        let next = new_session("codec-test", peer, "", "default", false);
        hbb_common::config::PeerConfig::remove(peer);
        assert_eq!(wanted(&next), Auto);
    }

    #[test]
    fn a_key_frame_is_asked_for_the_shown_display_only() {
        let s = new_session("refresh-test", "127.0.0.1:1", "", "default", false);
        let (tx, mut rx) = hbb_common::tokio::sync::mpsc::unbounded_channel();
        *s.sender.write().unwrap() = Some(tx);
        s.lc.write().unwrap().version = hbb_common::get_version_number("1.4.0");
        s.refresh_video(1);
        let Ok(crate::client::Data::Message(m)) = rx.try_recv() else { panic!("nothing sent") };
        assert_eq!(m.misc().refresh_video_display(), 1);
    }

    #[test]
    fn two_monitors_are_asked_for_in_one_message() {
        let s = new_session("two-test", "127.0.0.1:1", "", "default", false);
        let (tx, mut rx) = hbb_common::tokio::sync::mpsc::unbounded_channel();
        *s.sender.write().unwrap() = Some(tx);
        crate::ui::SESSIONS.write().unwrap().insert("two-test".to_owned(), s.clone());
        let show = |second| crate::ui::session_show("two-test", 0, second);
        let mut sent = || match rx.try_recv() {
            Ok(crate::client::Data::Message(m)) => Some(m.misc().clone()),
            _ => None,
        };
        s.ui_handler.set_displays(&vec![DisplayInfo::new(), DisplayInfo::new()]);
        // A computer before 1.2.4 drops the first monitor for the second.
        s.lc.write().unwrap().version = hbb_common::get_version_number("1.2.3");
        assert!(show(Some(1)).unwrap_err().contains("version"));
        s.lc.write().unwrap().version = hbb_common::get_version_number("1.2.4");
        for gone in [2, -1] {
            assert!(show(Some(gone)).unwrap_err().contains("no longer"));
        }
        assert!(sent().is_none(), "a refusal sends nothing");
        for (second, set) in [(Some(1), vec![0, 1]), (None, vec![0])] {
            show(second).unwrap();
            assert_eq!(sent().unwrap().switch_display().display, 0);
            let m = sent().unwrap();
            let c = m.capture_displays();
            assert_eq!((&c.set, c.add.len(), c.sub.len()), (&set, 0, 0));
            assert!(sent().is_none());
        }
        crate::ui::SESSIONS.write().unwrap().remove("two-test");
    }

    #[test]
    fn a_reloaded_window_hands_over_its_windows_session() {
        let _guard = crate::server::SETTINGS_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::ui::session_start("reload-test", "127.0.0.1:1", "", "default", false, None, Some(3));
        let s = crate::ui::session("reload-test").unwrap();
        let chosen = s.lc.read().unwrap().selected_windows_session_id;
        crate::ui::session_close("reload-test");
        ended(s);
        assert_eq!(chosen, Some(3));
    }
}

/// Used by `client/file_trait.rs` on non-flutter builds.
pub fn make_fd(id: i32, entries: &Vec<FileEntry>, only_count: bool) -> sciter::Value {
    let mut m = sciter::Value::map();
    m.set_item("id", id);
    let mut n: u64 = 0;
    let mut a = sciter::Value::array(0);
    for entry in entries {
        n += entry.size;
        if only_count {
            continue;
        }
        let mut e = sciter::Value::map();
        e.set_item("name", entry.name.to_owned());
        e.set_item("type", entry.entry_type.value());
        e.set_item("time", entry.modified_time as f64);
        e.set_item("size", entry.size as f64);
        a.push(e);
    }
    if !only_count {
        m.set_item("entries", a);
    }
    m.set_item("num_entries", entries.len() as i32);
    m.set_item("total_size", n as f64);
    m
}
