//! The window for a note after a session (docs/management.md, "Monthly report"): ticket number, outcome, text and
//! customer. Only when policy `session.note` asks for it and the relay takes notes (`team::notes`). The session itself
//! has ended before: nothing here delays that. What was typed is only ever sent to a relay, never written to disk.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::Mutex;

use librustdesk::ui::TauriSession;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, UserAttentionType, WindowEvent};

use crate::{app, policy, team};

pub const FEATURE: &str = "session.note";

/// Session windows (keys) that had a login. The core's own `peer_info` is cleared by a reconnect.
static LOGGED_IN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// Session numbers asked for: a file transfer or terminal has the number of the session it was opened from.
static ASKED: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
/// Ended sessions still being decided on, and open note windows.
static OPEN: AtomicUsize = AtomicUsize::new(0);
/// The app would have ended with its last window (`holds_exit`).
static EXIT_HELD: AtomicBool = AtomicBool::new(false);

/// `sink.rs`: the session of this window had a login.
pub fn logged_in(key: &str) {
    LOGGED_IN.lock().unwrap().insert(key.to_owned());
}

/// A half-written note keeps a forced update waiting, as a session does.
pub fn busy() -> bool {
    OPEN.load(SeqCst) != 0
}

/// The last window closed in a program without a tray icon (`--connect`): whether it stays for a note.
pub fn holds_exit() -> bool {
    // In this order: `ended` counts down first and looks at EXIT_HELD then.
    EXIT_HELD.store(true, SeqCst);
    let held = busy();
    EXIT_HELD.store(held, SeqCst);
    held
}

/// The session window `key` was destroyed; its session is closed right after this. On the main thread and
/// inside the event loop: everything else happens on a new thread (a window built in here can crash the app).
/// Only for a session's first window: another one beside it (a second screen) never asks.
pub fn ended(app: &AppHandle, key: &str, conn: &str) {
    let login = LOGGED_IN.lock().unwrap().remove(key);
    let Some(s) = librustdesk::ui::session(key) else { return };
    let (app, conn) = (app.clone(), conn.to_owned());
    OPEN.fetch_add(1, SeqCst);
    std::thread::spawn(move || {
        let (session, peer, name) = {
            let id = number(login, &s);
            let lc = s.lc.read().unwrap();
            (id, lc.get_id().to_owned(), lc.info.hostname.clone())
        };
        drop(s);
        let main_open = conn != "default" && app::open_sessions().iter().any(|(k, _, c)| c == "default" && librustdesk::ui::session(k).is_some_and(|s| s.lc.read().unwrap().session_id == session));
        if asks(session, main_open, policy::on(FEATURE), team::ask_notes) {
            if let Err(e) = open(&app, session, &peer, &name, false) {
                hbb_common::log::error!("note window: {e}");
            }
        }
        if OPEN.fetch_sub(1, SeqCst) == 1 && EXIT_HELD.swap(false, SeqCst) {
            app.exit(0);
        }
    });
}

/// The number of a session that had a login, else 0. A computer without a display, or without a user for a file
/// transfer, lets in too, but the core then shows an error instead of sending `peer_info`: only its own field says so.
fn number(login: bool, s: &TauriSession) -> u64 {
    let lc = s.lc.read().unwrap();
    if login || lc.peer_info.is_some() { lc.session_id } else { 0 }
}

/// One session, one question. `main_open`: a file transfer or terminal whose remote session still runs; that one asks.
/// `notes` can take time (it may ask a relay), so it comes last but one.
fn asks(session: u64, main_open: bool, policy: bool, notes: impl FnOnce() -> bool) -> bool {
    session != 0 && !main_open && policy && notes() && ASKED.lock().unwrap().insert(session)
}

/// Not on the main thread. `again`: from the organisation log of a computer, to add or replace a note.
pub fn open(app: &AppHandle, session: u64, peer: &str, name: &str, again: bool) -> tauri::Result<()> {
    let label = format!("note-{session}");
    if let Some(w) = app.get_webview_window(&label) {
        w.unminimize()?;
        return w.set_focus();
    }
    // The host reports its plain ID, also when it was reached as `ID@server`.
    let id = peer.split('@').next().unwrap_or_default();
    let known = team::status_find(id).iter().find_map(|h| h["customer"].as_str().map(str::to_owned)).unwrap_or_default();
    // It comes when a relay has answered: what somebody types into another session or note by then must not land here.
    let quiet = !again && app.webview_windows().values().any(|w| w.label() != "main" && w.is_focused().unwrap_or(false));
    let german = crate::lang::german();
    OPEN.fetch_add(1, SeqCst);
    let w = app::base(app, &label, &route(id, session, name, &known, again, quiet, german)).and_then(|b| {
        let title = if german { "Notiz zur Sitzung" } else { "Session note" };
        // Shown by the page it would take the focus: `show` always does.
        b.title(format!("{title} {id}")).inner_size(480.0, 600.0).min_inner_size(400.0, 400.0).center().visible(quiet).focused(!quiet).build()
    });
    match w {
        Ok(w) => {
            w.on_window_event(|e| {
                if let WindowEvent::Destroyed = e {
                    OPEN.fetch_sub(1, SeqCst);
                }
            });
            if quiet {
                w.request_user_attention(Some(UserAttentionType::Informational))?;
            }
        }
        Err(e) => {
            OPEN.fetch_sub(1, SeqCst);
            return Err(e);
        }
    }
    Ok(())
}

/// The page's address. `name` is what the computer calls itself: any length (a page with too long an address never
/// loads, and its window stays hidden) and any character.
fn route(id: &str, session: u64, name: &str, customer: &str, again: bool, quiet: bool, german: bool) -> String {
    let name: String = name.chars().filter(|c| !tether_trust::hidden_char(*c)).take(100).collect();
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.extend_pairs([("id", id), ("session", &session.to_string()), ("name", &name), ("customer", customer)]);
    q.extend_pairs([("again", again), ("quiet", quiet)].iter().filter(|(_, on)| *on).map(|(k, _)| (k, "1")));
    if german {
        q.append_pair("lang", "de");
    }
    format!("/note?{}", q.finish())
}

/// As the form sends it; empty: not given.
#[derive(serde::Deserialize)]
pub struct Note {
    tether_id: String,
    session: String,
    reference: String,
    outcome: String,
    text: String,
    customer: String,
}

/// The request (docs/api.md, "Session notes"). Pasted text often has invisible characters, which the relay refuses.
fn body(n: &Note) -> Value {
    let clean = |s: &str, may: &[char]| s.replace('\t', " ").chars().filter(|c| !tether_trust::hidden_char(*c) || may.contains(c)).collect::<String>().trim().to_owned();
    // The relay takes 32 characters. Only an address is longer, and the report finds that session by its number.
    let mut v = json!({ "tether_id": n.tether_id.chars().take(32).collect::<String>(), "session": n.session });
    for (k, s) in [("reference", clean(&n.reference, &[])), ("outcome", n.outcome.clone()), ("text", clean(&n.text, &['\n', '\u{200c}', '\u{200d}'])), ("customer", clean(&n.customer, &[]))] {
        if !s.is_empty() {
            v[k] = s.into();
        }
    }
    v
}

/// Ok only when a relay has the note on its disk.
pub fn save(n: &Note) -> Result<(), String> {
    let body = body(n).to_string();
    let relays: Vec<String> = policy::relay_bases().into_iter().map(|(h, _)| h).collect();
    save_with(&relays, |relay| team::relay_call(relay, "POST", "/api/team/session-note", Some(body.as_bytes()), 4096))
}

/// One relay after the other until one stored it. Else the reason: a relay's answer before one that was not reached.
fn save_with(relays: &[String], post: impl Fn(&str) -> Result<(u16, Vec<u8>), String>) -> Result<(), String> {
    let (mut said, mut offline) = (None, None);
    for relay in relays {
        match post(relay) {
            Ok((204, _)) => return Ok(()),
            Ok((code, b)) => {
                hbb_common::log::warn!("session note: {relay} answered {code}");
                said.get_or_insert_with(|| match code {
                    404 => "This server is too old for session notes.".to_owned(),
                    503 => "The server could not store it.".to_owned(),
                    _ => team::error_text(code, &String::from_utf8_lossy(&b)),
                });
            }
            Err(e) => {
                offline.get_or_insert(e);
            }
        }
    }
    Err(said.or(offline).unwrap_or_else(|| "offline: no server compiled into this build".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_question_per_session() {
        let yes = || true;
        let never = || -> bool { panic!("no relay is asked") };
        assert!(!asks(0, false, true, never), "no session number");
        assert!(!asks(71, true, true, never), "the remote session still runs");
        assert!(!asks(71, false, false, never), "the policy is off");
        assert!(!asks(71, false, true, || false), "the relay takes no notes");
        assert!(asks(71, false, true, yes));
        assert!(!asks(71, false, true, yes), "its file transfer or terminal closed later");
        assert!(asks(72, false, true, yes));
    }

    #[test]
    fn closing_the_second_window_leaves_the_question_to_the_first() {
        logged_in("two-notes");
        crate::second::gone("two-notes");
        assert!(LOGGED_IN.lock().unwrap().remove("two-notes"), "`ended` asks only for a session that had a login");
    }

    #[test]
    fn a_login_without_a_picture_counts() {
        let s = TauriSession::default();
        s.lc.write().unwrap().session_id = 71;
        assert_eq!((number(false, &s), number(true, &s)), (0, 71));
        s.lc.write().unwrap().peer_info = Some(Default::default()); // "No displays"
        assert_eq!(number(false, &s), 71);
    }

    #[test]
    fn the_computers_name_is_short_and_plain() {
        let r = route("184392571", 71, &format!("PC\u{202e}-\u{200b}1{}", "ä".repeat(2_200_000)), "47", false, false, true);
        assert!(r.starts_with("/note?id=184392571&session=71&name=PC-1%C3%A4") && r.ends_with("&customer=47&lang=de") && r.len() < 700, "{} {r:.200}", r.len());
        assert!(route("1", 71, "a", "", true, true, false).ends_with("&customer=&again=1&quiet=1"));
    }

    #[test]
    fn the_program_stays_only_for_a_note() {
        assert!(!holds_exit() && !EXIT_HELD.load(SeqCst));
        OPEN.fetch_add(1, SeqCst);
        assert!(busy() && holds_exit() && EXIT_HELD.swap(false, SeqCst));
        OPEN.fetch_sub(1, SeqCst);
        assert!(!busy() && !holds_exit());
    }

    #[test]
    fn what_a_relay_gets() {
        let n = |reference: &str, text: &str, customer: &str| Note { tether_id: "123456789".into(), session: "17212879163948211".into(), reference: reference.into(), outcome: String::new(), text: text.into(), customer: customer.into() };
        // Pasted from a web page: a byte order mark, a soft hyphen, a mark that turns the direction, a tab.
        let v = body(&n(" \u{feff}INC-\u{ad}47\u{202e}11 ", "Drucker\tgeht\r\nwieder \u{1f468}\u{200d}\u{1f4bb}\u{7}\n", "4711"));
        assert_eq!(v, json!({ "tether_id": "123456789", "session": "17212879163948211", "reference": "INC-4711", "text": "Drucker geht\nwieder \u{1f468}\u{200d}\u{1f4bb}", "customer": "4711" }));
        let long = Note { tether_id: "reception-pc-17.frankfurt.example.com".into(), ..n("x", "", "") };
        assert_eq!(body(&long)["tether_id"], "reception-pc-17.frankfurt.exampl");
        // Empty is left out: the relay refuses an empty field.
        assert_eq!(body(&n("\u{200b} ", " ", "")), json!({ "tether_id": "123456789", "session": "17212879163948211" }));
    }

    #[test]
    fn the_next_relay_is_asked_until_one_stored_it() {
        let relays = ["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let run = |answers: [Result<u16, &str>; 3]| {
            let asked = std::cell::Cell::new(0);
            let r = save_with(&relays, |relay| {
                let i = asked.replace(asked.get() + 1);
                assert_eq!(relay, relays[i]);
                answers[i].map(|c| (c, b"busy".to_vec())).map_err(str::to_owned)
            });
            (r, asked.get())
        };
        assert_eq!(run([Ok(404), Ok(204), Ok(204)]), (Ok(()), 2));
        assert_eq!(run([Err("offline: x"), Ok(503), Ok(204)]), (Ok(()), 3));
        // None: a relay's own words before "not reached".
        assert_eq!(run([Err("offline: x"), Ok(503), Ok(404)]), (Err("The server could not store it.".into()), 3));
        assert_eq!(run([Ok(404), Err("offline: x"), Err("offline: x")]), (Err("This server is too old for session notes.".into()), 3));
        assert_eq!(run([Err("offline: x"); 3]), (Err("offline: x".into()), 3));
        // 200 is not the promise.
        assert_eq!(run([Ok(200), Ok(429), Ok(429)]).0, Err("The server answered 200: busy".into()));
        assert!(save_with(&[], |_| unreachable!()).is_err());
    }
}
