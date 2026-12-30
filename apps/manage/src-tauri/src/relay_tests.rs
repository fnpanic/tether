//! Against stand-ins of the relays: admin key rotation, relays that are behind, the CDN's list.

use super::*;
use std::sync::Arc;

pub(crate) type Files = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

/// A relay that keeps what is put on it: documents and release files under the path they are read
/// from, custom apps as tether-api lists them. `GET`/`HEAD` of anything else: 404. `/no-listing`
/// makes the file list fail, `/held` holds the paths it marks as held.
pub(crate) fn relay() -> (String, Files) {
    let files = Files::default();
    let f = files.clone();
    let (server, _) = api::tests::fake_relay(move |method, path, body| {
        let mut f = f.lock().unwrap();
        let stored = match path {
            "/api/admin/policy" => "/api/policy".to_owned(),
            "/api/admin/access" => "/api/access".into(),
            "/api/admin/download-page" => "/page".into(),
            p => p.replacen("/api/admin/release/", "/download/", 1),
        };
        // `/down` and `/old` name a path whose writes fail, or that an older relay does not have.
        let is = |mark: &str| f.get(mark).is_some_and(|p| p == path.as_bytes());
        match method {
            "PUT" if is("/down") => (500, Vec::new()),
            "PUT" if is("/old") => (404, Vec::new()),
            "PUT" => {
                let mut b = body.to_vec();
                if path.starts_with("/api/admin/custom/") {
                    let v: Value = serde_json::from_slice(body).unwrap();
                    let doc: envelope::Signed = serde_json::from_value(v["profile"].clone()).unwrap();
                    use base64::Engine;
                    let p: Value = serde_json::from_slice(&base64::engine::general_purpose::STANDARD.decode(doc.payload).unwrap()).unwrap();
                    b = json!({"id": p["id"], "name": p["name"], "token": v["token"], "expires": v["expires"], "channel": v["channel"], "created": api::now(), "downloads": 1, "last_download": null}).to_string().into_bytes();
                }
                f.insert(stored, b);
                (204, Vec::new())
            }
            "DELETE" => (if f.remove(&stored).is_some() { 204 } else { 404 }, Vec::new()),
            "HEAD" => (if f.contains_key(path) { 200 } else { 404 }, Vec::new()),
            // The last proposal put, as tether-api lists it.
            _ if path.starts_with("/api/admin/proposals/") => {
                let live = f.get(if path.ends_with("policy") { "/api/policy" } else { "/api/admin/team" }).map(|b| proposals::sha256_hex(b));
                let p: Vec<Value> = f.get(path).map(|b| serde_json::from_slice(b).unwrap()).into_iter().collect();
                (200, json!({"live": live, "proposals": p}).to_string().into_bytes())
            }
            _ if path == "/api/admin/status" => (200, b"{}".to_vec()),
            _ if path == "/api/admin/custom" => {
                let rows: Vec<Value> = f.iter().filter(|(k, _)| k.starts_with("/api/admin/custom/")).map(|(_, v)| serde_json::from_slice(v).unwrap()).collect();
                (200, serde_json::to_vec(&rows).unwrap())
            }
            _ if path == "/api/admin/releases" && f.contains_key("/no-listing") => (500, Vec::new()),
            _ if path == "/api/admin/releases" => {
                let held = f.get("/held").map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
                let rows: Vec<Value> = f.keys().filter_map(|k| k.strip_prefix("/download/")?.split_once('/')).map(|(c, p)| json!({"channel": c, "path": p, "held": held.lines().any(|h| h == p)})).collect();
                (200, serde_json::to_vec(&rows).unwrap())
            }
            _ => f.get(path).map_or((404, Vec::new()), |b| (200, b.clone())),
        }
    });
    (server, files)
}

pub(crate) fn app(name: &str, relays: &[&String]) -> App {
    let dir = std::env::temp_dir().join(format!("tether-manage-relays-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let app = App { dir, keys: Mutex::new(Some(Keys::generate().unwrap())), diag: Mutex::new(None) };
    set_relays(&app, &relays.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(","));
    app
}

pub(crate) fn put(files: &Files, path: &str, b: impl Into<Vec<u8>>) {
    files.lock().unwrap().insert(path.into(), b.into());
}

pub(crate) fn run<T>(f: impl std::future::Future<Output = T>) -> T {
    async_runtime::block_on(f)
}

/// A key holder's Tether Manage for scripts/test-manage-service.sh: does what `ASK` says with the
/// functions behind Review and Sign and publish, with a vault of its own in the folder `KEY_HOLDER`,
/// and prints the answer as one JSON line.
#[cfg(feature = "service")]
#[test]
#[ignore = "a part of scripts/test-manage-service.sh"]
fn key_holder() {
    const PASSPHRASE: &str = "only for this test";
    let dir = PathBuf::from(std::env::var("KEY_HOLDER").unwrap());
    let a = App { dir, keys: Mutex::new(None), diag: Mutex::new(None) };
    let vault = fs::read(a.path("keys.json")).ok();
    let keys = vault.as_ref().map_or_else(Keys::generate, |v| Keys::open(v, PASSPHRASE)).unwrap();
    if vault.is_none() {
        a.write("keys.json", &keys.seal(PASSPHRASE).unwrap()).unwrap();
    }
    *a.keys.lock().unwrap() = Some(keys);
    set_relays(&a, &std::env::var("RELAYS").unwrap());
    let ask: Value = serde_json::from_str(&std::env::var("ASK").unwrap()).unwrap();
    let done: R<Value> = run(async {
        match ask["do"].as_str().unwrap() {
            "key" => Ok(json!(tether_trust::key_to_b64(&a.own_key().unwrap()))),
            // The Team page: exactly these key entries, each with its Tether Manage roles.
            "team" => {
                let seen: TeamDoc = serde_json::from_value(load_team(&a).await?["doc"].take()).map_err(err)?;
                let entry = |m: &Value| TeamMember { name: m["name"].as_str().unwrap().into(), key: m["key"].as_str().unwrap().into(), write: false, audit: false, sbom: false, agent: false, customers: vec![], service: false, manage: serde_json::from_value(m["manage"].clone()).unwrap() };
                let members = ask["members"].as_array().unwrap().iter().map(entry).collect();
                publish_team(&a, TeamDoc { members, ..seen.clone() }, None, vec![seen]).await
            }
            // The Policy page: the proposal with this note, else an empty policy; then it is removed.
            "policy" => {
                let live = load_live(&a).await?["bundle"].take();
                let list = proposals::list(&a, "policy").await?;
                let one = list["proposals"].as_array().unwrap().iter().find(|p| p["note"] == ask["note"]);
                let doc = one.map_or_else(|| Ok(Bundle::default()), |p| serde_json::from_value(p["doc"].clone())).map_err(err)?;
                let out = publish(&a, doc, None, serde_json::from_value(live).ok().into_iter().collect()).await?;
                if let Some(p) = one {
                    proposals::delete(&a, "policy", &serde_json::from_value(p["ids"].clone()).unwrap(), false).await?;
                }
                Ok(json!({"from": one.map(|p| &p["author"]["name"]), "stale": one.map(|p| &p["stale"]), "relays": out["relays"]}))
            }
            what => Err(format!("not known: {what}")),
        }
    });
    println!("\n{}", done.unwrap());
}

fn signed(doc: &impl Serialize, key: &SigningKey) -> Vec<u8> {
    serde_json::to_vec(&envelope::sign(&serde_json::to_vec(doc).unwrap(), key)).unwrap()
}

/// After an admin key rotation the relays still serve what the previous key signed: it is read,
/// marked, and the next publish goes on from it, signed by the vault. Only for listed keys.
#[test]
fn a_rotated_admin_key_goes_on_from_what_the_previous_one_signed() {
    let old = tether_trust::generate_key();
    let old_pub = tether_trust::key_to_b64(&old.verifying_key());
    let (r, files) = relay();
    let a = app("rotation", &[&r]);
    let member = TeamMember { name: "Anna".into(), key: tether_trust::key_to_b64(&tether_trust::generate_key().verifying_key()), write: true, audit: false, sbom: true, agent: true, customers: vec!["*".into()], service: false, manage: Vec::new() };
    let team = TeamDoc { serial: 7, oidc: None, roles: BTreeMap::new(), deny: Vec::new(), oidc_only: false, members: vec![member] };
    put(&files, "/api/policy", signed(&Bundle { serial: 40, ..Bundle::default() }, &old));
    put(&files, "/api/admin/team", team_upload(&team, &old).unwrap());
    let list = KeyList { serial: 3, issued_at: 1, keys: vec![ServerKey { key: old_pub.clone(), not_before: 0, expires: 0 }] };
    put(&files, "/api/server-keys", signed(&list, &old));

    // Not a key the apps trust: as before, nothing of it counts.
    let l = run(load_live(&a)).unwrap();
    assert_eq!((&l["serial"], &l["previous_key"]), (&Value::Null, &json!(false)));
    assert!(run(load_team(&a)).unwrap_err().contains("not signed by this app's admin key"));

    TEST_ADMIN_KEYS.with(|k| *k.borrow_mut() = old_pub);
    let l = run(load_live(&a)).unwrap();
    assert_eq!((&l["serial"], &l["previous_key"]), (&json!(40), &json!(true)));
    let seen: Bundle = serde_json::from_value(l["bundle"].clone()).unwrap();
    assert!(run(publish(&a, seen.clone(), None, vec![])).is_err(), "the live one was not reviewed");
    assert_eq!(run(publish(&a, seen.clone(), None, vec![seen])).unwrap()["serial"], 41);
    let l = run(load_live(&a)).unwrap();
    assert_eq!((&l["serial"], &l["previous_key"]), (&json!(41), &json!(false)), "signed by the vault now");

    let t = run(load_team(&a)).unwrap();
    assert_eq!((&t["doc"]["serial"], &t["previous_key"]), (&json!(7), &json!(true)));
    let doc: TeamDoc = serde_json::from_value(t["doc"].clone()).unwrap();
    assert_eq!(run(publish_team(&a, doc.clone(), None, vec![doc])).unwrap()["serial"], 8);
    assert_eq!(run(load_team(&a)).unwrap()["previous_key"], json!(false));

    let k = run(live_server_keys(&r, &a.verify_keys()));
    assert_eq!((verified_serial(&k), &k["previous_key"]), (Some(3), &json!(true)));
}

/// A proposal names what its draft was started from: a publish between the start of the draft and
/// Propose makes it stale, and so does not knowing what it was started from.
#[test]
fn a_proposal_is_stale_when_something_was_published_after_its_draft_was_started() {
    let (r, _) = relay();
    let a = app("draft-base", &[&r]);
    let publish = |deny: &str| {
        let group = tether_trust::policy::Group { profile: "customer".into(), overrides: Default::default() };
        let b = Bundle { groups: BTreeMap::from([(deny.to_owned(), group)]), ..Bundle::default() };
        let seen: Vec<Bundle> = serde_json::from_value(json!([run(load_live(&a)).unwrap()["bundle"]])).unwrap_or_default();
        let drafts = [DRAFT, DRAFT_BASE].map(|f| (f, fs::read(a.path(f)).ok()));
        let hash = run(super::publish(&a, b, None, seen)).unwrap()["hash"].clone();
        assert_eq!(run(load_draft(&a, false)).unwrap().1, hash, "the published one is the new base");
        // Another PC published: this one's draft stays.
        for (f, was) in drafts {
            match was {
                Some(b) => a.write(f, &b).unwrap(),
                None => fs::remove_file(a.path(f)).unwrap(),
            }
        }
    };
    let stale = |kind: &str, doc: &Value, base: &str| {
        run(proposals::put(&a, kind, doc, "", base)).unwrap();
        let l = run(proposals::list(&a, kind)).unwrap();
        assert_eq!(l["proposals"][0]["base"], json!(base), "what Review and a new proposal go on from");
        l["proposals"][0]["stale"] == json!([r])
    };
    publish("one");
    let (draft, base) = run(load_draft(&a, false)).unwrap();
    assert_eq!(json!(base), run(load_live(&a)).unwrap()["hash"]);
    save_draft(&a, &draft, &base).unwrap();
    let doc = json!(draft);
    assert!(!stale("policy", &doc, &run(load_draft(&a, false)).unwrap().1));
    publish("two");
    assert!(stale("policy", &doc, &run(load_draft(&a, false)).unwrap().1), "it would undo group two");
    // An earlier version's draft has no base, or changed the draft beside the base: kept, stale.
    save_draft(&a, &draft, run(load_live(&a)).unwrap()["hash"].as_str().unwrap()).unwrap();
    assert!(!stale("policy", &doc, &run(load_draft(&a, false)).unwrap().1));
    a.write(DRAFT, &serde_json::to_vec(&draft).unwrap()).unwrap();
    let changed = run(load_draft(&a, false)).unwrap();
    fs::remove_file(a.path(DRAFT_BASE)).unwrap();
    assert_eq!((&changed, &run(load_draft(&a, false)).unwrap()), (&(draft, String::new()), &changed));
    assert!(stale("policy", &doc, &changed.1));

    let mut team = TeamDoc { serial: 0, oidc: None, roles: BTreeMap::new(), deny: Vec::new(), oidc_only: false, members: Vec::new() };
    let key = a.admin_key().unwrap();
    run(a.fan_out("PUT", "/api/admin/team", team_upload(&TeamDoc { serial: 1, ..team.clone() }, &key).unwrap(), "application/json"));
    let started = run(load_team(&a)).unwrap();
    let base = started["base"].as_str().unwrap();
    assert!(!stale("team", &started["doc"], base));
    team.deny.push("00000000-0000-0000-0000-000000000001".into());
    run(publish_team(&a, team, None, vec![serde_json::from_value(started["doc"].clone()).unwrap()])).unwrap();
    assert!(stale("team", &started["doc"], base), "it would undo the deny list");
}

#[test]
fn the_passphrase_changes_and_the_vault_stays() {
    let a = app("passphrase", &[]);
    let public = a.keys.lock().unwrap().as_mut().unwrap().add_server_key();
    let sealed = a.keys.lock().unwrap().as_ref().unwrap().seal("the old one").unwrap();
    a.write("keys.json", &sealed).unwrap();
    let on_disk = || fs::read(a.path("keys.json")).unwrap();
    assert!(reseal(&a, "wrong", "the new one", |_| ()).is_err());
    assert!(reseal(&a, "the old one", "short", |_| ()).is_err());
    assert!(on_disk() == sealed, "nothing was written");
    reseal(&a, "the old one", "the new one", |_| ()).unwrap();
    assert!(Keys::open(&on_disk(), "the old one").is_err());
    let k = Keys::open(&on_disk(), "the new one").unwrap();
    assert_eq!((k.admin.verifying_key(), k.server_pubs()), (a.own_key().unwrap(), vec![public]));
    // Another vault was unlocked since: its file is not replaced.
    *a.keys.lock().unwrap() = Some(Keys::generate().unwrap());
    assert!(reseal(&a, "the new one", "a third one", |_| ()).unwrap_err().contains("not the one that is unlocked"));
}

/// A new installation has no relay until the administrator adds one; a settings file that cannot
/// be read stops everything that needs a relay instead of falling back to another list.
#[cfg(feature = "desktop")]
#[test]
fn no_relay_before_one_is_added() {
    let a = app("no-relay", &[]);
    fs::remove_file(a.path("settings.json")).unwrap();
    assert!(a.servers().is_empty());
    assert_eq!(run(load_draft(&a, false)).unwrap_err(), NO_RELAY, "an empty draft would delete the policy");
    assert_eq!(run(load_live(&a)).unwrap_err(), NO_RELAY);
    assert_eq!(run(a.call("GET", "/api/admin/devices", Vec::new(), "")).unwrap_err(), NO_RELAY);
    assert_eq!(run(publish(&a, Bundle::default(), None, vec![])).unwrap_err(), NO_RELAY);
    assert_eq!(none_ok(&[]).unwrap(), NO_RELAY);
    // A new vault says so in the settings: a list built into this app is for older vaults only.
    a.start_without_relays().unwrap();
    assert_eq!(read_settings(&a.dir).unwrap()["server"], "");
    assert_eq!(build_relays("relay.example.com, wss://k.example.com/ws/id,"), "https://relay.example.com,https://k.example.com");
    for bad in [&b"{\"server\": \"https://a.exa"[..], b"[]", b""] {
        fs::write(a.path("settings.json"), bad).unwrap();
        assert!(a.servers().is_empty());
        assert!(a.relays().unwrap_err().contains("settings.json could not be read"));
        assert!(a.start_without_relays().is_err() && fs::read(a.path("settings.json")).unwrap() == bad, "not overwritten");
    }
}

fn index(channel: &str, entries: &[(&str, &str, &str, &[u8], &str, bool)], key: &SigningKey) -> Vec<u8> {
    let releases: serde_json::Map<String, Value> = entries.iter().map(|(k, version, file, data, cdn, halted)| {
        let urls: Vec<String> = [cdn.to_string(), "https://{relay}/download".into()].iter().filter(|b| !b.is_empty()).map(|b| format!("{b}/{channel}/{k}/{file}")).collect();
        (k.to_string(), json!({"version": version, "file": file, "size": data.len(), "sha256": tether_trust::release::sha256_hex(data), "signature": "U0lH", "urls": urls, "rollout": {"start": 0, "steps": [[0, 100]]}, "halted": halted}))
    }).collect();
    signed(&json!({"type": "tether-releases/1", "channel": channel, "serial": 5, "issued": 1, "expires": 2_000_000_000u64, "releases": releases}), key)
}

/// A deploy replaces everything the CDN holds: what the signed indexes name there is kept even when
/// this PC's list does not know it.
#[test]
fn the_cdn_keeps_what_another_pc_published() {
    let (r, files) = relay();
    let a = app("cdn", &[&r]);
    let key = a.admin_key().unwrap();
    let base = "https://dl.example.com";
    put(&files, "/download/stable/releases.json", index("stable", &[
        ("customer/windows-x86_64", "0.7.1", "TetherQS-0.7.1.exe", b"qs", base, false),
        ("technician/windows-x86_64", "0.7.1", "Tether_0.7.1_x64-setup.exe", b"setup", base, false),
        ("customer/darwin-universal", "0.7.1", "TetherQS-0.7.1-universal.zip", b"zip", "", false),
    ], &key));
    put(&files, "/download/stable/customer/windows-x86_64/TetherQS-0.7.1.exe", "qs");
    put(&files, "/download/stable/technician/windows-x86_64/Tether_0.7.1_x64-setup.exe", "other bytes");
    let mut next = cdn::next_assets(&cdn::Assets::new(), "beta/customer/windows-x86_64", "0.7.2", &[("/beta/customer/windows-x86_64/TetherQS-0.7.2.exe".into(), b"new")]).unwrap();
    let _one = api::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let adopt = |next: &mut cdn::Assets| run(cdn_adopt(&a, &[r.clone()], &Dead::default(), base, next));
    // What the CDN holds cannot be learned: no deploy, which would replace it.
    put(&files, "/no-listing", "");
    assert!(adopt(&mut next).unwrap_err().contains("could not check"));
    files.lock().unwrap().remove("/no-listing");
    let warnings = adopt(&mut next).unwrap();
    let paths: Vec<&String> = next.keys().collect();
    assert_eq!(paths, ["/beta/customer/windows-x86_64/TetherQS-0.7.2.exe", "/stable/customer/windows-x86_64/TetherQS-0.7.1.exe"]);
    assert_eq!(next[paths[1]], cdn::Asset { hash: cdn::asset_hash(b"qs", paths[1]), size: 2, group: "stable/customer/windows-x86_64".into(), version: "0.7.1".into() });
    assert!(warnings.len() == 1 && warnings[0].contains("Tether_0.7.1_x64-setup.exe is no longer on the CDN"), "{warnings:?}");
}

/// The Standard page offers the version before a halted one, if every relay still has it.
#[test]
fn the_page_offers_the_version_before_a_halted_one() {
    let ((r1, f1), (r2, f2)) = (relay(), relay());
    let a = app("halted-page", &[&r1, &r2]);
    let key = a.admin_key().unwrap();
    let dir = "/download/stable/customer/windows-x86_64";
    for f in [&f1, &f2] {
        put(f, "/download/stable/releases.json", index("stable", &[("customer/windows-x86_64", "2.0.0", "TetherQS-2.0.0.exe", b"2", "", true)], &key));
        put(f, &format!("{dir}/latest.json"), r#"{"version":"2.0.0","platforms":{"windows-x86_64":{"url":"https://r/TetherQS-2.0.0.exe"}}}"#);
        for v in ["1.8.0", "2.0.0", "2.1.0"] {
            put(f, &format!("{dir}/TetherQS-{v}.exe"), v);
        }
    }
    put(&f1, &format!("{dir}/TetherQS-1.9.0.exe"), "1.9.0");
    let page = || run(render_page(&a, "T", "", false, true, &None));
    let html = page().unwrap();
    assert!(html.contains("TetherQS-1.8.0.exe") && !html.contains("TetherQS-1.9.0.exe") && !html.contains("TetherQS-2."), "{html}");
    // One the relay holds back (it was halted itself) is not offered, although it is the newest.
    for f in [&f1, &f2] {
        put(f, &format!("{dir}/TetherQS-1.8.5.exe"), "bad");
        put(f, "/held", "customer/windows-x86_64/TetherQS-1.8.5.exe");
    }
    let html = page().unwrap();
    assert!(html.contains("TetherQS-1.8.0.exe") && !html.contains("TetherQS-1.8.5.exe"), "{html}");
    f2.lock().unwrap().remove(&format!("{dir}/TetherQS-1.8.0.exe"));
    assert!(page().unwrap_err().contains("halted"));
}

/// A relay that lacks a file the page links keeps the page it has.
#[test]
fn the_page_goes_only_where_its_files_are() {
    let ((r1, f1), (r2, f2)) = (relay(), relay());
    let a = app("page-links", &[&r1, &r2]);
    let (file, other) = ("/download/stable/customer/windows-x86_64/TetherQS-1.0.0.exe", "/download/stable/technician/darwin-universal/Tether_1.0.0_universal.dmg");
    let html = format!("<a href=\"{file}?x=1\">a</a> <a href='{r1}{other}#top'>b</a> <a data-exe={file}>c</a> <a href=\"https://elsewhere.example{file}2\">d</a> see /download/ too");
    assert_eq!(page_links(&html, &a.servers()), [file, other]);
    for (f, p) in [(&f1, file), (&f1, other), (&f2, file)] {
        put(f, p, "x");
    }
    let out = run(publish_page(&a, html.clone(), None)).unwrap();
    assert!(out.iter().find(|r| r.server == r1).unwrap().ok);
    let e = out.iter().find(|r| r.server == r2).unwrap().error.clone().unwrap();
    assert!(e.contains(&format!("lacks {other}")) && e.contains("page was not updated there"), "{e}");
    assert!(f1.lock().unwrap().contains_key("/page") && !f2.lock().unwrap().contains_key("/page"));
    f1.lock().unwrap().remove(file);
    assert!(run(publish_page(&a, html, None)).is_err(), "no relay has every file");
}

/// A link that works on one relay only: the list says which relay is behind, its link points to
/// one that has it, and "Bring up to date" repeats the same link or the revoke.
#[test]
fn a_custom_app_that_a_relay_missed_is_brought_up_to_date() {
    let ((r1, f1), (r2, f2)) = (relay(), relay());
    let a = app("custom-behind", &[&r1, &r2]);
    let (id, path) = ("acme", "/api/admin/custom/acme");
    let profile = CustomProfile { id: id.into(), name: "ACME".into(), accent: "#112233".into(), welcome: String::new(), logo_png: String::new(), layer: Layer::new(), issued_at: api::now(), ..Default::default() };
    let local = CustomLocal { profile, token: custom::new_token(), expires: api::now() + 86_400, channel: "stable".into(), revoked: false };
    a.write("custom/acme.json", &serde_json::to_vec(&local).unwrap()).unwrap();
    let row = |token: &str, created: u64| json!({"id": id, "name": "ACME", "token": token, "expires": local.expires, "channel": "stable", "created": created, "downloads": 2, "last_download": 5}).to_string();
    let old = custom::new_token();
    put(&f1, path, row(&old, 1));
    put(&f2, path, row(&local.token, 1));
    let list = || run(list_custom(&a, &None)).unwrap();
    let state = |v: &Value| v["relays"].as_array().unwrap().iter().map(|r| r["state"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let l = list();
    assert_eq!((l.len(), state(&l[0]), &l[0]["behind"]), (1, vec!["old-link".to_owned(), "ok".into()], &json!([r1])));
    assert_eq!((l[0]["link"].as_str().unwrap(), &l[0]["downloads"]), (format!("{r2}/q/{}", local.token).as_str(), &json!(2)));
    assert!(run(sync_custom(&a, id)).unwrap().iter().all(|r| r.ok));
    let l = list();
    assert_eq!((state(&l[0]), &l[0]["downloads"]), (vec!["ok".to_owned(), "ok".into()], &json!(3)));
    assert!(run(sync_custom(&a, id)).is_err(), "nothing is behind");

    // Another PC made a new link since: this PC's copy is the old one and is not put back.
    let newer = custom::new_token();
    put(&f1, path, row(&newer, api::now() + 60));
    let l = list();
    assert_eq!((l[0]["token"].as_str().unwrap(), &l[0]["behind"]), (newer.as_str(), &json!([])));
    assert!(run(sync_custom(&a, id)).is_err());
    put(&f1, path, row(&local.token, 1));

    // A revoke that reached no relay changes nothing: the link works, the app stays editable.
    let gone = "http://127.0.0.1:9";
    set_relays(&a, gone);
    assert!(run(revoke_custom(&a, id)).is_err() && !a.custom_local(id).unwrap().revoked);

    // One that reached one relay only is repeated, not undone.
    set_relays(&a, &format!("{r1},{gone}"));
    assert!(run(revoke_custom(&a, id)).unwrap().iter().any(|r| !r.ok));
    assert!(a.custom_local(id).unwrap().revoked);
    set_relays(&a, &format!("{r1},{r2}"));
    let l = list();
    assert_eq!((state(&l[0]), l[0]["status"].as_str().unwrap()), (vec!["ok".to_owned(), "still-active".into()], "revoked"));
    assert!(run(sync_custom(&a, id)).unwrap().iter().any(|r| r.ok));
    assert!(list().is_empty() && a.custom_local(id).is_none() && f2.lock().unwrap().is_empty());
}
