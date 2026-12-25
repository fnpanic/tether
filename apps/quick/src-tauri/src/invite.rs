//! Invitation links (docs/invitations.md): the code comes from this program's file name, from a
//! second start while TetherQS runs, or is typed. TetherQS reports in with it once, signed with its
//! ID's key; the technician then sees this computer's name and ID and connects as with any ID. The
//! person here still accepts the session. ID and password stay on screen and work as always.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use hbb_common::config::{Config, LocalConfig};
use tether_trust::invite::{self, Claim};

use crate::{
    lang::{both, Both},
    policy,
};

/// `<hash>:<unix time>`: the last code a relay gave its final answer to; from that time on this
/// file name's code is not sent again. ("token": left out of the diagnostics.)
const DONE: &str = "tether-invite-token";
/// Not Ready, or a relay that does not answer: how soon again, when the text says so, and when it ends.
const AGAIN: Duration = Duration::from_secs(10);
const DOUBT: Duration = Duration::from_secs(2 * 60);
const GIVE_UP: Duration = Duration::from_secs(10 * 60);

#[derive(Clone)]
struct Job {
    code: String,
    /// Typed (or handed over by a restart): a refused one is the customer's to hear in full.
    typed: bool,
    /// Since when it could have been checked: from its start, or the end of a refusal.
    since: Instant,
    next: Instant,
    /// Reported in; the invitation runs until then.
    until: Option<Instant>,
}

/// Below the ID card in the window.
#[derive(Clone, serde::Serialize, PartialEq, Debug)]
pub struct Shown {
    /// `ok`, `wait` or `error`.
    tone: &'static str,
    text: Both,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// Nothing while sessions are refused: the window shows that reason, and nothing is sent.
pub fn shown() -> Option<Shown> {
    SHOWN.lock().unwrap().clone().filter(|_| policy::refusal().is_none())
}

fn checking() -> Shown {
    Shown { tone: "wait", text: both!("Checking your invitation…", "Ihre Einladung wird geprüft …") }
}

/// The organisation did not switch invitations off. Off by default only says that technicians do
/// not have them on by themselves; TetherQS cannot know who does.
pub fn allowed() -> bool {
    !policy::current().locked_off("connect.invitations")
}

fn begin(code: String, typed: bool) {
    let mut j = JOB.lock().unwrap();
    // The same file started twice.
    if j.as_ref().is_some_and(|j| j.code == code) {
        return;
    }
    let now = Instant::now();
    *j = Some(Job { code, typed, since: now, next: now, until: None });
    *SHOWN.lock().unwrap() = Some(checking());
}

/// The code in the name of the program at `path`, unless it is an old one.
pub fn from_file(path: &str) {
    if let Some(code) = invite::in_file_name(path).filter(|c| !is_done(&LocalConfig::get_option(DONE), c, crate::unix_now())) {
        begin(code, false);
    }
}

pub fn typed(text: &str) -> Result<(), Both> {
    if !allowed() {
        return Err(both!("Your organisation does not use invitations.", "Ihre Organisation benutzt keine Einladungen."));
    }
    let code = invite::parse(text).ok_or_else(|| both!("This code is not complete. It has 12 letters and digits.", "Dieser Code ist nicht vollständig. Er hat 12 Buchstaben und Ziffern."))?;
    *JOB.lock().unwrap() = None;
    begin(code, true);
    Ok(())
}

/// For a restart (update, admin access): the code this one works with.
pub fn hand_over() -> Option<String> {
    JOB.lock().unwrap().as_ref().map(|j| j.code.clone())
}

pub fn taken_over(code: &str) {
    if let Some(c) = invite::parse(code) {
        begin(c, true);
    }
}

fn is_done(done: &str, code: &str, now: u64) -> bool {
    done.split_once(':').is_some_and(|(h, t)| h == invite::hash(code) && t.parse().map_or(true, |t: u64| now >= t))
}

/// What the relays say to a code.
#[derive(Debug, PartialEq)]
enum Answer {
    Taken { by: String, left: u64 },
    Used,
    NotValid,
    /// Not reached, busy, or this ID is not known there yet.
    Again,
}

/// Each relay in turn: an invitation lives on one of them, and the others (also those from before
/// invitations) answer 404 as for a code nobody made.
fn ask<'a>(relays: impl IntoIterator<Item = &'a String>, mut send: impl FnMut(&str) -> Result<(u16, String), String>) -> Answer {
    let mut end = Answer::NotValid;
    for r in relays {
        match send(r) {
            Ok((200, b)) => {
                if let Some(v) = serde_json::from_str::<serde_json::Value>(&b).ok().filter(|v| v["left"].is_u64()) {
                    return Answer::Taken { by: plain(v["by"].as_str().unwrap_or_default()), left: v["left"].as_u64().unwrap_or(0) };
                }
                end = Answer::Again;
            }
            Ok((409, b)) if b.trim() == "invitation already used" => return Answer::Used,
            Ok((404, _)) => {}
            Ok((s, b)) => {
                hbb_common::log::warn!("invitation: a relay answered {s}: {}", plain(&b));
                end = Answer::Again;
            }
            Err(e) => {
                hbb_common::log::warn!("invitation: {e}");
                end = Answer::Again;
            }
        }
    }
    end
}

/// One line without hidden characters, as the relay takes it.
fn plain(s: &str) -> String {
    s.chars().filter(|c| !tether_trust::hidden_char(*c)).take(64).collect::<String>().trim().to_owned()
}

fn pc_name() -> String {
    Some(plain(&librustdesk::common::whoami_hostname())).filter(|n| !n.is_empty()).unwrap_or_else(|| "?".into())
}

fn claim(code: &str) -> Answer {
    let (hash, id, name, os) = (invite::hash(code), librustdesk::ui::api::get_id(), pc_name(), plain(&hbb_common::whoami::distro()));
    let os = if os.is_empty() { std::env::consts::OS.to_owned() } else { os };
    let (sk, _) = Config::get_key_pair();
    let Some(seed) = sk.get(..32).and_then(|s| <&[u8; 32]>::try_from(s).ok()) else { return Answer::Again };
    let c = Claim { hash: &hash, tether_id: &id, name: &name, os: &os, version: env!("CARGO_PKG_VERSION") };
    let body = serde_json::json!({ "code": code, "tether_id": id, "name": name, "os": os, "version": c.version, "proof": c.sign(seed) });
    let http = policy::http();
    ask(&policy::base_urls(), |base| {
        let r = http.api_within(&format!("{base}/api/invite/claim"), Duration::from_secs(10), Duration::from_secs(25), |c, u| c.post(u).json(&body))?;
        Ok((r.status().as_u16(), tether_trust::read_limited(r, 4096).map(|b| String::from_utf8_lossy(&b).into_owned())?))
    })
}

/// Reports in only when a technician could connect: the policy and the update check of this run
/// have arrived (a fresh download starts without either), nothing refuses sessions, and the relay
/// has confirmed this ID's key.
fn may_report() -> bool {
    let s = librustdesk::ui::api::get_connect_status();
    policy::checked() && crate::update::checked() && policy::refusal().is_none() && s.status_num == 1 && s.key_confirmed
}

#[derive(Debug, PartialEq)]
enum Due {
    Wait,
    /// Sessions are refused: the time does not count.
    Hold,
    Claim,
    /// Not Ready for too long: said as for a relay that does not answer.
    Doubt,
}

fn due(j: &Job, now: Instant, refused: bool, ready: bool) -> Due {
    if refused {
        Due::Hold
    } else if now < j.next {
        Due::Wait
    } else if ready {
        Due::Claim
    } else if now.duration_since(j.since) >= DOUBT {
        Due::Doubt
    } else {
        Due::Wait
    }
}

pub fn spawn() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(1));
        let Some(job) = JOB.lock().unwrap().clone() else { continue };
        let now = Instant::now();
        if !allowed() || job.until.is_some_and(|u| now >= u) {
            finish(&job.code, None, None);
        } else if job.until.is_some() && crate::sink::clients().iter().any(|c| c["authorized"] == true) {
            // Served its purpose: nothing about it after the session.
            done(&job.code, 0);
            finish(&job.code, None, None);
        } else if job.until.is_none() {
            match due(&job, now, policy::refusal().is_some(), may_report()) {
                Due::Wait => {}
                Due::Hold => finish(&job.code, Some(Job { since: now, next: now, ..job.clone() }), Some(checking())),
                Due::Claim => answered(&job, claim(&job.code)),
                Due::Doubt => answered(&job, Answer::Again),
            }
        }
    });
}

fn answered(job: &Job, a: Answer) {
    let since = job.since.elapsed();
    let text = text(&a, job.typed, since, &pc_name(), policy::current().get("security.approve-mode"));
    let mut next = None;
    match a {
        Answer::Taken { left, .. } if left > 0 => {
            done(&job.code, left);
            next = Some(Job { until: Some(Instant::now() + Duration::from_secs(left)), ..job.clone() });
        }
        Answer::Again if since < GIVE_UP => next = Some(Job { next: Instant::now() + if since < DOUBT { AGAIN } else { AGAIN * 3 }, ..job.clone() }),
        Answer::Again => {}
        _ => done(&job.code, 0),
    }
    finish(&job.code, next, text);
}

fn done(code: &str, left: u64) {
    LocalConfig::set_option(DONE.into(), format!("{}:{}", invite::hash(code), crate::unix_now() + left));
}

/// Unless another code came in meanwhile.
fn finish(code: &str, next: Option<Job>, text: Option<Shown>) {
    let mut j = JOB.lock().unwrap();
    if j.as_ref().is_some_and(|j| j.code == code) {
        *j = next;
        *SHOWN.lock().unwrap() = text;
    }
}

/// `None`: nothing to say (the work of this invitation was done earlier).
fn text(a: &Answer, typed: bool, since: Duration, pc: &str, approve: &str) -> Option<Shown> {
    let still = if approve == "click" { both!("You can still read out the ID above.", "Sie können weiterhin die ID oben vorlesen.") } else { both!("You can still read out the ID and password above.", "Sie können weiterhin ID und Passwort oben vorlesen.") };
    let (tone, first) = match a {
        Answer::Taken { left: 0, .. } => return None,
        Answer::Taken { by, .. } => {
            let mut b = both!(
                "Invitation from {by}. Your technician has been told that this computer is ready. If asked, this computer is called: {pc}.",
                "Einladung von {by}. Ihr Techniker weiß jetzt, dass dieser Computer bereit ist. Falls er fragt: Dieser Computer heißt {pc}.",
                by = by,
                pc = pc
            );
            if approve == "password" {
                b.en.push_str(" Your technician also needs the password above.");
                b.de.push_str(" Ihr Techniker braucht außerdem das Passwort oben.");
            }
            ("ok", b)
        }
        Answer::Used => ("error", both!("This invitation has already been used. Ask your technician for a new link.", "Diese Einladung wurde bereits verwendet. Bitten Sie Ihren Techniker um einen neuen Link.")),
        Answer::NotValid if typed => ("error", both!("This invitation is not valid or has expired. Ask your technician for a new link.", "Diese Einladung ist ungültig oder abgelaufen. Bitten Sie Ihren Techniker um einen neuen Link.")),
        // An old download started again is no mistake.
        Answer::NotValid => ("wait", both!("The invitation in this file is no longer valid. If you got a new link, start the newly downloaded file.", "Die Einladung in dieser Datei gilt nicht mehr. Wenn Sie einen neuen Link bekommen haben, starten Sie die neu heruntergeladene Datei.")),
        Answer::Again if since < DOUBT => ("wait", both!("The server for this invitation cannot be reached. Trying again.", "Der Server für diese Einladung ist nicht erreichbar. Es wird erneut versucht.")),
        Answer::Again => ("error", both!("This invitation could not be checked. Please check the code.", "Diese Einladung konnte nicht geprüft werden. Bitte prüfen Sie den Code.")),
    };
    Some(Shown { tone, text: Both { en: format!("{} {}", first.en, still.en), de: format!("{} {}", first.de, still.de) } })
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: &str = "K7Q2M9XD4HPB";

    #[test]
    fn relays_are_asked_in_turn() {
        let relays: Vec<String> = ["a", "b", "c"].map(str::to_owned).into();
        let run = |answers: [Result<(u16, &str), &str>; 3]| {
            let mut n = 0;
            let a = ask(&relays, |r| {
                assert_eq!(r, relays[n]);
                n += 1;
                answers[n - 1].map(|(s, b)| (s, b.to_owned())).map_err(str::to_owned)
            });
            (a, n)
        };
        let ok = Ok((200, r#"{"by":"Anna\u202e","left":50}"#));
        let taken = || Answer::Taken { by: "Anna".into(), left: 50 };
        let (unknown, old, down) = (Ok((404, "invitation not valid")), Ok((404, "not found")), Err("no route"));
        assert_eq!(run([old, unknown, ok]), (taken(), 3));
        assert_eq!(run([down, ok, unknown]), (taken(), 2));
        assert_eq!(run([Ok((409, "invitation already used\n")), ok, ok]), (Answer::Used, 1));
        assert_eq!(run([old, unknown, unknown]), (Answer::NotValid, 3));
        // One was not reached or does not know this ID yet: nobody may call the code wrong.
        for x in [down, Ok((409, "tether id unknown to this relay")), Ok((503, "")), Ok((429, "")), Ok((401, "")), Ok((200, "<html>"))] {
            assert_eq!(run([unknown, x, unknown]).0, Answer::Again, "{x:?}");
        }
    }

    /// Without an answer in sight the customer is told so, instead of "Checking" for good.
    #[test]
    fn waiting_ends() {
        let t = Instant::now();
        let j = Job { code: C.into(), typed: true, since: t, next: t, until: None };
        let at = |s: u64| t + Duration::from_secs(s);
        assert_eq!((due(&j, at(1), false, false), due(&j, at(1), false, true)), (Due::Wait, Due::Claim));
        assert_eq!(due(&j, at(120), false, false), Due::Doubt);
        assert_eq!(due(&j, at(900), true, false), Due::Hold);
        assert_eq!(due(&Job { next: at(150), ..j }, at(130), false, true), Due::Wait);
    }

    /// The code stays in the file name for good: later starts of the same file say nothing.
    #[test]
    fn a_code_that_was_dealt_with_is_not_sent_again() {
        let d = |t: u64| format!("{}:{t}", invite::hash(C));
        assert!(!is_done("", C, 100));
        assert!(!is_done(&d(200), C, 100), "still running: a restart shows it again");
        assert!(is_done(&d(100), C, 100));
        assert!(!is_done(&d(100), "K7Q2M9XD4HPC", 100), "another code");
    }

    #[test]
    fn texts_in_both_languages() {
        let t = |a: Answer, typed, secs, approve: &str| text(&a, typed, Duration::from_secs(secs), "ANNA-PC", approve);
        let taken = |left| Answer::Taken { by: "Ben".into(), left };
        let s = t(taken(60), false, 0, "both").unwrap();
        assert!(s.tone == "ok" && [&s.text.en, &s.text.de].iter().all(|x| x.contains("Ben") && x.contains("ANNA-PC") && x.contains("ID")));
        assert!(t(taken(60), false, 0, "password").unwrap().text.en.contains("also needs the password"));
        assert_eq!(t(taken(0), false, 0, "both"), None, "expired: the work is done");
        assert_ne!(t(Answer::NotValid, true, 0, "both"), t(Answer::NotValid, false, 0, "both"));
        assert_ne!(t(Answer::Again, true, 0, "both"), t(Answer::Again, true, 121, "both"));
        assert!(!t(Answer::Used, true, 0, "click").unwrap().text.en.contains("password"));
    }

    /// The page names what the customer has to click here.
    #[test]
    fn the_invitation_page_uses_the_windows_words() {
        let page = include_str!("../../../../server/api/src/invite.html");
        let texts = include_str!("../../src/lang.ts");
        for (key, n) in [("invite.link", 2), ("accept", 1)] {
            let line = texts.lines().find(|l| l.contains(&format!("\"{key}\": "))).unwrap();
            let words: Vec<&str> = line.split('"').collect();
            for w in [words[3], words[5]] {
                assert!(page.matches(w).count() >= n, "{w}");
            }
        }
    }

    #[test]
    fn a_typed_code() {
        assert!(typed("K7Q2-M9XD").is_err());
        assert!(typed("k7q2 m9xd 4hpb").is_ok());
        assert_eq!(hand_over().as_deref(), Some(C));
        assert_eq!(shown().unwrap().tone, "wait");
        finish("K7Q2M9XD4HPC", None, None);
        assert!(hand_over().is_some(), "the answer to an older code changes nothing");
        // Switched off by policy, also for a running TetherQS.
        let b = tether_trust::policy::Bundle::from_json(br#"{"serial":1,"issued_at":0,"profiles":{"customer":{"connect.invitations":{"state":"off"}}}}"#).unwrap();
        let on = |b| !tether_trust::policy::resolve(b, "customer", "", None).locked_off("connect.invitations");
        assert_eq!((on(None), on(Some(&b))), (true, false));
        finish(C, None, None);
        assert_eq!((hand_over(), shown()), (None, None));
    }

    /// With Tether's own part and a real relay API: `scripts/test-invitations.sh`.
    #[test]
    #[ignore = "run by scripts/test-invitations.sh"]
    fn whole_way() {
        let dir = std::path::PathBuf::from(std::env::var("TETHER_E2E_DIR").unwrap());
        // Before anything reads the config: an own folder, not the installed app's.
        *hbb_common::config::APP_NAME.write().unwrap() = "Tether-invitation-test".into();
        // Complete or absent for whoever waits for it.
        let put = |name: &str, s: String| {
            std::fs::write(dir.join(format!("{name}.tmp")), s).unwrap();
            std::fs::rename(dir.join(format!("{name}.tmp")), dir.join(name)).unwrap();
        };
        let wait = |name: &str| (0..1200).find_map(|_| std::fs::read_to_string(dir.join(name)).ok().or_else(|| { std::thread::sleep(Duration::from_millis(250)); None })).unwrap_or_else(|| panic!("{name} did not come"));
        let id = librustdesk::ui::api::get_id();
        let (sk, _) = Config::get_key_pair();
        put("peer", format!("{id} {}", hbb_common::base64::Engine::encode(&hbb_common::base64::engine::general_purpose::STANDARD, &sk[..32])));
        std::env::set_var("TETHER_DEV_API", wait("relay"));
        let code = invite::parse(&wait("code")).unwrap();
        assert_eq!(claim("K7Q2M9XD4HPB"), Answer::NotValid);
        // The second time: a restart gets the same answer.
        for _ in 0..2 {
            let a = claim(&code);
            assert!(matches!(&a, Answer::Taken { by, left } if by == "Anna" && (3000..=3600).contains(left)), "{a:?}");
        }
        wait("done");
    }
}
