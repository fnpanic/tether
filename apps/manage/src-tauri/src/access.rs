//! The access list (`tether_trust::access`, `GET /api/access`) as the Team page edits it: which
//! technician keys may connect to which groups of computers, and how strict each kind of computer
//! is. Read from every relay, signed with the vault, published to every relay. The computers judge
//! by it, the relays only hand it out.

use std::collections::BTreeMap;
use std::fs;

use serde_json::{json, Value};
use tether_trust::access::{self as list, AccessList, Draft, Mode, Rule};
use tether_trust::{envelope, VerifyingKey};

use crate::shell::State;
use crate::{api, check_reviewed, next_serial, none_ok, proposals, App, RelayResult, R};

/// Signed copies of the lists this PC published, by serial (as `team/published`).
const PUBLISHED: &str = "access/published";
/// Keys with `*` before a kind of computer may refuse everybody else: one can be lost.
const SPARE: usize = 2;
const NEWER: &str = "This access list was published by a newer Tether Manage. Update this one before you change it: it would drop what it does not know.";
/// Within the 90 days relays keep their team audit log (TEAM_AUDIT_RETENTION_DAYS).
const KEY_USE_DAYS: u64 = 90;
const KEY_USE: &str = "access/key-use.json";

/// A list that verifies with one of the admin keys.
struct Found {
    list: AccessList,
    hash: String,
    /// It has fields or modes this version does not know or show.
    newer: bool,
    previous_key: bool,
}

fn open(app: &App, raw: &[u8], keys: &[VerifyingKey]) -> R<Found> {
    let l = AccessList::open(raw, keys).map_err(|e| if e.contains("untrusted") { "The access list is signed by a different admin key".to_owned() } else { format!("Not a valid access list: {e}") })?;
    let payload: Value = serde_json::from_slice(&envelope::open_json(raw, keys)?).map_err(|e| e.to_string())?;
    let newer = serde_json::to_value(&l).map_err(|e| e.to_string())? != payload;
    Ok(Found { newer, list: l, hash: proposals::sha256_hex(raw), previous_key: app.previous_key(raw) })
}

/// Every relay's list; `Ok(None)`: it has none.
async fn relays(app: &App) -> R<Vec<(String, R<Option<Found>>)>> {
    let (servers, keys) = (app.relays()?, app.verify_keys());
    let got = futures_util::future::join_all(servers.iter().map(|sv| api::public_quick(sv, "/api/access"))).await;
    Ok(servers.into_iter().zip(got).map(|(sv, r)| (sv, r.and_then(|raw| raw.map(|b| open(app, &b, &keys)).transpose()))).collect())
}

/// The newest list this PC published with a present admin key.
fn copy(app: &App) -> Option<Found> {
    let keys = app.own_key().map_or_else(|| app.verify_keys(), |k| vec![k]);
    app.published(PUBLISHED).into_values().rev().find_map(|p| open(app, &fs::read(p).ok()?, &keys).ok())
}

/// The first with the highest serial.
fn newest(relays: &[(String, R<Option<Found>>)]) -> Option<&Found> {
    relays.iter().filter_map(|(_, r)| r.as_ref().ok()?.as_ref()).reduce(|a, b| if b.list.serial > a.list.serial { b } else { a })
}

fn unread(relays: &[(String, R<Option<Found>>)]) -> Vec<String> {
    relays.iter().filter_map(|(sv, r)| r.as_ref().err().map(|e| format!("{sv}: {e}"))).collect()
}

/// `known`: the keys the entries may belong to. A name can be read only with its key.
fn view(l: &AccessList, known: &[VerifyingKey]) -> Value {
    let by: BTreeMap<String, &VerifyingKey> = known.iter().map(|k| (list::key_hash(k), k)).collect();
    let staff: Vec<Value> = l.staff.iter().map(|e| {
        let key = by.get(&e.k);
        json!({ "k": e.k, "key": key.map(|k| tether_trust::key_to_b64(k)), "name": key.and_then(|k| l.name_of(k)), "scope": l.scopes[e.s], "terminal": e.t })
    }).collect();
    json!({ "serial": l.serial, "issued_at": l.issued_at, "org": l.org, "rules": l.rules, "staff": staff })
}

/// The access list of every relay: the newest one (`list`, null: none), what a publish must have
/// `reviewed`, the relays that serve something else (`differ`; `split`: those with the same serial)
/// or could not be read (`failed`). When this PC published a higher serial than any relay serves,
/// this PC's copy is the base instead (`rolled_back`), as for the team document. `keys`: the public
/// keys of the team document: the list itself only has their hashes.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn access_load(app: State<'_, App>, keys: Vec<String>) -> R<Value> {
    load(&app, &keys).await
}

pub(crate) async fn load(app: &App, keys: &[String]) -> R<Value> {
    let known: Vec<VerifyingKey> = keys.iter().filter_map(|k| tether_trust::key_from_b64(k).ok()).collect();
    let relays = relays(app).await?;
    let failed = unread(&relays);
    let live = newest(&relays);
    let copy = copy(app).filter(|c| live.is_none_or(|l| l.list.serial < c.list.serial));
    let Some(base) = copy.as_ref().or(live) else {
        return Ok(json!({ "list": null, "base": "", "reviewed": [], "differ": [], "split": [], "failed": failed, "rolled_back": null, "previous_key": false, "newer": null }));
    };
    let top = live.map(|l| l.list.serial);
    let rows = || relays.iter().filter_map(|(sv, r)| Some((sv, r.as_ref().ok()?.as_ref())));
    // Those with the highest live serial, unless they are the base: compared with too.
    let split: Vec<Value> = rows().filter_map(|(sv, f)| Some((sv, f?))).filter(|(_, f)| Some(f.list.serial) == top && f.hash != base.hash).map(|(sv, f)| json!({ "server": sv, "list": view(&f.list, &known) })).collect();
    let reviewed: std::collections::BTreeSet<(u64, &String)> = rows().filter_map(|(_, f)| f).filter(|f| Some(f.list.serial) == top).map(|f| (f.list.serial, &f.hash)).collect();
    let rolled_back = copy.as_ref().map(|c| format!("The relays serve {} but this PC published access list serial {}: a relay lost it or was restored from a backup. Computers keep the newest list they had and ignore an older one. Below is this PC's copy; sign and publish it to put it back.", top.map_or("no access list".into(), |s| format!("access list serial {s}")), c.list.serial));
    Ok(json!({
        "list": view(&base.list, &known), "base": base.hash, "reviewed": reviewed,
        "differ": rows().filter(|(_, f)| f.is_none_or(|f| f.hash != base.hash)).map(|(sv, _)| sv).collect::<Vec<_>>(),
        "split": split, "failed": failed, "rolled_back": rolled_back, "previous_key": base.previous_key,
        "newer": (base.newer || rows().filter_map(|(_, f)| f).any(|f| f.newer)).then_some(NEWER),
    }))
}

/// The strictest mode `to` newly asks of some computer (`Off`: no computer gets stricter). Rules
/// tell groups apart only by their patterns, so one group per pattern stands for all: the pattern's
/// own text, and a group that only begins with it.
fn raised(from: &[Rule], to: &[Rule]) -> Mode {
    let of = |rules: &[Rule]| AccessList { kind: String::new(), serial: 1, issued_at: 0, org: String::new(), salt: String::new(), scopes: vec![], staff: vec![], rules: rules.to_vec() };
    let groups: Vec<Option<String>> = [from, to].concat().iter().flat_map(|r| &r.groups).map(|g| g.strip_suffix('*').unwrap_or(g)).flat_map(|g| [Some(g.to_owned()), Some(format!("{g}\u{10ffff}"))]).chain([None]).collect();
    let (from, to) = (of(from), of(to));
    ["technician", "customer"].iter().flat_map(|p| groups.iter().map(|g| (from.mode(p, g.as_deref()), to.mode(p, g.as_deref())))).filter(|(a, b)| b > a).map(|(_, b)| b).max().unwrap_or(Mode::Off)
}

/// `d` is `before` with entries or terminal rights left out, nothing else.
fn only_removes(before: &AccessList, d: &Draft) -> bool {
    let had: BTreeMap<&String, (&Vec<String>, bool)> = before.staff.iter().map(|e| (&e.k, (&before.scopes[e.s], e.t))).collect();
    d.org == before.org && d.rules == before.rules && d.staff.iter().all(|p| tether_trust::key_from_b64(&p.key).is_ok_and(|k| had.get(&list::key_hash(&k)).is_some_and(|(scope, t)| **scope == p.scope && *t >= p.terminal)))
}

/// What has to be true before computers refuse everybody who is not listed: otherwise the
/// organisation can lock itself out. `everywhere`: every relay serves `before` and gets the new
/// list. Taking somebody off is never held up by it, but when nobody with everything is left the
/// admin has to have said so (`nobody`).
fn check_required(before: Option<&AccessList>, d: &Draft, everywhere: bool, nobody: bool) -> R<()> {
    let all = d.staff.iter().filter(|p| p.scope.iter().any(|s| s == "*")).count();
    if all < SPARE && d.rules.iter().any(|r| r.mode == Mode::Required) && !before.is_some_and(|b| only_removes(b, d)) {
        return Err(format!("Not published: “Only listed staff” needs at least {SPARE} keys that may connect to everything (there {}). Keep one of them on a spare PC in a safe: if the only one is lost, nobody gets in.", if all == 1 { "is 1".into() } else { format!("are {all}") }));
    }
    if all == 0 && !nobody && d.rules.iter().any(|r| r.mode == Mode::Required) {
        return Err("Not published: no key may connect to everything after this, while some computers accept only listed staff. Confirm that in the review first.".into());
    }
    if raised(before.map_or(&[], |b| &b.rules), &d.rules) == Mode::Required && !everywhere {
        return Err("Not published: before computers accept only listed staff, every relay must serve the present access list, and none may be left out. Publish the list with a milder setting to every relay first, and check who still connects unverified.".into());
    }
    Ok(())
}

/// Before the review: a list the computers can read, its size as signed, and the strictest mode it
/// newly asks of any computer.
#[cfg_attr(feature = "desktop", tauri::command)]
pub fn access_check(draft: Draft, rules: Vec<Rule>) -> R<Value> {
    let d = Draft { serial: 1, issued_at: api::now(), ..draft };
    Ok(json!({ "size": d.sign(&tether_trust::generate_key())?.len(), "attached": list::MAX_ATTACHED, "raised": raised(&rules, &d.rules) }))
}

/// Signs the list (serial and time are set here) and publishes it to every relay but those in
/// `skip`, then reads each one back. `reviewed`: from `access_load`, what the changes were compared with.
/// `nobody`: the admin confirmed that no key for everything is left (`check_required`).
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn access_publish(app: State<'_, App>, draft: Draft, skip: Option<Vec<String>>, reviewed: Vec<(u64, String)>, nobody: Option<bool>) -> R<Value> {
    publish(&app, draft, skip, reviewed, nobody == Some(true)).await
}

async fn publish(app: &App, draft: Draft, skip: Option<Vec<String>>, reviewed: Vec<(u64, String)>, nobody: bool) -> R<Value> {
    let admin = app.admin_key()?;
    let live = relays(app).await?;
    let found: Vec<&Found> = live.iter().filter_map(|(_, r)| r.as_ref().ok()?.as_ref()).collect();
    check_reviewed("access list", &found.iter().map(|f| (f.list.serial, &f.hash)).collect::<Vec<_>>(), &reviewed.iter().map(|(s, h)| (*s, h)).collect::<Vec<_>>())?;
    let copy = copy(app);
    if found.iter().copied().chain(&copy).any(|f| f.newer) {
        return Err(NEWER.into());
    }
    let before = found.iter().copied().chain(&copy).reduce(|a, b| if b.list.serial > a.list.serial { b } else { a });
    let failed = unread(&live);
    if before.is_none() && !failed.is_empty() {
        return Err(format!("Not published: no access list was found, but not every relay could be read, so one may exist ({}).", failed.join("; ")));
    }
    let (to, left) = app.chosen(&skip)?;
    let everywhere = left.is_empty() && before.is_some_and(|b| live.iter().all(|(_, r)| matches!(r, Ok(Some(f)) if f.hash == b.hash)));
    check_required(before.map(|b| &b.list), &draft, everywhere, nobody)?;
    let serial = next_serial(before.map(|b| b.list.serial), "access list")?;
    let raw = Draft { serial, issued_at: api::now(), ..draft }.sign(&admin)?;
    let (doc, hash) = (&raw, &proposals::sha256_hex(&raw));
    let mut results = futures_util::future::join_all(to.iter().map(|sv| async move {
        let r = match app.call_on(sv, "PUT", "/api/admin/access", doc.clone(), "application/json").await {
            Err(e) if e.contains("HTTP 404") => Err("This relay is older than 1.0 and cannot store an access list. Update it, then publish again.".into()),
            Err(e) => Err(e),
            Ok(_) => match api::public_quick(sv, "/api/access").await {
                Ok(Some(b)) if proposals::sha256_hex(&b) == *hash => Ok(json!({ "serial": serial })),
                Ok(_) => Err("Uploaded, but the relay does not serve it".into()),
                Err(e) => Err(format!("Uploaded, but it could not be read back: {e}")),
            },
        };
        RelayResult::of(sv, r)
    }))
    .await;
    if let Some(e) = none_ok(&results) {
        return Err(e);
    }
    results.extend(left);
    app.write(&format!("{PUBLISHED}/{serial}.json"), &raw)?;
    Ok(json!({ "serial": serial, "relays": results }))
}

/// When each key was last used at a relay, from the team audit logs: a spare key in a safe is
/// worth nothing if it no longer works. `null`: not within [`KEY_USE_DAYS`] and never seen before.
/// Kept on this PC and asked again after a day: relays record every read of the log and drop old
/// days. `failed`: the relays that did not answer.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn access_key_use(app: State<'_, App>, keys: Vec<String>) -> R<Value> {
    key_use(&app, &keys, api::now()).await
}

async fn key_use(app: &App, keys: &[String], now: u64) -> R<Value> {
    let servers = app.relays()?;
    // Per key: its last use, and when every relay was asked.
    let mut known: BTreeMap<String, (Option<u64>, u64)> = fs::read(app.path(KEY_USE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut failed: BTreeMap<&String, String> = BTreeMap::new();
    let mut used = serde_json::Map::new();
    // One key after the other: a relay reads its log for one request at a time.
    for key in keys {
        let id = tether_trust::team::key_id(&tether_trust::key_from_b64(key)?);
        let (mut last, mut asked) = known.get(key).copied().unwrap_or_default();
        if asked + 86_400 <= now {
            let since = last.map_or(0, |l| l + 1).max(now.saturating_sub(KEY_USE_DAYS * 86_400));
            let ask: Vec<&String> = servers.iter().filter(|sv| !failed.contains_key(sv)).collect();
            let got = futures_util::future::join_all(ask.iter().map(|sv| last_use(app, sv, &id, since))).await;
            for (sv, r) in ask.into_iter().zip(got) {
                match r {
                    Ok(at) => last = last.max(at.map(|t| t.min(now))),
                    Err(e) => drop(failed.insert(sv, format!("{sv}: {e}"))),
                }
            }
            if failed.is_empty() {
                asked = now;
            }
            known.insert(key.clone(), (last, asked));
        }
        used.insert(key.clone(), json!(last));
    }
    known.retain(|_, (_, asked)| *asked + 400 * 86_400 > now);
    app.write(KEY_USE, &serde_json::to_vec(&known).map_err(|e| e.to_string())?)?;
    Ok(json!({ "used": used, "failed": failed.into_values().collect::<Vec<_>>() }))
}

/// The newest record of the key with this id in one relay's team audit log since `since`.
async fn last_use(app: &App, relay: &str, id: &str, since: u64) -> R<Option<u64>> {
    let (mut from, mut last) = (format!("since={since}"), None);
    // shortcut: at most 50 000 records of one key (oldest first); more: its newest use may be later than shown.
    for _ in 0..10 {
        let b = app.call_on(relay, "GET", &format!("/api/admin/team-audit?{from}&actor={id}&limit=5000"), Vec::new(), "application/json").await?;
        let v: Value = serde_json::from_slice(&b).map_err(|_| "unexpected team audit answer".to_owned())?;
        last = last.max(v["records"].as_array().into_iter().flatten().filter_map(|r| r["ts"].as_u64()).max());
        match v["next"].as_str() {
            Some(n) => from = format!("cursor={}", crate::activity::enc(n)),
            None => break,
        }
    }
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay_tests::{app, put, relay, run};
    use tether_trust::access::DraftStaff;
    use tether_trust::{key_to_b64, SigningKey};

    fn person(name: &str, scope: &[&str]) -> DraftStaff {
        DraftStaff { key: key_to_b64(&tether_trust::generate_key().verifying_key()), name: name.into(), scope: scope.iter().map(|s| s.to_string()).collect(), terminal: false }
    }
    fn rule(profile: &str, group: &str, mode: Mode) -> Rule {
        Rule { profile: profile.into(), groups: vec![group.into()], mode }
    }
    fn draft(staff: &[&DraftStaff], mode: Mode) -> Draft {
        Draft { serial: 0, issued_at: 0, org: "Example IT".into(), staff: staff.iter().copied().cloned().collect(), rules: vec![rule("technician", "*", mode)] }
    }
    fn seen(a: &App) -> Vec<(u64, String)> {
        serde_json::from_value(run(load(a, &[])).unwrap()["reviewed"].take()).unwrap()
    }
    fn go(a: &App, d: Draft, skip: Option<Vec<String>>) -> R<Value> {
        run(publish(a, d, skip, seen(a), false))
    }

    #[test]
    fn required_needs_two_keys_with_everything_and_the_list_on_every_relay() {
        let ((r1, f1), (r2, f2)) = (relay(), relay());
        let a = app("access-required", &[&r1, &r2]);
        let (anna, ben, spare) = (person("Anna", &["*"]), person("Ben", &["acme*"]), person("Spare PC", &["*"]));
        let two = |mode| draft(&[&anna, &ben, &spare], mode);
        // Not as the first list, and not with one key for everything.
        assert!(go(&a, two(Mode::Required), None).unwrap_err().contains("every relay must serve"));
        assert!(go(&a, draft(&[&anna, &ben], Mode::Required), None).unwrap_err().contains("at least 2 keys"));
        assert!(f1.lock().unwrap().is_empty() && f2.lock().unwrap().is_empty());
        // The second relay misses the list.
        go(&a, two(Mode::Accept), Some(vec![r2.clone()])).unwrap();
        assert!(go(&a, two(Mode::Required), None).unwrap_err().contains("every relay must serve"));
        go(&a, two(Mode::Accept), None).unwrap();
        assert!(go(&a, two(Mode::Required), Some(vec![r2.clone()])).unwrap_err().contains("none may be left out"));
        assert!(go(&a, draft(&[&anna, &ben], Mode::Required), None).unwrap_err().contains("there is 1"));
        assert_eq!(go(&a, two(Mode::Required), None).unwrap()["serial"], 3);
        // From then on: a change with a relay missing goes through, giving "*" away does not, a removal always does.
        go(&a, Draft { staff: vec![anna.clone(), person("Cem", &["acme*"]), spare.clone()], ..two(Mode::Required) }, Some(vec![r2.clone()])).unwrap();
        let less = DraftStaff { scope: vec!["acme*".into()], ..spare.clone() };
        assert!(go(&a, draft(&[&anna, &less], Mode::Required), None).unwrap_err().contains("at least 2 keys"));
        go(&a, draft(&[&spare], Mode::Required), None).unwrap();
        // The last one too, but not by accident.
        assert!(go(&a, draft(&[], Mode::Required), None).unwrap_err().contains("no key may connect to everything"));
        run(publish(&a, draft(&[], Mode::Required), None, seen(&a), true)).unwrap();
        // Everybody locked out: milder settings are never held up.
        go(&a, draft(&[], Mode::Off), Some(vec![r2])).unwrap();
    }

    #[test]
    fn one_relay_fails_during_a_removal_and_gets_it_later() {
        let ((r1, f1), (r2, f2)) = (relay(), relay());
        let a = app("access-removal", &[&r1, &r2]);
        let (anna, ben) = (person("Anna", &["*"]), person("Ben", &["*"]));
        go(&a, draft(&[&anna, &ben], Mode::Accept), None).unwrap();
        put(&f2, "/down", b"/api/admin/access".to_vec());
        let out = go(&a, draft(&[&ben], Mode::Accept), None).unwrap();
        assert_eq!((&out["relays"][0]["ok"], &out["relays"][1]["ok"]), (&json!(true), &json!(false)), "{out}");
        assert!(out["relays"][1]["error"].as_str().unwrap().contains("HTTP 500"), "{out}");
        let keys = [anna.key.clone(), ben.key.clone()];
        let l = run(load(&a, &keys)).unwrap();
        assert_eq!((l["list"]["serial"].as_u64(), l["list"]["staff"].as_array().unwrap().len()), (Some(2), 1));
        assert_eq!((&l["list"]["staff"][0]["name"], &l["differ"]), (&json!("Ben"), &json!([r2])));
        f2.lock().unwrap().remove("/down");
        assert_eq!(go(&a, draft(&[&ben], Mode::Accept), None).unwrap()["serial"], 3);
        assert_eq!(f1.lock().unwrap()["/api/access"], f2.lock().unwrap()["/api/access"]);
        // A relay from before 1.0.
        put(&f2, "/old", b"/api/admin/access".to_vec());
        let out = go(&a, draft(&[&ben], Mode::Off), None).unwrap();
        assert!(out["relays"][1]["error"].as_str().unwrap().contains("older than 1.0"), "{out}");
    }

    #[test]
    fn the_newest_list_counts_and_another_publish_is_reviewed_first() {
        let ((r1, f1), (r2, f2)) = (relay(), relay());
        let a = app("access-newest", &[&r1, &r2]);
        let key = a.admin_key().unwrap();
        let anna = person("Anna", &["*"]);
        let signed = |serial, mode, by: &SigningKey| Draft { serial, ..draft(&[&anna], mode) }.sign(by).unwrap();
        assert_eq!(run(load(&a, &[])).unwrap()["list"], Value::Null);
        // A foreign or damaged list is named, never built on, and may hide the real one.
        put(&f1, "/api/access", signed(9, Mode::Off, &tether_trust::generate_key()));
        let l = run(load(&a, &[])).unwrap();
        assert!(l["list"].is_null() && l["failed"][0].as_str().unwrap().contains("different admin key"), "{l}");
        assert!(go(&a, draft(&[], Mode::Off), None).unwrap_err().contains("not every relay could be read"));
        // Two key holders at once: both lists are shown and both must be reviewed.
        put(&f1, "/api/access", signed(4, Mode::Off, &key));
        put(&f2, "/api/access", signed(4, Mode::Accept, &key));
        let l = run(load(&a, &[])).unwrap();
        assert_eq!((l["list"]["staff"][0]["key"].is_null(), l["split"][0]["server"].as_str(), l["reviewed"].as_array().unwrap().len()), (true, Some(r2.as_str()), 2));
        let one = vec![seen(&a)[0].clone()];
        assert!(run(publish(&a, draft(&[], Mode::Off), None, one, false)).unwrap_err().contains("not the one you reviewed"));
        assert_eq!(go(&a, draft(&[&anna], Mode::Accept), None).unwrap()["serial"], 5);
        // Both relays restored from a backup: this PC's copy is the base, above it the next serial.
        for f in [&f1, &f2] {
            put(f, "/api/access", signed(4, Mode::Off, &key));
        }
        let l = run(load(&a, &[])).unwrap();
        assert!(l["list"]["serial"] == 5 && l["rolled_back"].as_str().unwrap().contains("serial 4 but this PC published access list serial 5"), "{l}");
        assert_eq!(go(&a, draft(&[], Mode::Off), None).unwrap()["serial"], 6);
        // A later format is shown, not changed: another mode, another field of an entry beside the terminal right.
        let l: Value = serde_json::from_slice(&envelope::open_json(&signed(7, Mode::Off, &key), &[key.verifying_key()]).unwrap()).unwrap();
        for (at, field, value) in [("/rules/0", "mode", json!("later")), ("/staff/0", "u", json!(true))] {
            let mut j = l.clone();
            j["staff"][0]["t"] = json!(true);
            j.pointer_mut(at).unwrap()[field] = value;
            put(&f1, "/api/access", serde_json::to_vec(&envelope::sign(&serde_json::to_vec(&j).unwrap(), &key)).unwrap());
            assert_eq!(run(load(&a, &[])).unwrap()["newer"], NEWER, "{field}");
            assert_eq!(go(&a, draft(&[], Mode::Off), None).unwrap_err(), NEWER, "{field}");
        }
    }

    #[test]
    fn the_terminal_right_is_published_read_back_and_leaves_with_the_entry() {
        let (r, _) = relay();
        let a = app("access-terminal", &[&r]);
        let (anna, ben) = (person("Anna", &["*"]), person("Ben", &["*"]));
        let keys = [anna.key.clone(), ben.key.clone()];
        let rights = || {
            let l = run(load(&a, &keys)).unwrap();
            assert!(l["newer"].is_null(), "{l}");
            l["list"]["staff"].as_array().unwrap().iter().map(|s| (s["name"].as_str().unwrap().to_owned(), s["terminal"].as_bool().unwrap())).collect::<Vec<_>>()
        };
        let with = |p: &DraftStaff| DraftStaff { terminal: true, ..p.clone() };
        let list = |staff: &[&DraftStaff]| go(&a, draft(staff, Mode::Accept), None);
        list(&[&anna, &ben]).unwrap();
        assert_eq!(rights(), [("Anna".into(), false), ("Ben".into(), false)]);
        list(&[&with(&anna), &ben]).unwrap();
        assert_eq!(rights(), [("Anna".into(), true), ("Ben".into(), false)]);
        // The next change of somebody else keeps it, taking the person off removes it.
        list(&[&with(&anna)]).unwrap();
        assert_eq!(rights(), [("Anna".into(), true)]);
        list(&[&ben]).unwrap();
        assert_eq!(rights(), [("Ben".into(), false)]);
        // One key for everything left where only listed staff get in: the right can be taken, not given.
        go(&a, draft(&[&with(&anna), &ben], Mode::Accept), None).unwrap();
        go(&a, draft(&[&with(&anna), &ben], Mode::Required), None).unwrap();
        go(&a, draft(&[&with(&anna)], Mode::Required), None).unwrap();
        go(&a, draft(&[&anna], Mode::Required), None).unwrap();
        assert!(go(&a, draft(&[&with(&anna)], Mode::Required), None).unwrap_err().contains("at least 2 keys"));
        assert_eq!(rights(), [("Anna".into(), false)]);
    }

    /// Against the real tether-api, a stand-in can agree with a wrong idea of it. Only where
    /// `TETHER_API` names the program (on the build server: checks.yml).
    #[test]
    fn a_real_relay_takes_the_list() {
        use std::io::BufRead;
        use tether_trust::reqauth;
        let Some(bin) = std::env::var_os("TETHER_API") else { return eprintln!("NOT TESTED: set TETHER_API to a tether-api program") };
        struct Relay(std::process::Child);
        impl Drop for Relay {
            fn drop(&mut self) {
                let _ = (self.0.kill(), self.0.wait());
            }
        }
        let a = app("access-real", &[]);
        let key = a.admin_key().unwrap();
        let data = a.dir.join("relay");
        fs::create_dir_all(&data).unwrap();
        let mut child = std::process::Command::new(bin)
            .args(["--data", data.to_str().unwrap(), "--listen", "127.0.0.1:0"])
            .env("ADMIN_PUB_KEY", key_to_b64(&key.verifying_key()))
            .env("RELAY_HOST", "127.0.0.1")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let relay = Relay(child);
        let url = format!("http://{}", line.trim().strip_prefix("listening on ").unwrap());
        crate::set_relays(&a, &url);
        let call = |method: &str, path: &str, body: &[u8]| run(a.call_on(&url, method, path, body.to_vec(), "application/json"));

        let member = tether_trust::generate_key();
        let anna = DraftStaff { key: key_to_b64(&member.verifying_key()), terminal: true, ..person("Anna", &["*"]) };
        let spare = person("Spare PC", &["*"]);
        assert!(run(load(&a, &[])).unwrap()["list"].is_null());
        assert_eq!(go(&a, draft(&[&anna, &spare], Mode::Accept), None).unwrap()["relays"][0]["ok"], true);
        let first = fs::read(data.join("access.json")).unwrap();
        assert_eq!(go(&a, draft(&[&anna, &spare], Mode::Required), None).unwrap()["serial"], 2);
        let l = run(load(&a, &[anna.key.clone()])).unwrap();
        assert_eq!((&l["list"]["serial"], &l["list"]["staff"][0]["name"], &l["rolled_back"]), (&json!(2), &json!("Anna"), &Value::Null), "{l}");
        assert_eq!((&l["list"]["staff"][0]["terminal"], &l["list"]["staff"][1]["terminal"], &l["newer"]), (&json!(true), &json!(false), &Value::Null), "{l}");
        assert!(call("PUT", "/api/admin/access", &first).unwrap_err().contains("409"), "an older list");
        let foreign = Draft { serial: 9, ..draft(&[], Mode::Off) }.sign(&tether_trust::generate_key()).unwrap();
        assert!(call("PUT", "/api/admin/access", &foreign).unwrap_err().contains("400"));
        let status: Value = serde_json::from_slice(&call("GET", "/api/admin/status", b"").unwrap()).unwrap();
        assert_eq!(status["access_serial"], 2);

        // Anna's app asks the relay for the devices: her key was used, the spare one never was.
        call("PUT", "/api/admin/team", json!({"members": [{"name": "Anna", "key": anna.key, "write": false, "audit": false}]}).to_string().as_bytes()).unwrap();
        let sig = reqauth::sign_request_for(&member, &url, "GET", "/api/team/devices", b"", api::now());
        let r = run(async { api::client(&url).await.get(format!("{url}/api/team/devices")).header(reqauth::HEADER, sig).send().await.unwrap() });
        assert_eq!(r.status().as_u16(), 200);
        let used = run(key_use(&a, &[anna.key.clone(), spare.key.clone()], api::now())).unwrap();
        assert!(used["used"][&anna.key].as_u64().is_some_and(|t| t.abs_diff(api::now()) < 60) && used["used"][&spare.key].is_null(), "{used}");
        drop(relay);
    }

    #[test]
    fn stricter_for_any_group_is_seen() {
        use Mode::*;
        let t = |g: &str, m| rule("technician", g, m);
        assert_eq!(raised(&[], &[t("*", Off)]), Off);
        assert_eq!(raised(&[t("*", Accept)], &[t("*", Off)]), Off);
        assert_eq!(raised(&[t("servers*", Required), t("*", Accept)], &[t("servers*", Off), t("*", Accept)]), Off);
        // The order counts: the first rule that fits.
        assert_eq!(raised(&[t("*", Accept), t("servers*", Required)], &[t("servers*", Required), t("*", Accept)]), Required);
        // A milder exception gone, a longer pattern, only computers without a group, the other kind of computer.
        assert_eq!(raised(&[t("servers-test", Off), t("servers*", Required)], &[t("servers*", Required)]), Required);
        assert_eq!(raised(&[t("servers*", Accept)], &[t("servers-x*", Required), t("servers*", Accept)]), Required);
        assert_eq!(raised(&[t("*", Off)], &[rule("customer", "*", Accept), t("*", Off)]), Accept);
    }

    #[test]
    fn the_last_use_of_a_key_is_kept_and_asked_once_a_day() {
        let id = |k: &str| tether_trust::team::key_id(&tether_trust::key_from_b64(k).unwrap());
        let (anna, spare) = (person("Anna", &["*"]).key, person("Spare", &["*"]).key);
        let (now, old) = (1_800_000_000u64, id(&anna));
        let (r, asked) = api::tests::fake_relay(move |_, p, _| {
            let next = if p.contains("cursor") { Value::Null } else { json!("2026-01-01:5:ab") };
            let records = if p.contains(&old) { vec![json!({"ts": now - if p.contains("cursor") { 50 } else { 90 }})] } else { vec![] };
            (200, json!({"head": "", "records": records, "next": next}).to_string().into_bytes())
        });
        let a = app("access-key-use", &[&r]);
        let keys = [anna.clone(), spare.clone()];
        let got = run(key_use(&a, &keys, now)).unwrap();
        assert_eq!((&got["used"][&anna], &got["used"][&spare]), (&json!(now - 50), &Value::Null), "{got}");
        let n = asked.lock().unwrap().len();
        run(key_use(&a, &keys, now + 80_000)).unwrap();
        assert_eq!(asked.lock().unwrap().len(), n);
        run(key_use(&a, &keys, now + 90_000)).unwrap();
        assert!(asked.lock().unwrap()[n].1.contains(&format!("since={}", now - 49)));
    }
}
