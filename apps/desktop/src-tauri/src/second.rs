//! A session's second window: another monitor of the remote computer, beside the first window
//! (docs/getting-started.md, "Two monitors"). It is a view of the session, not a session: the first window
//! asks for all pictures (`session_switch_display`, to which the monitor of the second one is added here),
//! reconnects, asks and closes. Closing the second one ends nothing but its picture.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use librustdesk::ui as core;
use serde_json::{json, Value};
use tauri::{
    ipc::{Channel, InvokeResponseBody},
    AppHandle, Manager, PhysicalPosition, WebviewWindow, WindowEvent,
};

use crate::{app, fluxrt, keys, sink};

type Video = Channel<InvokeResponseBody>;

struct Second {
    display: i32,
    /// The monitor in the first window, once that asked for its picture.
    first: Option<i32>,
    /// None until its page has started.
    video: Option<Video>,
}

/// Session key -> its second window.
static OPEN: LazyLock<Mutex<HashMap<String, Second>>> = LazyLock::new(Default::default);
/// Window label -> the frame rate it keeps up with, and whether it has little to draw.
static FPS: LazyLock<Mutex<HashMap<String, (i32, bool)>>> = LazyLock::new(Default::default);

fn label(key: &str) -> String {
    format!("{}-2", sink::session_label(key))
}

fn display(key: &str) -> Option<i32> {
    OPEN.lock().unwrap().get(key).map(|s| s.display)
}

/// Which windows get an event: (the first, the second). `second`: the monitor in the second window.
fn receivers(name: &str, payload: &Value, second: Option<i32>) -> (bool, bool) {
    match (name, second) {
        (_, None) => (true, false),
        // The host sends it when a monitor changes its size or place, not only after a switch.
        ("switch_display", Some(d)) if payload["display"] == d => (false, true),
        ("cursor_data" | "cursor_id" | "cursor_position", _) => (true, true),
        _ => (true, false),
    }
}

/// The labels of the windows that get this event.
pub fn windows(key: &str, name: &str, payload: &Value) -> Vec<String> {
    let (first, second) = receivers(name, payload, display(key));
    first.then(|| sink::session_label(key)).into_iter().chain(second.then(|| label(key))).collect()
}

/// The channel for a picture of `display`: `first`, unless the second window shows it (None: its page has not started).
pub fn channel(key: &str, display: Option<&u8>, first: Option<Video>) -> Option<Video> {
    match OPEN.lock().unwrap().get(key) {
        Some(s) if display.is_some_and(|d| i32::from(*d) == s.display) => s.video.clone(),
        _ => first,
    }
}

/// The page of the first window started a connection. After a reload it does not know of a second window.
pub fn first_started(key: &str) {
    FPS.lock().unwrap().remove(&sink::session_label(key));
    if let Some(d) = display(key) {
        tell(&sink::session_label(key), Some(d));
    }
}

fn tell(label: &str, display: Option<i32>) {
    if let Some(s) = sink::get() {
        s.tell(label, "second", json!({ "display": display }));
    }
}

/// The first window shows `shown`; the second one goes on, unless it would show the same or a monitor that is gone.
pub fn show(app: &AppHandle, key: &str, shown: i32) -> Result<(), String> {
    let mut second = display(key);
    if second.is_some_and(|d| d == shown || core::session_can_show(key, d).is_err()) {
        close(app, key);
        second = None;
    }
    if let Some(s) = OPEN.lock().unwrap().get_mut(key) {
        s.first = Some(shown);
    }
    core::session_show(key, shown, second)
}

/// The monitor in the other window than the one that shows `display`.
pub fn other(key: &str, display: i32) -> Option<i32> {
    let open = OPEN.lock().unwrap();
    let s = open.get(key)?;
    if display == s.display { s.first } else { Some(s.display) }
}

/// The frame rate both windows keep up with.
pub fn fps(key: &str) -> i32 {
    let two = display(key).is_some();
    slowest(&FPS.lock().unwrap(), key, two).min(fluxrt::session_fps())
}

/// Of the windows that have something to draw; of all if none has. `two`: the second window is open, and
/// one that never told a limit keeps up with everything.
fn slowest(limits: &HashMap<String, (i32, bool)>, key: &str, two: bool) -> i32 {
    let of = |l: String| limits.get(&l).copied().or(two.then_some((i32::MAX, false)));
    let all: Vec<_> = [sink::session_label(key), label(key)].into_iter().filter_map(of).collect();
    let least = |quiet: bool| all.iter().filter(|l| quiet || !l.1).map(|l| l.0).min();
    least(false).or(least(true)).unwrap_or(i32::MAX)
}

/// `window` keeps up with `fps`; the host gets the lower one of both windows (see [`slowest`]).
pub fn limit_fps(s: &core::TauriSession, window: &str, key: &str, limit: i32, quiet: bool) {
    FPS.lock().unwrap().insert(window.to_owned(), (limit, quiet));
    s.limit_fps(fps(key));
}

/// Ends the second window; its `Destroyed` tells the first one.
pub fn close(app: &AppHandle, key: &str) {
    OPEN.lock().unwrap().remove(key);
    if let Some(w) = app.get_webview_window(&label(key)) {
        let _ = w.destroy();
    }
}

/// The second window was destroyed. The session goes on, so it is neither closed nor asked for a note here
/// (`note::ended` belongs to the first window).
pub fn gone(key: &str) {
    let label = label(key);
    OPEN.lock().unwrap().remove(key);
    keys::focus(key, &label, false);
    let limited = FPS.lock().unwrap().remove(&label).is_some();
    if let (true, Some(s)) = (limited, core::session(key)) {
        s.limit_fps(fps(key));
    }
    tell(&sink::session_label(key), None);
}

/// The first window was destroyed.
pub fn first_gone(app: &AppHandle, key: &str) {
    FPS.lock().unwrap().remove(&sink::session_label(key));
    close(app, key);
}

/// Ctrl+Alt+Home: the keyboard goes to the toolbar, which only the first window has.
pub fn local_escape(key: &str) {
    let Some(s) = sink::get() else { return };
    if display(key).is_some() {
        app::focus_session(s.app(), key);
    }
    core::UiSink::session_event(&*s, key, "local_escape", json!({}));
}

/// Where a window of `size` goes: the middle of a monitor the first window is not on, else a little beside that window.
/// `here`, `monitors`: position and size.
fn place(first: (i32, i32), here: Option<(i32, i32, i32, i32)>, monitors: &[(i32, i32, i32, i32)], size: (i32, i32)) -> (i32, i32) {
    match monitors.iter().find(|m| here.is_some_and(|h| h != **m)) {
        Some((x, y, w, h)) => (x + ((w - size.0) / 2).max(0), y + ((h - size.1) / 2).max(0)),
        None => (first.0 + 48, first.1 + 48),
    }
}

fn move_beside(first: &WebviewWindow, w: &WebviewWindow) -> tauri::Result<()> {
    let rect = |m: &tauri::Monitor| (m.position().x, m.position().y, m.size().width as i32, m.size().height as i32);
    let monitors: Vec<_> = first.available_monitors()?.iter().map(rect).collect();
    let (at, size) = (first.outer_position()?, w.outer_size()?);
    let (x, y) = place((at.x, at.y), first.current_monitor()?.as_ref().map(rect), &monitors, (size.width as i32, size.height as i32));
    w.set_position(PhysicalPosition::new(x, y))
}

/// Shows `display` in the second window: opens it, changes its monitor, or brings it to the front.
/// Async: creating a window from a synchronous command deadlocks on Windows (WebView2).
#[tauri::command]
pub async fn session_second_open(app: AppHandle, key: String, display: i32) -> Result<(), String> {
    core::session_can_show(&key, display)?;
    let label = label(&key);
    let known = {
        let mut open = OPEN.lock().unwrap();
        let known = open.get(&key).map(|s| s.display);
        open.entry(key.clone()).or_insert(Second { display, first: None, video: None }).display = display;
        known
    };
    if known == Some(display) {
        app::to_front(&app, &label);
    }
    if let Some(d) = known {
        if d != display {
            tell(&label, Some(display));
            tell(&sink::session_label(&key), Some(display));
        }
        return Ok(());
    }
    let route = format!("/session/{key}/2{}", if crate::lang::german() { "?lang=de" } else { "" });
    let w = app::base(&app, &label, &route).and_then(|b| b.inner_size(1280.0, 800.0).min_inner_size(640.0, 400.0).build()).map_err(|e| {
        OPEN.lock().unwrap().remove(&key);
        e.to_string()
    })?;
    if let Some(first) = app.get_webview_window(&sink::session_label(&key)) {
        let _ = move_beside(&first, &w);
    }
    w.on_window_event(move |e| match e {
        WindowEvent::Destroyed => gone(&key),
        WindowEvent::Focused(f) => {
            if *f {
                core::session_focus(&key);
            }
            keys::focus(&key, &label, *f);
        }
        _ => {}
    });
    Ok(())
}

/// The page of the second window is ready: its monitor, or None if the window was closed meanwhile.
#[tauri::command]
pub fn session_second_start(key: String, video: Video) -> Option<i32> {
    let d = OPEN.lock().unwrap().get_mut(&key).map(|s| {
        s.video = Some(video);
        s.display
    })?;
    FPS.lock().unwrap().remove(&label(&key));
    tell(&sink::session_label(&key), Some(d));
    Some(d)
}

#[tauri::command]
pub fn session_second_close(app: AppHandle, key: String) {
    close(&app, &key);
}

/// Ctrl+Alt+Home in the second window, where no keyboard hook takes it.
#[tauri::command]
pub fn session_local_escape(key: String) {
    local_escape(&key);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(key: &str, display: i32) {
        OPEN.lock().unwrap().insert(key.into(), Second { display, first: None, video: None });
    }

    #[test]
    fn every_event_has_its_window() {
        let sw = |d: i32| json!({ "display": d });
        let table = [
            ("switch_display", sw(1), (false, true)),
            ("switch_display", sw(0), (true, false)),
            ("cursor_data", json!({ "id": "1" }), (true, true)),
            ("cursor_id", json!({ "id": "1" }), (true, true)),
            ("cursor_position", json!({ "x": 1, "y": 1 }), (true, true)),
            ("peer_info", json!({}), (true, false)),
            ("msgbox", json!({}), (true, false)),
            ("record_status", json!({}), (true, false)),
            ("local_escape", json!({}), (true, false)),
        ];
        for (name, payload, want) in table {
            assert_eq!(receivers(name, &payload, Some(1)), want, "{name}");
            assert_eq!(receivers(name, &payload, None), (true, false), "{name}, one window");
        }
        open("ev", 1);
        assert_eq!(windows("ev", "cursor_id", &sw(0)), ["s-ev", "s-ev-2"]);
        assert_eq!(windows("ev", "switch_display", &sw(1)), ["s-ev-2"]);
        assert_eq!(windows("other", "switch_display", &sw(1)), ["s-other"]);
    }

    #[test]
    fn every_picture_has_its_window() {
        let ch = || Channel::new(|_| Ok(()));
        let (first, second) = (ch(), ch());
        let to = |key, d: u8| channel(key, Some(&d), Some(first.clone())).map(|c| c.id());
        assert_eq!(to("pic", 1), Some(first.id()));
        open("pic", 1);
        assert_eq!((to("pic", 0), to("pic", 1)), (Some(first.id()), None), "its page has not started");
        assert_eq!(session_second_start("pic".into(), second.clone()), Some(1));
        assert_eq!((to("pic", 0), to("pic", 1)), (Some(first.id()), Some(second.id())));
        // A monitor in neither window: the first one drops it (lib/video.ts).
        assert_eq!(to("pic", 2), Some(first.id()));
        gone("pic");
        assert_eq!(to("pic", 1), Some(first.id()));
        assert_eq!(session_second_start("pic".into(), second), None, "closed before its page started");
    }

    #[test]
    fn the_slower_window_sets_the_frame_rate() {
        let set = |l: &str, f| FPS.lock().unwrap().insert(l.into(), (f, false));
        let now = || slowest(&FPS.lock().unwrap(), "fps", false);
        assert_eq!(now(), i32::MAX);
        set("s-fps", 60);
        set("s-fps-2", 20);
        set("s-other", 5);
        assert_eq!(now(), 20);
        gone("fps");
        assert_eq!(now(), 60);
        set("s-fps", 15);
        first_started("fps");
        assert_eq!(now(), i32::MAX, "a reloaded page starts anew");
    }

    #[test]
    fn a_window_with_little_to_draw_holds_nobody_back() {
        let (first, second) = ("s-q".to_owned(), "s-q-2".to_owned());
        let fps = |limits: &[(&String, i32, bool)], two| slowest(&limits.iter().map(|(l, f, q)| ((*l).clone(), (*f, *q))).collect(), "q", two);
        assert_eq!(fps(&[(&first, 60, false), (&second, 5, true)], true), 60);
        assert_eq!(fps(&[(&second, 5, true)], true), i32::MAX, "the first one was never slow");
        assert_eq!(fps(&[(&first, 20, true), (&second, 5, true)], true), 5, "whichever moves first");
        assert_eq!(fps(&[(&first, 5, true)], false), 5, "alone it only holds back itself");
        assert_eq!(fps(&[(&first, 60, false), (&second, 5, false)], true), 5);
    }

    #[test]
    fn a_failed_decoder_asks_for_the_other_picture_too() {
        assert_eq!(other("dec", 0), None);
        open("dec", 1);
        assert_eq!((other("dec", 0), other("dec", 1)), (Some(1), None));
        OPEN.lock().unwrap().get_mut("dec").unwrap().first = Some(0);
        assert_eq!(other("dec", 1), Some(0));
    }

    #[test]
    fn it_opens_on_another_monitor() {
        let (left, main) = ((-1920, 0, 1920, 1080), (0, 0, 2560, 1440));
        assert_eq!(place((100, 90), Some(main), &[main, left], (1280, 800)), (-1600, 140));
        assert_eq!(place((100, 90), Some(left), &[main, left], (1280, 800)), (640, 320));
        assert_eq!(place((100, 90), Some(main), &[main], (1280, 800)), (148, 138));
        // Larger than that monitor: from its corner, not from outside.
        assert_eq!(place((0, 0), Some(main), &[main, (2560, 0, 1000, 600)], (1280, 800)), (2560, 0));
        // The first window's monitor is not known.
        assert_eq!(place((100, 90), None, &[main, left], (1280, 800)), (148, 138));
    }
}
