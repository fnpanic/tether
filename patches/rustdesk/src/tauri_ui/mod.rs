//! Tether (Tauri) UI bridge. Replaces the Sciter `ui` module when built with `--features tauri`.
//!
//! The embedding app installs a [`UiSink`]; every UI callback from the session layer, the
//! connection manager and the video path is forwarded to it as JSON events or binary frames.

pub mod access;
pub mod agent;
pub mod cm;
pub mod files;
pub mod remote;

use std::{
    collections::HashMap,
    sync::{atomic::Ordering, Arc, Mutex, RwLock},
};

use base::message_proto::*;
use hbb_common::{log, rendezvous_proto::ConnType};
use serde_json::{json, Value};

use crate::{
    client::{Interface, QualityStatus},
    ui_session_interface::Session,
};

pub use crate::client::host_key::UNREADABLE as KEY_UNREADABLE;
pub use crate::ui_session_interface::InvokeUiSession;
pub use remote::TauriHandler;
pub type TauriSession = Session<TauriHandler>;

lazy_static::lazy_static! {
    /// Session receiving raw keyboard grabs (read by `keyboard.rs`).
    pub static ref CUR_SESSION: Arc<Mutex<Option<Session<TauriHandler>>>> = Default::default();
    static ref SINK: RwLock<Option<Arc<dyn UiSink>>> = RwLock::new(None);
    static ref SESSIONS: RwLock<HashMap<String, Session<TauriHandler>>> = Default::default();
}

/// Session event: another key answered under a known ID, and the core stopped. An event of its own, because the
/// other computer can send any text, title and type of a `msgbox`.
pub const KEY_CHANGED: &str = "key_changed";

/// Connection type of a terminal with full rights: the core asks for a Windows administrator first
/// (msgbox types `terminal-admin-login…`), answered through `login`.
pub const TERMINAL_ADMIN: &str = "terminal-admin";

/// Implemented by the embedding app (Tauri) to receive everything the core wants to show.
pub trait UiSink: Send + Sync + 'static {
    /// A JSON event for a remote session window, keyed by the app's session key.
    fn session_event(&self, session: &str, name: &str, payload: Value);
    /// One binary video packet, see [`encode_video_header`] for the layout.
    fn video(&self, session: &str, packet: Vec<u8>);
    /// Incoming-connection manager event (host side).
    fn cm_event(&self, name: &str, payload: Value);
    /// The one-time password in [`api::temporary_password`] is a new one.
    fn password_changed(&self) {}
}

pub fn set_sink(sink: Arc<dyn UiSink>) {
    *SINK.write().unwrap() = Some(sink);
}

pub(crate) fn sink() -> Option<Arc<dyn UiSink>> {
    SINK.read().unwrap().clone()
}

// ---------------------------------------------------------------------------------------------
// Video packets
// ---------------------------------------------------------------------------------------------

/// Packet kinds.
pub const PKT_ENCODED: u8 = 0;
pub const PKT_RGBA: u8 = 1;
/// Exact rows of a still picture. `codec` 0: `w`, `h` are the strip's, `pts` its first row, the
/// payload its hash (u32) and RGBA rows. `codec` 1: the strips the webview holds and puts back
/// over every frame from now on: u32 pairs of first row and hash.
pub const PKT_EXACT: u8 = 2;
/// Codec ids inside an encoded packet.
pub const CODEC_VP8: u8 = 1;
pub const CODEC_VP9: u8 = 2;
pub const CODEC_AV1: u8 = 3;
pub const CODEC_H264: u8 = 4;
pub const CODEC_H265: u8 = 5;
pub const HEADER_LEN: usize = 16;

/// 16-byte little-endian header followed by the payload:
/// `kind u8 | codec u8 | flags u8 (bit0 key, bit1 bgra) | display u8 | w u32 | h u32 | pts u32`.
pub fn encode_video_header(
    kind: u8,
    codec: u8,
    flags: u8,
    display: usize,
    w: u32,
    h: u32,
    pts: i64,
    payload_len: usize,
) -> Vec<u8> {
    let mut v = Vec::with_capacity(HEADER_LEN + payload_len);
    v.push(kind);
    v.push(codec);
    v.push(flags);
    v.push(display.min(255) as u8);
    v.extend_from_slice(&w.to_le_bytes());
    v.extend_from_slice(&h.to_le_bytes());
    v.extend_from_slice(&(pts as u32).to_le_bytes());
    v
}

fn codec_bit(codec: u8) -> u8 {
    1 << codec
}

/// A frame of a monitor that the host does not list. It is dropped before each number gets its own decoder and,
/// while a recording runs, its own file: the host is not trusted with numbers.
pub fn unlisted_display<T: InvokeUiSession>(handler: &T, vf: &VideoFrame) -> bool {
    (handler as &dyn std::any::Any).downcast_ref::<TauriHandler>().is_some_and(|h| !h.lists(vf.display))
}

/// An exact strip of a still picture (`VideoFrame.exact`): its rows go to the webview as RGBA.
/// Returns `true` when `vf` was such a strip (it is never a picture to decode).
pub fn exact_passthrough<T: InvokeUiSession>(handler: &T, vf: &VideoFrame) -> bool {
    let Some(video_frame::Union::Exact(s)) = &vf.union else {
        return false;
    };
    let Some(h) = (handler as &dyn std::any::Any).downcast_ref::<TauriHandler>() else {
        return true;
    };
    use crate::server::video_service::exact_still::{exact_rows, ROWS};
    let Some(sink) = sink() else { return true };
    let key = h.key();
    // Without strips it is the list of held strips. It always goes on, whatever its size says
    // (an empty one from a host without a picture yet has width 0): it replaces the list before.
    if s.strips.is_empty() {
        let mut pkt = encode_video_header(PKT_EXACT, 1, 0, vf.display as usize, s.width, s.rows, 0, s.same.len() * 4);
        for v in s.same.iter().take(2 * 16384 / ROWS) {
            pkt.extend_from_slice(&v.to_le_bytes());
        }
        sink.video(&key, pkt);
        return true;
    }
    let w = s.width as usize;
    // The host is not trusted with sizes: a strip is a few rows of a real screen.
    if w == 0 || w > 16384 || s.rows as usize != ROWS {
        return true;
    }
    for strip in s.strips.iter().take(16384 / ROWS) {
        let rows = strip.height as usize;
        if rows == 0 || rows > ROWS {
            continue;
        }
        // Decompressed to at most the size the strip must have (not the general 256 MB limit).
        let Ok(raw) = zstd::bulk::decompress(&strip.data, w * rows * 3) else {
            continue;
        };
        if let Some(rgba) = exact_rows(&raw, w, rows) {
            let mut pkt = encode_video_header(PKT_EXACT, 0, 0, vf.display as usize, s.width, strip.height, strip.y as i64, 4 + rgba.len());
            pkt.extend_from_slice(&strip.hash.to_le_bytes());
            pkt.extend_from_slice(&rgba);
            sink.video(&key, pkt);
        }
    }
    true
}

/// Called from the client io loop for every received video frame. Returns `true` when the
/// frame was forwarded to the webview decoder and must not be decoded natively.
pub fn video_passthrough<T: InvokeUiSession>(handler: &T, vf: &VideoFrame) -> bool {
    let Some(h) = (handler as &dyn std::any::Any).downcast_ref::<TauriHandler>() else {
        return false;
    };
    let (codec, frames) = match &vf.union {
        Some(video_frame::Union::Vp8s(f)) => (CODEC_VP8, f),
        Some(video_frame::Union::Vp9s(f)) => (CODEC_VP9, f),
        Some(video_frame::Union::Av1s(f)) => (CODEC_AV1, f),
        Some(video_frame::Union::H264s(f)) => (CODEC_H264, f),
        Some(video_frame::Union::H265s(f)) => (CODEC_H265, f),
        _ => return false,
    };
    if h.passthrough.load(Ordering::Relaxed) & codec_bit(codec) == 0 {
        return false;
    }
    let Some(sink) = sink() else { return false };
    let key = h.key();
    for f in frames.frames.iter() {
        let mut pkt = encode_video_header(
            PKT_ENCODED,
            codec,
            f.key as u8,
            vf.display as usize,
            0,
            0,
            f.pts,
            f.data.len(),
        );
        pkt.extend_from_slice(&f.data);
        sink.video(&key, pkt);
    }
    if let Some(u) = &vf.union {
        h.record_passthrough(vf.display as usize, u);
    }
    true
}

// ---------------------------------------------------------------------------------------------
// Sessions (viewer side)
// ---------------------------------------------------------------------------------------------

/// `login_from`: key of a live session to the same peer whose login (the salted password hash the
/// core keeps in `lc.password`) the new connection reuses, so e.g. file transfer opened from a
/// remote session does not ask for the password again. It then has that session's number, too: one
/// session for the note afterwards.
/// `windows_sid`: the Windows session chosen in this window before it was reloaded.
pub fn session_start(
    key: &str,
    peer_id: &str,
    password: &str,
    conn_type: &str,
    force_relay: bool,
    login_from: Option<&str>,
    windows_sid: Option<u32>,
) {
    let session = remote::new_session(key, peer_id, password, conn_type, force_relay);
    session.lc.write().unwrap().selected_windows_session_id = windows_sid;
    // Without `from`: a reloaded window (same key) continues its own session, and a file transfer
    // or terminal (window reloaded after its pending login was used, or opened from Home) joins a
    // remote session to this peer. The host then lets it in without asking again.
    let from = login_from.and_then(self::session).or_else(|| self::session(key)).or_else(|| {
        // The only one: the app keeps one window per peer and connection type
        // (apps/desktop app.rs `open_session_with`).
        (conn_type != "default")
            .then(|| {
                SESSIONS.read().unwrap().values().find(|s| {
                    let lc = s.lc.read().unwrap();
                    lc.conn_type == ConnType::DEFAULT_CONN && lc.get_id() == peer_id
                }).cloned()
            })
            .flatten()
    });
    if let Some(from) = from {
        let from = from.lc.read().unwrap();
        if from.get_id() == peer_id {
            session.lc.write().unwrap().copy_login_from(&from);
        }
    }
    let old = SESSIONS
        .write()
        .unwrap()
        .insert(key.to_owned(), session.clone());
    // A second start for the same key (page reload) must not leave the first connection running.
    if let Some(old) = old {
        old.send(crate::client::Data::Replaced);
    }
    session.reconnect(force_relay);
}

pub fn session(key: &str) -> Option<Session<TauriHandler>> {
    SESSIONS.read().unwrap().get(key).cloned()
}

/// Whether the remote session a file transfer joined (`copy_login_from`) can let it in again:
/// "ready", "waiting" (it has no connection now) or "none".
pub fn session_parent(key: &str) -> &'static str {
    let Some(s) = session(key) else { return "none" };
    let secret = s.lc.read().unwrap().companion_secret.clone();
    let parent = SESSIONS.read().unwrap().values().find(|p| {
        let lc = p.lc.read().unwrap();
        lc.conn_type == ConnType::DEFAULT_CONN && lc.companion_secret == secret
    }).cloned();
    match parent {
        None => "none",
        Some(p) => {
            let connected = p.connection_round_state.lock().unwrap().is_connected();
            if connected && p.lc.read().unwrap().peer_info.is_some() { "ready" } else { "waiting" }
        }
    }
}

pub fn session_close(key: &str) {
    if let Some(s) = SESSIONS.write().unwrap().remove(key) {
        s.close();
        let mut cur = CUR_SESSION.lock().unwrap();
        if cur.as_ref().map(|c| c.ui_handler.key() == key).unwrap_or(false) {
            *cur = None;
        }
    }
}

/// Whether the window waits for the technician's word on the host's Windows session.
pub fn session_windows_held(key: &str, held: bool) {
    if let Some(s) = session(key) {
        s.send(crate::client::Data::WindowsHeld(held));
    }
}

/// The terminal's window wrote this much of the output it was given.
pub fn session_terminal_written(key: &str, bytes: usize) {
    if let Some(s) = session(key) {
        s.ui_handler.terminal_written(bytes);
    }
}

/// Whether the session's computer can show `display` beside another one.
pub fn session_can_show(key: &str, display: i32) -> Result<(), String> {
    let Some(s) = session(key) else { return Err("Not connected to the remote device.".to_owned()) };
    if !crate::common::is_support_multi_ui_session_num(s.lc.read().unwrap().version) {
        return Err("The remote computer's version cannot show two displays at once.".to_owned());
    }
    if !s.ui_handler.lists(display) {
        return Err("The remote computer no longer has this display.".to_owned());
    }
    Ok(())
}

/// Shows `display` in the session's first window and keeps `second` running beside it.
pub fn session_show(key: &str, display: i32, second: Option<i32>) -> Result<(), String> {
    if let Some(d) = second {
        session_can_show(key, d)?;
    }
    let Some(s) = session(key) else { return Err("Not connected to the remote device.".to_owned()) };
    s.show_displays(display, std::iter::once(display).chain(second).collect());
    Ok(())
}

/// Mark the session as the one receiving keyboard focus.
pub fn session_focus(key: &str) {
    *CUR_SESSION.lock().unwrap() = session(key);
}

/// Formats (`vp8`,`vp9`,`av1`,`h264`,`h265`) the webview can decode with WebCodecs.
pub fn session_set_webcodecs(key: &str, formats: &[String]) {
    let mut mask = 0u8;
    let mut external = 0u8;
    for f in formats {
        match f.as_str() {
            "vp8" => mask |= codec_bit(CODEC_VP8),
            "vp9" => mask |= codec_bit(CODEC_VP9),
            "av1" => mask |= codec_bit(CODEC_AV1),
            "h264" => {
                mask |= codec_bit(CODEC_H264);
                external |= scrap::codec::EXTERNAL_DECODING_H264;
            }
            "h265" => {
                mask |= codec_bit(CODEC_H265);
                external |= scrap::codec::EXTERNAL_DECODING_H265;
            }
            _ => {}
        }
    }
    scrap::codec::EXTERNAL_DECODING.store(external, Ordering::Relaxed);
    if let Some(s) = session(key) {
        s.ui_handler.passthrough.store(mask, Ordering::Relaxed);
        s.send(crate::client::Data::Message(
            s.lc.read().unwrap().update_supported_decodings(),
        ));
    }
}

/// The webview failed to decode `format`: decode it natively from now on and ask for a key frame.
pub fn session_webcodecs_failed(key: &str, codec: u8, display: i32) {
    if let Some(s) = session(key) {
        s.ui_handler
            .passthrough
            .fetch_and(!codec_bit(codec), Ordering::Relaxed);
        log::warn!("webcodecs failed for codec {codec}, falling back to native decoding");
        s.refresh_video(display);
    }
}

// ---------------------------------------------------------------------------------------------
// Main window helpers (thin re-exports of the crate-private ui_interface)
// ---------------------------------------------------------------------------------------------

pub mod api {
    pub use crate::ui_interface::{
        generate2fa, get_async_job_status, get_connect_status, get_fingerprint, get_option, get_options,
        has_valid_2fa, id_notice, new_id, refresh_options,
        get_local_option, set_local_option, is_installed, set_option, temporary_password,
        update_temporary_password, UiStatus,
        // macOS Screen Recording / Accessibility (always true elsewhere); `true` = let macOS prompt.
        is_can_screen_recording, is_process_trusted,
    };

    /// macOS: let the user (re)grant "screen" (Screen Recording) or "accessibility". A switch that
    /// is on but was granted to an earlier build's signature does not count, and macOS keeps
    /// asking; so when the permission is missing, this app's entry is reset first (`tccutil`
    /// needs no admin for one app), macOS then adds it afresh and the System Settings page opens.
    pub fn mac_fix(bundle_id: &str, which: &str) -> Result<(), String> {
        let (service, pane) = match which {
            "screen" => ("ScreenCapture", "Privacy_ScreenCapture"),
            "accessibility" => ("Accessibility", "Privacy_Accessibility"),
            _ => return Err("unknown permission".to_owned()),
        };
        #[cfg(target_os = "macos")]
        {
            use std::process::Command;
            let granted = if which == "screen" { is_can_screen_recording(false) } else { is_process_trusted(false) };
            if !granted {
                let out = Command::new("tccutil").args(["reset", service, bundle_id]).output();
                hbb_common::log::info!("tccutil reset {service} {bundle_id}: {:?}", out.map(|o| o.status));
            }
            if which == "screen" { is_can_screen_recording(true) } else { is_process_trusted(true) };
            Command::new("open")
                .arg(format!("x-apple.systempreferences:com.apple.preference.security?{pane}"))
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        let _ = (service, pane, bundle_id);
        Ok(())
    }

    /// Starts the background thread that mirrors server status/options into this UI process.
    pub fn start_status_sync() {
        crate::ui_interface::start_option_status_sync();
    }

    /// `set_option` with the hosting process's refusal.
    pub fn try_set_option(key: &str, value: &str) -> Result<(), String> {
        crate::ui_interface::try_set_option(key.to_owned(), value.to_owned()).map_err(|e| e.to_string())
    }

    /// The 2FA value to store when `code` belongs to the last `generate2fa`.
    pub fn checked_2fa(code: &str) -> Option<String> {
        crate::auth_2fa::checked_2fa(code)
    }

    /// Changes the hosting process's option without a copy in this user's profile.
    #[cfg(windows)]
    pub fn set_host_option(key: &str, value: &str) -> Result<(), String> {
        crate::ipc::set_host_option(key, value).map_err(|e| e.to_string())
    }


    pub fn get_id() -> String {
        crate::ipc::get_id()
    }

    /// Re-register this host with the current rendezvous servers (the list changed).
    pub fn restart_rendezvous() {
        crate::rendezvous_mediator::RendezvousMediator::restart();
    }

    pub fn set_permanent_password(pw: String) -> bool {
        crate::ui_interface::set_permanent_password_with_result(pw)
    }

    /// The command line's setter, for an administrator: whatever process hosts here (also from
    /// sudo, where it runs as the signed-in user). Ok(false): it could not be saved.
    pub fn set_host_password(pw: &str) -> Result<bool, String> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let _scope = crate::ipc::UserMainIpcScope::new();
        match crate::ipc::set_permanent_password_with_ack(pw.to_owned()) {
            // The host has saved it: that is what was asked for.
            Err(e) if e.to_string() == crate::ipc::HOST_UPDATED => {
                hbb_common::log::warn!("{e:#}");
                Ok(true)
            }
            r => r.map_err(|e| e.to_string()),
        }
    }

    /// The options in use in the process [`set_host_password`] talks to; None: no answer.
    pub fn host_options() -> Option<std::collections::HashMap<String, String>> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let _scope = crate::ipc::UserMainIpcScope::new();
        crate::ipc::host_options().ok()
    }

    /// Elevated administrator or SYSTEM; root.
    pub fn is_admin() -> bool {
        #[cfg(windows)]
        if crate::platform::is_elevated(None).unwrap_or(false) {
            return true;
        }
        crate::platform::is_root()
    }

    /// No connection of any kind to this process, those still signing in included.
    pub fn host_idle() -> bool {
        crate::Connection::alive_conns().is_empty()
    }

    /// The same for the hosts of every signed-in user and the login window, asked by root; false
    /// when one does not answer.
    #[cfg(target_os = "macos")]
    pub fn all_hosts_idle() -> bool {
        crate::updater::has_no_active_conns_ipc()
    }

    pub fn get_peer_name(id: &str) -> String {
        let c = crate::ui_interface::get_peer(id.to_owned());
        if !c.info.hostname.is_empty() {
            c.info.hostname
        } else {
            c.info.username
        }
    }

    /// Recent peers, newest first: `(id, hostname, username, platform)`.
    pub fn recent_peers(limit: usize) -> Vec<serde_json::Value> {
        hbb_common::config::PeerConfig::peers(None)
            .into_iter()
            .take(limit)
            .map(|(id, _, p)| {
                serde_json::json!({
                    "id": id,
                    "hostname": p.info.hostname,
                    "username": p.info.username,
                    "platform": p.info.platform,
                })
            })
            .collect()
    }

    /// This computer's clipboard, if it holds text.
    pub fn clipboard_text() -> Option<String> {
        arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok()
    }

    pub fn remove_peer(id: &str) {
        hbb_common::config::PeerConfig::remove(id);
    }

    /// Unattended access. Windows: Tether is already installed (NSIS), so only the service is created
    /// (UAC prompt), with the user's settings imported; never the core's full self-install
    /// (`install_me` replaces the install folder and registry). On success the core restarts the
    /// app so its server role moves into the service, i.e. this returns only on failure or cancel.
    /// macOS: a root LaunchDaemon and a LaunchAgent (admin prompt); on `true` the caller quits and
    /// Tether is reopened beside the agent, which hosts from then on.
    pub fn install_service() -> bool {
        #[cfg(windows)]
        return !crate::platform::install_service();
        #[cfg(target_os = "macos")]
        return crate::platform::macos::install_daemon();
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            crate::ui_interface::install_me(
                "desktopicon startmenu".to_owned(),
                crate::ui_interface::install_path(),
                false,
                false,
            );
            true
        }
    }

    /// Unattended access is on: the Windows service runs, the macOS launchd files exist
    /// (elsewhere: the core's install check).
    pub fn is_service_installed() -> bool {
        #[cfg(windows)]
        return crate::platform::windows::is_self_service_running();
        #[cfg(target_os = "macos")]
        return crate::platform::macos::is_installed_daemon(false);
        #[cfg(not(any(windows, target_os = "macos")))]
        return crate::ui_interface::is_installed();
    }

    /// The Windows service exists, running or not: it hosts, not this process.
    pub fn is_service_registered() -> bool {
        #[cfg(windows)]
        return crate::platform::windows::is_self_service_installed();
        #[cfg(not(windows))]
        return false;
    }

    /// Blocking HTTPS PUT of a file through the core's proxy/TLS-aware client.
    pub fn http_put_file(url: &str, bearer: &str, path: &std::path::Path) -> Result<(), String> {
        let client = crate::hbbs_http::create_http_client_with_url_strict(url)
            .map_err(|e| e.to_string())?;
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        // The blocking client's 30 s default would cut off large recordings.
        let mut req = client
            .put(url)
            .timeout(std::time::Duration::from_secs(3600))
            .body(file);
        if !bearer.is_empty() {
            req = req.bearer_auth(bearer);
        }
        let res = req.send().map_err(|e| e.to_string())?;
        if res.status().is_success() {
            Ok(())
        } else {
            Err(format!("HTTP {}", res.status()))
        }
    }

    pub fn app_name() -> String {
        crate::get_app_name()
    }

    pub fn version() -> String {
        crate::VERSION.to_owned()
    }
}

// ---------------------------------------------------------------------------------------------
// Sciter-module shims required by shared non-flutter code
// ---------------------------------------------------------------------------------------------

pub(crate) fn emit(key: &str, name: &str, payload: Value) {
    if let Some(s) = sink() {
        s.session_event(key, name, payload);
    }
}

pub(crate) fn quality_json(qs: &QualityStatus) -> Value {
    json!({
        "speed": qs.speed,
        "fps": qs.fps,
        "delay": qs.delay,
        "target_bitrate": qs.target_bitrate,
        "codec": qs.codec_format.map(|c| c.to_string()),
        "chroma": qs.chroma,
    })
}

pub(crate) fn conn_type_from_str(s: &str) -> ConnType {
    match s {
        "file-transfer" => ConnType::FILE_TRANSFER,
        "view-camera" => ConnType::VIEW_CAMERA,
        "port-forward" => ConnType::PORT_FORWARD,
        "terminal" | TERMINAL_ADMIN => ConnType::TERMINAL,
        _ => ConnType::DEFAULT_CONN,
    }
}
