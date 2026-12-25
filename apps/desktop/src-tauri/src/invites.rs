//! Invitation links (docs/invitations.md): an optional extra beside ID and password, off until the
//! technician switches it on in Settings or the policy does. While it is off no request leaves
//! this app. An invitation lives on the one relay that took it; the code is kept in memory only.
//! Relay side and format: docs/api.md "Invitations".

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Instant;

use hbb_common::config::LocalConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tether_trust::{invite, policy::Effective};

type R<T> = Result<T, String>;

const FEATURE: &str = "connect.invitations";
/// The technician's own choice (per Windows or macOS user): `Y`, `N` or not set.
const OPTION: &str = "tether-invitations";
const PATH: &str = "/api/team/invites";
/// The relay keeps `invites.json` below this.
const LIST_MAX: usize = 512 << 10;
const TOO_OLD: &str = "This server is too old for invitations. Ask your administrator to update it.";

#[derive(Serialize, Deserialize, Clone)]
struct Claim {
    at: u64,
    tether_id: String,
    name: String,
    os: String,
    version: String,
    fingerprint: String,
}

/// One invitation for the window; times in this computer's clock.
#[derive(Serialize, Deserialize, Clone)]
pub struct Row {
    #[serde(default)]
    relay: String,
    id: String,
    created: u64,
    expires: u64,
    claim: Option<Claim>,
    opened_again: u32,
    refused: u32,
    /// Only until this app is closed.
    #[serde(skip_deserializing)]
    link: Option<String>,
    #[serde(skip_deserializing)]
    code: Option<String>,
    /// Why its relay did not answer the last time; the row is then an older one.
    #[serde(skip_deserializing)]
    error: Option<String>,
}

/// A relay that did not list this app's invitations, and none there is known.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Missing {
    relay: String,
    error: String,
    /// It may do so soon: it is asked again.
    again: bool,
}

#[derive(Serialize)]
pub struct List {
    rows: Vec<Row>,
    missing: Vec<Missing>,
}

/// What switching off could not withdraw.
#[derive(Serialize, PartialEq, Debug, Default)]
pub struct Left {
    /// Open invitations that stay valid until their time is over.
    open: usize,
    /// Relays that did not say whether they hold any.
    relays: Vec<String>,
}

#[derive(Default)]
struct Listed {
    rows: Vec<Row>,
    /// Why it did not list them the last time, and whether to ask again soon. A relay that does not
    /// know this app is asked only when the dialog opens or after a sign-in (it counts such requests).
    error: Option<(bool, String)>,
    /// When `rows` was asked for or changed here: the answer to an earlier question is older.
    at: Option<Instant>,
}

#[derive(Default)]
struct Book {
    relays: BTreeMap<String, Listed>,
    /// Invitation id → code and link.
    links: HashMap<String, (String, String)>,
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);
/// Session window key → fingerprint of the computer that used the invitation.
static EXPECTED: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Locked by policy: what it says. Else the technician's choice, else the policy's default (off).
fn enabled_by(eff: &Effective, own: &str) -> bool {
    if eff.is_locked(FEATURE) || !matches!(own, "Y" | "N") {
        eff.on(FEATURE)
    } else {
        own == "Y"
    }
}

pub fn enabled() -> bool {
    enabled_by(&crate::policy::effective(), &LocalConfig::get_option(OPTION))
}

fn check_enabled() -> R<()> {
    if enabled() {
        Ok(())
    } else {
        Err(format!("locked:{FEATURE}: Invitation links are switched off."))
    }
}

/// The switch in Settings. Off: withdraws what is listed.
pub fn switch(on: bool) -> R<Left> {
    if crate::policy::effective().is_locked(FEATURE) {
        return Err(format!("locked:{FEATURE}: Managed by your organisation."));
    }
    let was = enabled();
    LocalConfig::set_option(OPTION.into(), if on { "Y" } else { "N" }.into());
    if on || !was {
        return Ok(Left::default());
    }
    let l = refresh(true, get);
    let open = l.rows.iter().filter(|r| r.claim.is_none() && r.expires > now() && remove(&r.relay, &r.id).is_err()).count();
    *BOOK.lock().unwrap() = None;
    Ok(Left { open, relays: l.missing.into_iter().map(|m| m.relay).collect() })
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Why a relay refused, for the technician.
fn refusal(code: u16, body: &str) -> String {
    let b = body.trim();
    match (code, b) {
        (404, _) => TOO_OLD.into(),
        (401, b) if b == "not a team member" => "Only technicians who are in your organisation's team or signed in can create invitations. Ask your administrator to add this app to the team, or sign in under Hosts › Team. Connecting with ID and password works without it.".into(),
        (403, b) if b.starts_with("invitations are switched off") => "Your organisation does not allow invitation links.".into(),
        (403, _) => "Your team membership does not allow invitations.".into(),
        (409, "too many open invitations") => "You have too many open invitations. Withdraw one first.".into(),
        (409, b) if b.starts_with("TetherQS on this server") => "TetherQS on this server is too old for invitations. Ask your administrator to publish version 0.7.1 or newer.".into(),
        (503, "too many invitations on this server") => "The server holds too many invitations. Try again later.".into(),
        (503, b) if b.contains("HBBS_PEER_URL") => "The server is not set up for invitations (HBBS_PEER_URL).".into(),
        _ => crate::team::error_text(code, b),
    }
}

/// Asks the relays in turn until one takes an invitation, each with its own code: a request whose
/// answer was lost may have reached its relay, and a code must never be good on two of them.
/// `send(relay, body)`: status and body. Answers the relay, the code and the relay's answer.
fn create_on(relays: &[(String, String)], minutes: u64, device: &str, mut send: impl FnMut(&str, &str) -> R<(u16, String)>) -> R<(usize, String, Value)> {
    // The most useful reason counts: a refusal, then "not reached", then "too old".
    let mut why: (u8, String) = (0, "Cannot reach the server.".into());
    for (i, (relay, _)) in relays.iter().enumerate() {
        let code = invite::new_code();
        let (rank, e) = match send(relay, &json!({ "hash": invite::hash(&code), "minutes": minutes, "device": device }).to_string()) {
            Ok((200, b)) => match serde_json::from_str::<Value>(&b) {
                Ok(v) if v["id"].is_string() && v["expires"].is_u64() => return Ok((i, code, v)),
                _ => (2, "The server's answer is not valid.".into()),
            },
            Ok((c, b)) => {
                let e = refusal(c, &b);
                if c == 409 && b.trim() == "too many open invitations" {
                    return Err(e);
                }
                (if c == 404 { 1 } else { 3 }, e)
            }
            Err(e) => (2, e),
        };
        if rank > why.0 {
            why = (rank, e);
        }
    }
    Err(why.1)
}

pub fn create(minutes: u64) -> R<Row> {
    check_enabled()?;
    let relays = crate::policy::relay_bases();
    let (i, code, v) = create_on(&relays, minutes, &crate::policy::install_uuid(), |relay, body| {
        let (c, b) = crate::team::invites_call(relay, "POST", PATH, Some(body.as_bytes()), 4096)?;
        Ok((c, String::from_utf8_lossy(&b).into_owned()))
    })?;
    let (relay, base) = &relays[i];
    let id = v["id"].as_str().unwrap_or_default().to_owned();
    // Switched off while the relays were asked: nothing listed it to withdraw it.
    if let Err(e) = check_enabled() {
        let _ = remove(relay, &id);
        return Err(e);
    }
    Ok(add(relay, base, id, &code, minutes))
}

fn add(relay: &str, base: &str, id: String, code: &str, minutes: u64) -> Row {
    let code = invite::shown(code);
    let link = format!("{base}/q/i#{code}");
    let t = now();
    let row = Row { relay: relay.to_owned(), id: id.clone(), created: t, expires: t + minutes * 60, claim: None, opened_again: 0, refused: 0, link: Some(link.clone()), code: Some(code.clone()), error: None };
    let mut book = BOOK.lock().unwrap();
    let book = book.get_or_insert_with(Book::default);
    let l = book.relays.entry(relay.to_owned()).or_default();
    // A list asked for meanwhile may have it already.
    l.rows.retain(|r| r.id != id);
    l.rows.push(row.clone());
    l.at = Some(Instant::now());
    book.links.insert(id, (code, link));
    row
}

fn drop_row(relay: &str, id: &str) {
    if let Some(l) = BOOK.lock().unwrap().as_mut().and_then(|b| b.relays.get_mut(relay)) {
        l.rows.retain(|r| r.id != id);
        l.at = Some(Instant::now());
    }
}

/// What `relay` lists, or why not; the flag: ask it again (it may have some).
fn get(relay: &str) -> Result<Vec<Row>, (bool, String)> {
    let (c, b) = crate::team::invites_call(relay, "GET", PATH, None, LIST_MAX).map_err(|e| (true, e))?;
    let text = String::from_utf8_lossy(&b);
    match c {
        200 => {}
        401 if !text.starts_with("session expired") => return Err((false, refusal(c, &text))),
        403 | 404 => return Err((false, refusal(c, &text))),
        _ => return Err((true, refusal(c, &text))),
    }
    let bad = |_| (true, "The server's answer is not valid.".to_owned());
    #[derive(Deserialize)]
    struct List {
        now: u64,
        invites: Vec<Row>,
    }
    let l: List = serde_json::from_str(&text).map_err(bad)?;
    // This computer's clock may be wrong: the relay's times are moved to it.
    let here = |t: u64| (t + now()).saturating_sub(l.now);
    Ok(l.invites
        .into_iter()
        .map(|mut r| {
            (r.created, r.expires) = (here(r.created), here(r.expires));
            if let Some(c) = &mut r.claim {
                c.at = here(c.at);
            }
            r
        })
        .collect())
}

/// `all`: every relay (the first time, when the dialog opens and after a sign-in), else those with
/// an invitation and those that may answer soon.
fn refresh(all: bool, get: impl Fn(&str) -> Result<Vec<Row>, (bool, String)> + Sync) -> List {
    let ask = |l: &Listed| l.error.as_ref().map_or(!l.rows.is_empty(), |e| e.0);
    let known: Option<Vec<String>> = BOOK.lock().unwrap().as_ref().map(|b| b.relays.iter().filter(|(_, l)| ask(l)).map(|(r, _)| r.clone()).collect());
    let relays = match known {
        Some(k) if !all => k,
        _ => crate::policy::relay_bases().into_iter().map(|(h, _)| h).collect(),
    };
    let asked = Instant::now();
    let answers: Vec<_> = std::thread::scope(|s| {
        let hs: Vec<_> = relays.iter().map(|r| s.spawn(|| get(r))).collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err((true, "failed".into())))).collect()
    });
    let mut book = BOOK.lock().unwrap();
    let book = book.get_or_insert_with(Book::default);
    for (relay, a) in relays.into_iter().zip(answers) {
        let l = book.relays.entry(relay.clone()).or_default();
        if l.at > Some(asked) {
            continue;
        }
        l.at = Some(asked);
        match a {
            Ok(mut rows) => {
                for r in &mut rows {
                    r.relay = relay.clone();
                    if let Some((c, l)) = book.links.get(&r.id) {
                        (r.code, r.link) = (Some(c.clone()), Some(l.clone()));
                    }
                }
                (l.rows, l.error) = (rows, None);
            }
            Err(e) => {
                // Kept as long as the relay lists them.
                l.rows.retain(|r| r.claim.as_ref().map_or(r.expires + 3600, |c| c.at + 12 * 3600) > now());
                l.rows.iter_mut().for_each(|r| r.error = Some(e.1.clone()));
                l.error = Some(e);
            }
        }
    }
    let mut rows: Vec<Row> = book.relays.values().flat_map(|l| l.rows.iter().cloned()).collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.created));
    let missing = book.relays.iter().filter(|(_, l)| l.rows.is_empty()).filter_map(|(relay, l)| {
        let (again, error) = l.error.clone()?;
        // An older relay has none.
        (error != TOO_OLD).then(|| Missing { relay: relay.clone(), error, again })
    });
    List { rows, missing: missing.collect() }
}

pub fn list(all: bool) -> R<List> {
    check_enabled()?;
    Ok(refresh(all, get))
}

fn remove(relay: &str, id: &str) -> R<()> {
    let (c, b) = crate::team::invites_call(relay, "DELETE", &format!("{PATH}/{id}"), None, 4096)?;
    match c {
        // 404 of the relay that holds it: gone already.
        204 | 404 => Ok(()),
        _ => Err(refusal(c, &String::from_utf8_lossy(&b))),
    }
}

fn find(relay: &str, id: &str) -> R<Row> {
    let b = BOOK.lock().unwrap();
    b.as_ref().and_then(|b| b.relays.get(relay)?.rows.iter().find(|r| r.id == id).cloned()).ok_or_else(|| "This invitation is no longer listed.".into())
}

/// The row stays until the relay that holds the invitation has answered.
pub fn withdraw(relay: &str, id: &str) -> R<()> {
    check_enabled()?;
    find(relay, id)?;
    remove(relay, id).map_err(|e| format!("Not withdrawn yet: {}", e.strip_prefix("offline: ").map_or(e.clone(), |x| format!("the server cannot be reached ({x})."))))?;
    drop_row(relay, id);
    Ok(())
}

/// The computer that used the invitation: its Tether ID and key fingerprint.
pub fn claimed_by(relay: &str, id: &str) -> R<(String, String)> {
    check_enabled()?;
    let c = find(relay, id)?.claim.ok_or("Nobody has used this invitation yet.")?;
    Ok((c.tether_id, c.fingerprint))
}

/// Session window `key` is only for the computer with this fingerprint.
pub fn expect(key: &str, fingerprint: &str) {
    EXPECTED.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.to_owned(), fingerprint.to_owned());
}

pub fn expected(key: &str) -> Option<String> {
    EXPECTED.lock().unwrap().as_ref()?.get(key).cloned()
}

pub fn forget(key: &str) {
    if let Some(m) = EXPECTED.lock().unwrap().as_mut() {
        m.remove(key);
    }
}

/// `shown`: the core's fingerprint of the connected computer (groups of four; empty: no key, which
/// is a difference too). True for a window that was not opened from an invitation.
pub fn is_expected(key: &str, shown: &str) -> bool {
    expected(key).map_or(true, |e| !e.is_empty() && e == shown.replace(' ', ""))
}

/// The session window knows it by "used the invitation" (reconnect.ts): never retried, shown as it is.
pub const OTHER_COMPUTER: &str = "Another computer answered, not the one that used the invitation. Tether ended the session. Ask the customer before you connect to this ID again.";

#[cfg(test)]
mod tests {
    use super::*;
    use tether_trust::policy::{resolve, Bundle, PROFILE_TECHNICIAN};

    #[test]
    fn off_by_default_and_the_policy_decides_when_it_locks() {
        let eff = |rule: &str| {
            let b = Bundle::from_json(format!(r#"{{"serial":1,"issued_at":0,"profiles":{{"technician":{{{rule}}}}}}}"#).as_bytes()).unwrap();
            resolve(Some(&b), PROFILE_TECHNICIAN, "", None)
        };
        let rule = |state: &str| eff(&format!(r#""{FEATURE}":{{"state":"{state}"}}"#));
        // Not set: the technician decides, off without a choice.
        assert_eq!(["", "N", "Y"].map(|own| enabled_by(&eff(""), own)), [false, false, true]);
        // Locked on, locked off, hidden: the own choice does not count.
        assert_eq!(["", "N", "Y"].map(|own| enabled_by(&rule("locked"), own)), [true; 3]);
        assert_eq!(["", "N", "Y"].map(|own| enabled_by(&rule("off"), own)), [false; 3]);
        assert_eq!(["", "N", "Y"].map(|own| enabled_by(&rule("hidden"), own)), [false; 3]);
        // "On" is the default the technician may change, as for every feature.
        assert_eq!(["", "N", "Y"].map(|own| enabled_by(&rule("on"), own)), [true, false, true]);
    }

    #[test]
    fn nothing_is_asked_while_it_is_off() {
        // The test's config folder has no choice stored, and there is no policy.
        assert!(!enabled());
        for e in [create(60).map(|_| ()).unwrap_err(), list(true).map(|_| ()).unwrap_err(), withdraw("r", "i").unwrap_err(), claimed_by("r", "i").map(|_| ()).unwrap_err()] {
            assert!(e.starts_with("locked:"), "{e}");
        }
    }

    #[test]
    fn the_next_relay_is_asked_with_another_code() {
        let relays: Vec<(String, String)> = ["a", "b"].map(|r| (r.to_owned(), format!("https://{r}"))).into();
        let run = |answers: [R<(u16, &str)>; 2]| {
            let mut hashes = vec![];
            let r = create_on(&relays, 60, "dev", |relay, body| {
                let v: Value = serde_json::from_str(body).unwrap();
                assert_eq!((v["minutes"].as_u64(), v["device"].as_str(), relay), (Some(60), Some("dev"), relays[hashes.len()].0.as_str()));
                hashes.push(v["hash"].as_str().unwrap().to_owned());
                answers[hashes.len() - 1].clone().map(|(c, b)| (c, b.to_owned()))
            });
            assert!(hashes.len() < 2 || hashes[0] != hashes[1], "one code on two relays");
            if let Ok((i, code, _)) = &r {
                assert_eq!(invite::hash(code), hashes[*i]);
            }
            (r.map(|x| x.0), hashes.len())
        };
        let ok = Ok((200, r#"{"id":"0011","expires":5}"#));
        let down: R<(u16, &str)> = Err("offline: no route".into());
        assert_eq!(run([ok.clone(), ok.clone()]), (Ok(0), 1));
        for other in [down.clone(), Ok((404, "not found")), Ok((401, "not a team member")), Ok((409, "TetherQS on this server is too old for invitations")), Ok((503, "x"))] {
            assert_eq!(run([other, ok.clone()]), (Ok(1), 2));
        }
        // None takes it: the refusal, not "too old" or "not reached", in either order.
        let refused = Ok((401, "not a team member"));
        for a in [[refused.clone(), down.clone()], [down.clone(), refused.clone()], [Ok((404, "not found")), refused.clone()]] {
            assert!(run(a).0.unwrap_err().starts_with("Only technicians"));
        }
        assert_eq!(run([Ok((404, "not found")), down.clone()]).0.unwrap_err(), "offline: no route");
        assert!(run([Ok((404, "not found")), Ok((404, "not found"))]).0.unwrap_err().contains("too old for invitations. Ask"));
        // The own limit is no reason to fill the other relay.
        assert_eq!(run([Ok((409, "too many open invitations")), ok]).1, 1);
    }

    #[test]
    fn a_session_with_another_key_is_refused() {
        // The same key on both sides: what the relay stores, and what the core shows.
        let k = tether_trust::generate_key().verifying_key();
        let core = librustdesk::common::pk_to_fingerprint(k.as_bytes().to_vec());
        assert!(is_expected("k1", &core), "not from an invitation");
        expect("k1", &invite::fingerprint(&k));
        assert!(is_expected("k1", &core));
        assert!(!is_expected("k1", ""), "no key at all");
        let other = tether_trust::generate_key().verifying_key();
        assert!(!is_expected("k1", &librustdesk::common::pk_to_fingerprint(other.as_bytes().to_vec())));
        forget("k1");
        assert!(is_expected("k1", ""));
        expect("k2", "");
        assert!(!is_expected("k2", ""));
        forget("k2");
    }

    #[test]
    fn a_relay_that_does_not_answer_keeps_its_rows() {
        let t = now();
        let row = |id: &str| Row { relay: String::new(), id: id.into(), created: t, expires: t + 60, claim: None, opened_again: 0, refused: 0, link: None, code: None, error: None };
        *BOOK.lock().unwrap() = Some(Book { relays: [("a", "1"), ("b", "2"), ("c", "3")].map(|(r, id)| (r.to_owned(), Listed { rows: vec![row(id)], ..Default::default() })).into(), links: [("1".to_owned(), ("CODE".to_owned(), "LINK".to_owned()))].into() });
        let l = refresh(false, |r| match r {
            "a" => Ok(vec![row("1")]),
            "b" => Err((true, "offline: x".into())),
            _ => Err((false, "not a member".into())),
        });
        assert!(l.missing.is_empty(), "their rows say it");
        let s: Vec<_> = l.rows.iter().map(|r| (r.id.as_str(), r.link.as_deref(), r.error.as_deref())).collect();
        assert_eq!(s, [("1", Some("LINK"), None), ("2", None, Some("offline: x")), ("3", None, Some("not a member"))]);
        // The one that refused is not asked every few seconds; one without invitations drops out.
        let asked = Mutex::new(vec![]);
        refresh(false, |r| {
            asked.lock().unwrap().push(r.to_owned());
            Ok(vec![])
        });
        asked.lock().unwrap().sort();
        assert_eq!(*asked.lock().unwrap(), ["a", "b"]);
        assert_eq!(refresh(false, |_| panic!("nothing to ask for")).rows.len(), 1);

        // Created and withdrawn while the list was under way: the older answer does not count.
        *BOOK.lock().unwrap() = Some(Book { relays: [("a", "1"), ("b", "2")].map(|(r, id)| (r.to_owned(), Listed { rows: vec![row(id)], ..Default::default() })).into(), ..Default::default() });
        let l = refresh(false, |r| {
            if r == "a" {
                add("a", "https://a", "new".into(), &invite::new_code(), 60);
                Ok(vec![])
            } else {
                drop_row("b", "2");
                Ok(vec![row("2")])
            }
        });
        let mut ids: Vec<_> = l.rows.iter().map(|r| r.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["1", "new"]);
        let l = refresh(false, |_| Ok(vec![row("new")]));
        assert!(l.rows.len() == 1 && l.rows[0].link.is_some(), "the next answer counts again");

        // Nothing known of a relay: said, and asked again unless it refused.
        *BOOK.lock().unwrap() = Some(Book { relays: ["down", "no", "old"].map(|r| (r.to_owned(), Listed { error: Some((true, "x".into())), ..Default::default() })).into(), ..Default::default() });
        let l = refresh(false, |r| Err(match r {
            "down" => (true, "offline: x".into()),
            "no" => (false, "not a member".into()),
            _ => (false, refusal(404, "not found")),
        }));
        assert_eq!(l.missing.iter().map(|m| (m.relay.as_str(), m.again)).collect::<Vec<_>>(), [("down", true), ("no", false)]);
        let l = refresh(false, |r| { assert_eq!(r, "down"); Ok(vec![row("4")]) });
        assert_eq!((l.rows.len(), l.missing.len()), (1, 1));
        *BOOK.lock().unwrap() = None;
    }

    /// With TetherQS's own part and a real relay API: `scripts/test-invitations.sh`.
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
        let wait = |name: &str| (0..1200).find_map(|_| std::fs::read_to_string(dir.join(name)).ok().or_else(|| { std::thread::sleep(std::time::Duration::from_millis(250)); None })).unwrap_or_else(|| panic!("{name} did not come"));
        *crate::team::TEST_DIR.lock().unwrap() = Some(dir.clone());
        let b64 = |b: &[u8]| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b);
        let key = crate::team::key_at(&crate::team::data_path("team-key")).unwrap();
        put("tech", b64(&key.to_bytes()));
        std::env::set_var("TETHER_DEV_API", wait("relay"));
        assert!(!enabled());
        assert_eq!(switch(true), Ok(Left::default()));
        let l = list(true).unwrap();
        assert!(l.rows.is_empty() && l.missing.is_empty());
        let (used, other) = (create(60).unwrap(), create(5).unwrap());
        assert!(used.link.as_ref().unwrap().starts_with(&std::env::var("TETHER_DEV_API").unwrap()));
        put("code", used.code.clone().unwrap());
        let ready = (0..240).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            list(false).unwrap().rows.into_iter().find(|r| r.claim.is_some())
        });
        let ready = ready.expect("TetherQS did not report in");
        assert_eq!((&ready.id, &ready.link), (&used.id, &used.link));
        // The computer that used it is the one the session is then held to.
        let peer = wait("peer");
        let (id, seed) = peer.split_once(' ').unwrap();
        let seed: [u8; 32] = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, seed).unwrap().try_into().unwrap();
        let shown = librustdesk::common::pk_to_fingerprint(tether_trust::SigningKey::from_bytes(&seed).verifying_key().as_bytes().to_vec());
        let (claimed, fingerprint) = claimed_by(&ready.relay, &ready.id).unwrap();
        assert_eq!((claimed.as_str(), fingerprint), (id, shown.replace(' ', "")));
        // Switching it off withdraws the open one.
        assert_eq!(switch(false), Ok(Left::default()));
        assert!(list(true).is_err());
        assert_eq!(switch(true), Ok(Left::default()));
        assert_eq!(list(true).unwrap().rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), [ready.id]);
        assert_ne!(other.id, used.id);
        put("done", String::new());
    }
}
