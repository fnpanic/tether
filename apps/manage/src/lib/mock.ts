// Browser-only stand-in for the Tauri backend so the UI can be previewed with `npm run dev`.
// Sample data, no crypto, nothing leaves the page. Two relays; the second is one policy serial and
// one release behind, and the policy names a third relay that is not configured.
import type { Bundle, Feature, HostKeyChange, HostKeyRelay, Layer, Rule } from "./ipc";

const f = (id: string, area: string, en: string, kind: Feature["kind"], def: string, profiles = ["technician", "customer"], choices: string[] = []): Feature => ({
  id, area, en, de: en, kind, default: def, choices, off_value: kind === "bool" ? "N" : choices[0] ?? "", option: null, profiles,
});
const FEATURES: Feature[] = [
  f("permission.control", "permissions", "Allow mouse and keyboard control", "bool", "Y"),
  f("permission.clipboard", "permissions", "Allow clipboard sync", "bool", "Y"),
  f("permission.file-transfer", "permissions", "Allow file transfer", "bool", "Y"),
  f("permission.terminal", "permissions", "Let technicians with the terminal right open a command line (Windows with the service, Mac with unattended access)", "bool", "N", ["technician"]),
  f("security.approve-mode", "security", "How incoming sessions are approved", "choice", "both", undefined, ["both", "click", "password"]),
  f("security.unattended", "security", "Allow unattended access (background service)", "bool", "Y", ["technician"]),
  f("security.user-settings", "security", "Standard users may change the password and security settings (PCs with one user; not through a group alone)", "bool", "N", ["technician"]),
  f("session.note", "connections", "Ask for a note, ticket number and outcome after each session", "bool", "N", ["technician"]),
  f("connect.reconnect-minutes", "connections", "Keep reconnecting after a connection loss (minutes)", "number", "10"),
  f("servers.list", "connections", "Additional relay servers (host names or wss:// URLs, comma-separated)", "text", ""),
  f("video.quality", "video", "Default image quality", "choice", "balanced", ["technician"], ["best", "balanced", "low"]),
  f("recording.mode", "recording", "Session recording", "choice", "on-request", ["technician"], ["off", "on-request", "always"]),
  f("update.channel", "updates", "Update channel", "text", "stable"),
  f("policy.refresh-minutes", "policy", "Check for policy changes every (minutes)", "number", "15"),
  f("policy.fast-apply", "policy", "Fast apply (check every minute)", "bool", "N"),
  f("customer.title", "customer", "Window title / company name", "text", "Tether Support", ["customer"]),
  f("customer.close-after-session", "customer", "Quit when the session ends", "bool", "N", ["customer"]),
  f("health.agent", "health", "Monitoring agent installed and removed by Tether (Windows; manual: as before)", "choice", "manual", undefined, ["manual", "on-request", "install", "remove"]),
  f("health.enrol-grant", "health", "Enrolment grant for agents Tether installs (set by Tether Manage)", "text", ""),
  f("customer.elevate", "customer", "Admin access for UAC prompts (Elevate button, technician requests)", "bool", "Y", ["customer"]),
];

const R1 = "https://relay1.example.com";
const R2 = "https://relay2.example.com";
// `?norelay`: a new vault without a relay. `?previouskey`: what is live was signed with a previous admin key.
const param = (name: string) => typeof location !== "undefined" && new URLSearchParams(location.search).has(name);
let servers = param("norelay") ? [] : [R1, R2];
let previousKey = param("previouskey");
// `?stale`: the draft and a waiting proposal of each kind were started before the last publish.
const stale = param("stale");
let unlocked = false;
let liveBundle: Bundle = {
  serial: 4, issued_at: 1793700000,
  profiles: {
    technician: { "permission.clipboard": { state: "off" }, "video.quality": { state: "on", value: "best" }, "servers.list": { state: "locked", value: "relay1.example.com, relay2.example.com, relay4.example.com" } },
  },
  groups: { "front-desk": { profile: "technician", overrides: { "permission.file-transfer": { state: "hidden" } } } },
  assignments: { "a1b2c3d4-0001": "front-desk" },
};
let draft: Bundle = JSON.parse(JSON.stringify(liveBundle));
const policyHash = () => `policy-${liveBundle.serial}`;
let draftBase = stale ? "older" : policyHash();
draft.profiles.technician["recording.mode"] = { state: "locked", value: "always" };
draft.profiles.technician["permission.clipboard"] = { state: "on" };
draft.profiles.customer = { "security.approve-mode": { state: "locked", value: "click" } };
let relaySerial: Record<string, number> = { [R1]: 4, [R2]: 3 };

const now = Math.floor(Date.now() / 1000);
const today = (() => {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  return Math.floor(d.getTime() / 1000);
})();
const devices = [
  { uuid: "a1b2c3d4-0001", id: "482 019 337", profile: "technician", version: "0.4.0", os: "windows 10.0.26300", serial: 4, ip: "84.12.9.20", last_seen: now - 120 },
  { uuid: "a1b2c3d4-0002", id: "771 204 118", profile: "technician", version: "0.3.1", os: "windows 10.0.22631", serial: 3, ip: "84.12.9.21", last_seen: Math.max(today + 60, now - 7200), update_state: "failed", update_version: "0.5.24" },
  { uuid: "a1b2c3d4-0003", id: "120 554 902", profile: "technician", version: "0.4.0", os: "macos 15.1", serial: 4, ip: "84.12.9.40", last_seen: now - 900 },
  { uuid: "c9f0e1aa-7731", id: "305 662 901", profile: "customer", version: "0.4.0", os: "windows 10.0.19045", serial: 4, ip: "91.4.77.3", last_seen: now - 400 },
  { uuid: "c9f0e1aa-7732", id: "305 662 950", profile: "customer", version: "0.3.0", os: "windows 10.0.19045", serial: 2, ip: "91.4.77.9", last_seen: today - 86400 * 3 },
  { uuid: "d0d0e1aa-0101", id: "611 093 448", profile: "customer", version: "0.4.0", os: "macos 14.6", serial: 3, ip: "77.20.1.5", last_seen: today - 3600 },
];

// Device keys (host_keys_all): `?hostkeys` a reinstalled PC, a copy that asks while the device is
// online, and a second relay that lacks an approval; `&enforce` one relay without an admin key; `&old` the PC runs an older app.
const code = (c: string) => c.repeat(16);
const asks = (o: Partial<HostKeyChange>): HostKeyChange => ({ id: "305662901", device: code("3fa9"), held: code("77c0"), result: "refused", client: "tether", same_uuid: false, online: false, ip: "91.4.77.3", first: now - 4000, last: now - 20, count: 130, ...o });
const mockQuery = new URLSearchParams(typeof location === "undefined" ? "" : location.search);
const hostKeys: HostKeyRelay[] = mockQuery.has("hostkeys")
  ? [
      { server: R1, error: null, old: false, mode: mockQuery.has("enforce") ? "enforce" : "count", admin_key: !mockQuery.has("enforce"), changes: [asks({ client: mockQuery.has("old") ? "old" : "tether" }), asks({ id: "482019337", device: code("01c2"), result: "other_machine", online: true, last: now - 7200 })], resets: [{ id: "771204118", device: code("aa11"), at: now - 86400 }] },
      { server: R2, error: null, old: false, mode: "count", admin_key: true, changes: [asks({ result: "unproven", last: now - 600 })], resets: [] },
    ]
  : [R1, R2].map((server) => ({ server, error: "Not found on the server. (HTTP 404: no details)", old: true, mode: null, admin_key: null, changes: [], resets: [] }));

// The access list (access_load; `?access=ahead`: a computer reports a newer one, `=partial`: one relay's devices are missing, two know different keys for a computer, `=lost`: no relay has it any more, this PC's copy goes back, `=slow`: reading it again takes 4 s): `?access` a live one with a key no entry has, computers of 1.0 that
// report it, and a second relay older than 1.0; without it there is none.
const withAccess = mockQuery.has("access");
let accessList: any = null;
if (withAccess) devices.slice(0, 4).forEach((d, i) => Object.assign(d, { version: "1.0.0", access: i < 3 ? { serial: !i && mockQuery.get("access") === "ahead" ? 9 : i < 2 ? 2 : 1, mode: i ? "off" : "accept", last_seen: d.last_seen } : null }));

// Session audit log (audit_all): one remote session with an upload, one file-transfer session
// still open, both relays logged the first connect (deduplicated by nonce), an IP whitelist alarm.
const conn = (ts: number, action: string, id: string, conn_id: number, extra: Record<string, unknown> = {}) => ({
  ts, kind: "conn", action, id, uuid: `dXVpZC0${id.replace(/ /g, "")}=`, conn_id, src: "91.4.77.3", relay: R1, nonce: `${id}-${conn_id}-${action}`, ...extra,
});
const audit = [
  conn(now - 7300, "connect", "305 662 901", 3, { ip: "84.12.9.20" }),
  conn(now - 7299, "connect", "305 662 901", 3, { ip: "84.12.9.20", relay: R2 }),
  conn(now - 7295, "login", "305 662 901", 3, { peer_id: "482 019 337", peer_name: "Anna Berger", conn_type: "remote", primary_auth: "click" }),
  { ...conn(now - 6900, "receive", "305 662 901", 3), kind: "file", peer_id: "482 019 337", peer_name: "Anna Berger", ip: "84.12.9.20", path: "C:\\Users\\praxis\\Desktop", is_file: false, num: 2, files: [["Treiber-Setup.exe", 4_200_000], ["readme.txt", 812]] },
  conn(now - 5400, "disconnect", "305 662 901", 3),
  conn(now - 900, "connect", "611 093 448", 1, { ip: "84.12.9.40", src: "77.20.1.5" }),
  conn(now - 897, "login", "611 093 448", 1, { peer_id: "120 554 902", peer_name: "Ben Kraus", conn_type: "file_transfer", primary_auth: "permanent_password", src: "77.20.1.5" }),
  { ...conn(now - 600, "send", "611 093 448", 1, { src: "77.20.1.5" }), kind: "file", peer_id: "120 554 902", peer_name: "Ben Kraus", ip: "84.12.9.40", path: "/Users/empfang/Documents/Rechnung-2026-10.pdf", is_file: true, num: 1, files: [["", 182_000]] },
  conn(now - 86400, "connect", "305 662 950", 5, { ip: "84.12.9.20" }),
  conn(now - 86398, "login", "305 662 950", 5, { peer_id: "482 019 337", peer_name: "Anna Berger", conn_type: "terminal", account: "system", primary_auth: "permanent_password" }),
  conn(now - 86100, "disconnect", "305 662 950", 5),
  { ts: now - 86400 * 2, kind: "alarm", action: "alarm", id: "305 662 950", uuid: "dXVpZC0zMDU2NjI5NTA=", conn_id: 0, typ: 0, info: '{"ip":"203.0.113.9"}', src: "91.4.77.9", relay: R1, nonce: "alarm-1" },
].sort((x, y) => y.ts - x.ts);

// The monthly report (session_report, and team_activity for the event session-note): five sessions
// from the second day of the month, one with a reconnect and a file transfer, one without a note, two of
// one customer; and a note whose session no computer reported.
const reported = (since: number) => {
  const t = since + 86_400 * 8;
  const at = (ts: number, action: string, id: string, conn_id: number, session_id: string) => ({
    ts, action, id, uuid: `dXVpZC0${id}=`, conn_id, session_id, nonce: `${session_id}-${conn_id}-${action}`, ...(action === "login" && { peer_id: "482019337", peer_name: "Anna Berger" }),
  });
  const [one, two, three, four] = ["17212879163948211", "9007199254740993", "9007199254740995", "12"];
  const recs = [
    at(t, "login", "305662901", 3, one), at(t + 600, "login", "305662901", 4, one), at(t + 900, "disconnect", "305662901", 4, one), at(t + 1800, "disconnect", "305662901", 3, one),
    at(t + 1900, "login", "305662901", 5, one), at(t + 2500, "disconnect", "305662901", 5, one),
    at(t + 90_000, "login", "611093448", 1, two), at(t + 90_720, "disconnect", "611093448", 1, two),
    at(t + 180_000, "login", "305662901", 9, three), at(t + 180_300, "disconnect", "305662901", 9, three),
    at(t + 190_000, "login", "120554902", 2, four),
  ];
  const note = (ts: number, tether_id: string, session: string, detail: Record<string, unknown>, customer?: string, name = "Anna Berger") => ({
    ts, event: "session-note", actor: { key_fingerprint: name.length + "a2b3c4d5e6f7a8b", name }, target: { tether_id, customer }, detail: { session, ...detail }, result: 204, self_reported: true, relay: R1,
  });
  const notes = [
    note(t + 2600, "305662901", one, { reference: "INC-4711", outcome: "solved", text: "Printer driver installed.\nTest page is fine." }, "4711"),
    note(t + 90_800, "611093448", two, { reference: "INC-4720", outcome: "follow-up", text: "New screen needed.", customer: "4712" }),
    note(t + 91_000, "611093448", two, { outcome: "open", text: "Screen ordered." }, undefined, "Ben Kraus"),
    note(t + 190_900, "120554902", four, { reference: "=INC-4731" }),
    note(t + 200_000, "771204118", "77", { text: "Help on the phone.", customer: "4713" }),
  ];
  return { recs, notes };
};

// `?silent` in the browser preview: the first relay does not answer (publish sheets, clean-up).
const silent = typeof location !== "undefined" && new URLSearchParams(location.search).has("silent");
const NO_ANSWER = "No answer from the server in time.";
// `?mixed`: "Publish the latest builds" gets mixed per-relay results: build 1 live everywhere (the
// second relay without its legacy latest.json), build 2 fails on the second relay, then Cancel
// comes too late for build 3.
const mixed = typeof location !== "undefined" && new URLSearchParams(location.search).has("mixed");
let mixedRun = 0;
// `?uploading`: "Publish the latest builds" stays in progress: the first build is done on both
// relays and the CDN, the second uploads (relay 1 at 50 %, relay 2 at 90 %), and nothing ends.
const uploading = typeof location !== "undefined" && new URLSearchParams(location.search).has("uploading");
/** Listeners of the preview's events (`release-progress`), in place of Tauri's. */
const listeners: Record<string, ((payload: any) => void)[]> = {};
export function mockListen(event: string, cb: (payload: any) => void) {
  (listeners[event] ??= []).push(cb);
  return () => void (listeners[event] = listeners[event].filter((x) => x !== cb));
}
const emit = (event: string, payload: unknown) => listeners[event]?.forEach((cb) => cb(payload));

// `?many` in the browser preview: 10 000 extra devices and 1 500 sessions, to check paging at fleet scale.
if (typeof location !== "undefined" && new URLSearchParams(location.search).has("many")) {
  for (let i = 0; i < 10_000; i++) {
    const id = String(100_000_000 + i * 7919).replace(/(\d{3})(?=\d)/g, "$1 ");
    devices.push({ uuid: `f1ee7000-${i}`, id, profile: i % 4 ? "customer" : "technician", version: i % 3 ? "0.4.0" : "0.3.1", os: i % 5 ? "windows 10.0.26300" : "macos 15.1", serial: 4 - (i % 2), ip: `10.${(i >> 8) & 255}.${i & 255}.7`, last_seen: now - i * 37 });
  }
  for (let i = 0; i < 1_500; i++) {
    const id = String(200_000_000 + i * 104_729).slice(0, 9).replace(/(\d{3})(?=\d)/g, "$1 ");
    audit.push(conn(now - i * 300 - 60, "connect", id, i, { ip: "84.12.9.20" }), conn(now - i * 300 - 55, "login", id, i, { peer_id: "482 019 337", peer_name: "Anna Berger", conn_type: "remote", primary_auth: "click" }), conn(now - i * 300, "disconnect", id, i));
  }
  audit.sort((x, y) => y.ts - x.ts);
}

const admin: Record<string, unknown> = {
  "/api/admin/devices": devices,
  "/api/admin/releases": [
    { channel: "stable", path: "technician/windows-x86_64/Tether_0.4.0_x64-setup.exe", size: 14_200_000, modified: now - 86400 * 3 },
    { channel: "stable", path: "technician/windows-x86_64/Tether_0.4.0_x64-setup.exe.sig", size: 420, modified: now - 86400 * 3 },
    { channel: "stable", path: "technician/windows-x86_64/latest.json", size: 610, modified: now - 86400 * 3 },
    { channel: "stable", path: "customer/windows-x86_64/TetherQS-0.4.0.exe", size: 9_800_000, modified: now - 86400 * 3 },
  ],
  "/api/admin/diag": [
    { ticket: "K7Q2M9XD", note: "Black screen after login, Dr. Weber", created: now - 3600, uploaded: now - 3000, size: 182_000, state: "uploaded" },
    { ticket: "P4RT8ZNA", note: "Audio missing", created: now - 600, uploaded: null, size: null, state: "open" },
  ],
  "/api/admin/diag-ticket": { ticket: "W3HX9QEL", expires: now + 86400 },
};

function resolve(b: Bundle | null, profile: string, device: string) {
  const values: Record<string, string> = {};
  const locked: string[] = [];
  const hidden: string[] = [];
  FEATURES.filter((x) => x.profiles.includes(profile)).forEach((x) => (values[x.id] = x.default));
  const g = b?.assignments[device];
  const layers = [b?.profiles[profile] ?? {}, g && b?.groups[g]?.profile === profile ? b.groups[g].overrides : {}];
  for (const l of layers)
    for (const [id, r] of Object.entries(l)) {
      const ft = FEATURES.find((x) => x.id === id);
      if (!ft || !(id in values)) continue;
      values[id] = r.state === "off" || r.state === "hidden" ? ft.off_value : r.value ?? (ft.kind === "bool" ? "Y" : ft.default);
      if (r.state !== "on") locked.push(id);
      if (r.state === "hidden") hidden.push(id);
    }
  return { profile, serial: b?.serial ?? 0, group: g ?? null, values, locked, hidden, sources: ["defaults", "profile"], rejected: [] };
}

const words = (id: string, r?: Rule) => {
  if (!r) return "default";
  const ft = FEATURES.find((x) => x.id === id);
  const v = r.value ?? (ft?.kind === "bool" ? "Y" : ft?.default ?? "");
  const s = v === "Y" ? "on" : v === "N" ? "off" : v;
  return r.state === "on" ? (ft?.kind === "bool" && v === "Y" ? "on" : `on (${s}, user may change)`) : r.state === "locked" ? (ft?.kind === "bool" ? `locked ${s}` : `locked to ${s}`) : r.state;
};
/** Same idea as live::changes in Rust, enough for previews. */
function diff(from: Bundle | null, to: Bundle) {
  const out: { scope: string; label: string | null; from: string | null; to: string | null; text: string; devices?: string[] }[] = [];
  const layer = (scope: string, a: Layer = {}, b: Layer = {}) => {
    for (const id of [...new Set([...Object.keys(a), ...Object.keys(b)])].sort()) {
      if (JSON.stringify(a[id]) === JSON.stringify(b[id])) continue;
      const label = FEATURES.find((x) => x.id === id)?.en ?? id;
      out.push({ scope, label, from: words(id, a[id]), to: words(id, b[id]), text: `${scope}: ${label}` });
    }
  };
  for (const p of ["technician", "customer"]) layer(p === "technician" ? "Technician profile" : "Customer profile", from?.profiles[p], to.profiles[p]);
  for (const g of new Set([...Object.keys(from?.groups ?? {}), ...Object.keys(to.groups)])) {
    if (!from?.groups[g]) out.push({ scope: `Group ${g}`, label: null, from: null, to: null, text: `Group ${g} created for ${to.groups[g].profile} devices` });
    if (!to.groups[g]) out.push({ scope: `Group ${g}`, label: null, from: null, to: null, text: `Group ${g} deleted` });
    else layer(`Group ${g}`, from?.groups[g]?.overrides, to.groups[g].overrides);
  }
  const moves = new Map<string, string[]>();
  for (const d of new Set([...Object.keys(from?.assignments ?? {}), ...Object.keys(to.assignments)])) {
    const [a, b] = [from?.assignments[d], to.assignments[d]];
    const what = b ? (a ? `moved from group ${a} to ${b}` : `added to group ${b}`) : `removed from group ${a}`;
    if (a !== b) moves.set(what, [...(moves.get(what) ?? []), d]);
  }
  for (const [what, devices] of moves) out.push({ scope: "Devices", label: null, from: null, to: null, text: devices.length > 1 ? `${devices.length} devices ${what}` : `Device ${devices[0].slice(0, 8)} ${what}`, ...(devices.length > 1 ? { devices } : {}) });
  return out;
}

const status = (sv: string) => ({ version: "0.4.0", manage_entries: sv === R2, disk_free: sv === R1 ? 18_400_000_000 : 1_600_000_000, devices: sv === R1 ? 5 : 2, policy_serial: relaySerial[sv] ?? 0, uptime: sv === R1 ? 1_296_000 : 7_400, ...(withAccess && sv === R1 && { access_serial: accessList?.serial ?? null }) });
const ok = (server: string, detail: unknown = null) => ({ server, ok: true, detail });

const logo = (() => {
  const c = document.createElement("canvas");
  c.width = c.height = 64;
  const g = c.getContext("2d")!;
  g.fillStyle = "#c8102e";
  g.fillRect(0, 0, 64, 64);
  g.fillStyle = "#fff";
  g.font = "bold 30px system-ui";
  g.fillText("AC", 12, 43);
  return c.toDataURL("image/png").split(",")[1];
})();
let custom: any[] = [
  {
    id: "k3v9q2m7x1c8w4za", name: "ACME Dental", token: "Qm9vZ2llLXRva2VuLWZvci1wcmV2aWV3LW9ubHktMDAx", expires: now + 86400 * 23, channel: "stable", created: now - 86400 * 7, downloads: 4, last_download: now - 7200,
    local: { id: "k3v9q2m7x1c8w4za", name: "ACME Dental", accent: "#c8102e", welcome: "Welcome to ACME Dental support. Read this ID to Anna.", logo_png: logo, layer: { "security.approve-mode": { state: "locked", value: "click" }, "customer.close-after-session": { state: "locked" } }, issued_at: now - 86400 * 7 },
  },
  { id: "p0x7n2", name: "Praxis Weber", token: "UHJheGlzLVdlYmVyLXByZXZpZXctdG9rZW4tMDAwMDAy", expires: now + 86400 * 4, channel: "stable", created: now - 86400 * 26, downloads: 1, last_download: now - 86400 * 20, local: null },
];

let customSynced = false;

// Team roster entries (the first team document below is made from them).
const TEAM_A = { name: "Anna Berger", key: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=", write: true, audit: true };
/** Of the entry nobody in the team has: known once a team document lists it again. */
const TEAM_GONE = "QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1xdXl8=";
let accessRead = 0;
const TEAM_B = { name: "Ben Kraus", key: "ICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj8=", write: false, audit: false };

// Server key rotation: relay 2 still serves the previous list.
const SK_OLD = "QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1xdXl8=";
let skRotation: Record<string, unknown> = {};
let skList: { serial: number; keys: { key: string; expires?: number }[] } = { serial: 1, keys: [{ key: SK_OLD }] };
// hbbs signs with the new key on R1 once its list was announced; R2 stays on the old key.
let skAgain = false;
const skLive = () => servers.map((s) => ({ server: s, reachable: true, verified: true, previous_key: param("previouskey") && !skAgain, signing: s === R1 && skList.keys.length > 1 ? skList.keys[1].key : SK_OLD, ...(s === R2 && skList.serial > 1 ? { serial: skList.serial - 1, keys: [{ key: SK_OLD }] } : skList) }));

// Staff sign-in (`?signin=auditor|operator|policy-editor|publisher|key-holder`): offered by the relays;
// with the parameter the person is signed in with that Tether Manage role.
const asRole = typeof location !== "undefined" ? new URLSearchParams(location.search).get("signin") : null;
let signin: Record<string, unknown> = { offered: true, problem: null, busy: false, signed_in: !!asRole, note: null, alarm: null, relays: [], manage: asRole ? [asRole] : [], ...(asRole ? { name: "Erika Editor", oid: "o-9", upn: "erika@example.com", roles: [`Tether.Manage.${asRole}`], exp: now + 3600 } : {}) };
const signedIn = (role: string) => ({ ...signin, busy: false, signed_in: true, name: "Erika Editor", oid: "o-9", upn: "erika@example.com", roles: [`Tether.Manage.${role}`], manage: [role], exp: now + 3600, note: null });

// The signed team document (team_load / team_publish); relay 2 still has the plain roster.
let teamDoc: any = { serial: 0, oidc: null, roles: {}, deny: [], oidc_only: false, members: [TEAM_A, TEAM_B].map((m) => ({ ...m, sbom: true, agent: true, customers: ["*"], service: false })) };
let teamSigned = false;
if (withAccess)
  accessList = {
    serial: 2, issued_at: now - 86400, org: "Example IT",
    rules: [{ profile: "technician", groups: ["front-desk"], mode: "accept" }, { profile: "technician", groups: ["*"], mode: "off" }, { profile: "customer", groups: ["*"], mode: "off" }],
    staff: [{ k: "0a1b2c3d4e5f6071", key: TEAM_A.key, name: TEAM_A.name, scope: ["*"], terminal: false }, { k: "1b2c3d4e5f607182", key: TEAM_B.key, name: TEAM_B.name, scope: ["front-desk", "acme*"], terminal: false }, { k: "2c3d4e5f60718293", key: null, name: null, scope: ["*"], terminal: true }],
  };
// Proposals per kind; one policy proposal by another editor.
let proposals: Record<string, any[]> = {
  policy: [{ kind: "policy", author: { key_fingerprint: "9f3a12b0c4d177e2", name: "Paul Planner", oid: "o-7", upn: "paul@example.com" }, created: now - 5400, note: "Clipboard back on for the front desk", serial: 4, doc: { ...JSON.parse(JSON.stringify(liveBundle)), profiles: { ...liveBundle.profiles, technician: { ...liveBundle.profiles.technician, "permission.clipboard": { state: "on" } } } }, ids: { [R1]: "0123456789abcdef", [R2]: "fedcba9876543210" }, relays: [R1, R2], base: stale ? "older" : policyHash(), stale: stale ? [R1, R2] : [] }],
  team: stale ? [{ kind: "team", author: { key_fingerprint: "9f3a12b0c4d177e2", name: "Paul Planner", oid: "o-7", upn: "paul@example.com" }, created: now - 9000, note: "Ben may write", serial: 0, doc: { ...teamDoc, members: teamDoc.members.map((m: any) => ({ ...m, write: true })) }, ids: { [R1]: "1123456789abcdef", [R2]: "1edcba9876543210" }, relays: [R1, R2], base: "older", stale: [R1, R2] }] : [],
  release: stale ? [{ kind: "release", author: { key_fingerprint: "77aa00bb11cc22dd", name: "Rita Release", oid: "o-8", upn: "rita@example.com" }, created: now - 3000, note: "0.7.2 for Windows", doc: { channel: "stable", app: "customer", platform: "windows-x86_64", version: "0.7.2", notes: "Fixes", where: "https://builds.example.com/tether/run/18234567890/artifacts/tether-release", files: [{ name: "TetherQS.exe", sha256: "ab".repeat(32) }] }, ids: { [R1]: "2123456789abcdef" }, relays: [R1], base: "", stale: [] }] : [],
};
const activity = [
  { ts: now - 60, event: "sign-in", actor: { key_fingerprint: "1a2b3c4d5e6f7a8b", name: "Anna Berger", oid: "o-1", upn: "anna@example.com" }, ip: "84.12.9.20", detail: { roles: ["Tether.Technician"], exp: now + 3540 }, result: 200, relay: R1 },
  { ts: now - 300, event: "report", actor: { key_fingerprint: "1a2b3c4d5e6f7a8b", name: "Anna Berger", oid: "o-1", upn: "anna@example.com" }, ip: "84.12.9.20", target: { uuid: "a1b2c3d4-0001", tether_id: "482019337", customer: "4711" }, result: 200, relay: R1 },
  { ts: now - 900, event: "policy-publish", actor: { key_fingerprint: "8263ec9e95b73cab", name: "admin" }, ip: "84.12.9.1", detail: { serial: 4 }, result: 204, relay: R2 },
  { ts: now - 1800, event: "search", actor: { key_fingerprint: "77aa00bb11cc22dd", name: "Ben Kraus" }, ip: "91.4.77.3", detail: { q: "acrobat", hits: 12 }, result: 200, relay: R2 },
];

/** Page templates saved in this preview session (page_template_*). */
const templates: Record<string, string> = {};

export async function mockInvoke<T>(cmd: string, a: any = {}): Promise<T> {
  await new Promise((r) => setTimeout(r, cmd === "access_load" && accessRead++ && mockQuery.get("access") === "slow" ? 4000 : 120));
  const out: Record<string, () => unknown> = {
    state: () => ({
      exists: true, unlocked,
      admin_pub: unlocked ? "q3Jm0yK0b0gk2sVQ1Q3c8b6m1Jf1n1w2C6o5tB1yZ2A=" : null,
      updater_pub: unlocked ? "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDRGM0E5QjFDMkQ3RTVBNjEKUldSaFduNHRISnM2VDJ5" : null,
      settings: { server: servers.join(", "), release_folder: "C:/install/remote-support/dist", page_title: "Remote support", page_intro: "Download Tether to get help from our support team." },
      servers,
      data_dir: "C:\\Users\\you\\AppData\\Roaming\\Tether-Manage",
      signin,
      source: "https://github.com/fnpanic/tether",
    }),
    signin_status: () => signin,
    signin_start: () => (signin = signedIn("policy-editor")),
    signin_cancel: () => (signin = { ...signin, busy: false, note: "Sign-in cancelled." }),
    signin_out: () => (signin = { offered: true, problem: null, busy: false, signed_in: false, note: "Signed out.", alarm: null, relays: [], manage: [] }),
    proposals_list: () => ({ proposals: proposals[a.kind] ?? [], failed: [] }),
    proposal_put: () => {
      const ids = Object.fromEntries(servers.map((s, i) => [s, `${String(i).repeat(8)}${Date.now().toString(16).slice(-8)}`]));
      proposals[a.kind] = [...(proposals[a.kind] ?? []), { kind: a.kind, author: { key_fingerprint: "e1e2e3e4e5e6e7e8", name: "Erika Editor", oid: "o-9", upn: "erika@example.com" }, created: Math.floor(Date.now() / 1000), note: a.note, serial: a.doc?.serial, doc: a.doc, ids, relays: servers, base: a.base, stale: a.base === { policy: policyHash(), team: `team-${teamDoc.serial}` }[a.kind as string] || a.kind === "release" ? [] : servers }];
      return servers.map((s) => ok(s, { id: ids[s] }));
    },
    proposal_delete: () => {
      for (const k of Object.keys(proposals)) proposals[k] = proposals[k].filter((p) => JSON.stringify(p.ids) !== JSON.stringify(a.ids));
      return servers.map((s) => ok(s));
    },
    team_check: () => (a.doc.oidc_only && !a.doc.oidc ? (() => { throw new Error("oidc_only needs the oidc part (people sign in with it)"); })() : null),
    team_activity: () => ({
      records: activity.filter((r) => (!a.filter?.actor || r.actor?.name.includes(a.filter.actor)) && (!a.filter?.event || r.event === a.filter.event)),
      relays: servers.map((s, i) => ({ server: s, ok: true, records: a.filter?.lines ? (i ? "" : reported(a.filter.since).notes.map((n) => JSON.stringify(n)).join("\n")) : null, head: "ab".repeat(32), more: false, broken: s === R2 && new URLSearchParams(location.search).has("rewritten"), chain: s === R2 && new URLSearchParams(location.search).has("rewritten") ? "broken" : "ok", warnings: s === R2 && new URLSearchParams(location.search).has("rewritten") ? [`${s}: the log no longer continues from the point this PC last read (5d41402abc4b…): records were removed or rewritten since. Compare with a copy kept elsewhere (the relay's journal), then accept the new state.`] : [] })),
    }),
    team_activity_accept: () => null,
    audit_export: () => null,
    keys_unlock: () => (a.passphrase === "wrong" ? (() => { throw new Error("Wrong passphrase, or the key file is damaged."); })() : (unlocked = true)),
    serverkeys_live: () => ({ relays: skLive(), rotation: skRotation }),
    serverkeys_rotation_set: () => (skRotation = a.rotation),
    serverkeys_save_files: () => null,
    serverkeys_delete_files: () => null,
    serverkeys_generate: () => "Qm9vbXRvd25OZXdTZXJ2ZXJLZXlGb3JQcmV2aWV3MDE=",
    serverkeys_publish: () => {
      skAgain = true;
      skList = { serial: skList.serial + 1, keys: a.keys };
      return { serial: skList.serial, relays: servers.map((s) => ok(s, { serial: skList.serial })), signing_checked: true };
    },
    keys_lock: () => (unlocked = false),
    keys_passphrase: () => (a.old === "wrong" ? (() => { throw new Error("Wrong passphrase, or the key file is damaged."); })() : null),
    keys_import_check: () => [],
    settings_set: () => (servers = String(a.settings.server).split(",").map((s: string) => s.trim()).filter(Boolean)),
    admin: () => (a.path === "/api/admin/status" ? status(R1) : admin[a.path] ?? null),
    relays_check: () => servers.map((s) => (silent && s === R1 ? { server: s, ok: false, error: NO_ANSWER, detail: null } : ok(s, status(s)))),
    devices_all: () => (mockQuery.get("access") === "partial" ? { devices: devices.map((d, i) => (i === 3 ? { ...d, access: null, ids: ["305 662 901", "999 000 111"] } : d)), failed: [`${R2}: timed out`] } : { devices, failed: [] }),
    host_keys_all: () => JSON.parse(JSON.stringify(hostKeys)),
    host_key_reset: () => {
      if (!unlocked) throw new Error("Unlock the keys first.");
      for (const r of hostKeys) r.resets = [...r.resets.filter((x) => x.id !== a.id), { id: a.id, device: a.device, at: Math.floor(Date.now() / 1000) }];
      return hostKeys.map((r) => ok(r.server, null));
    },
    host_keys_send: () => {
      for (const r of hostKeys) r.resets = hostKeys[0].resets;
      return hostKeys.map((r) => ok(r.server, null));
    },
    audit_all: () => ({ events: audit.filter((e) => e.ts >= a.since), failed: [], truncated: [] }),
    session_report: () => ({ relays: servers.map((server, i) => ({ server, gaps: [], records: i ? "" : reported(a.since).recs.map((r) => JSON.stringify(r)).join("\n") })), customers: { "305662901": "4711" } }),
    text_save: () => null,
    // `?agentbuild=1`: a build that manages the health monitoring agent (TETHER_HEALTH_AGENT=1).
    features: () => FEATURES.filter((x) => x.area !== "health" || new URLSearchParams(location.search).get("agentbuild") === "1"),
    policy_draft: () => {
      if (!servers.length) throw new Error("No relay is set. Add yours under Status and relays.");
      return [draft, draftBase];
    },
    // `?nosave`: the draft cannot be saved.
    policy_save_draft: () => {
      if (new URLSearchParams(location.search).has("nosave")) throw new Error("The disk is full");
      draftBase = a.base;
      return (draft = a.bundle);
    },
    policy_check: () => {
      const [size, n] = [Math.ceil((JSON.stringify(a.bundle).length * 4) / 3), Object.keys(a.bundle.assignments).length];
      if (size > 256 << 10) throw new Error(`The policy is too large: ${Math.ceil(size / 1024)} KiB. Relays and apps take at most 256 KiB. Its ${n} device assignments make up most of it.`);
    },
    policy_minimum_check: () => [],
    grant_create: () => `mockgrant${Date.now()}`,
    grant_revoke: () => servers.map((s) => ok(s, { note: "Grant revoked" })),
    grants_revoke_pending: () => [],
    grants_info: () => {
      const layers: Record<string, unknown> = {};
      const each = (k: string, l: Layer) => l["health.enrol-grant"]?.value && (layers[k] = { status: "valid", id: "0123456789abcdef0123456789abcdef", exp: now + 300 * 86400, customer: null, made_here: true, renew: false, why: null });
      Object.entries(a.bundle.profiles as Record<string, Layer>).forEach(([p, l]) => each(`profile:${p}`, l));
      Object.entries(a.bundle.groups as Record<string, { overrides: Layer }>).forEach(([g, x]) => each(`group:${g}`, x.overrides));
      return { layers, pending: [], live_revoked: [] };
    },
    policy_preview: () => resolve(a.bundle, a.profile, a.device),
    policy_diff: () => diff(a.from, a.to),
    policy_live: () => {
      if (!servers.length) throw new Error("No relay is set. Add yours under Status and relays.");
      const eff = (p: string) => {
        const e = resolve(liveBundle, p, "");
        return Object.entries(e.values).map(([id, value]) => ({ id, value, locked: e.locked.includes(id), hidden: e.hidden.includes(id), source: liveBundle.profiles[p]?.[id] ? "profile" : "default" }));
      };
      return {
        relays: servers.map((s) => ({ server: s, reachable: true, error: null, serial: relaySerial[s] ?? null, issued_at: liveBundle.issued_at - (relaySerial[s] === liveBundle.serial ? 0 : 86400), verified: true, note: null })),
        serial: liveBundle.serial, issued_at: liveBundle.issued_at,
        effective: { technician: eff("technician"), customer: eff("customer") },
        unconfigured: ["relay4.example.com"].filter((h) => !servers.includes(`https://${h}`)),
        bundle: liveBundle,
        hash: policyHash(),
        split: [],
        previous_key: previousKey,
      };
    },
    policy_publish: () => {
      previousKey = false;
      const serial = liveBundle.serial + 1;
      liveBundle = { ...a.bundle, serial, issued_at: now };
      servers.forEach((s) => (relaySerial[s] = serial));
      return { serial, hash: policyHash(), relays: servers.map((s) => ok(s, { serial })) };
    },
    policy_sync: () => servers.map((s) => {
      const already = relaySerial[s] === liveBundle.serial;
      relaySerial[s] = liveBundle.serial;
      return ok(s, { serial: liveBundle.serial, already });
    }),
    policy_history: () => [4, 3, 2].map((s, i) => ({ serial: s, issued_at: now - i * 86400 * 4, server: true, local: i < 2 })),
    policy_local: () => liveBundle,
    releases_overview: () => ({
      errors: [],
      rows: [
        { channel: "stable", kind: "technician", platform: "windows-x86_64", latest: "0.4.0", relays: [{ server: R1, published: "0.4.0", has_latest: true, error: null }, { server: R2, published: "0.3.1", has_latest: false, error: null }] },
        { channel: "stable", kind: "technician", platform: "darwin-universal", latest: "0.4.0", relays: [{ server: R1, published: "0.4.0", has_latest: true, error: null }, { server: R2, published: null, has_latest: false, error: null }] },
        { channel: "stable", kind: "customer", platform: "windows-x86_64", latest: "0.4.0", relays: [{ server: R1, published: "0.4.0", has_latest: true, error: null }, { server: R2, published: "0.4.0", has_latest: true, error: null }] },
        { channel: "beta", kind: "technician", platform: "windows-x86_64", latest: "0.4.1-beta", relays: [{ server: R1, published: "0.4.0", has_latest: true, error: null }, { server: R2, published: "0.4.0", has_latest: false, error: null }] },
      ].map((r) => ({ ...r, relays: r.relays.filter((x) => servers.includes(x.server)) })),
    }),
    release_sync: () => servers.map((s) => (s === R1 ? ok(s, { already: true }) : ok(s, { url: `${s}/download/…` }))),
    release_scan: () => [
      { kind: "customer", platform: "darwin-universal", version: "0.5.1", file: "dist/macos/TetherQS-0.5.1-universal.zip", published: "0.4.0", newer: true, problem: null },
      { kind: "customer", platform: "windows-x86_64", version: "0.5.1", file: "dist/quick/TetherQS-0.5.1.exe", published: "0.5.1", newer: false, problem: null },
      { kind: "technician", platform: "darwin-universal", version: "0.5.1", file: "dist/macos/Tether_0.5.1_universal.app.tar.gz", published: "0.4.0", newer: true, problem: null },
      { kind: "technician", platform: "windows-x86_64", version: "0.5.1", file: "dist/windows/Tether_0.5.1_x64-setup.exe", published: "0.4.0", newer: true, problem: null },
    ],
    file_hashes: () => (a.paths as string[]).map((p) => ({ name: p.split(/[\\/]/).pop(), sha256: "ab".repeat(32) })),
    release_publish: () => {
      if (uploading) {
        const p = (dir: string, server: string, file: string, sent: number, total: number, done = false) => ({ dir, version: "0.5.1", server, file, sent, total, done, error: null });
        ["CDN", R1, R2].forEach((s) => emit("release-progress", p("customer/darwin-universal", s, "", 0, 0, true)));
        emit("release-progress", p("technician/darwin-universal", R1, "Tether_0.5.1_universal.app.tar.gz", 8_700_000, 17_373_327));
        emit("release-progress", p("technician/darwin-universal", R2, "Tether_0.5.1_universal.app.tar.gz", 15_600_000, 17_373_327));
        return new Promise(() => {});
      }
      if (!mixed) return servers.map((s) => ok(s, { url: `${s}/download/…`, live: true }));
      const n = ++mixedRun;
      const rows = servers.map((s, i) =>
        i === 0
          ? ok(s, { url: `${s}/download/…`, live: true })
          : n === 2
            ? { server: s, ok: false, error: "The upload stalled: the server took nothing for 30 s (1572864 of 3145728 bytes sent). (release index not updated on this relay)", detail: null }
            : ok(s, { live: true, warning: `release index written, so it is live here; legacy latest.json not updated: ${NO_ANSWER} Older apps (before 0.5.24) do not see this release yet; run Publish to missing relays later.` }),
      );
      const late = { server: "Cancel", ok: false, error: `Too late to cancel: Tether_0.5.1_x64-setup.exe 0.5.1 is live on ${servers.join(", ")} (the release index was already being written). To stop devices installing it, halt it under Rollouts.`, detail: null };
      return n === 3 ? [...rows, late] : rows;
    },
    release_cancel: () => null,
    release_index: () => ({
      channel: "stable",
      serial: 12,
      expires: now + 24 * 86400,
      days_left: 24,
      stale: false,
      relays: servers.map((s) => ({ server: s, serial: 12 })),
      entries: [
        { key: "technician/windows-x86_64", version: "0.5.24", percent: 10, halted: false, security: false, mandatory: false, forced: false, start: now - 7200, steps: [[0, 1], [3600, 10], [21600, 50], [86400, 100]], cdn: true },
        { key: "customer/windows-x86_64", version: "0.5.24", percent: 100, halted: false, security: true, mandatory: false, forced: false, start: now - 7200, steps: [[0, 100]], cdn: true },
      ],
    }),
    release_control: () => servers.map((s) => ok(s)),
    release_prune_plan: () => {
      // Canned plan: what the relays held on 2026-11-07, shortened; R2 still publishes 0.5.22.
      const rel = (dir: string, v: string, why: string[], r2: "drop" | "keep" | null, n = 3, size = 34_898_944) => ({
        version: v, files: Array.from({ length: n }, (_, i) => `${dir.startsWith("customer") ? "TetherQS" : "Tether"}-${v}.${i}`), bytes: size,
        why, relays: Object.fromEntries(servers.map((s) => [s, s === R2 ? r2 : why.length ? "keep" : "drop"]).filter(([, x]) => x)), offer: !why.length && r2 !== "keep",
      });
      const keep = a.keep ?? 2;
      const vs = (dir: string) => ["0.5.24", "0.5.23", "0.5.22", "0.5.21", "0.5.20", "0.5.19"].map((v, i) =>
        i === 0 ? rel(dir, v, ["index", "latest.json", "download page"], "keep") : i <= keep ? rel(dir, v, i === 1 ? ["previous", "pinned"] : ["previous"], "keep") : v === "0.5.22" && dir.startsWith("technician") ? rel(dir, v, [], "keep") : rel(dir, v, [], "drop"));
      const groups = ["customer/windows-x86_64", "technician/windows-x86_64", "technician/darwin-universal"].map((dir) => ({ channel: "stable", dir, published: servers.map((s) => ({ server: s, version: "0.5.24" })), versions: vs(dir) }));
      if (silent) groups.forEach((g) => g.versions.forEach((v) => v.offer && Object.assign(v, { offer: false, withheld: true })));
      const offer = groups.flatMap((g) => g.versions.filter((v) => v.offer));
      return { keep, relays: servers, index_differs: false, blocked: silent ? [{ server: R1, error: NO_ANSWER }] : [], groups, offer: { versions: offer.length, files: offer.reduce((n, v) => n + v.files.length, 0), bytes: offer.reduce((n, v) => n + v.bytes, 0) }, kept_versions: groups.flatMap((g) => g.versions).length - offer.length };
    },
    release_prune: () => servers.map((s) => ok(s, { deleted: a.delete, kept: [], gone: [], failed: [], freed_bytes: a.delete.length * 34_898_944 })),
    release_index_refresh: () => [],
    cdn_state: () => ({ enabled: false, base: "", worker: "", credentials: null }),
    cdn_configure: () => null,
    page_render: async () => (await import("./mock-page.html?raw")).default,
    page_publish: () => servers.map((s) => ok(s)),
    page_template_save: () => {
      const file = `${Date.now()}-${String(a.name).replace(/\.html?$/, "").replace(/[^A-Za-z0-9_-]/g, "_")}.html`;
      templates[file] = a.html;
      return file;
    },
    page_template_list: () => Object.keys(templates).sort().reverse().map((file) => ({ file, size: templates[file].length })),
    page_template_delete: () => void delete templates[a.file],
    page_template_read: () => templates[a.file] ?? (() => { throw new Error("missing"); })(),
    page_data: () => {
      const r = (file: string, cdn = false) => ({ version: "0.5.24", file, size: 24_100_000, sha256: "9f".repeat(32), notes: "Faster reconnects.", minimum_version: "", mandatory: false, date: now - 7200, cdn_url: cdn ? `https://tether-dl.example.workers.dev/stable/technician/windows-x86_64/${file}` : null });
      return { "technician/windows-x86_64": r("Tether_0.5.24_x64-setup.exe", true), "customer/windows-x86_64": r("TetherQS-0.5.24.exe"), "technician/darwin-universal": r("Tether_0.5.24_universal.dmg") };
    },
    // Relay 2 missed the first app until "Bring up to date".
    custom_list: () => custom.map((c, i) => {
      const relays = servers.map((s) => ({ server: s, state: i === 0 && s === R2 && !customSynced ? "missing" : "ok" }));
      return { ...c, link: `${R1}/q/${c.token}`, status: c.expires > now ? "active" : "expired", relays, behind: relays.filter((r) => r.state !== "ok").map((r) => r.server) };
    }),
    custom_sync: () => {
      customSynced = true;
      return [ok(R2)];
    },
    custom_save: () => {
      const id = a.args.id ?? Math.random().toString(36).slice(2, 18);
      const token = "TmV3LXByZXZpZXctdG9rZW4tZm9yLXRoZS1tb2NrLTAx";
      const row = { id, name: a.args.name, token, expires: now + a.args.days * 86400, channel: a.args.channel, created: now, downloads: 0, last_download: null, local: { ...a.args, id, issued_at: now } };
      custom = [...custom.filter((c) => c.id !== id), row];
      return { id, link: `${R1}/q/${token}`, relays: servers.map((s) => ok(s)) };
    },
    custom_delete: () => {
      custom = custom.filter((c) => c.id !== a.id);
      return servers.map((s) => ok(s));
    },
    team_load: () => ({ doc: teamDoc, base: `team-${teamDoc.serial}`, signed: teamSigned || param("signed") || param("previouskey"), previous_key: param("previouskey") && !teamSigned, differ: teamSigned ? [] : [R2], split: [], failed: [] }),
    team_publish: () => {
      teamDoc = { ...a.doc, serial: teamDoc.serial + 1 };
      teamSigned = true;
      return { serial: teamDoc.serial, relays: servers.map((s) => ok(s)) };
    },
    access_load: () => {
      const lost = mockQuery.get("access") === "lost" && accessList.serial === 2;
      return {
        list: accessList && { ...accessList, staff: accessList.staff.map((s: any) => (s.key || !a.keys.includes(TEAM_GONE) ? s : { ...s, key: TEAM_GONE, name: "Xaver Old" })) },
        base: `access-${accessList?.serial ?? 0}`,
        reviewed: accessList && !lost ? [[accessList.serial, `access-${accessList.serial}`]] : [],
        differ: lost ? [R1, R2] : withAccess && accessList?.serial === 2 ? [R2] : [],
        split: [], failed: [], rolled_back: lost ? "The relays serve no access list but this PC published access list serial 2." : null, previous_key: false, newer: null,
      };
    },
    access_check: () => {
      const strict = (rules: any[]) => ["required", "accept"].find((m) => rules.some((r) => r.mode === m)) ?? "off";
      return { size: 900, attached: 96 << 10, raised: strict(a.draft.rules) === strict(a.rules) ? "off" : strict(a.draft.rules) };
    },
    access_publish: () => {
      accessList = { ...a.draft, serial: (accessList?.serial ?? 0) + 1, issued_at: now, staff: a.draft.staff.map((s: any, i: number) => ({ ...s, k: `${i}a1b2c3d4e5f6071`.slice(0, 16) })) };
      return { serial: accessList.serial, relays: servers.map((s) => (withAccess && s === R2 ? { server: s, ok: false, error: "Not found on the server. (HTTP 404: no details)", detail: null } : ok(s))) };
    },
    access_key_use: () => ({ used: Object.fromEntries(a.keys.map((k: string) => [k, k === TEAM_B.key ? now - 86400 : null])), failed: [] }),
    diag_list: () => {
      const all = admin["/api/admin/diag"] as { state: string }[];
      // The first ticket was uploaded on two relays (each takes one upload per code).
      const uploads = (t: { ticket: string; uploaded?: number | null; size?: number | null }) =>
        !t.uploaded ? [] : t.ticket === "K7Q2M9XD" ? [{ relay: servers[servers.length - 1], uploaded: t.uploaded, size: t.size }, { relay: servers[0], uploaded: t.uploaded - 900, size: 150_000 }] : [{ relay: servers[0], uploaded: t.uploaded, size: t.size }];
      return { tickets: all.filter((t) => (t.state === "closed") === !!a.archived).map((t) => ({ ...t, relays: servers, uploads: uploads(t as never), upload_relay: uploads(t as never)[0]?.relay })), failed: [] };
    },
    diag_close: () => {
      const t = (admin["/api/admin/diag"] as { ticket: string; state: string; closed?: number }[]).find((x) => x.ticket === a.ticket);
      if (t) Object.assign(t, { state: "closed", closed: now });
      return servers.map((s) => ok(s));
    },
    diag_delete: () => {
      admin["/api/admin/diag"] = (admin["/api/admin/diag"] as { ticket: string }[]).filter((x) => x.ticket !== a.ticket);
      return servers.map((s) => ok(s));
    },
    diag_open: () => ({
      size: 182_000,
      files: [{ name: "diagnostics.json", size: 2100 }, { name: "logs/tether.log", size: 160_000 }, { name: "logs/core.log", size: 21_000 }],
      diagnostics: JSON.stringify({ app: "0.4.0", os: "windows 10.0.26300", route: "443/direct", policy_serial: 4 }, null, 2),
    }),
  };
  if (!(cmd in out)) return null as T;
  return (await out[cmd]()) as T;
}
