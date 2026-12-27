//! Team activity (design 12.5): the relays' team audit logs (`GET /api/admin/team-audit`) merged
//! by time, and per relay the last chain head this PC checked (`team-audit-heads.json`: the head
//! and the time of the newest record checked, nothing else). Each read checks the chain itself:
//! every record since the stored head is hashed over its exact line bytes and must be the `prev`
//! of the next one, up to the relay's head; so a relay that rewrote its log, or set `prev` to the
//! stored head over rewritten records, is caught. The stored head moves only along a checked
//! chain (or when none was stored); a log that no longer continues, or one where the record after
//! the stored head was not found within what was read, is warned about until the person reads
//! further back or accepts the relay's current state. The problems the relay reports in what it
//! read (`problems`) and the records of dropped lines and chain gaps are warnings too.
//!
//! What is shown and exported are the very lines the check read (one unfiltered read from the
//! period's start, filtered here), and only those that chain to the stored head: back from its own
//! record (each one's hash is the `prev` of the next, so a record changed before the stored head
//! breaks the chain there) and on from it. Records that do not are left out and counted in a
//! warning. With no stored head yet (the first read), the chain back from the newest record read.
//! The service's own log (teamaudit.rs, the same format) is one more source there, checked the same.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ops::Range;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Value};

use crate::report::{size, ROOM};
use crate::shell::State;
use crate::{App, R};

const HEADS: &str = "team-audit-heads.json";
/// Pages of 5000 records read to check the chain since the stored head; "Read further back": DEEP_PAGES.
const VERIFY_PAGES: usize = 10;
const DEEP_PAGES: usize = 100;
/// The check reads from this long before the stored head's time: a record is stamped when its
/// request came and written when it was answered, so the next one may be a little older.
/// shortcut: a record answered more than an hour after it came would read as a break; raise if seen.
const MARGIN: u64 = 3600;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Head {
    pub head: String,
    /// Relay time of the newest record checked with it.
    pub ts: u64,
}

#[derive(Deserialize, Default, Clone)]
pub struct Filter {
    since: Option<u64>,
    until: Option<u64>,
    actor: Option<String>,
    device: Option<String>,
    customer: Option<String>,
    event: Option<String>,
    limit: Option<u32>,
    /// For the monthly report: every record that fits, as `records` of its relay (report.rs, `lines`).
    #[serde(default)]
    lines: bool,
}

pub(crate) fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

impl Filter {
    /// Records shown at most (the newest), as far as they fit (`Walk::room`).
    fn limit(&self) -> usize {
        if self.lines { usize::MAX } else { self.limit.unwrap_or(1000).clamp(1, 5000) as usize }
    }

    /// Whether `r` is shown: as the relay's own filter (tether-api `teamaudit::Query::matches`).
    fn matches(&self, r: &Value) -> bool {
        let f = |o: &Option<String>| o.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
        let any = |o: &Option<String>, xs: &[&Value]| f(o).is_none_or(|f| xs.iter().any(|x| x.as_str() == Some(f.as_str())));
        let ts = r["ts"].as_u64().unwrap_or(0);
        let (a, t) = (&r["actor"], &r["target"]);
        ts >= self.since.unwrap_or(0)
            && self.until.is_none_or(|u| ts <= u)
            && any(&self.actor, &[&a["name"], &a["key_fingerprint"], &a["oid"], &a["upn"]])
            && any(&self.device, &[&t["uuid"], &t["tether_id"]])
            && any(&self.customer, &[&t["customer"]])
            && any(&self.event, &[&r["event"]])
    }
}

fn load(app: &App) -> BTreeMap<String, Head> {
    std::fs::read(app.path(HEADS)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// What a read shows about the log itself: the relay's `problems`, and records of dropped lines
/// or a chain gap the relay found at start. `true`: stored records from `since` on may be missing. A
/// dropped one was never stored, and who waits for that (a note's writer) was told.
fn warnings_of(relay: &str, page: &Value, since: u64) -> Vec<(bool, String)> {
    let first = crate::release::rfc3339(since);
    let mut w = Vec::new();
    for p in page["problems"].as_array().into_iter().flatten() {
        let what = match p["problem"].as_str().unwrap_or("") {
            "prev-mismatch" => "a line does not follow the one before it (changed, removed or inserted)",
            "unreadable" => "an unreadable line",
            "truncated" => "a line cut off",
            "head-not-found" => "the newest lines are not the ones the relay last wrote",
            "starts-after-removed-day" => continue, // retention, not a break
            other => other,
        };
        let day = p["day"].as_str().unwrap_or("?");
        w.push((day >= &first[..10], format!("{relay}: the log shows {what} ({day} at byte {}).", p["at"])));
    }
    for r in page["records"].as_array().into_iter().flatten() {
        match r["event"].as_str() {
            Some("dropped") => w.push((false, format!("{relay}: records were dropped ({}).", r["detail"]))),
            Some("chain-gap") => w.push((r["ts"].as_u64() >= Some(since), format!("{relay}: the relay found a gap in its chain at start ({}).", r["detail"]))),
            _ => {}
        }
    }
    w
}

/// What the check found.
#[derive(Debug, PartialEq)]
enum Chain {
    /// Every record since the stored head follows the one before it, up to the relay's head.
    Continues(Head),
    /// Follows as far as read; more to read. The head moves to the last record checked.
    Partly(Head),
    /// The record after the stored head was not among those read; more to read. The head stays.
    Undecided,
    /// Removed, rewritten or cut.
    Broken,
}

/// The chain check over the records since the stored head, fed page by page (oldest first).
struct Walk {
    stored: Head,
    /// The hash of the last record checked; `None` until the record after the stored head is seen.
    cur: Option<String>,
    ts: u64,
    /// Time of the first line read.
    from: Option<u64>,
    seen: HashSet<String>,
    broken: bool,
    /// Every line read: how many, the hash of the last one, and those that do not follow the line
    /// before them (oldest first).
    n: usize,
    last: Option<String>,
    breaks: Vec<usize>,
    /// The stored head's own line, and the first line naming it as `prev`.
    anchor: Option<usize>,
    after: Option<usize>,
    /// The records to show: the newest `limit` lines `keep` matches as far as they fit in `room`
    /// (what they take in the answer), and every line it matches.
    keep: Option<Filter>,
    room: usize,
    used: usize,
    kept: VecDeque<(usize, String)>,
    matched: Vec<usize>,
    /// The day the lines begin, when older ones were removed for their age or the log's size.
    begins: Option<String>,
}

impl Walk {
    fn new(stored: &Head) -> Walk {
        Walk { stored: stored.clone(), cur: None, ts: stored.ts, from: None, seen: HashSet::new(), broken: false, n: 0, last: None, breaks: Vec::new(), anchor: None, after: None, keep: None, room: ROOM, used: 0, kept: VecDeque::new(), matched: Vec::new(), begins: None }
    }

    /// Records as the relay holds them (the exact line bytes it hashed).
    fn feed(&mut self, lines: &[&str]) {
        for l in lines {
            let v: Value = serde_json::from_str(l).unwrap_or(Value::Null);
            let prev = v["prev"].as_str().unwrap_or("");
            let h = crate::proposals::sha256_hex(l.as_bytes());
            let i = self.n;
            self.n += 1;
            self.from.get_or_insert(v["ts"].as_u64().unwrap_or(0));
            if self.last.as_deref().is_some_and(|p| p != prev) {
                self.breaks.push(i);
            }
            if h == self.stored.head {
                self.anchor.get_or_insert(i);
            }
            if let Some(f) = self.keep.as_ref().filter(|f| f.matches(&v)) {
                self.matched.push(i);
                self.used += size(l);
                self.kept.push_back((i, (*l).to_owned()));
                while self.kept.len() > f.limit() || self.used > self.room {
                    self.used -= self.kept.pop_front().map_or(0, |(_, l)| size(&l));
                }
            }
            self.last = Some(h.clone());
            match &self.cur {
                None if prev != self.stored.head => continue, // before the stored head
                None => {
                    self.after.get_or_insert(i);
                }
                Some(c) if prev != c => self.broken = true,
                Some(_) => {}
            }
            self.ts = self.ts.max(v["ts"].as_u64().unwrap_or(0));
            self.seen.insert(h.clone());
            self.cur = Some(h);
        }
    }

    /// The lines that chain to the point trusted: back to the stored head's own line, and on from
    /// it with `on` (the check found the log continuing: not after a break, where it is not known
    /// which side was changed); with `first` (none stored) back from the last line read, taken as it is.
    fn checked(&self, first: bool, on: bool) -> Range<usize> {
        let from = |i: usize| self.breaks.iter().copied().rfind(|&b| b <= i).unwrap_or(0);
        let to = |i: usize| if on { self.breaks.iter().copied().find(|&b| b > i).unwrap_or(self.n) } else { i };
        match (first, self.anchor, self.after) {
            (true, ..) if self.n > 0 => from(self.n - 1)..self.n,
            (false, Some(k), _) => from(k)..to(k).max(k + 1),
            (false, None, Some(a)) => a..to(a),
            _ => 0..0,
        }
    }

    /// Whether the stored head is from a day the log's keeper no longer has (`keep` days, whole ones) and
    /// the lines read begin later: nothing is left to check it against, and nothing was tampered with.
    fn expired(&self, keep: u64, now: u64) -> bool {
        let day = |t: u64| t / 86_400;
        self.cur.is_none() && day(self.stored.ts) + keep < day(now) && self.from.is_some_and(|t| t > self.stored.ts)
    }

    /// `relay_head`: the head the relay named in its last answer; `done`: nothing more to read.
    fn finish(&self, relay_head: &str, done: bool) -> Chain {
        match &self.cur {
            _ if self.broken => Chain::Broken,
            None if relay_head == self.stored.head => Chain::Continues(self.stored.clone()),
            None if done => Chain::Broken,
            None => Chain::Undecided,
            Some(c) if !done => Chain::Partly(Head { head: c.clone(), ts: self.ts }),
            // The relay's head was written before it answered, so it is among the records read.
            Some(c) if self.seen.contains(relay_head) => Chain::Continues(Head { head: c.clone(), ts: self.ts }),
            Some(_) => Chain::Broken,
        }
    }
}

/// An answer of the route: parsed, and its records as the exact bytes the relay sent.
#[derive(Deserialize)]
struct Raw {
    head: String,
    records: Vec<Box<RawValue>>,
}

/// The logs shown: every relay's, and in the service build the service's own.
fn sources(app: &App) -> Vec<String> {
    #[cfg(feature = "service")]
    return [app.servers(), vec![crate::service::SOURCE.to_owned()]].concat();
    #[cfg(not(feature = "service"))]
    app.servers()
}

async fn page_bytes(app: &App, relay: &str, q: &str) -> R<Vec<u8>> {
    #[cfg(feature = "service")]
    if relay == crate::service::SOURCE {
        return crate::service::own_log(q);
    }
    app.call_on(relay, "GET", &format!("/api/admin/team-audit?{q}"), Vec::new(), "application/json").await
}

/// Reads unfiltered from `since` up to `pages` pages, feeding `walk`: the relay's last head,
/// whether everything was read, the read's warnings and the newest record time.
async fn read_since(app: &App, relay: &str, since: u64, pages: usize, walk: &mut Walk) -> R<(String, bool, Vec<(bool, String)>, Option<u64>)> {
    let period = walk.keep.as_ref().and_then(|f| f.since).unwrap_or(0);
    let (mut q, mut head, mut warnings, mut newest) = (format!("since={since}&limit=5000"), String::new(), Vec::new(), None);
    for _ in 0..pages {
        let b = page_bytes(app, relay, &q).await?;
        let bad = |_| "unexpected team audit answer".to_owned();
        let (v, raw): (Value, Raw) = (serde_json::from_slice(&b).map_err(bad)?, serde_json::from_slice(&b).map_err(bad)?);
        walk.feed(&raw.records.iter().map(|r| r.get()).collect::<Vec<_>>());
        warnings.extend(warnings_of(relay, &v, period));
        for p in v["problems"].as_array().into_iter().flatten().filter(|p| p["problem"] == "starts-after-removed-day") {
            walk.begins = walk.begins.take().max(p["day"].as_str().map(str::to_owned));
        }
        newest = newest.max(newest_ts(&v));
        head = raw.head;
        match v["next"].as_str() {
            Some(n) => q = format!("limit=5000&cursor={}", enc(n)),
            None => return Ok((head, true, warnings, newest)),
        }
    }
    Ok((head, false, warnings, newest))
}

/// Who keeps the head the next read is checked against, as the pages call it.
const HERE: &str = if cfg!(feature = "service") { "this service" } else { "this PC" };

/// How many days `source` keeps its log, where that is known: only of the service's own. A relay's
/// word for it would let it hide what it removed.
fn kept_days(source: &str) -> Option<u64> {
    #[cfg(feature = "service")]
    if source == crate::service::SOURCE {
        return Some(crate::service::config().days);
    }
    let _ = source;
    None
}

/// One relay: one unfiltered read from the period's start (or the stored head's time, if earlier),
/// the chain check against the stored head over it, and of its lines those `filter` matches that
/// chain to the stored head. `room`: what they may take in the answer.
async fn relay_activity(app: &App, relay: &str, stored: Option<Head>, filter: &Filter, pages: usize, room: usize) -> R<(Vec<Value>, Value, Option<Head>)> {
    let mut warnings = Vec::new();
    let mut walk = Walk::new(stored.as_ref().unwrap_or(&Head { head: String::new(), ts: 0 }));
    (walk.keep, walk.room) = (Some(filter.clone()), room);
    let since = filter.since.unwrap_or(0).min(stored.as_ref().map_or(u64::MAX, |h| h.ts)).saturating_sub(MARGIN);
    let (head, done, w, newest) = read_since(app, relay, since, pages, &mut walk).await?;
    let expired = stored.is_some() && done && kept_days(relay).is_some_and(|d| walk.expired(d, crate::api::now()));
    let stored = stored.filter(|_| !expired);
    let note = expired.then(|| format!("{relay}: the lines last checked here are older than the log is kept (AUDIT_DAYS), so there is nothing to compare with. The check starts again from the lines there are."));
    let mut chain = None;
    let mut warn = |w: String| warnings.push((true, w));
    if let Some(h) = &stored {
        let c = walk.finish(&head, done);
        let short = &h.head[..h.head.len().min(12)];
        match &c {
            Chain::Broken => warn(format!("{relay}: the log no longer continues from the point {HERE} last read ({short}…): records were removed or rewritten since. Compare with a copy kept elsewhere (the relay's journal), then accept the new state.")),
            Chain::Undecided => warn(format!("{relay}: too many records since the last read to find where the log continues from the point {HERE} last checked ({short}…); that point is kept. Read further back, or accept the relay's current state.")),
            Chain::Partly(_) => warn(format!("{relay}: the log continues as far as read, but more records since the last check remain; read again to check the rest.")),
            Chain::Continues(_) => {}
        }
        chain = Some(c);
    }
    warnings.extend(w);
    let on = matches!(chain, Some(Chain::Continues(_) | Chain::Partly(_)));
    let shown = walk.checked(stored.is_none(), on);
    let hidden = walk.matched.iter().filter(|i| !shown.contains(i)).count();
    if hidden > 0 {
        warnings.push((true, format!("{relay}: {hidden} records of this period are not shown: they do not chain to the point {HERE} checked, so they may have been changed, removed or inserted.")));
    }
    warnings.dedup();
    // The stored head moves only along a checked chain, or is set when there was none.
    let (new, state) = match chain {
        None => (Some(walk.last.clone().map_or(Head { head: head.clone(), ts: 0 }, |l| Head { head: l, ts: newest.unwrap_or(0) })), "first"),
        Some(Chain::Continues(h)) => (Some(h), "ok"),
        Some(Chain::Partly(h)) => (Some(h), "partly"),
        Some(Chain::Undecided) => (None, "undecided"),
        Some(Chain::Broken) => (None, "broken"),
    };
    let more = !done || walk.matched.len() > walk.kept.len();
    // Whole days (UTC) are removed: lines of this period are gone only when the log begins after its first day.
    let cut = walk.begins.as_deref() > crate::release::rfc3339(filter.since.unwrap_or(0)).get(..10);
    let kept = walk.kept.iter().filter(|(i, _)| shown.contains(i)).map(|(_, l)| l.as_str());
    let (mut records, mut lines) = (Vec::new(), None);
    if filter.lines {
        lines = Some(kept.flat_map(|l| [l, "\n"]).collect::<String>());
    } else {
        for l in kept {
            let mut r: Value = serde_json::from_str(l).map_err(crate::err)?;
            r["relay"] = json!(relay);
            records.push(r);
        }
    }
    let missing: Vec<&String> = warnings.iter().filter(|w| w.0).map(|w| &w.1).collect();
    let all: Vec<&String> = warnings.iter().map(|w| &w.1).collect();
    let info = json!({"server": relay, "ok": true, "head": head, "more": more, "cut": cut, "warnings": all, "missing": missing, "records": lines, "note": note, "chain": state, "broken": state == "broken"});
    Ok((records, info, new))
}

fn newest_ts(page: &Value) -> Option<u64> {
    page["records"].as_array().into_iter().flatten().filter_map(|r| r["ts"].as_u64()).max()
}

/// The team activity of every relay with `filter`, newest first, and each relay's state; `deep`:
/// the chain check reads further back ("Read further back").
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn team_activity(app: State<'_, App>, filter: Option<Filter>, deep: Option<bool>) -> R<Value> {
    activity(&app, filter.unwrap_or_default(), deep.unwrap_or(false)).await
}

async fn activity(app: &App, filter: Filter, deep: bool) -> R<Value> {
    let pages = if deep { DEEP_PAGES } else { VERIFY_PAGES };
    let relays = app.relays()?;
    // Only relays hold notes for the report.
    let servers = if filter.lines { relays } else { sources(app) };
    let heads = load(app);
    let got = futures_util::future::join_all(servers.iter().map(|sv| relay_activity(app, sv, heads.get(sv).cloned(), &filter, pages, ROOM / servers.len()))).await;
    let (mut all, mut relays, mut heads_new) = (Vec::new(), Vec::new(), heads.clone());
    for (sv, r) in servers.iter().zip(got) {
        match r {
            Ok((recs, info, new)) => {
                all.extend(recs);
                relays.push(info);
                if let Some(h) = new {
                    heads_new.insert(sv.clone(), h);
                }
            }
            Err(e) => relays.push(json!({"server": sv, "ok": false, "error": e, "warnings": []})),
        }
    }
    if heads_new != heads {
        app.write(HEADS, &serde_json::to_vec(&heads_new).unwrap())?;
    }
    all.sort_by_key(|r| std::cmp::Reverse(r["ts"].as_u64()));
    Ok(json!({"records": all, "relays": relays}))
}

/// Accepts a relay's current state after a warning (the person compared it with a copy kept
/// elsewhere, or took the risk): its newest record and that record's time.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn team_activity_accept(app: State<'_, App>, server: String) -> R<()> {
    accept(&app, &server).await
}

async fn accept(app: &App, server: &str) -> R<()> {
    if !sources(app).iter().any(|s| s == server) {
        return Err("This relay is not in the relay list.".into());
    }
    let mut heads = load(app);
    let old = heads.get(server).cloned().unwrap_or(Head { head: String::new(), ts: 0 });
    let mut walk = Walk::new(&old);
    let (head, done, _, newest) = read_since(app, server, old.ts.saturating_sub(MARGIN), DEEP_PAGES, &mut walk).await?;
    if !done {
        return Err("Too many records to read on this relay; try again later.".into());
    }
    // The relay's time of its newest record (not this PC's clock): the next check reads from there.
    heads.insert(server.to_owned(), Head { head, ts: newest.unwrap_or(old.ts) });
    app.write(HEADS, &serde_json::to_vec(&heads).unwrap())
}

/// Manage's own record of an export (`POST /api/admin/audit-event`) on every relay; failures are not shown.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn audit_export(app: State<'_, App>, what: String, rows: u64) -> R<()> {
    let body = serde_json::to_vec(&json!({"event": "export", "what": what, "rows": rows})).unwrap();
    let _ = app.fan_out("POST", "/api/admin/audit-event", body, "application/json").await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proposals::sha256_hex;
    use std::sync::Mutex;

    /// `n` chained records after `prev0`, as the relay writes them (the line is what is hashed).
    fn chain(prev0: &str, n: usize, ts0: u64) -> Vec<String> {
        let mut prev = prev0.to_owned();
        (0..n)
            .map(|i| {
                let l = format!(r#"{{"ts":{},"event":"sign-in","prev":"{prev}"}}"#, ts0 + i as u64);
                prev = sha256_hex(l.as_bytes());
                l
            })
            .collect()
    }

    fn answer(head: &str, lines: &[String], next: bool) -> Vec<u8> {
        format!(r#"{{"head":"{head}","records":[{}],"next":{},"problems":[]}}"#, lines.join(","), if next { "\"2026-11-26:0:00\"" } else { "null" }).into_bytes()
    }

    fn walked(stored: &Head, lines: &[String], relay_head: &str, done: bool) -> Chain {
        let mut w = Walk::new(stored);
        w.feed(&lines.iter().map(String::as_str).collect::<Vec<_>>());
        w.finish(relay_head, done)
    }

    #[test]
    fn the_chain_is_checked_over_the_exact_lines_since_the_stored_head() {
        let h0 = "0".repeat(64);
        let older = chain(&"1".repeat(64), 2, 90);
        let stored = Head { head: sha256_hex(older[1].as_bytes()), ts: 91 };
        let l = chain(&stored.head, 3, 100);
        let tip = sha256_hex(l[2].as_bytes());
        let all: Vec<String> = older.iter().chain(&l).cloned().collect();
        assert_eq!(walked(&stored, &all, &tip, true), Chain::Continues(Head { head: tip.clone(), ts: 102 }));
        // Nothing new: the relay's head is still the stored one.
        assert_eq!(walked(&stored, &older, &stored.head, true), Chain::Continues(stored.clone()));
        // A record between the stored head and the end rewritten (its own prev still right): the
        // next record no longer names its hash.
        let mut forged = l.clone();
        forged[1] = forged[1].replace("sign-in", "sign-out");
        assert_eq!(walked(&stored, &forged, &tip, true), Chain::Broken);
        // A relay that names the stored head as prev of a rewritten record.
        let other = chain(&stored.head, 2, 100);
        assert_eq!(walked(&stored, &[other[0].replace("sign-in", "export"), l[1].clone(), l[2].clone()], &tip, true), Chain::Broken);
        // The relay's head is not among the records read.
        assert_eq!(walked(&stored, &l, &h0, true), Chain::Broken);
        // More to read: checked so far (the head moves along it), or the start not found yet.
        assert_eq!(walked(&stored, &l[..2], &tip, false), Chain::Partly(Head { head: sha256_hex(l[1].as_bytes()), ts: 101 }));
        assert_eq!(walked(&stored, &chain(&h0, 2, 100), &tip, false), Chain::Undecided);
        assert_eq!(walked(&stored, &chain(&h0, 2, 100), &tip, true), Chain::Broken);
    }

    /// Days removed as configured are no alarm; any other missing line is.
    #[test]
    fn a_head_older_than_the_log_is_kept_starts_the_check_again() {
        const DAY: u64 = 86_400;
        let now = 1_000 * DAY + 5;
        let walk = |head_days_ago: u64, first_days_ago: u64| {
            let mut w = Walk::new(&Head { head: "a".repeat(64), ts: now - head_days_ago * DAY });
            w.feed(&chain(&"b".repeat(64), 2, now - first_days_ago * DAY).iter().map(String::as_str).collect::<Vec<_>>());
            w
        };
        assert!(walk(90, 30).expired(30, now) && walk(31, 30).expired(30, now));
        assert!(!walk(30, 29).expired(30, now), "that day is still kept");
        assert!(!walk(90, 95).expired(30, now), "the log reaches back further, and the line is not there");
        let l = chain(&"1".repeat(64), 2, now);
        let mut w = Walk::new(&Head { head: sha256_hex(l[0].as_bytes()), ts: now - 90 * DAY });
        w.feed(&[&l[1]]);
        assert!(!w.expired(30, now), "it continues");
        assert_eq!(kept_days("https://a.example"), None);
    }

    #[test]
    fn problems_dropped_records_and_gaps_are_warnings() {
        let p = json!({"head": "h", "records": [{"event": "dropped", "detail": {"queue_full": 3}}, {"ts": 1795651300, "event": "chain-gap", "detail": {"expected": "a", "found": "b"}}, {"event": "summary"}], "problems": [{"day": "2026-11-26", "at": 120, "problem": "prev-mismatch"}, {"day": "2026-08-01", "at": 0, "problem": "starts-after-removed-day"}]});
        let w = warnings_of("https://r1", &p, 1_795_651_200); // 2026-11-26
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w[0].1.contains("does not follow") && w[0].1.contains("2026-11-26"));
        assert!(w[1].1.contains("dropped") && w[2].1.contains("gap"));
        // Which of them can mean that a stored record of the period is missing.
        assert_eq!(w.iter().map(|w| w.0).collect::<Vec<_>>(), [true, false, true]);
        assert_eq!(warnings_of("https://r1", &p, 1_795_737_600).iter().map(|w| w.0).collect::<Vec<_>>(), [false; 3], "from before it");
    }

    /// The monthly report gets the lines as text, the newest as far as they fit into the relay's share.
    #[test]
    fn the_report_gets_every_record_that_fits() {
        let l = chain(&"0".repeat(64), 6_000, 100);
        let tip = sha256_hex(l[5_999].as_bytes());
        let (t, all) = (tip.clone(), l.clone());
        let (big, _) = crate::api::tests::fake_relay(move |_, _, _| (200, answer(&t, &all, false)));
        let (small, _) = crate::api::tests::fake_relay(move |_, _, _| (200, answer(&sha256_hex(b"{}"), &["{}".to_owned()], false)));
        let app = app_with("lines", &[&big, &small]);
        let filter = Filter { since: Some(100), lines: true, ..Default::default() };
        let out = crate::shell::async_runtime::block_on(activity(&app, filter.clone(), true)).unwrap();
        assert_eq!((out["records"].clone(), out["relays"][0]["more"].clone()), (json!([]), json!(false)));
        assert_eq!(out["relays"][0]["records"].as_str().unwrap().lines().collect::<Vec<_>>(), l, "more than 5000, in the log's order");
        let room = 100 * size(&l[5_999]);
        let (_, info, _) = crate::shell::async_runtime::block_on(relay_activity(&app, &big, None, &filter, 1, room)).unwrap();
        assert_eq!((info["records"].as_str().unwrap().lines().collect::<Vec<_>>(), info["more"].clone()), (l[5_900..].iter().map(String::as_str).collect(), json!(true)));
    }

    #[test]
    fn filters_pick_records_as_the_relay_does() {
        let r = json!({"ts": 10, "event": "search", "actor": {"key_fingerprint": "ab12", "name": "Anna Berger", "oid": "o-1", "upn": "anna@example.com"}, "target": {"uuid": "dev-1", "tether_id": "123456789", "customer": "4711"}});
        let f = |f: Filter| f.matches(&r);
        assert!(f(Filter::default()) && f(Filter { since: Some(10), until: Some(10), event: Some("".into()), ..Default::default() }));
        for actor in ["Anna Berger", "ab12", "o-1", " anna@example.com "] {
            assert!(f(Filter { actor: Some(actor.into()), ..Default::default() }), "{actor}");
        }
        assert!(f(Filter { device: Some("123456789".into()), customer: Some("4711".into()), event: Some("search".into()), ..Default::default() }));
        for no in [Filter { since: Some(11), ..Default::default() }, Filter { until: Some(9), ..Default::default() }, Filter { actor: Some("Anna".into()), ..Default::default() }, Filter { device: Some("dev-2".into()), ..Default::default() }, Filter { customer: Some("47".into()), ..Default::default() }, Filter { event: Some("sign-in".into()), ..Default::default() }] {
            assert!(!f(no));
        }
        assert_eq!((Filter::default().limit(), Filter { limit: Some(99_999), ..Default::default() }.limit()), (1000, 5000));
    }

    fn app_with(name: &str, relays: &[&String]) -> App {
        let dir = std::env::temp_dir().join(format!("tm-activity-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = App { dir, keys: Mutex::new(Some(crate::keys::Keys::generate().unwrap())), diag: Mutex::new(None) };
        crate::set_relays(&app, &relays.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(","));
        app
    }

    /// Three relays: one whose record after the stored head is not within the pages read (its
    /// head stays, it is warned about, its records are not shown), two read for the first time;
    /// their records merged by time.
    #[test]
    fn relays_merge_and_an_undecided_check_keeps_the_stored_head() {
        let h_a = Head { head: "a".repeat(64), ts: 10_000 };
        // Always more, never the record after the stored head.
        let (a, seen_a) = crate::api::tests::fake_relay(|_, _, _| (200, answer(&"9".repeat(64), &chain(&"8".repeat(64), 2, 9_000), true)));
        let b_lines = chain(&"0".repeat(64), 2, 6_000);
        let b_head = sha256_hex(b_lines[1].as_bytes());
        let (b, _) = crate::api::tests::fake_relay(move |_, _, _| (200, answer(&b_head, &b_lines, false)));
        let c_lines = chain(&"1".repeat(64), 1, 6_005);
        let c_head = sha256_hex(c_lines[0].as_bytes());
        let (c, _) = crate::api::tests::fake_relay(move |_, _, _| (200, answer(&c_head, &c_lines, false)));
        let app = app_with("merge", &[&a, &b, &c]);
        app.write(HEADS, &serde_json::to_vec(&BTreeMap::from([(a.clone(), h_a.clone())])).unwrap()).unwrap();
        let out = crate::shell::async_runtime::block_on(activity(&app, Filter { since: Some(5_000), ..Default::default() }, false)).unwrap();
        let got: Vec<(u64, String)> = out["records"].as_array().unwrap().iter().map(|r| (r["ts"].as_u64().unwrap(), r["relay"].as_str().unwrap().to_owned())).collect();
        assert_eq!(got, [(6_005, c.clone()), (6_001, b.clone()), (6_000, b.clone())]);
        let ra = &out["relays"][0];
        assert_eq!((ra["chain"].as_str(), ra["broken"].as_bool(), ra["more"].as_bool()), (Some("undecided"), Some(false), Some(true)));
        assert!(ra["warnings"][0].as_str().unwrap().contains("that point is kept"), "{ra}");
        assert!(ra["warnings"].to_string().contains("records of this period are not shown"), "{ra}");
        assert_eq!((out["relays"][1]["chain"].as_str(), out["relays"][1]["more"].as_bool()), (Some("first"), Some(false)));
        let heads = load(&app);
        assert_eq!(heads[&a], h_a, "an undecided check does not move the stored head");
        assert_eq!((heads[&b].ts, heads[&c].ts), (6_001, 6_005));
        // The check read from an hour before the period (or the stored time, if earlier), then
        // followed the relay's cursor; nothing else was asked.
        let verify: Vec<String> = seen_a.lock().unwrap().iter().map(|r| r.1.clone()).collect();
        assert_eq!((verify.len(), verify[0].as_str()), (VERIFY_PAGES, format!("/api/admin/team-audit?since={}&limit=5000", 5_000 - MARGIN).as_str()));
        assert!(verify[1].contains("cursor=2026-11-26%3A0%3A00"), "{verify:?}");
    }

    /// The records shown are the bytes the chain check read, not a second answer: a relay that
    /// answers the check with its real log and the shown read with other records shows its real
    /// log (M1-2).
    #[test]
    fn only_the_records_the_check_read_are_shown() {
        let stored = Head { head: "5".repeat(64), ts: 100 };
        let l = chain(&stored.head, 3, 100);
        let tip = sha256_hex(l[2].as_bytes());
        let (t, lines) = (tip.clone(), l.clone());
        let (c, _) = crate::api::tests::fake_relay(move |_, path, _| {
            if path.contains("limit=5000") {
                return (200, answer(&t, &lines, false));
            }
            (200, answer(&t, &[r#"{"ts":101,"event":"forged","prev":"x"}"#.to_owned()], false))
        });
        let app = app_with("shown-checked", &[&c]);
        app.write(HEADS, &serde_json::to_vec(&BTreeMap::from([(c.clone(), stored)])).unwrap()).unwrap();
        let out = crate::shell::async_runtime::block_on(activity(&app, Filter { since: Some(50), ..Default::default() }, false)).unwrap();
        assert_eq!(out["relays"][0]["chain"], "ok");
        let shown: Vec<(u64, &str)> = out["records"].as_array().unwrap().iter().map(|r| (r["ts"].as_u64().unwrap(), r["event"].as_str().unwrap())).collect();
        assert_eq!(shown, [(102, "sign-in"), (101, "sign-in"), (100, "sign-in")]);
    }

    /// Records before the stored head are checked back from it: one rewritten there (the stored
    /// record's `prev` no longer names it) is not shown, nor anything before it, and that is said.
    /// The filter applies to the checked records only.
    #[test]
    fn records_before_the_stored_head_are_checked_back_from_it() {
        let older = chain(&"0".repeat(64), 3, 90);
        let stored = Head { head: sha256_hex(older[2].as_bytes()), ts: 92 };
        let l = chain(&stored.head, 2, 100);
        let tip = sha256_hex(l[1].as_bytes());
        let mut log: Vec<String> = older.iter().chain(&l).cloned().collect();
        log[1] = log[1].replace("sign-in", "sign-out");
        let (c, seen) = crate::api::tests::fake_relay(move |_, _, _| (200, answer(&tip, &log, false)));
        let app = app_with("before-head", &[&c]);
        app.write(HEADS, &serde_json::to_vec(&BTreeMap::from([(c.clone(), stored)])).unwrap()).unwrap();
        let out = crate::shell::async_runtime::block_on(activity(&app, Filter { since: Some(80), ..Default::default() }, false)).unwrap();
        let ts: Vec<u64> = out["records"].as_array().unwrap().iter().map(|r| r["ts"].as_u64().unwrap()).collect();
        assert_eq!(ts, [101, 100, 92], "the rewritten record (91) and the one before it (90) are not shown");
        let w = out["relays"][0]["warnings"].to_string();
        assert!(w.contains("2 records") && w.contains("not shown"), "{w}");
        // Read once, unfiltered, from the period's start (an hour before it): nothing else is asked.
        let asked: Vec<String> = seen.lock().unwrap().iter().map(|r| r.1.clone()).collect();
        assert_eq!(asked, ["/api/admin/team-audit?since=0&limit=5000"]);
        // A filter picks among the checked records; the newest `limit` of them are shown.
        let only = Filter { since: Some(80), event: Some(" sign-in ".into()), limit: Some(1), ..Default::default() };
        let out = crate::shell::async_runtime::block_on(activity(&app, only, false)).unwrap();
        let ts: Vec<u64> = out["records"].as_array().unwrap().iter().map(|r| r["ts"].as_u64().unwrap()).collect();
        assert_eq!((ts, out["relays"][0]["more"].as_bool()), (vec![101], Some(true)));
    }

    /// Days a relay removed as configured are no alarm, but whoever reports a period must know.
    #[test]
    fn a_log_that_begins_within_the_period_is_cut() {
        const DAY: u64 = 86_400;
        // It begins on 1970-04-11.
        let l = chain(&"7".repeat(64), 2, 100 * DAY);
        let body = format!(r#"{{"head":"{}","records":[{}],"next":null,"problems":[{{"day":"1970-04-11","at":0,"problem":"starts-after-removed-day"}}]}}"#, sha256_hex(l[1].as_bytes()), l.join(","));
        let (c, _) = crate::api::tests::fake_relay(move |_, _, _| (200, body.clone().into_bytes()));
        for (since, cut) in [(99 * DAY, true), (100 * DAY + 5, false), (101 * DAY, false)] {
            let app = app_with("cut", &[&c]);
            let out = crate::shell::async_runtime::block_on(activity(&app, Filter { since: Some(since), ..Default::default() }, true)).unwrap();
            assert_eq!((out["relays"][0]["cut"].clone(), out["relays"][0]["warnings"].clone()), (json!(cut), json!([])), "{since}");
        }
    }

    /// A relay that rewrote a record after the stored head is broken (head kept); accepting its
    /// state stores its head with the time of its newest record, not this PC's clock.
    #[test]
    fn a_rewritten_log_is_broken_and_accepting_takes_the_relays_time() {
        let stored = Head { head: "5".repeat(64), ts: 100 };
        let mut l = chain(&stored.head, 3, 100);
        let tip = sha256_hex(l[2].as_bytes());
        l[1] = l[1].replace("sign-in", "sign-out");
        let (c, _) = crate::api::tests::fake_relay(move |_, _, _| (200, answer(&tip, &l, false)));
        let app = app_with("rewritten", &[&c]);
        app.write(HEADS, &serde_json::to_vec(&BTreeMap::from([(c.clone(), stored.clone())])).unwrap()).unwrap();
        let out = crate::shell::async_runtime::block_on(activity(&app, Filter::default(), false)).unwrap();
        assert_eq!(out["relays"][0]["chain"], "broken");
        assert!(out["relays"][0]["warnings"][0].as_str().unwrap().contains("removed or rewritten"));
        assert_eq!(out["records"], json!([]), "after a break it is not known which side was changed");
        assert_eq!(load(&app)[&c], stored);
        crate::shell::async_runtime::block_on(accept(&app, &c)).unwrap();
        let h = &load(&app)[&c];
        assert_eq!((h.ts, h.head.len()), (102, 64), "the newest record's time");
        assert!(crate::shell::async_runtime::block_on(accept(&app, "https://elsewhere")).is_err());
    }
}
