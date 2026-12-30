//! Pure helpers behind the publish flow: what changed between the live policy and the draft (in
//! plain words), the live effective values per profile with their source, relays the policy knows
//! but Tether Manage does not publish to, and the device list merged over every relay.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use tether_trust::policy::{self, Bundle, Feature, Kind, Layer, Rule, State};

#[derive(Serialize, Debug, PartialEq)]
pub struct Change {
    /// "Technician profile", "Customer profile", "Group <name>" or "Devices".
    pub scope: String,
    /// Feature label (English), when the change is about one feature.
    pub label: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    /// The whole change as one sentence.
    pub text: String,
    /// Security-relevant ([`risky`]): listed first and shown as a warning in the review.
    pub risk: bool,
    /// Changes where devices connect or which versions still work: the review needs an explicit tick before signing.
    pub confirm: bool,
    /// The devices (uuids) of a change that is the same for several.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<String>,
}

/// Features whose change a reviewer must not miss: where devices connect and take policy and
/// updates from, the version below which no session works, how sessions are approved and secured,
/// the agent and its enrolment grant, tunnels, elevation, recording uploads.
fn risky(id: &str) -> (bool, bool) {
    let confirm = matches!(id, "servers.list" | "settings.server" | "update.minimum-version");
    let risk = confirm
        || id.starts_with("security.")
        || id.starts_with("health.")
        || matches!(id, "update.channel" | "update.enabled" | "permission.tunnel" | "customer.elevate" | "connect.incoming" | "recording.upload-target" | "recording.upload-token");
    (risk, confirm)
}

fn shown(f: Option<&Feature>, v: &str) -> String {
    match (f.map(|f| f.kind), v) {
        (Some(Kind::Bool) | None, "Y") => "on".into(),
        (Some(Kind::Bool) | None, "N") => "off".into(),
        (_, "") => "empty".into(),
        _ => v.into(),
    }
}

/// A rule in plain words: "default", "on (best)", "locked to click", "off", "hidden".
pub fn rule_words(f: Option<&Feature>, r: Option<&Rule>) -> String {
    let Some(r) = r else { return "default".into() };
    let bool_ = f.map_or(false, |f| f.kind == Kind::Bool);
    let v = r.value.clone().unwrap_or_else(|| if bool_ { "Y".into() } else { f.map_or("", |f| f.default).into() });
    match r.state {
        State::On if bool_ && v == "Y" => "on".into(),
        State::On => format!("on ({}, user may change)", shown(f, &v)),
        State::Locked if bool_ => format!("locked {}", shown(f, &v)),
        State::Locked => format!("locked to {}", shown(f, &v)),
        State::Off => "off".into(),
        State::Hidden => "hidden".into(),
    }
}

fn layer_changes(scope: &str, from: &Layer, to: &Layer, out: &mut Vec<Change>) {
    let ids: BTreeSet<&String> = from.keys().chain(to.keys()).collect();
    for id in ids {
        let (a, b) = (from.get(id), to.get(id));
        if a == b {
            continue;
        }
        let f = policy::feature(id);
        let label = f.map_or(id.as_str(), |f| f.en).to_owned();
        let (fw, tw) = (rule_words(f, a), rule_words(f, b));
        let (risk, confirm) = risky(id);
        out.push(Change { scope: scope.into(), text: format!("{scope}: {label}: {fw} → {tw}"), label: Some(label), from: Some(fw), to: Some(tw), risk, confirm, devices: Vec::new() });
    }
}

fn profile_scope(p: &str) -> String {
    match p {
        policy::PROFILE_TECHNICIAN => "Technician profile".into(),
        policy::PROFILE_CUSTOMER => "Customer profile".into(),
        _ => format!("Profile {p}"),
    }
}

fn short(uuid: &str) -> &str {
    uuid.get(..8).unwrap_or(uuid)
}

/// Everything that differs between `live` (what devices get now; `None` = nothing published) and
/// `draft`. Serial and issue time are ignored.
pub fn changes(live: Option<&Bundle>, draft: &Bundle) -> Vec<Change> {
    let empty = Bundle::default();
    let live = live.unwrap_or(&empty);
    let none = Layer::new();
    let mut out = Vec::new();
    let profiles: BTreeSet<&String> = live.profiles.keys().chain(draft.profiles.keys()).collect();
    // Technician first, then customer, then anything else.
    let mut profiles: Vec<&String> = profiles.into_iter().collect();
    profiles.sort_by_key(|p| (p.as_str() != policy::PROFILE_TECHNICIAN, p.as_str() != policy::PROFILE_CUSTOMER, p.as_str().to_owned()));
    for p in profiles {
        layer_changes(&profile_scope(p), live.profiles.get(p).unwrap_or(&none), draft.profiles.get(p).unwrap_or(&none), &mut out);
    }
    let groups: BTreeSet<&String> = live.groups.keys().chain(draft.groups.keys()).collect();
    for g in groups {
        let scope = format!("Group {g}");
        match (live.groups.get(g), draft.groups.get(g)) {
            (None, Some(d)) => {
                out.push(Change { scope: scope.clone(), label: None, from: None, to: None, text: format!("{scope} created for {} devices", d.profile), risk: false, confirm: false, devices: Vec::new() });
                layer_changes(&scope, &none, &d.overrides, &mut out);
            }
            (Some(_), None) => out.push(Change { scope: scope.clone(), label: None, from: None, to: None, text: format!("{scope} deleted"), risk: false, confirm: false, devices: Vec::new() }),
            (Some(l), Some(d)) => {
                if l.profile != d.profile {
                    out.push(Change { scope: scope.clone(), label: None, from: Some(l.profile.clone()), to: Some(d.profile.clone()), text: format!("{scope} now targets {} devices (was {})", d.profile, l.profile), risk: false, confirm: false, devices: Vec::new() });
                }
                layer_changes(&scope, &l.overrides, &d.overrides, &mut out);
            }
            (None, None) => {}
        }
    }
    let devices: BTreeSet<&String> = live.assignments.keys().chain(draft.assignments.keys()).collect();
    // Many devices with the same move are one line with a list, or nobody reads the review.
    let mut moves: BTreeMap<(Option<&String>, Option<&String>), Vec<String>> = BTreeMap::new();
    for d in devices {
        let (a, b) = (live.assignments.get(d), draft.assignments.get(d));
        if a != b {
            moves.entry((a, b)).or_default().push(d.clone());
        }
    }
    for ((a, b), mut devices) in moves {
        let who = if let [one] = &devices[..] { format!("Device {}", short(one)) } else { format!("{} devices", devices.len()) };
        let what = match (a, b) {
            (Some(x), Some(y)) => format!("moved from group {x} to {y}"),
            (Some(g), None) => format!("removed from group {g}"),
            (_, g) => format!("added to group {}", g.map_or("", |g| g)),
        };
        if devices.len() == 1 {
            devices.clear();
        }
        out.push(Change { scope: "Devices".into(), label: None, from: a.cloned(), to: b.cloned(), text: format!("{who} {what}"), risk: false, confirm: false, devices });
    }
    // What a reviewer must not miss first (stable: the order within each part stays).
    out.sort_by_key(|c| !c.risk);
    out
}

#[derive(Serialize, Debug, PartialEq)]
pub struct EffRow {
    pub id: String,
    pub value: String,
    pub locked: bool,
    pub hidden: bool,
    /// "default" or "profile": which layer decides for a device without a group.
    pub source: &'static str,
}

/// What a device of `profile` without a group gets from `bundle` (`policy::resolve`), per feature.
pub fn effective_rows(bundle: Option<&Bundle>, profile: &str) -> Vec<EffRow> {
    let eff = policy::resolve(bundle, profile, "", None);
    let layer = bundle.and_then(|b| b.profiles.get(profile));
    eff.values
        .iter()
        .map(|(id, v)| EffRow {
            id: id.clone(),
            value: v.clone(),
            locked: eff.locked.contains(id),
            hidden: eff.hidden.contains(id),
            source: if layer.map_or(false, |l| l.contains_key(id)) { "profile" } else { "default" },
        })
        .collect()
}

/// Host of a `https://host[:port][/…]` relay address.
fn https_host(s: &str) -> String {
    let s = s.strip_prefix("https://").unwrap_or(s);
    s.split(['/', ':']).next().unwrap_or(s).to_ascii_lowercase()
}

/// Relay hosts named in a policy's `servers.list` (any profile or group, on or locked) that are not
/// in Tether Manage's own relay list: devices may use them, but publishes do not reach them.
pub fn unconfigured_hosts(servers: &[String], bundles: &[&Bundle]) -> Vec<String> {
    let mine: BTreeSet<String> = servers.iter().map(|s| https_host(s)).collect();
    let mut out = BTreeSet::new();
    for b in bundles {
        let layers = b.profiles.values().chain(b.groups.values().map(|g| &g.overrides));
        for l in layers {
            let Some(r) = l.get(policy::SERVERS_LIST) else { continue };
            if !matches!(r.state, State::On | State::Locked) {
                continue;
            }
            for e in policy::parse_servers(r.value.as_deref().unwrap_or("")).unwrap_or_default() {
                let h = policy::server_host(&e).to_ascii_lowercase();
                if !mine.contains(&h) {
                    out.insert(h);
                }
            }
        }
    }
    out.into_iter().collect()
}

/// Device lists of several relays merged by `uuid`, newest `last_seen` wins (a client heartbeats to
/// whichever relay it uses; docs/relay-ha.md). A row whose device signs its heartbeats (`key`) stays
/// ahead of an unsigned one from a relay that does not know that key, as long as the relays keep it.
/// The report about the access list (`access`) counts only when it is signed with the key of the row
/// that stays and no relay knows another key for the uuid: anybody can send one with an own key to a
/// relay that has not met the device. Else it is left out, as if the device had not reported. When
/// relays know different keys, the rest of the row may be made up too: `ids` then has every Tether ID
/// reported with a key.
pub fn merge_devices(lists: impl IntoIterator<Item = Vec<Value>>) -> Vec<Value> {
    let mut by: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for d in lists.into_iter().flatten() {
        if let Some(uuid) = d["uuid"].as_str() {
            by.entry(uuid.to_owned()).or_default().push(d);
        }
    }
    let key = |d: &Value| d["key"].as_str().unwrap_or_default().to_owned();
    let seen = |d: &Value| d["last_seen"].as_u64().unwrap_or(0);
    let rank = |d: &Value| seen(d) + if key(d).is_empty() { 0 } else { 7 * 86_400 };
    by.into_values()
        .filter_map(|rows| {
            let mut d = rows.iter().reduce(|a, b| if rank(b) > rank(a) { b } else { a })?.clone();
            let own = key(&d);
            let signed = || rows.iter().filter(|r| !key(r).is_empty());
            let rivals = signed().any(|r| key(r) != own);
            let one_key = !own.is_empty() && !rivals;
            // The process that lets sessions in reports by itself, maybe to another relay than the window.
            let access = rows.iter().filter(|r| one_key && key(r) == own).map(|r| &r["access"]).max_by_key(|a| seen(a)).cloned().unwrap_or_default();
            // 0: so far only that process was heard, the app itself not.
            let last = seen(&d).max(seen(&access)).max(seen(&d["access"]));
            if d["last_seen"] != last {
                d["last_seen"] = last.into();
            }
            if d["access"] != access {
                d["access"] = access;
            }
            if rivals {
                let ids: BTreeSet<&str> = signed().filter_map(|r| r["id"].as_str()).filter(|id| !id.is_empty()).collect();
                d["ids"] = ids.into_iter().collect();
            }
            Some(d)
        })
        .collect()
}

/// Where the bundle sets a minimum version: `(scope, profile, minimum, update channel)` as a device
/// of each profile and group gets them. A group that changes neither is left out.
pub fn minimums(b: &Bundle) -> Vec<(String, String, String, String)> {
    const PROBE: &str = "-";
    let of = |b: &Bundle, profile: &str| {
        let e = policy::resolve(Some(b), profile, PROBE, None);
        (e.get("update.minimum-version").trim().to_owned(), e.get("update.channel").to_owned())
    };
    let profiles = [policy::PROFILE_TECHNICIAN, policy::PROFILE_CUSTOMER].map(|p| (profile_scope(p), p.to_owned(), of(b, p)));
    let groups = b.groups.iter().filter_map(|(name, g)| {
        let mut one = b.clone();
        one.assignments.insert(PROBE.into(), name.clone());
        let got = of(&one, &g.profile);
        (got != of(b, &g.profile)).then(|| (format!("Group {name}"), g.profile.clone(), got))
    });
    profiles.into_iter().chain(groups).filter(|(_, _, (min, _))| !min.is_empty()).map(|(s, p, (min, ch))| (s, p, min, ch)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tether_trust::policy::Group;

    fn rule(state: State, v: Option<&str>) -> Rule {
        Rule { state, value: v.map(Into::into) }
    }

    #[test]
    fn minimum_versions_per_layer_need_a_tick() {
        assert_eq!(risky("update.minimum-version"), (true, true));
        let min = |v: &str| ("update.minimum-version".to_owned(), rule(State::Locked, Some(v)));
        let mut b = Bundle::default();
        assert!(minimums(&b).is_empty());
        b.profiles.insert("technician".into(), [min("0.7.0")].into());
        b.groups.insert("test".into(), Group { profile: "technician".into(), overrides: [("update.channel".to_owned(), rule(State::Locked, Some("test")))].into() });
        b.groups.insert("same".into(), Group { profile: "technician".into(), overrides: Layer::new() });
        b.groups.insert("quick".into(), Group { profile: "customer".into(), overrides: [min("0.8.0")].into() });
        let row = |s: &str, p: &str, m: &str, c: &str| (s.to_owned(), p.to_owned(), m.to_owned(), c.to_owned());
        assert_eq!(minimums(&b), [row("Technician profile", "technician", "0.7.0", "stable"), row("Group quick", "customer", "0.8.0", "stable"), row("Group test", "technician", "0.7.0", "test")]);
    }

    #[test]
    fn changes_in_plain_words() {
        let mut live = Bundle { serial: 4, ..Default::default() };
        live.profiles.insert("technician".into(), Layer::from([("permission.clipboard".into(), rule(State::Off, None))]));
        live.groups.insert("old".into(), Group { profile: "technician".into(), overrides: Layer::new() });
        live.assignments.insert("aaaaaaaa-1111".into(), "old".into());
        let mut draft = Bundle { serial: 9, issued_at: 5, ..Default::default() };
        draft.profiles.insert(
            "technician".into(),
            Layer::from([
                ("permission.clipboard".into(), rule(State::On, None)),
                ("video.quality".into(), rule(State::Locked, Some("best"))),
            ]),
        );
        draft.profiles.insert("customer".into(), Layer::from([("security.approve-mode".into(), rule(State::On, Some("click")))]));
        draft.groups.insert("desk".into(), Group { profile: "customer".into(), overrides: Layer::from([("connect.chat".into(), rule(State::Hidden, None))]) });
        draft.assignments.insert("aaaaaaaa-1111".into(), "desk".into());
        draft.groups.get_mut("desk").unwrap().overrides.insert("servers.list".into(), rule(State::Locked, Some("evil.example.com")));
        let all = changes(Some(&live), &draft);
        // Security-relevant first, marked; where devices connect also needs the tick.
        assert_eq!(all.iter().map(|c| (c.risk, c.confirm)).take(3).collect::<Vec<_>>(), [(true, false), (true, true), (false, false)]);
        assert!(all.iter().skip(2).all(|c| !c.risk));
        let texts: Vec<String> = all.into_iter().map(|c| c.text).collect();
        assert_eq!(
            texts,
            [
                "Customer profile: How incoming sessions are approved: default → on (click, user may change)",
                "Group desk: Additional relay servers (host names or wss:// URLs, comma-separated): default → locked to evil.example.com",
                "Technician profile: Allow clipboard sync: off → on",
                "Technician profile: Default image quality: default → locked to best",
                "Group desk created for customer devices",
                "Group desk: Chat in sessions: default → hidden",
                "Group old deleted",
                "Device aaaaaaaa moved from group old to desk",
            ]
        );
        // Serial and time alone are no change; nothing published = compare with an empty bundle.
        assert!(changes(Some(&draft), &Bundle { serial: 1, ..draft.clone() }).is_empty());
        assert_eq!(changes(None, &draft).len(), 7);
        assert!(changes(None, &Bundle::default()).is_empty());
    }

    #[test]
    fn many_devices_are_one_change() {
        let live = Bundle { assignments: [("away".to_owned(), "desk".to_owned())].into(), ..Default::default() };
        let mut draft = Bundle::default();
        draft.assignments.extend((0..500).map(|i| (format!("device-{i:03}"), "desk".to_owned())));
        let all = changes(Some(&live), &draft);
        assert_eq!(all.iter().map(|c| (c.text.as_str(), c.devices.len())).collect::<Vec<_>>(), [("500 devices added to group desk", 500), ("Device away removed from group desk", 0)]);
        assert_eq!(all[0].devices[499], "device-499");
    }

    #[test]
    fn effective_rows_have_sources() {
        let mut b = Bundle::default();
        b.profiles.insert("customer".into(), Layer::from([("connect.chat".into(), rule(State::Hidden, None))]));
        let rows = effective_rows(Some(&b), "customer");
        let chat = rows.iter().find(|r| r.id == "connect.chat").unwrap();
        assert_eq!((chat.value.as_str(), chat.locked, chat.hidden, chat.source), ("N", true, true, "profile"));
        let t = rows.iter().find(|r| r.id == "customer.title").unwrap();
        assert_eq!((t.value.as_str(), t.locked, t.source), ("Tether Support", false, "default"));
        // Technician-only features are not part of the customer view.
        assert!(rows.iter().all(|r| r.id != "recording.mode"));
        assert!(effective_rows(None, "technician").iter().all(|r| r.source == "default"));
    }

    #[test]
    fn relays_known_to_the_policy_but_not_configured() {
        let mut b = Bundle::default();
        b.profiles.insert("technician".into(), Layer::from([(policy::SERVERS_LIST.into(), rule(State::Locked, Some("relay1.example.com, Relay2.example.com")))]));
        b.groups.insert("g".into(), Group { profile: "customer".into(), overrides: Layer::from([(policy::SERVERS_LIST.into(), rule(State::On, Some("wss://relay3.example.com/ws/id")))]) });
        let one = vec!["https://relay1.example.com".to_owned()];
        assert_eq!(unconfigured_hosts(&one, &[&b]), ["relay2.example.com", "relay3.example.com"]);
        let all = vec!["https://relay1.example.com".into(), "https://relay2.example.com/".into(), "https://relay3.example.com:443".into()];
        assert!(unconfigured_hosts(&all, &[&b]).is_empty());
        // An off/hidden server list adds nothing.
        b.profiles.get_mut("technician").unwrap().get_mut(policy::SERVERS_LIST).unwrap().state = State::Off;
        b.groups.clear();
        assert!(unconfigured_hosts(&one, &[&b]).is_empty());
    }

    #[test]
    fn devices_merge_by_uuid_newest_wins() {
        let a = vec![json!({"uuid":"u1","last_seen":10,"serial":3}), json!({"uuid":"u2","last_seen":50})];
        let b = vec![json!({"uuid":"u1","last_seen":20,"serial":4}), json!({"last_seen":99})];
        let m = merge_devices([a, b]);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0]["serial"], 4);
        assert_eq!(m[1]["uuid"], "u2");
        let signed = || vec![json!({"uuid":"u1","last_seen":10,"key":"k","id":"real"})];
        let made_up = |at: u64| vec![json!({"uuid":"u1","last_seen":at,"id":"other"})];
        assert_eq!(merge_devices([signed(), made_up(99)])[0]["id"], "real");
        assert_eq!(merge_devices([signed(), made_up(10 + 8 * 86_400)])[0]["id"], "other");
        // The window and the hosting process report to different relays, in either order.
        let window = || vec![json!({"uuid":"u1","key":"k","last_seen":100,"version":"1.0.0","access":{"serial":2,"mode":"off","last_seen":5}})];
        let host = || vec![json!({"uuid":"u1","key":"k","last_seen":0,"version":"1.0.0","access":{"serial":3,"mode":"accept","last_seen":90}})];
        for m in [merge_devices([window(), host()]), merge_devices([host(), window()])] {
            assert_eq!((m[0]["last_seen"].as_u64(), m[0]["access"]["serial"].as_u64()), (Some(100), Some(3)));
        }
        assert_eq!(merge_devices([host()])[0]["last_seen"], 90);
        assert!(merge_devices([signed(), signed()])[0].get("access").is_none());
    }

    /// A leaving technician knows the uuids and tells a relay that has not met the computer that it
    /// is strict: it must stay on the list of computers whose password has to be changed.
    #[test]
    fn a_report_with_another_key_or_none_does_not_count() {
        let row = |key: &str, mode: &str, seen: u64| vec![json!({"uuid":"u1","key":key,"version":"1.0.0","last_seen":seen,"access":{"serial":3,"mode":mode,"last_seen":seen}})];
        for lists in [[row("k1", "off", 90), row("k2", "required", 95)], [row("k2", "required", 95), row("k1", "off", 90)], [row("k1", "off", 95), row("k2", "required", 90)]] {
            let m = merge_devices(lists);
            assert_eq!((m.len(), &m[0]["access"], &m[0]["last_seen"]), (1, &Value::Null, &json!(95)));
        }
        assert_eq!(merge_devices([row("k1", "off", 90), row("", "required", 95)])[0]["access"]["mode"], "off");
        assert_eq!(merge_devices([row("k1", "off", 90), row("", "required", 90 + 8 * 86_400)])[0]["access"], Value::Null);
        assert_eq!(merge_devices([row("", "required", 90)])[0]["access"], Value::Null, "nobody signed it");
        assert_eq!(merge_devices([row("k1", "off", 90), row("k1", "accept", 95)])[0]["access"]["mode"], "accept");
    }

    /// Their row may be the newer one: the computer's real ID must still be there to read.
    #[test]
    fn every_id_is_shown_when_relays_know_different_keys() {
        let row = |key: &str, id: &str, seen: u64| vec![json!({"uuid":"u1","key":key,"id":id,"last_seen":seen})];
        for lists in [[row("k1", "real", 90), row("k2", "made up", 95)], [row("k2", "made up", 95), row("k1", "real", 90)]] {
            assert_eq!(merge_devices(lists)[0]["ids"], json!(["made up", "real"]));
        }
        assert_eq!(merge_devices([row("k1", "real", 90), row("k2", "", 95)])[0]["ids"], json!(["real"]));
        assert_eq!(merge_devices([row("k1", "real", 90), row("", "made up", 90 + 8 * 86_400)])[0]["ids"], json!(["real"]));
        for lists in [[row("k1", "real", 90), row("k1", "new", 95)], [row("k1", "real", 90), row("", "made up", 95)]] {
            assert!(merge_devices(lists)[0].get("ids").is_none());
        }
    }
}
