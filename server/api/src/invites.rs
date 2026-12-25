//! Invitation links (docs/invitations.md, docs/api.md "Invitations"): a team member's Tether makes
//! a code and registers its hash here; the customer opens `/q/i#<code>`, and the first TetherQS that
//! reports in with the code, signed with its Tether ID's key, takes the invitation. The member then
//! sees that computer's name and ID and connects as with any ID: an invitation gives no right.
//! `invites.json` holds only hashes; the code itself arrives in POST bodies and is never logged.
//! shortcut: an invitation lives on the one relay that took it and cannot be used while that relay
//! is down, share them between relays when that turns out to matter.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tether_trust::invite::{self, Claim as Signed};
use tether_trust::policy::{resolve, Bundle, PROFILE_CUSTOMER, PROFILE_TECHNICIAN};
use tiny_http::Request;

use crate::teamaudit::{Actor, Rec, Target};
use crate::{customer_release, empty, envelope, internal, json, lock, not_found, now, random_bytes, rate_ip, rate_ok, status, text, App, Body, Resp, LIMIT_SMALL};

/// The first release whose TetherQS takes a code: the page offers no older one.
const MIN_VERSION: &str = "0.7.1";
const MINUTES: std::ops::RangeInclusive<u64> = 5..=1440;
const OPEN_PER_OWNER: usize = 20;
/// All of them, finished ones included (these make room, the oldest first): under 512 KiB.
const MAX: usize = 500;
/// Requests per address and minute on the public routes (an IPv6 client: its /64).
const IP_PER_MIN: u32 = 30;
/// An invitation nobody took is listed as expired this long, a used one for this long after its use.
const EXPIRED_KEEP: u64 = 3600;
const USED_KEEP: u64 = 12 * 3600;
const FILE: &str = "invites.json";
const FEATURE: &str = "connect.invitations";
const NOT_VALID: &str = "invitation not valid";
const PAGE: &str = include_str!("invite.html");

/// Who made it: a signed-in person (`oid`, whatever key they use), else the roster key.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub(crate) struct Owner {
    pub kid: String,
    pub person: Option<Person>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Person {
    pub issuer: String,
    pub oid: String,
    pub roles: Vec<String>,
}

/// The roles may change between two sign-ins of the same person.
impl PartialEq for Person {
    fn eq(&self, o: &Self) -> bool {
        (&self.issuer, &self.oid) == (&o.issuer, &o.oid)
    }
}

impl Owner {
    fn same(&self, o: &Owner) -> bool {
        self.person == o.person && (self.person.is_some() || self.kid == o.kid)
    }
}

/// The computer that took it, as its TetherQS said.
#[derive(Serialize, Deserialize, Clone)]
struct Claim {
    at: u64,
    tether_id: String,
    name: String,
    os: String,
    version: String,
    /// `tether_trust::invite::fingerprint` of the key hbbs held for the ID (the whole key).
    fingerprint: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct Invite {
    id: String,
    hash: String,
    owner: Owner,
    /// The policy device id of the Tether that made it, as it said (its group may allow or forbid it).
    device: String,
    /// The owner's name, shown to the customer.
    by: String,
    created: u64,
    expires: u64,
    #[serde(default)]
    claim: Option<Claim>,
    /// Openings of the page after its use, and other computers refused.
    #[serde(default)]
    opened_again: u32,
    #[serde(default)]
    refused: u32,
}

impl Invite {
    fn open(&self, t: u64) -> bool {
        self.claim.is_none() && t < self.expires
    }

    fn keep(&self, t: u64) -> bool {
        match &self.claim {
            Some(c) => t < c.at + USED_KEEP,
            None => t < self.expires + EXPIRED_KEEP,
        }
    }
}

#[derive(Default)]
pub(crate) struct Invites {
    list: Vec<Invite>,
    hits: HashMap<String, (u64, u32)>,
    /// Counts changed since the last save (written by `maintain`, not once per public request).
    dirty: bool,
}

impl Invites {
    pub(crate) fn open(data: &Path) -> Self {
        Invites { list: crate::load_json(&data.join(FILE)), ..Default::default() }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    hash: String,
    minutes: u64,
    device: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateRequest {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimRequest {
    code: String,
    tether_id: String,
    name: String,
    os: String,
    version: String,
    proof: String,
}

fn plain(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.chars().count()) && !s.chars().any(tether_trust::hidden_char)
}

impl App {
    fn save_invites(&mut self) -> Result<(), Resp> {
        self.save(FILE, &self.invites.list).map_err(internal)?;
        self.invites.dirty = false;
        Ok(())
    }

    /// `POST /api/team/invites` (member-authenticated).
    pub(crate) fn invite_create(&mut self, body: &[u8], owner: Owner, by: &str) -> Result<Resp, Resp> {
        let rq: Create = serde_json::from_slice(body).map_err(|e| text(400, &e.to_string()))?;
        if rq.hash.len() != 64 || !rq.hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(text(400, "bad hash"));
        }
        if !MINUTES.contains(&rq.minutes) {
            return Err(text(400, "minutes must be 5 to 1440"));
        }
        if rq.device.len() > 64 || !rq.device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(text(400, "bad device"));
        }
        if !allowed(published(&self.data).as_ref(), &rq.device) {
            return Err(text(403, "invitations are switched off by policy"));
        }
        let t = now();
        // The answer got lost and the same Tether asks again (another route to this relay).
        if let Some(i) = self.invites.list.iter().find(|i| i.hash == rq.hash) {
            return if i.owner.same(&owner) { Ok(json(&json!({"id": i.id, "expires": i.expires}))) } else { Err(text(409, "invitation exists")) };
        }
        if status::conf().hbbs.is_empty() {
            return Err(text(503, "invitations need HBBS_PEER_URL"));
        }
        if customer_release(&self.data, "stable", "windows-x86_64").is_none_or(|(_, v)| tether_trust::version::below_minimum(&v, MIN_VERSION)) {
            return Err(text(409, "TetherQS on this server is too old for invitations"));
        }
        if self.invites.list.iter().filter(|i| i.open(t) && i.owner.same(&owner)).count() >= OPEN_PER_OWNER {
            return Err(text(409, "too many open invitations"));
        }
        if self.invites.list.len() >= MAX {
            let finished = self.invites.list.iter().enumerate().filter(|(_, i)| !i.open(t)).min_by_key(|(_, i)| i.claim.as_ref().map_or(i.expires, |c| c.at)).map(|(n, _)| n);
            self.invites.list.remove(finished.ok_or_else(|| text(503, "too many invitations on this server"))?);
        }
        self.check_space(LIMIT_SMALL)?;
        let mut id = [0u8; 8];
        random_bytes(&mut id).map_err(internal)?;
        let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let expires = t + rq.minutes * 60;
        self.invites.list.push(Invite { id: id.clone(), hash: rq.hash, owner, device: rq.device, by: by.to_owned(), created: t, expires, claim: None, opened_again: 0, refused: 0 });
        if let Err(e) = self.save_invites() {
            self.invites.list.pop();
            return Err(e);
        }
        if let Some(rec) = self.audit_pending.as_mut() {
            rec.detail = json!({"invite": id, "minutes": rq.minutes});
        }
        Ok(json(&json!({"id": id, "expires": expires})))
    }

    /// `GET /api/team/invites`: the caller's own.
    pub(crate) fn invite_list(&self, owner: &Owner) -> Result<Resp, Resp> {
        let v: Vec<_> = self
            .invites
            .list
            .iter()
            .filter(|i| i.owner.same(owner))
            .map(|i| json!({"id": i.id, "created": i.created, "expires": i.expires, "claim": i.claim, "opened_again": i.opened_again, "refused": i.refused}))
            .collect();
        // Sent with a length, not chunked (as the other lists).
        Ok(json(&json!({"now": now(), "invites": v})).with_chunked_threshold(usize::MAX))
    }

    /// `DELETE /api/team/invites/<id>`: from now on the link is not valid. A running session stays.
    pub(crate) fn invite_withdraw(&mut self, id: &str, owner: &Owner) -> Result<Resp, Resp> {
        let i = self.invites.list.iter().position(|i| i.id == id && i.owner.same(owner)).ok_or_else(|| text(404, NOT_VALID))?;
        let old = self.invites.list.remove(i);
        if let Err(e) = self.save_invites() {
            self.invites.list.insert(i, old);
            return Err(e);
        }
        Ok(empty(204))
    }

    /// A new roster, team document or policy (and the start): invitations of people who may no
    /// longer make one end at once. A session that merely expired ends none.
    pub(crate) fn invites_check_owners(&mut self) {
        let n = self.invites.list.len();
        let (team, policy) = (&self.team, published(&self.data));
        self.invites.list.retain(|i| team.may_invite(&i.owner) && allowed(policy.as_ref(), &i.device));
        let gone = n - self.invites.list.len();
        if gone > 0 {
            eprintln!("invitations: {gone} ended, their technician may no longer make them");
            let _ = self.save_invites();
        }
    }

    pub(crate) fn invites_maintain(&mut self, t: u64) {
        self.invites.hits.retain(|_, (start, _)| t < *start + 60);
        let n = self.invites.list.len();
        self.invites.list.retain(|i| i.keep(t));
        if self.invites.dirty || self.invites.list.len() != n {
            let _ = self.save_invites();
        }
    }

    /// The invitation of `code`, open or used; one answer for unknown, expired and withdrawn.
    fn invite_find(&self, code: &str, t: u64) -> Result<usize, Resp> {
        let hash = invite::hash(code);
        self.invites.list.iter().position(|i| i.hash == hash && (i.claim.is_some() || i.open(t))).ok_or_else(|| text(404, NOT_VALID))
    }

    /// The public routes: `POST /api/invite/state` and `/claim`.
    pub(crate) fn invite_public(&mut self, rq: &Request, body: &Body, what: &str) -> Result<Resp, Resp> {
        if !matches!(what, "state" | "claim") {
            return Err(not_found());
        }
        if !rate_ok(&mut self.invites.hits, rate_ip(rq), now(), IP_PER_MIN) {
            return Err(text(429, "too many requests"));
        }
        let body = body.bytes(LIMIT_SMALL)?;
        // serde's message could quote the body: never the code in an answer or a log.
        let bad = || text(400, "bad request");
        if what == "claim" {
            let mut c: ClaimRequest = serde_json::from_slice(body).map_err(|_| bad())?;
            c.code = invite::parse(&c.code).ok_or_else(bad)?;
            return self.invite_claim(c, crate::client_ip(rq));
        }
        let s: StateRequest = serde_json::from_slice(body).map_err(|_| bad())?;
        let i = self.invite_find(&invite::parse(&s.code).ok_or_else(bad)?, now())?;
        // Opening the page never uses it up; after its use the technician hears of it.
        let i = &mut self.invites.list[i];
        let used = i.claim.is_some();
        if used && i.opened_again < 999 {
            i.opened_again += 1;
            self.invites.dirty = true;
        }
        Ok(json(&json!({"state": if used { "used" } else { "open" }})))
    }

    fn invite_claim(&mut self, c: ClaimRequest, ip: String) -> Result<Resp, Resp> {
        if !status::peer_id_ok(&c.tether_id) || !plain(&c.name, 64) || !plain(&c.os, 64) || !plain(&c.version, 32) || c.proof.len() > 128 {
            return Err(text(400, "bad request"));
        }
        let hash = invite::hash(&c.code);
        if let Some(r) = self.invite_used(&c, &hash, &ip)? {
            return Ok(r);
        }
        self.defer(move |app| {
            let pk = crate::hbbs_peer_pk(&status::conf().hbbs, &c.tether_id).map_err(|_| text(503, "tether proof unavailable"))?;
            let key = tether_trust::key_from_b64(&pk.ok_or_else(|| text(409, "tether id unknown to this relay"))?).map_err(internal)?;
            if !signed(&c, &hash).verify(&key, &c.proof) {
                return Err(text(401, "tether proof does not match"));
            }
            let mut a = lock(app);
            // Not locked meanwhile: taken, withdrawn or expired since?
            if let Some(r) = a.invite_used(&c, &hash, &ip)? {
                return Ok(r);
            }
            let t = now();
            let i = a.invite_find(&c.code, t)?;
            a.invites.list[i].claim = Some(Claim { at: t, tether_id: c.tether_id.clone(), name: c.name.clone(), os: c.os.clone(), version: c.version.clone(), fingerprint: invite::fingerprint(&key) });
            if let Err(e) = a.save_invites() {
                a.invites.list[i].claim = None;
                return Err(e);
            }
            a.invite_audit("invite-used", i, &c.tether_id, &ip, 200);
            Ok(taken(&a.invites.list[i], t))
        })
    }

    /// The answer for an invitation that is in use: the same computer again gets the same one (its
    /// answer was lost, it updated or restarted), another one is refused and counted. `None`: open.
    fn invite_used(&mut self, c: &ClaimRequest, hash: &str, ip: &str) -> Result<Option<Resp>, Resp> {
        let t = now();
        let i = self.invite_find(&c.code, t)?;
        let Some(by) = &self.invites.list[i].claim else { return Ok(None) };
        let key = hex_key(&by.fingerprint);
        if by.tether_id == c.tether_id && key.is_some_and(|k| signed(c, hash).verify(&k, &c.proof)) {
            return Ok(Some(taken(&self.invites.list[i], t)));
        }
        self.invites.list[i].refused = (self.invites.list[i].refused + 1).min(999);
        self.invites.dirty = true;
        if self.invites.list[i].refused == 1 {
            self.invite_audit("invite-refused", i, &c.tether_id, ip, 409);
        }
        Err(text(409, "invitation already used"))
    }

    fn invite_audit(&self, event: &'static str, i: usize, tether_id: &str, ip: &str, code: u16) {
        let i = &self.invites.list[i];
        let target = Target { tether_id: Some(tether_id.to_owned()), ..Default::default() };
        self.team_audit.submit(Rec::new(event, None::<Actor>, Some(ip.to_owned()), target, json!({"invite": i.id, "by": i.by})).answered(code));
    }

    /// `GET /q/i`: the page, the same for every invitation (the code stays in the fragment).
    pub(crate) fn invite_page(&mut self) -> Result<Resp, Resp> {
        let data = self.data.clone();
        self.defer(move |_| page(&data))
    }
}

fn signed<'a>(c: &'a ClaimRequest, hash: &'a str) -> Signed<'a> {
    Signed { hash, tether_id: &c.tether_id, name: &c.name, os: &c.os, version: &c.version }
}

/// `left`: seconds, not a time (the customer's clock may be wrong).
fn taken(i: &Invite, t: u64) -> Resp {
    json(&json!({"by": i.by, "left": i.expires.saturating_sub(t)}))
}

fn hex_key(s: &str) -> Option<tether_trust::VerifyingKey> {
    let mut b = [0u8; 32];
    for (i, o) in b.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    tether_trust::VerifyingKey::from_bytes(&b).ok()
}

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// The published policy (its signature was checked against the admin keys when it was stored).
pub(crate) fn published(data: &Path) -> Option<Bundle> {
    let doc: envelope::Signed = serde_json::from_slice(&std::fs::read(data.join("policy.json")).ok()?).ok()?;
    let key = tether_trust::key_from_b64(&doc.key).ok()?;
    Bundle::from_json(&envelope::open(&doc, &[key]).ok()?).ok()
}

/// Whether the policy lets the Tether `device` make invitations: not locked off (off by default
/// leaves it to the technician, who switched them on).
fn allowed(policy: Option<&Bundle>, device: &str) -> bool {
    !resolve(policy, PROFILE_TECHNICIAN, device, None).locked_off(FEATURE)
}

/// The customer's title of the published policy (its profile; groups are per device).
fn title(data: &Path) -> String {
    resolve(published(data).as_ref(), PROFILE_CUSTOMER, "", None).get("customer.title").to_owned()
}

fn page(data: &Path) -> Result<Resp, Resp> {
    let file = |platform: &str| {
        let (f, v) = customer_release(data, "stable", platform)?;
        let name = f.file_name()?.to_str()?.to_owned();
        (!tether_trust::version::below_minimum(&v, MIN_VERSION)).then(|| format!("/download/stable/customer/{platform}/{name}"))
    };
    let mut n = [0u8; 16];
    random_bytes(&mut n).map_err(internal)?;
    let nonce: String = n.iter().map(|b| format!("{b:02x}")).collect();
    let html = PAGE
        .replace("{{nonce}}", &nonce)
        .replace("{{win}}", &file("windows-x86_64").unwrap_or_default())
        .replace("{{mac}}", &file("darwin-universal").unwrap_or_default())
        // Last: what the administrator wrote is not a template.
        .replace("{{title}}", &escape(&title(data)));
    let csp = format!("default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'");
    Ok(tiny_http::Response::from_string(html)
        .with_header(crate::hdr("Content-Type", "text/html; charset=utf-8"))
        .with_header(crate::hdr("Content-Security-Policy", &csp))
        .with_header(crate::hdr("Cache-Control", "no-store"))
        .with_header(crate::hdr("Referrer-Policy", "no-referrer"))
        .with_header(crate::hdr("X-Content-Type-Options", "nosniff"))
        .boxed())
}
