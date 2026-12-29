// In-browser stand-in for the Rust backend, used by `npm run dev` outside Tauri and UI screenshots.
import type { Evt } from "./ipc";
import { lang } from "./lang";

type Cb = (e: Evt) => void;
const listeners: Record<string, Cb[]> = { session: [], cm: [], password: [] };

/** A device key's fingerprint as the core formats it (pk_to_fingerprint). */
const FINGERPRINT = "0f1e 2d3c 4b5a 6978 8796 a5b4 c3d2 e1f0 0f1e 2d3c 4b5a 6978 8796 a5b4 c3d2 e1f0";

const state = {
  password: "k7x9q2",
  moved: false,
  options: {} as Record<string, string>,
  peers: [
    { id: "184392571", hostname: "Design-Studio", username: "maria", platform: "Mac OS" },
    { id: "902114538", hostname: "FINANCE-PC-07", username: "j.berg", platform: "Windows" },
    { id: "551870034", hostname: "build-runner", username: "ci", platform: "Linux" },
    { id: "327660915", hostname: "Reception", username: "front", platform: "Windows" },
  ],
};

// Advanced mode's mock fleet is its own chunk, like the page it feeds.
let fleetCache: Promise<import("./mock-fleet").Fleet> | null = null;
const fleet = () => (fleetCache ??= import("./mock-fleet").then((m) => m.fleet()));
const team = { rev: 0, doc: null as unknown, by: "", at: 0 };

// Staff sign-in (`?signin=offered|alarm|noroles`; none: no relay offers it). `?perm=sbom,agent,write,audit`:
// what the signed-in person (or, without sign-in, the roster key) may do; default: everything.
const signin = { signed: false, note: null as string | null };
const q = (k: string) => new URLSearchParams(globalThis.location?.search).get(k);
/** `?admin=1`: the service with a standard user, the prompt accepted; `?admin=no`: declined. */
async function adminPrompt() {
  if (!q("admin")) return;
  await new Promise((r) => setTimeout(r, 300));
  if (q("admin") === "no") throw "This change needs an administrator. Nothing was changed.";
}
function perms() {
  const p = q("perm");
  const has = (x: string) => p === null || p.split(",").includes(x);
  return { write: has("write") && q("team") !== "ro", audit: has("audit"), sbom: has("sbom"), agent: has("agent") };
}
function signinState() {
  const mode = q("signin");
  if (!mode) return { offered: false, busy: false, signed_in: false, relays: [] };
  const relays = signin.signed ? [{ relay: "relay.example.com", ok: true, text: "Signed in." }, mode === "alarm" ? { relay: "relay2.example.com", ok: false, text: "This sign-in was already used at relay2.example.com: someone may have your sign-in. Sign out and tell your administrator." } : { relay: "relay2.example.com", ok: true, text: "Signed in." }] : [];
  const s = { offered: true, busy: false, signed_in: signin.signed, relays, note: signin.note, alarm: signin.signed && mode === "alarm" ? relays[1].text : null };
  if (!signin.signed) return s;
  const roles = ["Tether.Technician", ...(perms().sbom ? ["Tether.Software"] : []), ...(perms().agent ? ["Tether.Agent"] : [])];
  return { ...s, name: "Software Technician", upn: "software@tether.test", roles, exp: Math.floor(Date.now() / 1000) + 3600, customers: ["*"], ...perms() };
}

/** Exported for the UI tests (viewer-mock.e2e.mjs). */
export function emit(event: string, name: string, payload: unknown) {
  for (const cb of listeners[event] ?? []) cb({ name, payload });
}

function rgbaFrame(w: number, h: number, display = 0): ArrayBuffer {
  const buf = new ArrayBuffer(16 + w * h * 4);
  const v = new DataView(buf);
  v.setUint8(0, 1); // PKT_RGBA
  v.setUint8(3, display);
  v.setUint32(4, w, true);
  v.setUint32(8, h, true);
  new Uint8Array(buf, 16).fill(90);
  return buf;
}

/** `?wts=1`: a host with two Windows sessions. As the real one, it shows nothing until the viewer
 *  chose, and ends the connection when that is not the session it runs in, to start again there. */
export const wts = { sid: 1, args: {} as Record<string, unknown> };
function wtsLogin() {
  const names: [number, string][] = [[1, "Console: anna"], [3, "RDP: ben"]];
  const sessions = names.map(([sid, name]) => ({ sid, name: sid === wts.sid ? `${name} (running)` : name }));
  emit("session", "peer_info", { hostname: "TERMINAL-01", username: wts.sid === 1 ? "anna" : "ben", platform: "Windows", displays: [{ x: 0, y: 0, width: 2560, height: 1440 }], current_display: 0, windows: { sessions, current: wts.sid } });
}
function wtsShow() {
  if (wts.args.conn === "file-transfer") emit("session", "folder_files", { id: 0, path: `C:\\Users\\sid${wts.sid}`, is_local: false, only_count: false, entries: [{ name: "Desktop", type: 0, size: 0, modified: 1761900000 }] });
  else (wts.args.video as { onmessage?: (b: ArrayBuffer) => void } | null)?.onmessage?.(rgbaFrame(320, 180));
}

function termLogin() {
  emit("session", "peer_info", { hostname: "Design-Studio", username: "maria", platform: "Windows", displays: [], current_display: 0, can_terminal: true });
}

/** What `session_parent` says about the session a file transfer was opened from. */
export const ft = { parent: "none" };

/** Invitation links; the UI test fills in `claim` to play the customer. */
export const invites = {
  rows: [] as import("./invite").Invite[],
  on: () => (q("invites") ? q("invites") === "locked" : state.options.invitations === "Y"),
};

/** The session window's saved switches. */
const toggles: Record<string, boolean> = { "enable-file-copy-paste": true };

let removed: [number, (typeof state.peers)[number]?] = [-1];

export const mock = {
  async invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    const a = args ?? {};
    // UI tests set `window.__mockCalls = []` to see what the page asked the backend for.
    (globalThis as { __mockCalls?: unknown[] }).__mockCalls?.push({ cmd, args: a });
    switch (cmd) {
      case "status":
        return { id: "731204986", password: state.password, status: Number(q("status") ?? 1), key_confirmed: true, id_notice: state.moved ? "moved" : (q("idnotice") ?? ""), proxy_notice: q("proxy") ?? "", installed: !!q("admin"), needs_admin: !!q("admin"), version: "0.1.0", source: "https://github.com/fnpanic/tether/tree/0123456789abcdef0123456789abcdef01234567" } as T;
      case "device_fingerprint":
        return FINGERPRINT as T;
      // Kept over a reload, as the core keeps it per computer.
      case "session_quality":
        sessionStorage.setItem("tether.mock.quality", String(a.quality));
        return undefined as T;
      case "session_get_toggle":
        return !!toggles[String(a.name)] as T;
      case "session_toggle":
        // The host answers a block with an event of its own; the test sends it.
        if (/block-input$/.test(String(a.name))) return false as T;
        return (toggles[String(a.name)] = !toggles[String(a.name)]) as T;
      case "session_quality_get":
        return (sessionStorage.getItem("tether.mock.quality") ?? "balanced") as T;
      case "take_new_id":
        state.moved = true;
        return undefined as T;
      case "refresh_password":
        state.password = Math.random().toString(36).slice(2, 8);
        return undefined as T;
      case "recent_peers":
        // `?hosts=N` also fills the recent list (Home search shows from 5 devices); `?recent=0` empties it.
        if (new URLSearchParams(location.search).get("recent") === "0") return [] as T;
        return (new URLSearchParams(location.search).has("hosts") ? [...state.peers, ...(await fleet()).peers.slice(0, 40)] : state.peers) as T;
      case "remove_peer":
        removed = [state.peers.findIndex((p) => p.id === a.id), state.peers.find((p) => p.id === a.id)];
        state.peers = state.peers.filter((p) => p.id !== a.id);
        return undefined as T;
      case "restore_peer":
        if (removed[1]) state.peers.splice(removed[0], 0, removed[1]);
        return undefined as T;
      case "tfa_enabled":
        return (state.options["2fa"] === "on") as T;
      case "tfa_begin":
        return "otpauth://totp/Tether:731204986?secret=JBSWY3DPEHPK3PXP&issuer=Tether" as T;
      case "tfa_confirm":
        if (a.code !== "123456") throw "That code is not valid. Check the time on your phone and try again.";
        await adminPrompt();
        state.options["2fa"] = "on";
        return undefined as T;
      case "tfa_disable":
        await adminPrompt();
        state.options["2fa"] = "";
        return undefined as T;
      case "get_option":
        return (state.options[a.key as string] ?? "") as T;
      case "set_option":
        await adminPrompt();
        state.options[a.key as string] = a.value as string;
        return undefined as T;
      case "set_permanent_password":
        if (String(a.password).length < 12) throw "Use at least 12 characters.";
        await adminPrompt();
        return undefined as T;
      case "open_session":
        window.open(`#/session/mock?peer=${a.peer}&conn=${a.conn ?? "default"}${lang === "de" ? "&lang=de" : ""}`, "_blank");
        return "mock" as T;
      case "session_policy_get":
        // `?rec=always`: policy recording.mode.
        return (a.id === "recording.mode" ? (new URLSearchParams(location.search).get("rec") ?? "") : "") as T;
      case "session_parent":
        return ft.parent as T;
      case "session_trust_key":
        return (String(a.typed).length >= 16 && FINGERPRINT.startsWith(String(a.typed))) as T;
      case "session_reconnect":
        if (new URLSearchParams(location.search).has("wts")) setTimeout(wtsLogin, 50);
        return undefined as T;
      case "session_select_windows_session":
        // `wts=stays`: a 0.6.3 host that cannot switch shows its current session instead.
        if (a.sid === wts.sid || new URLSearchParams(location.search).get("wts") === "stays") setTimeout(wtsShow, 20);
        else {
          wts.sid = a.sid as number;
          setTimeout(() => emit("session", "msgbox", { type: "error", title: "Connection Error", text: "Reset by the peer", retry: true }), 50);
        }
        // Until then the answer is not on its way: a call made meanwhile can overtake it.
        await new Promise((r) => setTimeout(r, 10));
        (globalThis as { __mockCalls?: unknown[] }).__mockCalls?.push({ cmd: "windows_session_sent" });
        return undefined as T;
      case "session_start":
        // A terminal: with full rights the core asks first, for a Windows administrator.
        if (a.conn === "terminal" && !q("nohost")) {
          if (a.fullRights) setTimeout(() => emit("session", "msgbox", { type: "terminal-admin-login", title: "", text: "" }), 100);
          else setTimeout(termLogin, 100);
          return undefined as T;
        }
        // `?nohost=1`: nothing comes by itself; the test sends the failure.
        if (q("nohost")) return undefined as T;
        if (new URLSearchParams(globalThis.location?.search).has("wts")) {
          wts.args = { ...a };
          setTimeout(wtsLogin, 100);
          return undefined as T;
        }
        const who = state.peers.find((p) => p.id === a.peer) ?? (a.peer ? (await fleet()).peers.find((p) => p.id === a.peer) : undefined) ?? { hostname: String(a.peer ?? ""), username: "", platform: "Windows" };
        // `?main=1`: the host's main monitor is its second one.
        setTimeout(() => emit("session", "peer_info", { hostname: who.hostname, username: who.username, platform: who.platform, displays: [{ x: 0, y: 0, width: 2560, height: 1440 }, { x: 2560, y: 0, width: 1920, height: 1080 }], can_block_input: true, can_terminal: !q("noterm"), current_display: Number(new URLSearchParams(globalThis.location?.search).get("main") ?? 0) }), 600);
        setTimeout(() => emit("session", "connection_type", { secured: true, direct: true, stream_type: "" }), 650);
        setTimeout(() => emit("session", "fingerprint", { fingerprint: FINGERPRINT }), 650);
        // One grey 16:9 picture (RGBA packet, see video.ts), so the stage and the toolbar show.
        setTimeout(() => (a.video as { onmessage?: (b: ArrayBuffer) => void } | null)?.onmessage?.(rgbaFrame(320, 180)), 700);
        setTimeout(() => emit("session", "quality", { fps: { 0: 60 }, delay: 14, target_bitrate: 3800, codec: "H264", speed: "4.2MB/s" }), 900);
        return undefined as T;
      // The second window (`#/session/mock/2`) is a tab of its own: here the first one learns of it, there it lives alone.
      case "session_second_open":
        emit("session", "second", { display: a.display });
        return undefined as T;
      case "session_second_close":
        emit("session", "second", { display: null });
        return undefined as T;
      case "session_second_start": {
        const displays = [{ x: 0, y: 0, width: 2560, height: 1440 }, { x: 2560, y: 0, width: 1920, height: 1080 }, { x: -1280, y: 0, width: 1280, height: 720 }].slice(0, Number(q("monitors") ?? 2));
        setTimeout(() => emit("session", "main", { live: true, name: "Design-Studio", displays, display: 0, viewOnly: false, pointer: false, sharpen: "off" }), 100);
        setTimeout(() => (a.video as { onmessage?: (b: ArrayBuffer) => void }).onmessage?.(rgbaFrame(320, 180, 1)), 200);
        return 1 as T;
      }
      case "recordings_list":
        return {
          folder: "C:\\Users\\demo\\Videos\\Tether",
          custom: false,
          locked: false,
          items: [
            { name: "2026-11-05_14-03-22_Design-Studio_184392571.webm", peer_id: "184392571", peer_name: "Design-Studio", started_ms: 1793973802000, duration_s: 725, size: 48_234_112, pending: false },
            { name: "2026-11-04_09-12-40_402118736.mp4", peer_id: "402118736", peer_name: "", started_ms: 1793869960000, duration_s: 94, size: 6_120_448, pending: true },
          ],
        } as T;
      case "session_admin_login":
        setTimeout(termLogin, 100);
        return undefined as T;
      case "session_terminal_open":
        setTimeout(() => {
          emit("session", "terminal", { type: "opened", success: true, message: "" });
          emit("session", "terminal", { type: "data", data: btoa("Windows PowerShell\r\n\r\nPS C:\\Users\\maria> ") });
        }, 50);
        return undefined as T;
      case "session_terminal_input":
        // What a shell does: it shows what is typed.
        emit("session", "terminal", { type: "data", data: btoa(unescape(encodeURIComponent(String(a.data).replace(/\r/g, "\r\n")))) });
        return undefined as T;
      case "cm_clients":
        // `?cm=terminal|terminal-full`: a terminal that asks and one that is open.
        if (q("cm")?.startsWith("terminal")) {
          const base = { name: "Anna Berg", verified: { name: "Anna Berg", org: "Example IT", in_area: true }, keyboard: false, clipboard: true, audio: true, file: true, restart: true, recording: false, block_input: false, is_file_transfer: false, is_terminal: true, terminal_full_rights: q("cm") === "terminal-full" };
          return [{ ...base, id: 1, peer_id: "184392571", authorized: false }, { ...base, id: 2, peer_id: "902114538", name: "Ben Kurz", authorized: true }] as T;
        }
        // `?cm=1`: only the first (a request).
        return [{ id: 1, peer_id: "184392571", name: q("verified") ? "Anna Berg" : "maria@Design-Studio", verified: q("verified") ? { name: "Anna Berg", org: "Example IT", in_area: q("verified") !== "out" } : null, authorized: false, keyboard: true, clipboard: true, audio: true, file: true, restart: true, recording: false, block_input: false, is_file_transfer: false },
          { id: 2, peer_id: "902114538", name: "j.berg@FINANCE-PC-07", authorized: true, keyboard: true, clipboard: true, audio: true, file: true, restart: true, recording: false, block_input: false, is_file_transfer: false }].slice(0, new URLSearchParams(location.search).get("cm") === "1" ? 1 : 2) as T;
      case "policy_state": {
        // `?ui=forced|off` in the page URL: policy ui.advanced for the mode tests.
        const ui = new URLSearchParams(location.search).get("ui");
        // `?invites=locked|off`: policy connect.invitations.
        if (q("invites")) return { profile: "technician", serial: 1, group: null, values: { "connect.invitations": invites.on() ? "Y" : "N" }, locked: ["connect.invitations"], hidden: [], sources: ["profile"] } as T;
        // `?note=1` (or `none`: a relay before 1.0): policy session.note.
        if (q("note")) return { profile: "technician", serial: 1, group: null, values: { "session.note": "Y" }, locked: [], hidden: [], sources: ["profile"] } as T;
        return (ui ? { profile: "technician", serial: 1, group: null, values: { "ui.advanced": ui }, locked: ["ui.advanced"], hidden: [], sources: ["profile"] } : undefined) as T;
      }
      case "language":
        return (state.options["tether-language"] ?? "") as T;
      case "set_language":
        state.options["tether-language"] = String(a.language);
        return (a.language === "de") as T;
      case "invites_enabled":
        return invites.on() as T;
      case "invites_switch":
        state.options.invitations = a.on ? "Y" : "N";
        if (!a.on) invites.rows = [];
        return { open: 0, relays: [] } as T;
      case "invites_create": {
        if (q("invite") === "old") throw "This server is too old for invitations. Ask your administrator to update it.";
        const t = Math.floor(Date.now() / 1000), id = String(invites.rows.length + 1), code = "K7Q2-M9XD-4HPB";
        const row = { relay: "relay.example.com", id, created: t, expires: t + Number(a.minutes) * 60, claim: null, opened_again: 0, refused: 0, link: `https://relay.example.com/q/i#${code}`, code, error: null };
        invites.rows.push(row);
        return { ...row } as T;
      }
      case "invites_list":
        // `?invite=silent`: a server that does not answer.
        return { rows: invites.rows.map((r) => ({ ...r })), missing: q("invite") === "silent" ? [{ relay: "relay2.example.com", error: "offline: no route", again: true }] : [] } as T;
      case "invites_withdraw":
        if (q("invite") === "down") throw "Not withdrawn yet: the server cannot be reached.";
        invites.rows = invites.rows.filter((r) => r.id !== a.id);
        return undefined as T;
      case "invites_connect":
        return "k9" as T;
      case "main_window_fit":
        return undefined as T;
      case "hosts_peers":
        return [...state.peers.map((p, i) => ({ ...p, last: Math.floor(Date.now() / 1000) - i * 3600 })), ...(await fleet()).peers] as T;
      case "hosts_store_load":
        try {
          const f = await fleet();
          return (localStorage.getItem("tether.mock.hostsStore") ?? (f.peers.length ? f.store : null)) as T;
        } catch {
          return null as T;
        }
      case "hosts_store_save":
        if (String(a.doc).length > 16 * 1024 * 1024) throw "The host list is too large to save (16 MB).";
        try {
          localStorage.setItem("tether.mock.hostsStore", String(a.doc));
        } catch {
          /* quota: keep in memory only */
        }
        return undefined as T;
      case "hosts_online": {
        await new Promise((r) => setTimeout(r, 120));
        const f = await fleet();
        return (a.ids as string[]).filter((id) => f.online.has(id) || id === "184392571" || id === "551870034") as T;
      }
      case "sessions_open":
        return [
          { key: "k1", peer: "184392571", conn: "default" },
          { key: "k2", peer: "551870034", conn: "file-transfer" },
        ] as T;
      case "session_focus_window":
        return true as T;
      case "team_identity":
        return { key: "q2o5n0d6m7m3l1k8p4g2b7r9x0c5v8z1a3s6d9f2g4h=", fingerprint: "9F3A-12B0-C4D1-77E2",
          // `?area=acme*,beta` (or none, unlisted): an access list.
          access: q("area") === null ? null : { org: "Example IT", scope: q("area") === "unlisted" ? null : q("area") === "none" ? [] : q("area")!.split(","), terminal: !q("noterm") } } as T;
      case "team_me":
        if (signin.signed) return { name: "Software Technician", ...perms(), customers: ["*"], service: false } as T;
        if (new URLSearchParams(location.search).get("team") === "none") throw "not-member: This app is not in your organisation's team. Send its key to your administrator.";
        // `?team=ro`: a member without write permission.
        return { name: "Anna (Helpdesk)", write: new URLSearchParams(location.search).get("team") !== "ro", audit: true, ...(q("perm") === null ? {} : { sbom: perms().sbom, agent: perms().agent }), ...(q("note") === "1" && { notes: true }) } as T;
      case "team_permissions":
        return { signed_in: signin.signed, ...perms() } as T;
      case "team_audit_export":
        return undefined as T;
      case "team_signin_status":
        return signinState() as T;
      case "team_sign_in":
        await new Promise((r) => setTimeout(r, 300));
        if (q("signin") === "noroles") {
          signin.note = "relay.example.com: Your account has no Tether role. Ask your administrator to assign one. · relay2.example.com: Your account has no Tether role. Ask your administrator to assign one.";
          throw signin.note;
        }
        Object.assign(signin, { signed: true, note: null });
        return signinState() as T;
      case "team_sign_out":
        Object.assign(signin, { signed: false, note: "Signed out." });
        return signinState() as T;
      case "team_signin_cancel":
        return signinState() as T;
      case "team_devices":
        return (await fleet()).org as T;
      case "team_status":
        return [
          { relay: "relay.example.com", hosts: (await fleet()).status },
          { relay: "relay2.example.com", hosts: (await fleet()).second },
        ] as T;
      case "team_status_host":
        return (await fleet()).report(String(a.uuid)) as T;
      case "team_status_sbom":
        return (await fleet()).sbom(String(a.uuid)) as T;
      case "team_status_software":
        return (await fleet()).software(String(a.relay), String(a.q), String(a.v ?? "")) as T;
      case "team_status_find": {
        const f = await fleet();
        const all = [...f.status.map((s) => ({ ...s, relay: "relay.example.com" })), ...f.second.map((s) => ({ ...s, relay: "relay2.example.com" }))];
        return all.filter((x) => x.tether_id === a.id) as T;
      }
      case "team_status_link":
        return (await fleet()).link(String(a.uuid), String(a.tetherId)) as T;
      case "team_status_unlink":
        return (await fleet()).unlink(String(a.uuid)) as T;
      case "team_status_allow_claim":
        return (await fleet()).allowClaim(String(a.uuid)) as T;
      case "team_status_remove":
        return (await fleet()).remove(String(a.uuid)) as T;
      case "team_tags_get":
        return { relay: "relay.example.com", only: true, rev: team.rev, doc: team.doc, updated_by: team.by, updated_at: team.at } as T;
      case "team_tags_put":
        if (a.rev !== team.rev) return { ok: false, conflict: { rev: team.rev, doc: team.doc } } as T;
        team.rev++;
        team.doc = JSON.parse(String(a.doc));
        team.by = "Anna (Helpdesk)";
        team.at = Math.floor(Date.now() / 1000);
        return { ok: true, rev: team.rev } as T;
      case "team_audit": {
        // `?auditdown`: the relay that has this host's records does not answer.
        if (q("auditdown") !== null) return { rows: [], missing: ["relay.example.com"] } as T;
        const t = Math.floor(Date.now() / 1000);
        const rows = [
          { ts: t - 3600, action: "login", id: a.device, session_id: "17212879163948211", peer_id: "731204986", peer_name: "anna", conn_type: "remote", ip: "198.51.100.7" },
          { ts: t - 2400, action: "disconnect", id: a.device },
          { ts: t - 86400 * 3, action: "login", id: a.device, session_id: "9007199254740993", peer_id: "402118736", peer_name: "ben", conn_type: "file_transfer", ip: "203.0.113.20" },
        ];
        return { rows, missing: [] } as T;
      }
      // `?notefail=<text>` until the address changes: no relay stored it. `?noteslow=<ms>`: it takes that long.
      case "session_note":
        if (q("noteslow")) await new Promise((r) => setTimeout(r, Number(q("noteslow"))));
        if (q("notefail")) throw q("notefail");
        return undefined as T;
      case "note_open":
        return undefined as T;
      // `?agentbuild=1`: a build that manages the health monitoring agent (TETHER_HEALTH_AGENT=1).
      case "health_agent_build":
        return (q("agentbuild") === "1") as T;
      case "session_agent":
      case "health_agent_status": {
        // `?agent=<state>`: what the (remote, or for Settings this) computer answers to `status`;
        // install and remove succeed after a moment. Without it Settings shows no agent line.
        const want = new URLSearchParams(location.search).get("agent");
        if (cmd === "health_agent_status" && !want) throw "unknown command";
        const t = Math.floor(Date.now() / 1000);
        await new Promise((r) => setTimeout(r, a.action === "status" || !a.action ? 300 : 1200));
        if (a.action === "install") return { state: "installed", version: "0.2.0", installed_by: "session", detail: "Installed 0.2.0, linked to 731204986; first report within five minutes.", at: t } as T;
        if (a.action === "remove") return { state: "removed-by-tether", version: "", installed_by: "session", detail: "Removed: the agent's service, folders and enrolment are gone.", at: t } as T;
        const st = want ?? "not-installed";
        // The host's own reasons (agent_elevated.rs, agent.rs) for the states whose detail the dialog shows as its added line.
        const detail: Record<string, string> = {
          failed: "no relay answered with the agent's index",
          "not-allowed": "Windows would not ask for confirmation on this computer; the person at the computer can install it there.",
          busy: "Tether is installing the agent; ask for the status later",
        };
        return { state: st, version: st.startsWith("installed") ? "0.2.0" : "", installed_by: st === "installed" ? "policy" : "", detail: Object.hasOwn(detail, st) ? detail[st] : "", at: st === "not-installed" ? 0 : t - 3 * 86400 } as T;
      }
      // `?agentcard=1`: the home view's Install card (policy install, Tether without its service);
      // Install… ends as if the person declined the prompt.
      case "health_agent_offer":
        return (new URLSearchParams(location.search).get("agentcard") === "1") as T;
      case "health_agent_install":
        await new Promise((r) => setTimeout(r, 800));
        return { state: "not-installed", version: "", installed_by: "", detail: "Administrator approval was not given (declined, or no administrator's name and password).", at: 0 } as T;
      case "session_keyboard":
        return { dir: "pc-mac", shortcuts: true, system_keys: true, alt_tab_remote: false, hook: true } as T;
      case "fs_home_dir":
        return "C:\\Users\\demo" as T;
      case "fs_local_dir":
        return { path: a.path, entries: [{ name: "Documents", type: 1, size: 0, modified: 1761900000 }, { name: "Downloads", type: 1, size: 0, modified: 1761900000 }, { name: "report-q3.pdf", type: 4, size: 2483021, modified: 1761900000 }, { name: "notes.txt", type: 4, size: 1204, modified: 1761900000 }] } as T;
      case "diag_info": {
        // Settings › Diagnostics as on a real install (long names, two relays, one route failing).
        const t = Math.floor(Date.now() / 1000);
        return {
          version: "0.5.27",
          id: "731204986",
          os: "Windows 10.0.26300 (Workstation)",
          policy: { serial: 12, group: "Reception desks Hamburg", sources: ["relay", "cache"] },
          relay: "relay-eu-west-1.support.example-company-name.com",
          proxy: "http://proxy.corp.example-company-name.internal:3128",
          proxyNotice: q("proxy") ?? "",
          dns: { host: "relay-eu-west-1.support.example-company-name.com", addrs: ["203.0.113.10", "2001:db8::10"], ms: 4 },
          routes: [
            { url: "wss://relay-eu-west-1.support.example-company-name.com/ws/id", via_proxy: true, ok: true, error: "", ms: 229, at: t - 60 },
            { url: "wss://relay-us-east-2.support.example-company-name.com/ws/id", via_proxy: false, ok: false, error: "connection timed out after 5 s (tcp connect to 203.0.113.9:443)", ms: 5000, at: t - 60 },
          ],
          errors: ["[2026-11-08 09:12:40] WARN relay-us-east-2.support.example-company-name.com: connection timed out after 5 s"],
          verboseUntil: 0,
          logDir: "C:\Users\demo\AppData\Roaming\Tether\log",
        } as T;
      }
      case "diag_upload":
        // The code K7Q2M9XD is accepted; any other gets the message for an unreachable relay.
        await new Promise((r) => setTimeout(r, 150));
        if (a.ticket !== "K7Q2M9XD") throw "Could not reach the support server. Try again later; if it keeps failing, ask your support contact for a new code.";
        return undefined as T;
      default:
        return undefined as T;
    }
  },
  async listen(event: string, cb: Cb) {
    listeners[event].push(cb);
    return () => {
      listeners[event] = listeners[event].filter((x) => x !== cb);
    };
  },
};
