//! Session audit log: the connection, file-transfer and alarm records the host side of every
//! Tether app posts (RustDesk Pro shape, `vendor/rustdesk/src/server/connection.rs`
//! `post_conn_audit` / `post_file_audit` / `post_alarm_audit`). Unauthenticated device telemetry:
//! anything that can reach the relay can post a record, so records are evidence of what a host
//! reported, not proof (SECURITY.md). They feed nothing else in tether-api.
//!
//! Stored as one JSON line per record in `audit/<YYYY-MM-DD>.jsonl` (UTC day of the server
//! timestamp), files older than the retention dropped. Younger ones are never dropped to make room:
//! anyone can post, so a flood may cost the rest of its own day, not the history. One day takes at
//! most half of the space that is left, one address a tenth of that.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Map, Value};

pub const LIMIT: u64 = 32 << 10;
pub const IP_PER_MIN: u32 = 120;
pub const DEVICE_PER_MIN: u32 = 60;
pub const READ_MAX: usize = 5000;
/// Record bytes one read returns at most: READ_MAX records of LIMIT each would be 160 MB in
/// memory (MemoryMax=64M).
const READ_BYTES: usize = 8 << 20;
const READ_WAIT: Duration = Duration::from_secs(5);
const DAY: u64 = 86_400;
/// Longer than the client's retry window (120 s), so a retried post is stored once.
const NONCE_TTL: u64 = 600;
const NONCES_MAX: usize = 50_000;
/// Addresses counted one by one per day; the ones after them share one budget.
const SOURCES_MAX: usize = 50_000;

const CONN_TYPES: [&str; 5] = ["remote", "file_transfer", "port_forward", "view_camera", "terminal"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Conn {
    id: String,
    uuid: String,
    conn_id: i64,
    #[serde(default)]
    session_id: u64,
    nonce: String,
    action: Option<String>,
    ip: Option<String>,
    peer: Option<(String, String)>,
    #[serde(rename = "type")]
    conn_type: Option<usize>,
    primary_auth: Option<u8>,
    two_factor: Option<u8>,
    conn_audit_ref: Option<String>,
    /// Whose rights a terminal has.
    account: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePost {
    id: String,
    uuid: String,
    peer_id: String,
    conn_id: i64,
    #[serde(rename = "type")]
    typ: u8,
    path: String,
    is_file: bool,
    /// JSON text of `FileInfo`.
    info: String,
    nonce: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileInfo {
    ip: String,
    name: String,
    num: u64,
    files: Vec<(String, i64)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Alarm {
    id: String,
    uuid: String,
    typ: u8,
    info: String,
    conn_id: i64,
    nonce: String,
    conn_audit_ref: Option<String>,
}

/// Free text as it is kept: control characters replaced, cut to `max` bytes. A name nobody chose for
/// the log must not cost the record (a macOS or Linux file name may hold a line break).
fn plain(s: &str, max: usize) -> String {
    let mut s = s.replace(char::is_control, "\u{FFFD}");
    if s.len() > max {
        let end = (0..=max - 3).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0);
        s.truncate(end);
        s.push('\u{2026}');
    }
    s
}

fn token(what: &str, s: &str, max: usize, extra: &[u8]) -> Result<(), String> {
    if s.is_empty() || s.len() > max || !s.bytes().all(|b| b.is_ascii_alphanumeric() || extra.contains(&b)) {
        return Err(format!("bad {what}"));
    }
    Ok(())
}

fn ip(s: &str) -> Result<(), String> {
    s.parse::<IpAddr>().map(|_| ()).map_err(|_| "bad ip".to_owned())
}

/// Device fields every record has: Tether ID, base64 machine uuid, retry nonce.
fn head(id: &str, uuid: &str, nonce: &str) -> Result<(), String> {
    if id.len() > 32 || !id.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("bad id".into());
    }
    token("uuid", uuid, 128, b"+/=_-")?;
    token("nonce", nonce, 64, b"-")
}

/// A validated record without `ts`/`src` (set by the caller): `(uuid, nonce, record)`.
pub fn parse(kind: &str, body: &[u8]) -> Result<(String, String, Map<String, Value>), String> {
    let e = |e: serde_json::Error| e.to_string();
    let (uuid, nonce, mut r) = match kind {
        "conn" => {
            let c: Conn = serde_json::from_slice(body).map_err(e)?;
            head(&c.id, &c.uuid, &c.nonce)?;
            let action = match (c.action.as_deref(), &c.peer) {
                (Some("new"), None) => "connect",
                (Some("close"), None) => "disconnect",
                (None, Some(_)) => "login",
                _ => return Err("bad action".into()),
            };
            if action == "connect" {
                ip(c.ip.as_deref().ok_or("missing ip")?)?;
            } else if c.ip.is_some() {
                return Err("unexpected ip".into());
            }
            let mut r = json!({"kind": "conn", "action": action, "id": c.id, "uuid": c.uuid, "conn_id": c.conn_id, "session_id": c.session_id.to_string()});
            if let Some(ipv) = c.ip {
                r["ip"] = json!(ipv);
            }
            if let Some((pid, pname)) = c.peer {
                let t = c.conn_type.ok_or("missing type")?;
                r["peer_id"] = json!(plain(&pid, 32));
                r["peer_name"] = json!(plain(&pname, 128));
                r["conn_type"] = json!(CONN_TYPES.get(t).ok_or("bad type")?);
            } else if c.conn_type.is_some() {
                return Err("unexpected type".into());
            }
            if let Some(a) = c.primary_auth.filter(|a| *a <= 4) {
                r["primary_auth"] = json!(["none", "click", "temporary_password", "permanent_password", "switch_sides"][a as usize]);
            } else if c.primary_auth.is_some() {
                return Err("bad primary_auth".into());
            }
            if let Some(t) = c.two_factor {
                if t > 15 {
                    return Err("bad two_factor".into());
                }
                r["two_factor"] = json!(t);
            }
            if let Some(a) = c.conn_audit_ref {
                r["ref"] = json!(plain(&a, 128));
            }
            if let Some(a) = c.account {
                if r["conn_type"] != "terminal" || !["user", "system"].contains(&a.as_str()) {
                    return Err("bad account".into());
                }
                r["account"] = json!(a);
            }
            (c.uuid, c.nonce, r)
        }
        "file" => {
            let f: FilePost = serde_json::from_slice(body).map_err(e)?;
            head(&f.id, &f.uuid, &f.nonce)?;
            let action = match f.typ {
                0 => "send",
                1 => "receive",
                _ => return Err("bad type".into()),
            };
            let info: FileInfo = serde_json::from_str(&f.info).map_err(|e| format!("info: {e}"))?;
            // The client sends at most 10 (largest first) plus the total count.
            if info.files.len() > 10 {
                return Err("too many files".into());
            }
            let files: Vec<_> = info.files.iter().map(|(name, size)| (plain(name, 1024), size)).collect();
            ip(&info.ip)?;
            let r = json!({"kind": "file", "action": action, "id": f.id, "uuid": f.uuid, "conn_id": f.conn_id, "peer_id": plain(&f.peer_id, 32),
                "peer_name": plain(&info.name, 128), "ip": info.ip, "path": plain(&f.path, 4096), "is_file": f.is_file, "num": info.num, "files": files});
            (f.uuid, f.nonce, r)
        }
        "alarm" => {
            let a: Alarm = serde_json::from_slice(body).map_err(e)?;
            head(&a.id, &a.uuid, &a.nonce)?;
            if a.typ > 31 {
                return Err("bad typ".into());
            }
            let mut r = json!({"kind": "alarm", "action": "alarm", "id": a.id, "uuid": a.uuid, "conn_id": a.conn_id, "typ": a.typ, "info": plain(&a.info, 1024)});
            if let Some(x) = a.conn_audit_ref {
                r["ref"] = json!(plain(&x, 128));
            }
            (a.uuid, a.nonce, r)
        }
        _ => return Err("unknown audit type".into()),
    };
    r["nonce"] = json!(nonce);
    let Value::Object(map) = r else { unreachable!() };
    Ok((uuid, nonce, map))
}

/// `YYYY-MM-DD` (UTC) of a unix time (days-from-civil inverse, H. Hinnant).
pub fn date(t: u64) -> String {
    let z = (t / DAY) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", yoe + era * 400 + (m <= 2) as i64, m, d)
}

pub struct Log {
    pub dir: PathBuf,
    /// 0: records are accepted and dropped (audit log off).
    pub retention_days: u64,
    max_bytes: u64,
    /// The day being written, its size and the size of all others.
    day: String,
    today: u64,
    others: u64,
    /// Bytes stored today per source address. shortcut: a restart forgets them.
    sources: HashMap<String, u64>,
    nonces: HashMap<String, u64>,
}

/// Why a record was not stored.
#[derive(Debug)]
pub enum Refused {
    /// Today has used its share of the log.
    Full,
    /// This address has used its share of today.
    Source,
    Io(io::Error),
}

impl Log {
    pub fn open(dir: PathBuf, retention_days: u64, max_bytes: u64) -> io::Result<Self> {
        Ok(Log { dir, retention_days, max_bytes, day: String::new(), today: 0, others: 0, sources: HashMap::new(), nonces: HashMap::new() })
    }

    /// The oldest day kept.
    fn cutoff(&self, t: u64) -> String {
        date(t.saturating_sub(self.retention_days.saturating_mul(DAY)))
    }

    /// Whether records since `since` may be gone: older than the retention, or nothing is kept.
    pub fn expired(&self, since: u64, t: u64) -> bool {
        self.retention_days == 0 || date(since) < self.cutoff(t)
    }

    /// Retention: whole days, never `today`.
    pub fn prune(&mut self, t: u64) {
        let cutoff = self.cutoff(t);
        let today = date(t);
        (self.today, self.others) = (0, 0);
        for (day, n) in files(&self.dir) {
            if day == today {
                self.today = n;
            } else if day >= cutoff || fs::remove_file(self.dir.join(format!("{day}.jsonl"))).is_err() {
                self.others += n;
            }
        }
        if self.day != today {
            self.day = today;
            self.sources.clear();
        }
        self.nonces.retain(|_, seen| t < *seen + NONCE_TTL);
    }

    /// True if the record with this nonce was stored in the last 10 minutes (a client retry).
    pub fn seen(&self, nonce: &str) -> bool {
        self.nonces.contains_key(nonce)
    }

    /// Appends one record posted from `source`.
    pub fn append(&mut self, nonce: String, source: String, rec: &Map<String, Value>, t: u64) -> Result<(), Refused> {
        if self.retention_days == 0 {
            return Ok(());
        }
        let mut line = serde_json::to_vec(rec).map_err(|e| Refused::Io(io::Error::other(e)))?;
        line.push(b'\n');
        if self.day != date(t) {
            self.prune(t);
        }
        let n = line.len() as u64;
        let day_max = self.max_bytes.saturating_sub(self.others) / 2;
        if self.today + n > day_max {
            return Err(Refused::Full);
        }
        let source = if self.sources.len() < SOURCES_MAX || self.sources.contains_key(&source) { source } else { String::new() };
        let used = self.sources.entry(source).or_default();
        if *used + n > day_max / 10 {
            return Err(Refused::Source);
        }
        let p = self.dir.join(format!("{}.jsonl", self.day));
        let mut f = OpenOptions::new().append(true).create(true).mode(0o600).open(p).map_err(Refused::Io)?;
        f.write_all(&line).map_err(Refused::Io)?;
        *used += n;
        self.today += n;
        if self.nonces.len() < NONCES_MAX {
            self.nonces.insert(nonce, t);
        }
        Ok(())
    }
}

/// `(day, size)` of every log file in `dir`, oldest first.
fn files(dir: &Path) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(".jsonl")?.to_owned(), e.metadata().ok()?.len())))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Records in the log at `dir` with `ts >= since` (`ts <= until` and `id` or `uuid` == `device` if given),
/// newest first, each as its JSON line; true if older ones were left out to stay within
/// READ_BYTES. Needs no `Log` (runs without the state lock): files are only appended to, a
/// half-written last line does not parse and is skipped, a file pruned meanwhile is skipped.
pub fn read(dir: &Path, since: u64, until: Option<u64>, limit: usize, device: &str) -> (Vec<String>, bool) {
    let (first, last) = (date(since), until.map(date));
    // A line without the device's text cannot match: skipped unparsed. Valid while serde_json
    // writes the value unescaped (no quote, backslash or control character in it).
    let quick = !device.is_empty() && !device.chars().any(|c| c == '"' || c == '\\' || c.is_control());
    let mut out = Vec::new();
    let (mut bytes, mut cut) = (0, false);
    for (day, _) in files(dir).into_iter().rev() {
        if day < first || out.len() >= limit || cut {
            break;
        }
        if last.as_ref().is_some_and(|l| day > *l) {
            continue;
        }
        let Ok(f) = fs::File::open(dir.join(format!("{day}.jsonl"))) else { continue };
        // Lines are in time order: keep the last `limit` matches of the day.
        let mut keep = VecDeque::new();
        let mut kept = 0;
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if quick && !line.contains(device) {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let ts = v["ts"].as_u64().unwrap_or(0);
            if ts < since || until.is_some_and(|u| ts > u) || (!device.is_empty() && v["id"] != device && v["uuid"] != device) {
                continue;
            }
            kept += line.len();
            keep.push_back(line);
            while keep.len() > limit - out.len() || bytes + kept > READ_BYTES {
                cut |= keep.len() <= limit - out.len();
                kept -= keep.pop_front().map_or(0, |l| l.len());
            }
        }
        bytes += kept;
        out.extend(keep.into_iter().rev());
    }
    (out, cut)
}

/// The response of a `read`: the JSON array of the records, `X-Audit-Truncated: 1` if it was cut.
/// One read at a time relay-wide (each holds up to READ_BYTES); another waits READ_WAIT, then `429`.
pub fn response(dir: &Path, data: &Path, since: u64, until: Option<u64>, limit: usize, device: &str) -> Result<crate::Resp, crate::Resp> {
    static READING: AtomicUsize = AtomicUsize::new(0);
    let t = Instant::now();
    let _slot = loop {
        if let Some(s) = crate::UploadSlot::take(&READING, 1) {
            break s;
        }
        if t.elapsed() > READ_WAIT {
            return Err(crate::text(429, "busy").with_header(crate::hdr("Retry-After", "2")));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    crate::test_pause();
    let (lines, cut) = read(dir, since, until, limit, device);
    let r = crate::json_file(data, |w| {
        for (i, l) in lines.iter().enumerate() {
            w.write_all(if i == 0 { b"[" } else { b"," }).and_then(|_| w.write_all(l.as_bytes())).map_err(serde_json::Error::io)?;
        }
        w.write_all(if lines.is_empty() { b"[]" } else { b"]" }).map_err(serde_json::Error::io)
    })?;
    Ok(if cut { r.with_header(crate::hdr("X-Audit-Truncated", "1")) } else { r })
}

/// `application/x-www-form-urlencoded` value.
pub fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            // Both digits checked: from_str_radix would also take a leading '+'.
            b'%' => match b.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit)).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
                Some(x) => {
                    out.push(x);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(1_794_009_599), "2026-11-06");
    }

    #[test]
    fn a_strange_file_name_does_not_cost_the_record() {
        let long = "\u{e9}".repeat(3000);
        let info = json!({"ip": "192.0.2.7", "name": "Anna", "num": 2, "files": [["a\nb", 5], [long, 6]]}).to_string();
        let body = json!({"id": "1", "uuid": "dQ==", "peer_id": "2", "conn_id": 3, "type": 0, "path": "/tmp/x\ty", "is_file": false, "info": info, "nonce": "n"});
        let r = parse("file", body.to_string().as_bytes()).unwrap().2;
        assert_eq!(r["path"], "/tmp/x\u{FFFD}y");
        assert_eq!(r["files"][0], json!(["a\u{FFFD}b", 5]));
        let name = r["files"][1][0].as_str().unwrap();
        assert!(name.len() <= 1024 && name.len() > 1000 && name.ends_with("\u{e9}\u{2026}"), "{name}");
        assert!(parse("file", body.to_string().replace("dQ==", "a b").as_bytes()).is_err());
    }

    #[test]
    fn a_terminal_login_names_its_account() {
        let login = |conn_type: u8, account: Value| {
            let mut b = json!({"id": "1", "uuid": "dQ==", "conn_id": 3, "nonce": "n", "peer": ["2", "Anna"], "type": conn_type});
            if !account.is_null() {
                b["account"] = account;
            }
            parse("conn", b.to_string().as_bytes()).map(|r| r.2)
        };
        for a in ["user", "system"] {
            assert_eq!(login(4, json!(a)).unwrap()["account"], a);
        }
        assert!(!login(4, Value::Null).unwrap().contains_key("account"), "a record without it is stored as before");
        for bad in ["", "root", "SYSTEM"] {
            assert!(login(4, json!(bad)).is_err(), "{bad:?}");
        }
        assert!(login(0, json!("user")).is_err(), "not a terminal");
        let close = json!({"id": "1", "uuid": "dQ==", "conn_id": 3, "nonce": "n", "action": "close", "account": "user"});
        assert!(parse("conn", close.to_string().as_bytes()).is_err(), "not a login");
    }

    /// Twenty addresses that post without end cost the day they do it on, not the days before, and
    /// one address alone not even that; the next day takes records again.
    #[test]
    fn a_flood_costs_only_its_own_day() {
        let dir = std::env::temp_dir().join(format!("tether-audit-flood-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let t = 1_794_009_599;
        let earlier = "genuine\n".repeat(1000);
        for d in [1, 89] {
            fs::write(dir.join(format!("{}.jsonl", date(t - d * DAY))), &earlier).unwrap();
        }
        fs::write(dir.join(format!("{}.jsonl", date(t - 91 * DAY))), "past the retention\n").unwrap();
        let max = 1 << 20;
        let mut l = Log::open(dir.clone(), 90, max).unwrap();
        let Value::Object(rec) = json!({"ts": t, "info": "x".repeat(900)}) else { unreachable!() };
        let mut n = 0;
        let mut post = |l: &mut Log, from: String, t: u64| {
            n += 1;
            l.append(n.to_string(), from, &rec, t)
        };
        let flood = |l: &mut Log, post: &mut dyn FnMut(&mut Log, String, u64) -> Result<(), Refused>, from: &str| loop {
            if let Err(e) = post(l, from.to_owned(), t) {
                return e;
            }
        };
        assert!(matches!(flood(&mut l, &mut post, "flood-0"), Refused::Source));
        post(&mut l, "device".into(), t).expect("one address took the whole day");
        for i in 1..20 {
            flood(&mut l, &mut post, &format!("flood-{i}"));
        }
        assert!(matches!(post(&mut l, "device".into(), t), Err(Refused::Full)));
        for d in [1, 89] {
            assert_eq!(fs::read_to_string(dir.join(format!("{}.jsonl", date(t - d * DAY)))).unwrap(), earlier);
        }
        assert!(!dir.join(format!("{}.jsonl", date(t - 91 * DAY))).exists());
        post(&mut l, "device".into(), t + DAY).expect("the next day is full too");
        assert!(files(&dir).iter().map(|(_, n)| n).sum::<u64>() <= max);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_filters_by_device_also_with_escaped_ids() {
        let dir = std::env::temp_dir().join(format!("tether-audit-read-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let t = 1_794_009_599;
        let mut f = fs::File::create(dir.join(format!("{}.jsonl", date(t)))).unwrap();
        for id in ["a\"b", "a\\b", "abc", "xyz"] {
            writeln!(f, "{}", json!({"ts": t, "id": id, "uuid": "u-1"})).unwrap();
        }
        for (device, n) in [("a\"b", 1), ("a\\b", 1), ("abc", 1), ("u-1", 4), ("b", 0), ("", 4)] {
            assert_eq!(read(&dir, 0, None, 10, device).0.len(), n, "{device}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// As Tether Manage reads a period: the next page ends at the oldest second of the page before,
    /// records it already has go out by nonce.
    #[test]
    fn pages_backwards_give_every_record_once() {
        let dir = std::env::temp_dir().join(format!("tether-audit-pages-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let t = 1_794_009_599; // the last second of a day
        // Three records in each of these seconds, over three days.
        let seconds = [t - 2 * DAY, t - DAY - 5, t - DAY, t - 7, t - 1, t];
        for (i, ts) in seconds.into_iter().enumerate() {
            let mut f = OpenOptions::new().create(true).append(true).open(dir.join(format!("{}.jsonl", date(ts)))).unwrap();
            for k in 0..3 {
                writeln!(f, "{}", json!({"ts": ts, "id": "a", "nonce": format!("{i}-{k}")})).unwrap();
            }
        }
        // Read from the second `since` to the second `until`, four at a time.
        let all = |since: u64, until: u64| {
            let (mut until, mut got) = (until, Vec::new());
            for _ in 0..20 {
                let page: Vec<Value> = read(&dir, since, Some(until), 4, "a").0.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
                got.extend(page.iter().map(|r| r["nonce"].as_str().unwrap().to_owned()).filter(|n| !got.contains(n)).collect::<Vec<_>>());
                if page.len() < 4 {
                    break;
                }
                until = page[3]["ts"].as_u64().unwrap();
            }
            got.sort();
            got
        };
        let want = |seconds: std::ops::Range<usize>| seconds.flat_map(|i| (0..3).map(move |k| format!("{i}-{k}"))).collect::<Vec<_>>();
        assert_eq!(all(0, t), want(0..6));
        // Both ends in the middle of a day, themselves included.
        assert_eq!(all(t - DAY, t - 1), want(2..5));
        assert_eq!(all(t - DAY + 1, t - 8), want(0..0));
        // Without an end: as before.
        assert_eq!(read(&dir, t - 1, None, 10, "").0.len(), 6);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_stops_at_the_byte_budget() {
        let _rss = crate::teamaudit::RSS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tether-audit-budget-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (t, pad) = (1_794_009_599, "x".repeat(7000));
        // Two days of 1000 records of 7 KB: 14 MB.
        for day in [t - DAY, t] {
            let mut f = fs::File::create(dir.join(format!("{}.jsonl", date(day)))).unwrap();
            for i in 0..1000 {
                writeln!(f, "{}", json!({"ts": day, "id": "a", "conn_id": i, "path": pad})).unwrap();
            }
        }
        let (lines, cut) = read(&dir, 0, None, READ_MAX, "");
        let size: usize = lines.iter().map(String::len).sum();
        assert!(cut && size <= READ_BYTES && size > READ_BYTES - 8000, "{cut} {size}");
        // The newest are kept, newest first: all of the last day, then the end of the day before.
        let v: Vec<Value> = lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!((v[0]["ts"].as_u64(), v[0]["conn_id"].as_u64()), (Some(t), Some(999)));
        assert_eq!((v[1000]["ts"].as_u64(), v[1000]["conn_id"].as_u64()), (Some(t - DAY), Some(999)));
        assert_eq!(read(&dir, 0, None, 100, ""), (lines[..100].to_vec(), false));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unescapes() {
        assert_eq!(unescape("a%2Bb%3D+c"), "a+b= c");
        assert_eq!(unescape("50%"), "50%");
        assert_eq!(unescape("%zz1"), "%zz1");
        assert_eq!(unescape("%+1"), "% 1");
    }
}
