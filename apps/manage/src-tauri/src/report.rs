//! The monthly report (docs/management.md): every login and disconnect the relays recorded in a
//! period, and which customer each computer belongs to. The page joins them with the notes from
//! Team activity (src/lib/report.ts). Whatever is missing is named: a report is never silently short.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Value};

use crate::shell::State;
use crate::{api, App, R};

/// Records in one answer of a relay, and answers read of one relay.
const PAGE: usize = 5000;
const PAGES: usize = 40;
/// What the records of all relays may take in one answer: a worker of the service may say 32 MiB in
/// a line (worker.rs, `LINE`) and has 256 MB. Each relay has its share, so that a flood of made-up
/// records on one costs the others nothing.
pub const ROOM: usize = 24 << 20;
const TOO_MANY: &str = "has more session records in this period than one report can hold: the oldest are missing.";
const LOST: &str = "refused session records of this period (its log was full), or cannot read some.";

/// What the report needs of a record.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Record {
    ts: u64,
    action: String,
    id: String,
    uuid: String,
    conn_id: i64,
    session_id: String,
    nonce: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_name: Option<String>,
}

/// What a record takes as a line of a string within the answer: quotes and backslashes twice, and the line break.
pub fn size(line: &str) -> usize {
    line.len() + line.bytes().filter(|b| matches!(b, b'"' | b'\\')).count() + 2
}

/// One relay's logins and disconnects of the period, one JSON text per line (as values they would
/// not fit into a worker's memory), and what is missing, as the rest of a sentence about the relay.
/// Read backwards: the next answer ends with the oldest second of the last one, and what that one
/// had of this second is left out. They take at most `room`.
async fn records(app: &App, relay: &str, since: u64, mut until: u64, mut room: usize) -> (String, Vec<String>) {
    let (mut out, mut gaps, mut border) = (String::new(), Vec::new(), HashSet::<String>::new());
    let key = match app.request_key() {
        Ok(k) => k,
        Err(e) => return (out, vec![format!("was not asked: {e}")]),
    };
    for n in 0.. {
        if n == PAGES {
            gaps.push(TOO_MANY.to_owned());
            break;
        }
        let path = format!("/api/admin/audit?since={since}&until={until}&limit={PAGE}");
        let (body, [cut, expired, lost]) = match api::admin_quick_flags(relay, &key, &path, ["X-Audit-Truncated", "X-Audit-Expired", "X-Audit-Lost"]).await {
            Ok(r) => r,
            Err(e) if e.contains("unknown parameter until") => {
                gaps.push("runs a version before 1.0, which cannot be read month by month. Update it.".to_owned());
                break;
            }
            Err(e) => {
                gaps.push(format!("did not send all its session records: {e}"));
                break;
            }
        };
        let Ok(page) = serde_json::from_slice::<Vec<&RawValue>>(&body) else {
            gaps.push("sent an unexpected list of session records.".to_owned());
            break;
        };
        if expired && n == 0 {
            gaps.push("no longer keeps session records from the beginning of this period, or did not store any then.".to_owned());
        }
        if lost && !gaps.iter().any(|g| g == LOST) {
            gaps.push(LOST.to_owned());
        }
        let (mut fresh, mut oldest, mut at_oldest) = (false, until, HashSet::new());
        for raw in &page {
            let Ok(r) = serde_json::from_str::<Record>(raw.get()) else {
                gaps.push("sent a session record that cannot be read.".to_owned());
                return (out, gaps);
            };
            if r.ts != oldest {
                (oldest, at_oldest) = (r.ts, HashSet::new());
            }
            at_oldest.insert(raw.get().to_owned());
            if r.ts == until && border.contains(raw.get()) {
                continue;
            }
            fresh = true;
            // Without a session number nobody tried to log in.
            if !matches!(r.action.as_str(), "login" | "disconnect") || matches!(r.session_id.as_str(), "" | "0") {
                continue;
            }
            let line = serde_json::to_string(&r).unwrap();
            let Some(left) = room.checked_sub(size(&line)) else {
                gaps.push(TOO_MANY.to_owned());
                return (out, gaps);
            };
            room = left;
            out += &line;
            out.push('\n');
        }
        if page.len() < PAGE && !cut {
            break;
        }
        if !fresh {
            gaps.push("has more session records in one second than it can send: older ones are missing.".to_owned());
            break;
        }
        if oldest == until {
            border.extend(at_oldest);
        } else {
            (until, border) = (oldest, at_oldest);
        }
    }
    (out, gaps)
}

/// The customer reference of each Tether ID one relay knows; none while its health reporting is off.
async fn customers(app: &App, relay: &str) -> R<BTreeMap<String, String>> {
    #[derive(Deserialize)]
    struct Pin {
        tether_id: Option<String>,
        customer: Option<String>,
    }
    #[derive(Deserialize)]
    struct Pins {
        devices: Vec<Pin>,
        next: Option<String>,
    }
    let (mut all, mut path) = (BTreeMap::new(), "/api/admin/status/devices".to_owned());
    // 1000 computers each.
    for _ in 0..100 {
        let b = match app.call_on(relay, "GET", &path, Vec::new(), "").await {
            Err(e) if e.contains("status reporting is off") => return Ok(all),
            r => r?,
        };
        let p: Pins = serde_json::from_slice(&b).map_err(|_| "unexpected answer".to_owned())?;
        all.extend(p.devices.into_iter().filter_map(|d| Some((d.tether_id?, d.customer?))));
        match p.next {
            Some(n) => path = format!("/api/admin/status/devices?after={}", crate::activity::enc(&n)),
            None => return Ok(all),
        }
    }
    Err("the list is too long".into())
}

/// What the relays recorded from `since` to `until`, both included.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn session_report(app: State<'_, App>, since: u64, until: u64) -> R<Value> {
    report(&app, since, until, ROOM).await
}

async fn report(app: &App, since: u64, until: u64, room: usize) -> R<Value> {
    let servers = app.relays()?;
    let room = room / servers.len();
    let got = futures_util::future::join_all(servers.iter().map(|sv| async {
        let (records, mut gaps) = records(app, sv, since, until, room).await;
        let known = customers(app, sv).await.unwrap_or_else(|e| {
            gaps.push(format!("did not send which customer each computer belongs to: {e}"));
            BTreeMap::new()
        });
        (records, gaps, known)
    }))
    .await;
    let (mut relays, mut customers) = (Vec::new(), BTreeMap::new());
    for (sv, (records, gaps, known)) in servers.iter().zip(got) {
        relays.push(json!({"server": sv, "records": records, "gaps": gaps}));
        for (id, c) in known {
            customers.entry(id).or_insert(c);
        }
    }
    Ok(json!({"relays": relays, "customers": customers}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay_tests::{app, run};
    use std::sync::{Arc, Mutex};

    /// A relay as server/api audit.rs `read` answers, over `log` (oldest first), at most `max` a page.
    fn relay(log: Vec<Value>, max: usize) -> (String, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let (server, _) = crate::api::tests::fake_relay(move |_, path, _| {
            seen.lock().unwrap().push(path.to_owned());
            if path.starts_with("/api/admin/status/devices") {
                return match path.split_once("after=") {
                    None => (200, br#"{"devices":[{"uuid":"a","tether_id":"1","customer":"4711"},{"uuid":"b","tether_id":"2","customer":null}],"next":"b"}"#.to_vec()),
                    Some(_) => (200, br#"{"devices":[{"uuid":"c","tether_id":"3","customer":"4712"}],"next":null}"#.to_vec()),
                };
            }
            let q = |k: &str| path.split(['?', '&']).find_map(|p| p.strip_prefix(k)).unwrap().parse::<u64>().unwrap();
            let (since, until, limit) = (q("since="), q("until="), q("limit=") as usize);
            let page: Vec<&Value> = log.iter().rev().filter(|r| (since..=until).contains(&r["ts"].as_u64().unwrap())).take(limit.min(max)).collect();
            (200, serde_json::to_vec(&page).unwrap())
        });
        (server, asked)
    }

    /// Three records per session as the hosts post them, several in one second.
    fn log(n: u64) -> Vec<Value> {
        (0..n)
            .map(|i| {
                let action = ["connect", "login", "disconnect"][(i % 3) as usize];
                let mut r = json!({"ts": 1000 + i / 7, "kind": "conn", "action": action, "id": "1", "uuid": "dXU=", "conn_id": i / 3, "session_id": if action == "connect" { "0".into() } else { (u64::MAX - i / 3).to_string() }, "nonce": format!("n{i}"), "src": "192.0.2.1"});
                if action == "login" {
                    r["peer_id"] = json!("9");
                    r["peer_name"] = json!("Anna \"A\" Berger");
                }
                r
            })
            .collect()
    }

    fn lines(out: &Value, relay: usize) -> Vec<Value> {
        out["relays"][relay]["records"].as_str().unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn a_relay_with_12000_records_is_read_completely_and_an_old_one_makes_the_report_incomplete() {
        let all = log(12_000);
        let (a, asked) = relay(all.clone(), PAGE);
        let (old, _) = crate::api::tests::fake_relay(|_, path, _| if path.contains("until") { (400, b"unknown parameter until".to_vec()) } else { (503, b"status reporting is off".to_vec()) });
        let out = run(report(&app("report-all", &[&a, &old]), 0, 9000, ROOM)).unwrap();
        let mut got: Vec<String> = lines(&out, 0).iter().map(|r| r["nonce"].as_str().unwrap().to_owned()).collect();
        got.reverse();
        let want: Vec<String> = all.iter().filter(|r| r["action"] != "connect").map(|r| r["nonce"].as_str().unwrap().to_owned()).collect();
        assert_eq!(got.len(), 8000);
        assert!(got == want, "each once, in order");
        assert_eq!(lines(&out, 0)[7999], json!({"ts": 1000, "action": "login", "id": "1", "uuid": "dXU=", "conn_id": 0, "session_id": "18446744073709551615", "nonce": "n1", "peer_id": "9", "peer_name": "Anna \"A\" Berger"}));
        assert_eq!(out["relays"][0]["gaps"], json!([]));
        assert_eq!(asked.lock().unwrap().iter().filter(|p| p.contains("/audit?")).count(), 3);
        // No list of customers is no gap; the old version is, and only that.
        let gaps = out["relays"][1]["gaps"].as_array().unwrap();
        assert!(gaps.len() == 1 && gaps[0].as_str().unwrap().contains("before 1.0"), "{gaps:?}");
        assert_eq!(out["customers"], json!({"1": "4711", "3": "4712"}));
    }

    #[test]
    fn what_cannot_be_read_is_said() {
        let gaps = |name: &str, relay: &String, room: usize| run(report(&app(name, &[relay]), 0, 9000, room)).unwrap()["relays"][0]["gaps"].to_string();
        // More in one second than an answer holds.
        let one_second: Vec<Value> = log(PAGE as u64 + 1).into_iter().map(|mut r| { r["ts"] = json!(5); r }).collect();
        assert!(gaps("report-second", &relay(one_second, PAGE).0, ROOM).contains("in one second"));
        // More than fits.
        let some = relay(log(30), PAGE).0;
        assert!(gaps("report-room", &some, 1000).contains("the oldest are missing"));
        assert_eq!(gaps("report-fits", &some, ROOM), "[]");
        // A flooded relay takes no room from another one.
        let (flood, few) = (relay(log(3_000), PAGE).0, relay(log(30), PAGE).0);
        let out = run(report(&app("report-flood", &[&flood, &few]), 0, 9000, 20_000)).unwrap();
        assert!(out["relays"][0]["gaps"].to_string().contains("the oldest are missing") && !lines(&out, 0).is_empty());
        assert_eq!((lines(&out, 1).len(), out["relays"][1]["gaps"].clone()), (20, json!([])));
        // The room is for all relays together.
        assert!(out["relays"][0]["records"].as_str().unwrap().len() <= 10_000);
        // Endless: a relay that always has older ones.
        let (endless, asked) = crate::api::tests::fake_relay(|_, path, _| {
            let Some(until) = path.split(['?', '&']).find_map(|p| p.strip_prefix("until=")) else { return (200, br#"{"devices":[],"next":null}"#.to_vec()) };
            let ts = until.parse::<u64>().unwrap() - 1;
            (200, format!("[{}]", vec![format!(r#"{{"ts":{ts},"action":"connect"}}"#); PAGE].join(",")).into_bytes())
        });
        assert!(gaps("report-pages", &endless, ROOM).contains("the oldest are missing"));
        assert_eq!(asked.lock().unwrap().iter().filter(|r| r.1.contains("/audit?")).count(), PAGES);
        // No answer, and no list of customers.
        let (down, _) = crate::api::tests::fake_relay(|_, _, _| (500, vec![]));
        let g = gaps("report-down", &down, ROOM);
        assert!(g.contains("session records") && g.contains("which customer"), "{g}");
    }

    /// The headers of a real answer.
    #[test]
    fn a_cut_answer_is_read_on_and_an_expired_period_is_said() {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut head = String::new();
                let mut r = BufReader::new(s.try_clone().unwrap());
                while r.read_line(&mut head).is_ok_and(|n| n > 2) {}
                let rec = |ts: u64| format!(r#"[{{"ts":{ts},"action":"login","session_id":"7","nonce":"n{ts}"}}]"#);
                let (flags, body) = if head.contains("status/devices") {
                    ("", r#"{"devices":[],"next":null}"#.to_owned())
                } else if head.contains("until=9000") {
                    ("X-Audit-Truncated: 1\r\nX-Audit-Expired: 1\r\nX-Audit-Lost: 1\r\n", rec(50))
                } else {
                    ("X-Audit-Expired: 1\r\nX-Audit-Lost: 1\r\n", rec(40))
                };
                let _ = write!(&s, "HTTP/1.1 200 X\r\n{flags}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let out = run(report(&app("report-flags", &[&server]), 0, 9000, ROOM)).unwrap();
        assert_eq!(lines(&out, 0).iter().map(|r| r["ts"].as_u64().unwrap()).collect::<Vec<_>>(), [50, 40]);
        let gaps = out["relays"][0]["gaps"].as_array().unwrap();
        assert!(gaps.len() == 2 && gaps[0].as_str().unwrap().contains("no longer keeps") && gaps[1].as_str().unwrap().contains("refused"), "{gaps:?}");
    }
}
