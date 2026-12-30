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
//!
//! Whoever reads a period must know what it lacks: `audit.complete` beside the folder holds the first day from which
//! on nothing was removed or left unstored by the settings (they may change), an empty
//! `<day>.lost` marks a day on which a record was refused.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};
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
/// In `audit.complete` instead of a day, sorted as text like the days: complete from the beginning, and
/// nothing stored at present.
const ALWAYS: &str = "0";
const OFF: &str = "off";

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
    /// The first day from which on the log is complete, or ALWAYS or OFF; and what `audit.complete` says.
    complete: String,
    saved: String,
    /// The last day marked as `.lost`.
    lost: String,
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
    /// Opens `dir`, created if need be, at the time `t`.
    pub fn open(dir: PathBuf, retention_days: u64, max_bytes: u64, t: u64) -> io::Result<Self> {
        let new = !dir.exists();
        crate::mkdirs(&dir, 0o700)?;
        let saved = fs::read_to_string(dir.with_extension("complete")).unwrap_or_default();
        let complete = match saved.as_str() {
            _ if retention_days == 0 => OFF.into(),
            // Off until now: the first whole day is tomorrow.
            OFF => date(t + DAY),
            "" if new => ALWAYS.into(),
            // From before 1.0: nobody noted what was removed or not stored. Its oldest day is known to be there.
            "" => files(&dir, ".jsonl").first().map_or_else(|| date(t + DAY), |f| f.0.clone()),
            s => s.into(),
        };
        let mut l = Log { dir, retention_days, max_bytes, day: String::new(), today: 0, others: 0, sources: HashMap::new(), nonces: HashMap::new(), complete, saved, lost: String::new() };
        l.save_complete();
        Ok(l)
    }

    /// Writes `audit.complete` if it says something else; what fails is tried again at the next `prune`.
    fn save_complete(&mut self) {
        if self.saved == self.complete {
            return;
        }
        let (tmp, file) = (self.dir.with_extension("tmp"), self.dir.with_extension("complete"));
        let write = || {
            let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
            f.write_all(self.complete.as_bytes())?;
            f.sync_all()?;
            fs::rename(&tmp, &file)
        };
        match write() {
            Ok(()) => self.saved = self.complete.clone(),
            Err(e) => eprintln!("error: audit log: {}: {e}", file.display()),
        }
    }

    /// A record of the time `t` was refused: whoever reads that day is told.
    pub fn lost(&mut self, t: u64) {
        let day = date(t);
        if self.retention_days > 0 && self.lost != day && fs::write(self.dir.join(format!("{day}.lost")), b"").is_ok() {
            self.lost = day;
        }
    }

    /// The oldest day kept.
    fn cutoff(&self, t: u64) -> String {
        date(t.saturating_sub(self.retention_days.saturating_mul(DAY)))
    }

    /// Whether records since `since` may be gone: older than the retention, removed under an
    /// earlier setting, or never stored because the log was off.
    pub fn expired(&self, since: u64, t: u64) -> bool {
        let day = date(since);
        day < self.complete || day < self.cutoff(t)
    }

    /// Retention: whole days, never `today`.
    pub fn prune(&mut self, t: u64) {
        let cutoff = self.cutoff(t);
        let today = date(t);
        (self.today, self.others) = (0, 0);
        let days = files(&self.dir, ".jsonl");
        // Noted before the first one goes; on a full disk only after it.
        if self.complete < cutoff && days.iter().any(|(day, _)| *day < cutoff) {
            self.complete = cutoff.clone();
        }
        self.save_complete();
        for (day, n) in days {
            if day == today {
                self.today = n;
            } else if day >= cutoff || fs::remove_file(self.dir.join(format!("{day}.jsonl"))).is_err() {
                self.others += n;
            }
        }
        self.save_complete();
        for (day, _) in files(&self.dir, ".lost").into_iter().take_while(|(day, _)| *day < cutoff) {
            let _ = fs::remove_file(self.dir.join(format!("{day}.lost")));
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
        let write = || {
            let mut f = OpenOptions::new().read(true).append(true).create(true).mode(0o600).open(p)?;
            // After a line cut by a crash the next one starts on its own.
            if crate::teamaudit::ends_unterminated(&mut f)? {
                f.write_all(b"\n")?;
            }
            crate::status::append_whole(&f, &line, |mut f, b| f.write_all(b))
        };
        write().map_err(Refused::Io)?;
        *used += n;
        self.today += n;
        if self.nonces.len() < NONCES_MAX {
            self.nonces.insert(nonce, t);
        }
        Ok(())
    }
}

/// `(day, size)` of every file `<day><ext>` in `dir`, oldest first.
fn files(dir: &Path, ext: &str) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(ext)?.to_owned(), e.metadata().ok()?.len())))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// What [`read`] found.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// Newest first by `ts`, each as its JSON line.
    pub lines: Vec<String>,
    /// Older ones were left out to stay within READ_BYTES.
    pub cut: bool,
    /// On a day asked for a record was refused, or a line or the whole file cannot be read.
    pub lost: bool,
}

/// Records in the log at `dir` with `ts >= since` (`ts <= until` and `id` or `uuid` == `device` if given).
/// Needs no `Log` (runs without the state lock): files are only appended to, the last line may be
/// half-written and is skipped then, a file pruned meanwhile is skipped.
pub fn read(dir: &Path, since: u64, until: Option<u64>, limit: usize, device: &str) -> Found {
    let (first, last) = (date(since), until.map(date));
    // A line without the device's text cannot match: skipped unparsed. Valid while serde_json
    // writes the value unescaped (no quote, backslash or control character in it).
    let quick = !device.is_empty() && !device.chars().any(|c| c == '"' || c == '\\' || c.is_control());
    let asked = |day: &String| *day >= first && last.as_ref().is_none_or(|l| day <= l);
    let mut lost = files(dir, ".lost").iter().any(|(day, _)| asked(day));
    let mut out = Vec::new();
    let (mut bytes, mut cut) = (0, false);
    for (i, (day, _)) in files(dir, ".jsonl").into_iter().rev().enumerate() {
        if day < first || out.len() >= limit || cut {
            break;
        }
        if !asked(&day) {
            continue;
        }
        let mut f = match fs::File::open(dir.join(format!("{day}.jsonl"))) {
            Ok(f) => BufReader::new(f),
            Err(e) => {
                lost |= e.kind() != ErrorKind::NotFound;
                continue;
            }
        };
        // The newest `limit` matches of the day, oldest first.
        let mut keep: VecDeque<(u64, String)> = VecDeque::new();
        let mut kept = 0;
        loop {
            let mut line = Vec::new();
            match f.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => {
                    lost = true;
                    break;
                }
            }
            let whole = line.pop_if(|b| *b == b'\n').is_some();
            let parsed = String::from_utf8(line).ok().and_then(|l| {
                let v = if quick && !l.contains(device) { Value::Null } else { serde_json::from_str::<Value>(&l).ok()? };
                Some((l, v))
            });
            let Some((line, v)) = parsed else {
                // The newest file's last line may be on its way.
                lost |= whole || i > 0;
                continue;
            };
            let ts = v["ts"].as_u64().unwrap_or(0);
            if ts < since || until.is_some_and(|u| ts > u) || (!device.is_empty() && v["id"] != device && v["uuid"] != device) {
                continue;
            }
            kept += line.len();
            // Behind those of the same second; the lines are in time order unless the clock was set back.
            let at = keep.iter().rposition(|(t, _)| *t <= ts).map_or(0, |i| i + 1);
            keep.insert(at, (ts, line));
            while keep.len() > limit - out.len() || bytes + kept > READ_BYTES {
                cut |= keep.len() <= limit - out.len();
                kept -= keep.pop_front().map_or(0, |(_, l)| l.len());
            }
        }
        bytes += kept;
        out.extend(keep.into_iter().rev().map(|(_, l)| l));
    }
    Found { lines: out, cut, lost }
}

/// The response of a `read`: the JSON array of the records, `X-Audit-Truncated: 1` if it was cut;
/// with `until`, `X-Audit-Lost: 1` if records of that period were lost.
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
    let Found { lines, cut, lost } = read(dir, since, until, limit, device);
    let r = crate::json_file(data, |w| {
        for (i, l) in lines.iter().enumerate() {
            w.write_all(if i == 0 { b"[" } else { b"," }).and_then(|_| w.write_all(l.as_bytes())).map_err(serde_json::Error::io)?;
        }
        w.write_all(if lines.is_empty() { b"[]" } else { b"]" }).map_err(serde_json::Error::io)
    })?;
    let r = if cut { r.with_header(crate::hdr("X-Audit-Truncated", "1")) } else { r };
    Ok(if lost && until.is_some() { r.with_header(crate::hdr("X-Audit-Lost", "1")) } else { r })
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
        let root = std::env::temp_dir().join(format!("tether-audit-flood-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dir = root.join("audit");
        fs::create_dir_all(&dir).unwrap();
        let t = 1_794_009_599;
        let earlier = "genuine\n".repeat(1000);
        for d in [1, 89] {
            fs::write(dir.join(format!("{}.jsonl", date(t - d * DAY))), &earlier).unwrap();
        }
        fs::write(dir.join(format!("{}.jsonl", date(t - 91 * DAY))), "past the retention\n").unwrap();
        let max = 1 << 20;
        let mut l = Log::open(dir.clone(), 90, max, t).unwrap();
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
        assert!(files(&dir, ".jsonl").iter().map(|(_, n)| n).sum::<u64>() <= max);
        fs::remove_dir_all(&root).unwrap();
    }

    /// What was removed or never stored stays known when the settings change.
    #[test]
    fn a_longer_retention_does_not_make_the_removed_days_complete() {
        let root = std::env::temp_dir().join(format!("tether-audit-complete-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dir = root.join("audit");
        let t = 1_794_009_599;
        let ago = |d: u64| t - d * DAY;
        let open = |days: u64, t: u64| {
            let mut l = Log::open(dir.clone(), days, 1 << 20, t).unwrap();
            l.prune(t);
            l
        };
        let put = |d: u64| fs::write(dir.join(format!("{}.jsonl", date(ago(d)))), "{}\n").unwrap();
        // A new relay lacks nothing from before it, also after a restart.
        assert!(!open(90, t).expired(ago(80), t) && !open(90, t).expired(ago(80), t));
        assert!(open(90, t).expired(ago(91), t), "older than the retention");
        put(40);
        put(20);
        drop(open(30, t));
        assert!(!dir.join(format!("{}.jsonl", date(ago(40)))).exists());
        let l = open(90, t);
        assert!(l.expired(ago(31), t) && !l.expired(ago(30), t), "40 days ago was removed with 30");
        // Off for ten days, then on again.
        assert!(open(0, t).expired(t, t));
        let (on, l) = (t + 10 * DAY, open(90, t + 10 * DAY));
        assert!(l.expired(ago(0), on) && l.expired(on, on) && !l.expired(on + DAY, on + DAY));
        // A log from before the file: it is complete from its oldest day on, as far as anybody knows.
        fs::remove_file(dir.with_extension("complete")).unwrap();
        put(12);
        let l = open(90, t);
        assert!(l.expired(ago(13), t) && !l.expired(ago(12), t));
        fs::remove_dir_all(&root).unwrap();
    }

    /// A record that was refused, a file or line that cannot be read: said for the days it concerns.
    #[test]
    fn what_was_lost_is_said() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("tether-audit-lost-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dir = root.join("audit");
        let t = 1_794_009_599;
        let mut l = Log::open(dir.clone(), 90, 1 << 20, t).unwrap();
        let mut n = 0;
        let mut post = |l: &mut Log, t: u64| {
            n += 1;
            let Value::Object(r) = json!({"ts": t, "nonce": n.to_string()}) else { unreachable!() };
            l.append(n.to_string(), "a".into(), &r, t).unwrap();
        };
        let file = |t: u64| dir.join(format!("{}.jsonl", date(t)));
        let got = |since: u64, until: u64| {
            let f = read(&dir, since, Some(until), 10, "");
            (f.lines.len(), f.lost)
        };
        post(&mut l, t);
        // Cut by a crash, or on its way: not an error in the newest file. The next one is not glued to it.
        OpenOptions::new().append(true).open(file(t)).unwrap().write_all(b"{\"ts\":17").unwrap();
        assert_eq!(got(t - 60, t), (1, false));
        post(&mut l, t);
        assert_eq!(got(t - 60, t), (2, true));
        // Bytes that are no text do not hide the rest of the day.
        let d = t + DAY;
        post(&mut l, d);
        OpenOptions::new().append(true).open(file(d)).unwrap().write_all(b"\xff\n").unwrap();
        post(&mut l, d);
        assert_eq!(got(d - 60, d), (2, true));
        // A whole day that cannot be opened (a link to itself: root may read any file).
        let d = d + DAY;
        symlink(file(d), file(d)).unwrap();
        post(&mut l, d + DAY);
        assert_eq!(got(d - 60, d + DAY), (1, true));
        assert_eq!(got(d + DAY - 60, d + DAY), (1, false), "that day is not asked for");
        // A refused record; the note goes with its day.
        let d = d + 2 * DAY;
        post(&mut l, d);
        l.lost(d);
        assert_eq!((got(d - 60, d), got(d - DAY, d - DAY)), ((1, true), (1, false)));
        l.prune(d + 91 * DAY);
        assert_eq!(files(&dir, ".lost"), []);
        fs::remove_dir_all(&root).unwrap();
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
            assert_eq!(read(&dir, 0, None, 10, device).lines.len(), n, "{device}");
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
        // Three records in each of these seconds, over three days; the clock was set back once.
        let seconds = [t - 2 * DAY, t - DAY - 5, t - DAY, t - 7, t - 1, t];
        for i in [0, 1, 2, 4, 3, 5] {
            let ts = seconds[i];
            let mut f = OpenOptions::new().create(true).append(true).open(dir.join(format!("{}.jsonl", date(ts)))).unwrap();
            for k in 0..3 {
                writeln!(f, "{}", json!({"ts": ts, "id": "a", "nonce": format!("{i}-{k}")})).unwrap();
            }
        }
        // Read from the second `since` to the second `until`, four at a time.
        let all = |since: u64, until: u64| {
            let (mut until, mut got) = (until, Vec::new());
            for _ in 0..20 {
                let page: Vec<Value> = read(&dir, since, Some(until), 4, "a").lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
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
        assert_eq!(read(&dir, t - 1, None, 10, "").lines.len(), 6);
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
        let Found { lines, cut, .. } = read(&dir, 0, None, READ_MAX, "");
        let size: usize = lines.iter().map(String::len).sum();
        assert!(cut && size <= READ_BYTES && size > READ_BYTES - 8000, "{cut} {size}");
        // The newest are kept, newest first: all of the last day, then the end of the day before.
        let v: Vec<Value> = lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!((v[0]["ts"].as_u64(), v[0]["conn_id"].as_u64()), (Some(t), Some(999)));
        assert_eq!((v[1000]["ts"].as_u64(), v[1000]["conn_id"].as_u64()), (Some(t - DAY), Some(999)));
        assert_eq!(read(&dir, 0, None, 100, ""), Found { lines: lines[..100].to_vec(), cut: false, lost: false });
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
