// Layout audit (docs/ui-audit.md): node tools/ui-audit.mjs <desktop|quick|manage|service> <label> [scenario-regex]
// Every window state x window size x light/dark in Edge (mock mode; TetherQS with a Tauri IPC stand-in).
// Screenshots and findings.json -> $UIAUDIT_OUT (default C:/vms/uiaudit)/<app>/<label>/. Needs `npm ci` per app.
import { createRequire } from "node:module";
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
const CLONE = process.env.CLONE ?? new URL("..", import.meta.url).pathname.replace(/^\/([A-Z]:)/, "$1");
const require = createRequire(`${CLONE}/apps/desktop/package.json`);
const { chromium } = require("playwright-core");

const [app, phase, filter] = process.argv.slice(2);
const OUT = `${process.env.UIAUDIT_OUT ?? "C:/vms/uiaudit"}/${app}/${phase}`;
mkdirSync(OUT, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- window size sets: [name, w, h, dpr]
// A maximized window on 1366x768 gets the work area: screen / scale minus the Windows 11 taskbar,
// which is 48 CSS px at any scale (measured in the VM at 150 %: 911x464, taskbar 72 device px).
const TASKBAR = 48, work = (scale) => [Math.floor(1366 / scale), Math.floor(768 / scale) - TASKBAR, scale];
const common = [["1280x720", 1280, 720 - TASKBAR, 1], ["1366@125", ...work(1.25)], ["1366@150", ...work(1.5)]];
const SIZES = {
  main: [["default", 1000, 660, 1], ["min", 820, 560, 1], ...common],
  adv: [["default", 1280, 800, 1], ["min", 1000, 600, 1], ...common],
  session: [["default", 1280, 800, 1], ["min", 640, 400, 1], ...common],
  cm: [["fixed", 380, 560, 1], ["small-screen", 380, work(1.5)[1], 1.5]],
  quick: [["fixed", 420, 560, 1], ["small-screen", 420, work(1.5)[1], 1.5]],
  manage: [["default", 1180, 800, 1], ["min", 900, 600, 1], ...common],
};

// ---- helpers for actions
/** In the page: on how many lines the text of `el` stands. */
const lines = (el) => { const r = document.createRange(); r.selectNodeContents(el); return new Set([...r.getClientRects()].map((x) => Math.round(x.top))).size; };
// Layout is checked here, not speed: ten windows with 5000 hosts each keep a small CI machine busy for seconds.
const CLICK = 20000;
/** The session toolbar hides 2.2 s after the start, sooner than a busy PC gets here: its handle brings it back. */
const btn = async (p, name) => {
  const b = p.getByRole("button", { name, exact: typeof name === "string" }).first();
  const handle = p.getByRole("button", { name: /^(Show toolbar|Symbolleiste anzeigen)$/ });
  await b.or(handle).first().waitFor({ timeout: CLICK });
  if (!(await b.isVisible()) && (await handle.isVisible())) await handle.click();
  await b.click({ timeout: CLICK });
};
/** What is read out when a listed person asks: who it is, and that the computer is not in their area. */
const saysWho = async (p, inArea) => {
  const s = await p.getByRole("alert").filter({ hasText: "Anna Berg" }).innerText({ timeout: CLICK });
  if (!/(Verified|Geprüft): Anna Berg, /.test(s) || inArea === /(not in this person's area|nicht zum Bereich dieser Person)/.test(s)) throw new Error(`the alert says: ${s}`);
};
const txt = (p, re) => p.getByText(re).first().click({ timeout: CLICK });

/** Desktop: an event from the backend, sent through the mock. */
const emitMock = (event, name, payload) => (p) => p.evaluate(async ([event, name, payload]) => (await import("/src/lib/mock.ts")).emit(event, name, payload), [event, name, payload]);
/** In the page of a German window: texts and labels that are still English. Names and texts of others are not. */
async function englishLeft() {
  const { TEXTS } = await import("/src/lib/lang.ts");
  const en = new Set(Object.values(TEXTS).filter((x) => x.en !== x.de).map((x) => x.en.trim()));
  const de = new Set(Object.values(TEXTS).map((x) => x.de.trim()));
  const all = [];
  for (const el of document.querySelectorAll("#root *")) {
    if (el.closest("[role=option], pre, [data-check], table")) continue;
    if (el.tagName !== "TEXTAREA") for (const n of el.childNodes) if (n.nodeType === 3) all.push(n.textContent.trim());
    for (const a of ["aria-label", "title", "placeholder"]) if (el.hasAttribute(a)) all.push(el.getAttribute(a).trim());
  }
  return [...new Set(all)].filter((s) => (en.has(s) && !de.has(s)) || /\b(the|is|are|and|of|to|not|your|with|for|this|on|by)\b/.test(s.replace(/\S+:\S+/g, ""))).filter((s) => !s.includes("zzzz")).map((s) => ["english", s.slice(0, 120)]);
}

/** In the page of a Windows contrast theme (`*-contrast`): what is a switch, on or selected can be told apart. */
function contrast() {
  const out = [], bg = (el) => getComputedStyle(el).backgroundColor, seen = (el) => el.getClientRects().length > 0;
  const page = bg(document.body), name = (el) => (el.getAttribute("aria-label") || el.innerText || el.title).trim().slice(0, 40);
  if (!matchMedia("(forced-colors: active)").matches) return [["contrast", "forced colours are not on"]];
  const tracks = { true: new Set(), false: new Set() };
  for (const s of [...document.querySelectorAll("[role=switch]")].filter(seen)) {
    tracks[s.getAttribute("aria-checked")]?.add(bg(s));
    if (bg(s.firstElementChild) === bg(s)) out.push(["contrast", `the knob of "${name(s)}" cannot be seen`]);
  }
  if ([...tracks.true].some((c) => tracks.false.has(c))) out.push(["contrast", "on and off switches look the same"]);
  for (const b of [...document.querySelectorAll("button")].filter(seen)) if (!parseFloat(getComputedStyle(b).borderTopWidth)) out.push(["contrast", `no border: ${name(b)}`]);
  for (const x of [...document.querySelectorAll("[aria-checked=true],[aria-pressed=true],[aria-selected=true],[aria-current=true]")].filter(seen)) if (bg(x) === page) out.push(["contrast", `selected, but looks like the rest: ${name(x)}`]);
  return out;
}

// ---- TetherQS stand-in for Tauri IPC
function fakeTauri(state) {
  let n = 0;
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
    transformCallback: (cb) => { const id = ++n; (window.__cbs ??= {})[id] = cb; return id; },
    unregisterCallback: () => {},
    convertFileSrc: (s) => s,
    invoke: async (cmd, args) => {
      if (cmd === "state") return state;
      if (cmd === "plugin:event|listen") { (window.__listeners ??= {})[args.event] = args.handler; return ++n; }
      if (cmd === "health_agent_consent_pending") return state.agentAsk ?? null;
      if (cmd === "diag_upload") throw state.uploadError;
      if (cmd === "diagnostics") return { version: "0.5.26", id: state.id, fingerprint: "0f1e 2d3c 4b5a 6978 8796 a5b4 c3d2 e1f0 0f1e 2d3c 4b5a 6978 8796 a5b4 c3d2 e1f0", servers: ["https://relay-eu-west-1.support.example-company-name.com", "https://relay-us-east-2.support.example-company-name.com"], source: "https://github.com/example/tether/tree/v0.5.26", proxy: "http://proxy.corp.example-company-name.internal:3128", elevated: false, policy_serial: 12, policy_group: "Reception desks Hamburg" };
      if (cmd === "diagnostics_probe") return args.server.includes("us") ? { reachable: false, ms: null, error: "connection timed out after 5 s (tcp connect to 203.0.113.9:21116)" } : { reachable: true, ms: 23, error: null };
      if (cmd === "elevate") return new Promise(() => {}); // the restart is running
      if (cmd === "update_check") return "TetherQS 0.5.26 is up to date";
      return cmd.startsWith("plugin:") ? (cmd.endsWith("listen") ? ++n : false) : null;
    },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
}
const PERMS = ["keyboard", "clipboard", "file", "audio", "restart"].map((name) => ({ name, allowed: true, locked: name === "restart" }));
const qclient = (id, o = {}) => ({ id, peer_id: String(100000000 + id), name: "Thomas", authorized: true, is_file_transfer: false, keyboard: true, clipboard: true, file: true, audio: true, restart: true, block_input: false, ...o });
const qstateEn = (o = {}, b = {}, u = {}) => ({
  id: "731204986", password: "k7x9q2", status: 1, version: "0.5.26", elevated: false, blocked: false, mac: null,
  branding: { title: "Tether Support", accent: "#0071e3", elevate: true, chat: true, approve_mode: "", consent_text: "Your technician wants to record this session.", diagnostics: true, perms: PERMS, custom_app: null, logo: "", ...b },
  update: { available: null, notes: "", required: false, forced_at: null, installing: false, error: null, check_failed: false, progress: null, serial: 1, stale: false, phase: "", waiting_idle: false, ...u },
  clients: [], after_restart: true, ...o,
});
const LONG = "Praxis Dr. med. Hans-Joachim Müller-Lüdenscheidt und Kollegen Gemeinschaftspraxis";

// ---- scenarios: [name, sizeSet, path, opts]
const APPS = {
  desktop: {
    dir: "desktop", port: 5231,
    scenarios: [
      // The main window in both languages.
      ...["en", "de"].flatMap((lang) => {
        const tr = (en, de) => (lang === "de" ? de : en);
        const at = (path) => path + tr("", "?lang=de");
        const SECTIONS = [["security", "Security", "Sicherheit"], ["unattended", "Unattended access", "Unbeaufsichtigt"], ["recording", "Recording", "Aufzeichnung"], ["appearance", "Appearance", "Darstellung"], ["network", "Network", "Netzwerk"], ["diagnostics", "Diagnostics", "Diagnose"], ["about", "About", "Info"]];
        return [
          ["home", "main", at("/#/")],
          ["home-many", "main", at("/?hosts=200#/")],
          ["home-empty", "main", at("/?recent=0#/")],
          ["home-id-refused", "main", at("/?idnotice=held%203FA9%2001C2%2077DE%2040B1#/"), { act: (p) => btn(p, tr("Use a new ID", "Neue ID verwenden")) }],
          ["hosts-id-refused", "adv", at("/?hosts=50&idnotice=held%203FA9%2001C2%2077DE%2040B1#/hosts")],
          ["home-more-menu", "main", at("/#/"), { act: (p) => btn(p, tr(/^More for /, /^Mehr zu /)) }],
          ["home-longid", "main", at("/#/"), { act: (p) => p.getByRole("combobox", { name: tr("Remote device ID", "ID des entfernten Computers") }).fill("1234567890123456789012345678901234567890") }],
          ["home-search-none", "main", at("/?hosts=200#/"), { act: (p) => p.getByRole("textbox", { name: tr("Search recent devices", "Zuletzt verwendete Geräte durchsuchen") }).fill("zzzzzz") }],
          ...SECTIONS.map(([id, en, de]) => [`settings-${id}`, "main", at("/#/"), { act: async (p) => { await btn(p, tr("Settings", "Einstellungen")); await p.getByRole("dialog", { name: tr("Settings", "Einstellungen") }).getByRole("button", { name: tr(en, de), exact: true }).click(); } }]),
          ...[["settings-diag-sent", "K7Q2M9XD"], ["settings-diag-error", "ZZZZZZZZ"]].map(([n, code]) => [n, "main", at("/#/"), { act: async (p) => { await btn(p, tr("Settings", "Einstellungen")); await p.getByRole("dialog", { name: tr("Settings", "Einstellungen") }).getByRole("button", { name: tr("Diagnostics", "Diagnose"), exact: true }).click(); await p.getByRole("textbox", { name: tr("Support ticket code", "Ticket-Code vom Support") }).fill(code); await btn(p, tr("Send to support", "An den Support senden")); await sleep(400); await p.getByRole("button", { name: tr("Send to support", "An den Support senden") }).scrollIntoViewIfNeeded(); } }]),
          // Where the access list lets this app connect to.
          ...[["groups", "acme*,beta-office,servers-frankfurt*"], ["all", "*"], ["none", "none"], ["unlisted", "unlisted"]].map(([n, area]) => [`settings-area-${n}`, "main", at(`/?area=${area}#/`), { act: async (p) => { await btn(p, tr("Settings", "Einstellungen")); await p.getByTestId("own-area").scrollIntoViewIfNeeded({ timeout: CLICK }); } }]),
          ["settings-contrast", "main", at("/#/"), { contrast: true, act: async (p) => { await btn(p, tr("Settings", "Einstellungen")); await p.getByRole("dialog", { name: tr("Settings", "Einstellungen") }).getByRole("button", { name: tr("Security", "Sicherheit") }).click(); }, expect: contrast }],
          ["hosts-contrast", "adv", at("/?hosts=50#/hosts"), { contrast: true, act: (p) => p.getByRole("grid", { name: "Hosts" }).getByRole("row").nth(1).click(), expect: contrast }],
          ["recordings", "main", at("/#/"), { act: (p) => btn(p, tr("Recordings", "Aufzeichnungen")) }],
          ["hosts", "adv", at("/?hosts=5000#/hosts")],
          ["hosts-empty", "adv", at("/?hosts=0#/hosts")],
          ["hosts-none-found", "adv", at("/?hosts=5000#/hosts"), { act: (p) => p.getByRole("combobox", { name: tr("Search hosts", "Hosts suchen") }).fill("zzzzzzzz") }],
          ["hosts-detail", "adv", at("/?hosts=5000#/hosts"), { act: async (p) => { await p.getByRole("grid", { name: "Hosts" }).getByRole("row").nth(1).click(); } }],
          ["hosts-selection", "adv", at("/?hosts=5000#/hosts"), { act: async (p) => { await p.getByRole("checkbox", { name: tr("Select all shown", "Alle angezeigten auswählen") }).click(); } }],
          ["hosts-palette", "adv", at("/?hosts=5000#/hosts"), { act: (p) => btn(p, tr("Open command palette", "Befehlspalette öffnen")) }],
          ["hosts-tag-rules", "adv", at("/?hosts=5000#/hosts"), { act: (p) => btn(p, tr("Tag rules", "Tag-Regeln")) }],
          ["hosts-tag-colours", "adv", at("/?hosts=5000#/hosts"), { act: (p) => btn(p, tr("Tag colours", "Tag-Farben")) }],
          ["hosts-team", "adv", at("/?hosts=5000#/hosts"), { act: (p) => btn(p, "Team") }],
          ["hosts-open-sessions", "adv", at("/?hosts=5000#/hosts"), { act: (p) => btn(p, tr("Open sessions", "Offene Sitzungen")) }],
          ["hosts-shortcuts", "adv", at("/?hosts=5000#/hosts"), { act: (p) => btn(p, tr("Keyboard shortcuts", "Tastenkürzel")) }],
          ["hosts-settings", "adv", at("/?hosts=5000#/hosts"), { act: (p) => btn(p, tr("Settings", "Einstellungen")) }],
          ["home-invite", "main", at("/?invites=locked#/"), { act: (p) => btn(p, tr("Invite customer", "Kunden einladen")) }],
          ...[["add", "Add host", "Host hinzufügen"], ["import", "Import", "Importieren"], ["export", "Export", "Exportieren"]].map(([id, en, de]) => [`hosts-${id}`, "adv", at("/?hosts=200#/hosts"), { act: async (p) => { await btn(p, tr("Open command palette", "Befehlspalette öffnen")); await p.keyboard.type(tr(en, de)); await p.keyboard.press("Enter"); } }]),
          ["hosts-health", "adv", at("/?hosts=200#/hosts"), { act: async (p) => {
            const id = await p.evaluate(async () => (await (await import("/src/lib/mock.ts")).mock.invoke("team_status"))[0].hosts.find((h) => h.overall === "crit").tether_id);
            await p.getByRole("combobox", { name: tr("Search hosts", "Hosts suchen") }).fill(id); await sleep(400);
            await p.getByRole("grid", { name: "Hosts" }).getByRole("row").nth(1).click(); await p.getByTestId("health-section").scrollIntoViewIfNeeded();
          } }],
        ].map(([name, set, path, o = {}]) => (lang === "de" ? [`${name}-de`, set, path, { ...o, expect: o.expect ?? englishLeft }] : [name, set, path, o]));
      }),
      ["cm-contrast", "cm", "/#/cm", { contrast: true, act: (p) => p.locator("button", { hasText: /@/ }).nth(1).click(), expect: contrast }],
      ["session-options-contrast", "session", "/#/session/mock?peer=184392571", { contrast: true, act: (p) => btn(p, "Session options"), expect: contrast }],
      // The windows of a connection: every state in both languages.
      ...["en", "de"].flatMap((lang) => {
        const tr = (en, de) => (lang === "de" ? de : en);
        const m = (o) => emitMock("session", "msgbox", { title: "Connection Error", text: "", retry: false, ...o });
        const session = (q = "") => `/${q}#/session/mock?peer=184392571${tr("", "&lang=de")}`;
        const files = session() + "&conn=file-transfer", terminal = session() + "&conn=terminal";
        const shell = (p) => p.getByTestId("term-account").waitFor({ timeout: CLICK });
        const cm = (q = "") => `/${q}#/cm${tr("", "?lang=de")}`;
        const actions = (p) => btn(p, tr("Remote actions", "Aktionen am entfernten Computer"));
        const pin = (p) => btn(p, tr("Pin toolbar", "Symbolleiste anheften")); // a state that takes longer than the toolbar stays
        const agent = async (p) => { await pin(p); await actions(p); await btn(p, /^(Health monitoring agent|Überwachungsprogramm)/); await p.getByTestId("agent-dialog").getByRole("button").nth(1).waitFor(); };
        const select = (p, pane, ...names) => (async () => { for (const n of names) await p.getByRole("listbox").nth(pane).getByRole("option", { name: n }).click({ modifiers: ["Control"] }); })();
        const listing = emitMock("session", "folder_files", { id: 0, path: "C:\\Users\\maria", is_local: false, entries: [{ name: "Archive", type: 0, size: 0 }, { name: "Link", type: 2, size: 0 }, { name: "report-q3.pdf", type: 4, size: 2483021 }] });
        const keyChanged = emitMock("session", "key_changed", null);
        // With the keyboard alone: the field has the focus.
        const keyWrong = async (p) => { await keyChanged(p); await p.locator("#key-line:focus").waitFor(); await p.keyboard.type("0000 0000 0000 0000"); await p.keyboard.press("Enter"); await p.getByText(tr("This does not match", "Das passt nicht")).waitFor({ timeout: CLICK }); if (!(await p.getByRole("alert").last().evaluate((e) => e.getBoundingClientRect().bottom <= innerHeight + 1))) throw new Error("the refusal is outside the window"); };
        const upload = async (p) => { await select(p, 0, "Documents", "report-q3.pdf"); await btn(p, tr(/^Upload/, /^Hochladen/)); await sleep(200); };
        return [
          ["cm", "cm", cm()],
          ["cm-second", "cm", cm(), { act: (p) => p.locator("button", { hasText: /@/ }).nth(1).click() }],
          ...["in", "out"].map((v) => [`cm-verified-${v}`, "cm", cm(`?verified=${v}`), { act: async (p) => { await p.getByTestId("cm-verified").waitFor({ timeout: CLICK }); await saysWho(p, v === "in"); } }]),
          ["cm-chat", "cm", cm(), { act: async (p) => { await p.locator("button", { hasText: /@/ }).nth(1).click(); await p.getByRole("radio").nth(1).click(); } }],
          ["cm-message", "cm", cm(), { act: emitMock("cm", "chat", { id: 2, text: "Hi, I am connecting now. " + "z".repeat(200) }) }],
          ["cm-consent", "cm", cm(), { act: emitMock("cm", "record_consent_request", { conn_id: 2, peer_name: LONG, text: "The technician wants to record this session. Allow?" }) }],
          ["cm-agent", "cm", cm(), { act: async (p) => { await p.locator("button", { hasText: /@/ }).nth(1).click(); await emitMock("cm", "health_agent", { id: 2, action: "install", outcome: "installed" })(p); } }],
          ["cm-none", "cm", cm(), { act: async (p) => { for (const id of [1, 2]) await emitMock("cm", "remove_connection", { id })(p); } }],
          ...[["files", { is_file_transfer: true }], ["camera", { is_view_camera: true }], ["terminal", { is_terminal: true }], ["network", { port_forward: "192.168.100.200:3389" }]].map(([n, c]) => [`cm-${n}`, "cm", cm("?cm=1"), { act: emitMock("cm", "add_connection", { ...qclient(1, { authorized: false, name: LONG }), ...c }) }]),
          ...["terminal", "terminal-full"].map((n) => [`cm-${n}-open`, "cm", cm(`?cm=${n}`), { act: (p) => p.getByRole("button", { name: "Ben Kurz" }).click() }]),
          ["terminal", "session", terminal, { act: shell }],
          ["terminal-paste", "session", terminal, { act: async (p) => { await shell(p); await p.evaluate(() => { const d = new DataTransfer(); d.setData("text/plain", "dir\nwhoami\n"); document.querySelector(".xterm-helper-textarea").dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: d })); }); await p.getByRole("dialog").waitFor(); } }],
          ["terminal-full-ask", "session", terminal, { act: async (p) => { await shell(p); await btn(p, tr("Open with full rights", "Mit vollen Rechten öffnen")); await p.getByRole("dialog").waitFor(); } }],
          ["terminal-full-login", "session", terminal, { act: async (p) => { await shell(p); await emitMock("session", "msgbox", { type: "terminal-admin-login-password", title: "", text: "" })(p); } }],
          ["terminal-lost", "session", terminal, { act: async (p) => { await shell(p); await m({ type: "error", text: "Reset by the peer" })(p); } }],
          ["terminal-refused", "session", terminal, { act: async (p) => { await shell(p); await m({ type: "error", title: "Login Error", text: "You may not open a terminal on this computer. Ask your administrator." })(p); } }],
          ["session", "session", session()],
          ["session-second", "session", `/?monitors=3#/session/mock/2${tr("", "?lang=de")}`],
          ["session-keyboard", "session", session(), { act: (p) => btn(p, tr("Keyboard", "Tastatur")) }],
          ["session-options", "session", session(), { act: (p) => btn(p, tr("Session options", "Sitzungsoptionen")) }],
          ["session-blocked", "session", session(), { act: async (p) => { await emitMock("session", "block_input", { on: true })(p); await emitMock("session", "permission", { name: "audio", value: false })(p); await btn(p, tr("Session options", "Sitzungsoptionen")); } }],
          ["session-local", "session", session(), { act: async (p) => { await p.locator("canvas").focus(); await p.keyboard.press("Control+Alt+Home"); } }],
          ["session-actions", "session", session("?agentbuild=1"), { act: actions }],
          ["session-lock-confirm", "session", session(), { act: async (p) => { await actions(p); await p.getByText(tr("Lock screen…", "Bildschirm sperren …")).click(); } }],
          ["session-restart-confirm", "session", session(), { act: async (p) => { await actions(p); await p.getByText(tr("Restart…", "Neu starten …")).click(); } }],
          ["session-quality", "session", session(), { act: (p) => p.locator(`button[title="${tr("Image quality", "Bildqualität")}"]`).click() }],
          ["session-stats", "session", session(), { act: (p) => btn(p, tr("Statistics", "Statistik")) }],
          ["session-chat", "session", session(), { act: (p) => btn(p, /^Chat/) }],
          ["session-notes", "session", session(), { act: async (p) => { await emitMock("session", "permission", { name: "keyboard", value: false })(p); await m({ type: "custom-uac-nocancel" })(p); await m({ type: "custom-elevated-foreground-nocancel" })(p); } }],
          ["session-notes-local", "session", session(), { act: async (p) => { await m({ type: "custom-uac-nocancel" })(p); await m({ type: "custom-elevated-foreground-nocancel" })(p); await p.locator("canvas").focus(); await p.keyboard.press("Control+Alt+Home"); await p.getByTestId("kbd-local").waitFor(); } }],
          ["session-refused", "session", session("?rec=ask"), { act: async (p) => { await emitMock("session", "portable_service", { running: false })(p); await m({ type: "elevation-error", text: "it is turned off by policy on that computer." })(p); } }],
          ["session-password", "session", session("?nohost=1"), { act: m({ type: "input-password", text: "saved-password-outdated" }) }],
          ["session-key", "session", session("?nohost=1"), { act: keyChanged }],
          ["session-key-wrong", "session", session("?nohost=1"), { act: keyWrong }],
          ["session-waiting", "session", session("?nohost=1"), { act: m({ type: "wait-remote-accept-nook" }) }],
          ["session-error", "session", session("?nohost=1"), { act: m({ type: "error", title: "Connection blocked", text: "This connection could not be end-to-end encrypted, so it was refused. Check that both devices use the same server key." }) }],
          ["session-offline", "session", session("?nohost=1"), { act: m({ type: "error", text: "Remote desktop is offline" }) }],
          ["session-reconnecting", "session", session(), { act: m({ type: "error", text: "Timeout", retry: true }) }],
          ["session-restarting", "session", session(), { act: async (p) => { const text = "Connection in progress. Please wait."; await m({ type: "restarting", title: "Restarting remote device", text })(p); await p.getByText(tr(text, "Bitte warten Sie.")).waitFor(); } }],
          ["session-mac", "session", session("?nohost=1"), { act: async (p) => { await m({ type: "tether-mac-permission", title: "screen-recording,accessibility" })(p); await emitMock("session", "close_success", {})(p); } }],
          ["session-windows", "session", session("?wts=1")],
          ["session-agent", "session", session("?agentbuild=1"), { act: agent }],
          ["session-agent-install", "session", session("?agentbuild=1&agent=removed-locally"), { act: async (p) => { await agent(p); await p.getByTestId("agent-dialog").getByRole("button").first().click(); } }],
          ["session-agent-busy", "session", session("?agentbuild=1&agent=busy"), { act: agent }],
          ...[["installed", "not-installed", tr("Install", "Installieren")], ["removed", "installed", tr("Remove", "Entfernen")]].map(([n, state, name]) => [`session-agent-${n}`, "session", session(`?agentbuild=1&agent=${state}`), { act: async (p) => {
            const d = p.getByTestId("agent-dialog");
            await agent(p); await d.getByRole("button").first().click(); await d.getByRole("button", { name, exact: true }).click(); await d.getByText(tr(/^(Installed 0|Removed:)/, /^(Installiert|Entfernt:)/)).waitFor();
          } }]),
          // The first computer of the mock fleet that has a health report.
          ["session-health", "session", session("?hosts=200"), { act: async (p) => {
            const id = await p.evaluate(async () => (await (await import("/src/lib/mock.ts")).mock.invoke("team_status"))[0].hosts.find((h) => h.overall === "crit").tether_id);
            await p.evaluate((id) => { location.hash = location.hash.replace("184392571", id); location.reload(); }, id);
            await pin(p); await btn(p, tr(/^Health/, /^Zustand/)); await sleep(800); await p.evaluate(() => document.querySelectorAll("[data-testid=health-section] button[aria-expanded=false]").forEach((b) => /^(Raw|Roh)/.test(b.innerText) || b.click())); await sleep(500);
          } }],
          ["filetransfer", "session", files],
          ["filetransfer-jobs", "session", files, { act: async (p) => { await upload(p); await emitMock("session", "job_error", { id: 1, err: "Not copied: a.txt (in use)" })(p); await emitMock("session", "job_done", { id: 2, file_num: 0 })(p); await select(p, 0, "Downloads"); await btn(p, tr(/^Upload/, /^Hochladen/)); } }],
          ["filetransfer-exists", "session", files, { act: async (p) => { await upload(p); await emitMock("session", "override_file", { id: 1, file_num: 0, to: "C:\\Users\\maria\\report-q3.pdf", is_upload: true, is_identical: true })(p); } }],
          ["filetransfer-delete", "session", files, { act: async (p) => { await listing(p); await select(p, 1, "Archive", "Link", "report-q3.pdf"); await btn(p, tr("Delete 3 items", "3 Elemente löschen")); } }],
          ["filetransfer-newfolder", "session", files, { act: (p) => btn(p, tr("New folder", "Neuer Ordner")) }],
          ["filetransfer-password", "session", files.replace("/#", "/?nohost=1#"), { act: m({ type: "re-input-password" }) }],
          ["filetransfer-key", "session", files.replace("/#", "/?nohost=1#"), { act: keyWrong }],
          ["filetransfer-lost", "session", files, { act: async (p) => { await upload(p); await m({ type: "error", text: "Connection not allowed" })(p); } }],
        ].map(([name, set, path, o = {}]) => (lang === "de" ? [`${name}-de`, set, path, { ...o, expect: englishLeft }] : [name, set, path, o]));
      }),
    ],
  },
  quick: {
    dir: "quick", port: 5232,
    // Every state in both languages; `tr`: what the backend would send.
    scenarios: ["en", "de"].flatMap((lang) => {
      const tr = (en, de) => (lang === "de" ? de : en);
      const qstate = (o, b = {}, u = {}) => qstateEn({ lang, ...o }, { welcome: tr("Give this ID and password to your support technician.", "Nennen Sie Ihrem Techniker diese ID und das Passwort."), ...b }, { last_check: tr("TetherQS 0.5.26 is up to date.", "TetherQS 0.5.26 ist aktuell."), ...u });
      return [
        ["idle", "quick", "/", { state: qstate() }],
        ["idle-id-moved", "quick", "/", { state: qstate({ moved: true }), act: (p) => p.getByTestId("qs-id-moved").getByText(/^(This device has a new ID|Dieses Gerät hat eine neue ID)/).waitFor() }],
        ["idle-click-only", "quick", "/", { state: qstate({}, { approve_mode: "click" }) }],
        ["idle-long-branding", "quick", "/", { state: qstate({ status: 0 }, { title: LONG, welcome: LONG + ". " + LONG, custom_app: LONG, logo: "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='200' height='40'%3E%3Crect width='200' height='40' fill='%23e30'/%3E%3C/svg%3E" }) }],
        ["idle-update-mac", "quick", "/", { state: qstate({ mac: { screen: false, accessibility: false } }, {}, { available: "0.5.27", forced_at: Math.floor(Date.now() / 1000) + 600, error: tr("download failed: error decoding response body: operation timed out", "Der Download ist fehlgeschlagen: error decoding response body: operation timed out") }) }],
        ["idle-blocked", "quick", "/", { state: qstate({ blocked: true, status: 2 }, {}, { available: "0.5.27", installing: true, progress: [3, 10] }) }],
        ["request", "quick", "/", { state: qstate({ clients: [qclient(1, { authorized: false, name: LONG })] }) }],
        ["request-plain", "quick", "/", { state: qstate({ clients: [qclient(1, { authorized: false, name: "Thomas Example" })] }, { approve_mode: "both" }) }],
        ...[true, false].flatMap((in_area) => [false, true].map((authorized) => [`${authorized ? "session" : "request"}-verified-${in_area ? "in" : "out"}`, "quick", "/",
          { state: qstate({ clients: [qclient(1, { authorized, name: "Anna Berg", verified: { name: "Anna Berg", org: LONG.slice(0, 64), in_area } })] }), act: async (p) => { await p.getByTestId("qs-verified").waitFor({ timeout: CLICK }); if (!authorized) await saysWho(p, in_area); } }])),
        ["request-update-mac", "quick", "/", { state: qstate({ mac: { screen: true, accessibility: false }, clients: [qclient(1, { authorized: false })] }, {}, { available: "0.5.27" }) }],
        ["session", "quick", "/", { state: qstate({ clients: [qclient(1, { name: LONG })] }) }],
        ["session-contrast", "quick", "/", { contrast: true, state: qstate({ clients: [qclient(1, { name: LONG }), qclient(2, { audio: false })] }), expect: contrast }],
        ["session-recording", "quick", "/", { state: qstate({ clients: [qclient(1, { name: LONG, recording: true })] }) }],
        ["session-chat", "quick", "/", { state: qstate({ clients: [qclient(1)] }), emit: [{ name: "chat", payload: { id: 1, text: "Hi, I am connecting now. " + "z".repeat(200) } }], act: async (p) => { await p.getByTestId("qs-tab-chat").click(); for (const m of ["Hello", "x".repeat(300), "https://example.com/a/very/long/link/without/spaces/" + "y".repeat(120)]) { await p.getByTestId("qs-chat-input").fill(m); await p.getByTestId("qs-chat-input").press("Enter"); } } }],
        ["session-two", "quick", "/", { state: qstate({ clients: [qclient(1), qclient(2, { name: "Second technician" })] }, {}, { available: "0.5.27" }) }],
        ["session-two-chat", "quick", "/", { state: qstate({ clients: [qclient(1), qclient(2)] }), act: (p) => p.getByTestId("qs-tab-chat").nth(1).click() }],
        ["help", "quick", "/", { state: qstate({}, { custom_app: LONG }, { stale: true }), act: async (p) => { await btn(p, /^(Help|Hilfe)$/); await sleep(300); if (!/^([0-9a-f]{4} ){15}[0-9a-f]{4}$/.test(await p.getByTestId("fingerprint").textContent())) throw new Error("fingerprint not as in the technician's window"); if ((await p.getByTestId("fingerprint").evaluate(lines)) !== 4) throw new Error("fingerprint not on four lines as in the technician's window"); } }],
        ["idle-no-host", "quick", "/", { state: qstate({ status: -1 }), act: (p) => p.getByTestId("qs-offline").getByText(/(open it again|öffnen Sie es noch einmal)\./).waitFor({ timeout: CLICK }) }],
        // A lost connection is said after 5 s, a failed copy at once, and both can be read.
        ["idle-offline", "quick", "/", { state: qstate({ status: -2 }), act: async (p) => { await p.getByTestId("qs-offline").waitFor({ timeout: CLICK }); await p.getByTestId("qs-offline").getByRole("button").click(); await p.getByTestId("fingerprint").waitFor(); await btn(p, /^(Back|Zurück)$/); } }],
        ["idle-copy-refused", "quick", "/", { state: qstate(), act: async (p) => { await p.evaluate(() => Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async () => Promise.reject(new Error("refused")) } })); await btn(p, /^(Copy ID|ID kopieren)$/); await p.getByText(/^(Could not copy|Kopieren hat nicht geklappt)/).waitFor(); } }],
        ["consent", "quick", "/", { state: qstate({ clients: [qclient(1)] }), emit: [{ name: "record_consent_request", payload: { conn_id: 1, peer_name: LONG, text: LONG + ". " + LONG + ". " + LONG } }] }],
        ["idle-elevated", "quick", "/", { state: qstate({ elevated: true }, {}, { available: "0.5.27", waiting_idle: true }) }],
        ["idle-elevating", "quick", "/", { state: qstate(), act: (p) => btn(p, /^(Allow admin access|Adminzugriff erlauben)$/) }],
        ["idle-copied", "quick", "/", { state: qstate(), act: async (p) => { await btn(p, /^(Show password|Passwort anzeigen)$/); await btn(p, /^(Copy ID|ID kopieren)$/); } }],
        ...[["files", { is_file_transfer: true }], ["camera", { is_view_camera: true }], ["terminal", { is_terminal: true }], ["network", { port_forward: "192.168.100.200:3389" }]].map(([n, c]) => [`request-${n}`, "quick", "/", { state: qstate({ clients: [qclient(1, { authorized: false, name: "", ...c })] }, { approve_mode: "click" }) }]),
        // Still there after 4 s.
        ["request-refused", "quick", "/", { state: qstate(), emit: [{ name: "refused", payload: { reason: "update-required" } }], act: async (p) => { await sleep(3600); if (!(await p.locator("[role=status][popover]").isVisible())) throw new Error("the message is gone"); } }],
        ["idle-incoming-off", "quick", "/", { state: qstate({ incoming_off: true }) }],
        ["idle-update-failed", "quick", "/", { state: qstate({ blocked: true }, {}, { available: "0.5.27", error: tr("Version 0.5.27 did not start, so version 0.5.26 stays in use: could not restart: no answer within 45 s", "Version 0.5.27 ist nicht gestartet. Version 0.5.26 bleibt in Betrieb: TetherQS konnte nicht neu starten: keine Antwort innerhalb von 45 s") }) }],
        ["session-agent", "quick", "/", { state: qstate({ clients: [qclient(1)] }), emit: [{ name: "health_agent", payload: { id: 1, action: "install", outcome: "installed" } }] }],
        ["session-files", "quick", "/", { state: qstate({ clients: [qclient(1, { recording: true }), qclient(2, { is_file_transfer: true, peer_id: "100000001" })] }) }],
        ["session-chat-empty", "quick", "/", { state: qstate({ clients: [qclient(1)] }), act: (p) => p.getByTestId("qs-tab-chat").click() }],
        ["help-send", "quick", "/", { state: qstate({ uploadError: tr("Could not reach the support server. Try again later; if it keeps failing, ask your support contact for a new code.", "Der Support-Server ist nicht erreichbar. Bitte versuchen Sie es später noch einmal. Klappt es weiterhin nicht, fragen Sie den Support nach einem neuen Code.") }, { diagnostics_upload: true }, { last_check: tr("relay-eu-west-1.support.example-company-name.com: error sending request: connection timed out", "relay-eu-west-1.support.example-company-name.com: error sending request: connection timed out"), check_failed: true }), act: async (p) => { await btn(p, /^(Help|Hilfe)$/); await p.getByTestId("qs-diag-code").fill("K7Q2M9XD"); await p.getByTestId("qs-diag-code").press("Enter"); await p.getByTestId("qs-diag-result").scrollIntoViewIfNeeded(); } }],
        ["consent-default", "quick", "/", { state: qstate({ clients: [qclient(1)] }), emit: [{ name: "record_consent_request", payload: { conn_id: 1, peer_name: "", text: tr("The technician wants to record this session. Allow?", "Der Techniker möchte diese Sitzung aufzeichnen. Erlauben Sie das?") } }] }],
        // The texts of agent_elevated.rs `dialog`.
        ["agent-install", "quick", "/", { state: qstate({ clients: [qclient(1)], agentAsk: { id: 1, title: tr("Install the health monitoring program?", "Programm zur Überwachung dieses Computers installieren?"), paragraphs: tr(
          ["A technician (support of TetherQS) asks to install Tether Monitor.", "Your support organisation: Example Practice IT", "Name given by the technician (not verified): Thomas", "It runs in the background as a Windows service, stays on this computer after this session, and sends information about the computer's state and installed software to relay-eu-west-1.support.example-company-name.com.", "What it sends is listed in Tether's privacy policy (PRIVACY.md in Tether's documentation, rows “Health report” and “Software list”).", "You can remove it at any time in Settings › Apps › Tether Monitor.", "Windows will ask for administrator approval next."],
          ["Ein Techniker (Support von TetherQS) möchte Tether Monitor installieren.", "Ihre Support-Organisation: Example Practice IT", "Vom Techniker angegebener Name (nicht geprüft): Thomas", "Es läuft als Windows-Dienst im Hintergrund, bleibt nach dieser Sitzung auf diesem Computer und sendet Informationen über den Zustand des Computers und die installierte Software an relay-eu-west-1.support.example-company-name.com.", "Was gesendet wird, steht in der Datenschutzerklärung von Tether (auf Englisch: PRIVACY.md, Zeilen „Health report“ und „Software list“).", "Sie können es jederzeit unter Einstellungen › Apps › Tether Monitor entfernen.", "Als Nächstes fragt Windows nach der Zustimmung eines Administrators."],
        ), yes: tr("Install", "Installieren"), no: tr("Don't install", "Nicht installieren") } }) , expect: () => (/^(Don't install|Nicht installieren)$/.test(document.activeElement?.innerText) ? [] : [["agent-focus", "the declining button does not have the focus"]]) }],
      ].map(([name, ...rest]) => [lang === "de" ? `${name}-de` : name, ...rest]);
    }),
  },
  manage: {
    dir: "manage", port: 5233,
    scenarios: [
      ["gate-unlock", "manage", "/", { noUnlock: true }],
      ["gate-error", "manage", "/", { noUnlock: true, act: async (p) => { await p.locator("input[type=password]").first().fill("wrong"); await p.locator("input[type=password]").first().press("Enter"); await p.getByRole("alert").waitFor(); } }],
      ...["Status and relays", "Policy", "Devices", "Sessions", "Team", "Releases", "Download page", "Custom apps", "Diagnostics", "Keys"].map((n) => [`page-${n.split(" ")[0].toLowerCase()}`, "manage", "/", { page: n }]),
      ["page-team-activity", "manage", "/", { page: "Team activity" }],
      ["team-activity-rewritten", "manage", "/?rewritten", { page: "Team activity" }],
      ["devices-keys", "manage", "/?hostkeys&enforce", { page: "Devices", act: (p) => p.getByText(/has no admin key: it cannot take approvals/).waitFor({ timeout: CLICK }) }],
      ["devices-keys-allow", "manage", "/?hostkeys", { page: "Devices", act: async (p) => { await p.getByRole("button", { name: "Allow this device…" }).last().click({ timeout: CLICK }); const d = p.getByRole("dialog"); for (const t of ["01C2 01C2 01C2 01C2", /is online now/, /or a stranger/]) await d.getByText(t).waitFor({ timeout: CLICK }); } }],
      ["devices-keys-allowed", "manage", "/?hostkeys", { page: "Devices", act: async (p) => { await btn(p, "Send to all relays"); await p.getByText("has every approval").first().waitFor({ timeout: CLICK }); await btn(p, "Allow this device…"); await p.getByRole("dialog").getByRole("button", { name: "Allow this device" }).click({ timeout: CLICK }); await btn(p, "Done"); await p.getByText("allowed, waiting for the device").waitFor({ timeout: CLICK }); } }],
      ["devices-keys-allow-old", "manage", "/?hostkeys&enforce&old", { page: "Devices", act: async (p) => { await btn(p, "Allow this device…"); const d = p.getByRole("dialog"); for (const t of [/--set-id 305662901/, /no admin key there/]) await d.getByText(t).first().waitFor({ timeout: CLICK }); await d.getByRole("button", { name: "Allow this device" }).click({ timeout: CLICK }); for (const t of [/hbbs ignores it/, /still has to take this ID again/]) await d.getByText(t).waitFor({ timeout: CLICK }); } }],
      ["page-devices-many", "manage", "/?many", { page: "Devices" }],
      ["page-sessions-many", "manage", "/?many", { page: "Sessions" }],
      ["sessions-report", "manage", "/", { page: "Sessions", act: async (p) => { await p.getByRole("radio", { name: "Monthly report" }).click({ timeout: CLICK }); await p.getByTestId("report-row").first().waitFor({ timeout: CLICK }); } }],
      ["policy-not-saved", "manage", "/?nosave", { page: "Policy", act: async (p) => { await p.getByRole("main").getByRole("switch").first().click({ timeout: CLICK }); await sleep(3500); await p.getByRole("alert").getByText(/^Could not save the draft/).waitFor(); } }],
      ["policy-contrast", "manage", "/", { page: "Policy", contrast: true, expect: contrast }],
      ["policy-new-group", "manage", "/", { page: "Policy", act: (p) => btn(p, "New group") }],
      ["team-add", "manage", "/", { page: "Team", act: (p) => btn(p, "Add key entry") }],
      ["team-add-manage", "manage", "/", { page: "Team", act: async (p) => { await btn(p, "Add key entry"); await p.getByRole("checkbox", { name: "Operator" }).check({ timeout: CLICK }); await p.getByRole("dialog").getByText(/must run 0\.8\.0/).scrollIntoViewIfNeeded(); } }],
      ["team-manage-roles", "manage", "/", { page: "Team", act: async (p) => { await btn(p, "Ben Kraus: Tether Manage roles"); await p.getByRole("checkbox", { name: "Key holder" }).check({ timeout: CLICK }); await p.getByRole("checkbox", { name: "Operator" }).check({ timeout: CLICK }); await btn(p, "Use these roles"); if (await p.getByRole("switch", { name: "Ben Kraus: write" }).isEnabled()) throw new Error("team permissions beside Tether Manage roles"); } }],
      // Taking the last role away would make a technician: not saved.
      ["team-manage-roles-none", "manage", "/", { page: "Team", act: async (p) => { await btn(p, "Ben Kraus: Tether Manage roles"); await p.getByRole("checkbox", { name: "Operator" }).check({ timeout: CLICK }); await btn(p, "Use these roles"); await btn(p, "Ben Kraus: Tether Manage roles"); await p.getByRole("checkbox", { name: "Operator" }).uncheck({ timeout: CLICK }); await p.getByText(/would be a technician entry/).waitFor({ timeout: CLICK }); if (await p.getByRole("button", { name: "Use these roles" }).isEnabled()) throw new Error("saves an entry without roles"); } }],
      // Publishing waits for the version tick; old relays are named.
      ["team-manage-publish", "manage", "/", { page: "Team", act: async (p) => { await btn(p, "Ben Kraus: Tether Manage roles"); await p.getByRole("checkbox", { name: "Operator" }).check({ timeout: CLICK }); await btn(p, "Use these roles"); await btn(p, "Sign and publish…"); const d = p.getByRole("dialog"), go = d.getByRole("button", { name: /^Sign and publish · 2/ }); await d.getByText(/older than 0\.8\.0 and refuses/).first().waitFor({ timeout: CLICK }); if (await go.isEnabled()) throw new Error("publishes without the tick"); await d.getByRole("checkbox", { name: /runs 0\.8\.0 or newer/ }).check({ timeout: CLICK }); await d.getByRole("checkbox", { name: /I compared the fingerprint/ }).check({ timeout: CLICK }); if (!(await go.isEnabled())) throw new Error("does not publish with the ticks"); } }],
      // A key replaced under the same name: both fingerprints, and publishing waits for the comparison. A role change alone does not.
      ["team-key-replaced", "manage", "/?signed", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"), go = d.getByRole("button", { name: /^Sign and publish · 2/ }), tick = d.getByRole("checkbox", { name: /I compared the fingerprint/ }); await p.getByRole("switch", { name: "Ben Kraus: write" }).click({ timeout: CLICK }); await btn(p, "Sign and publish…"); await d.getByText(/gains write/).waitFor({ timeout: CLICK }); if ((await tick.count()) || !(await go.isEnabled())) throw new Error("asks for a comparison without a new key"); await d.getByRole("button", { name: "Cancel" }).click(); await btn(p, "Remove Ben Kraus"); await btn(p, "Take the entry out of the draft"); await btn(p, "Add key entry"); await d.getByLabel("Name").fill("Ben Kraus"); await d.getByLabel("Public key").fill("QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1xdXl8="); await btn(p, "Add"); await btn(p, "Sign and publish…"); await d.getByText(/key replaced, [0-9A-F]{4}(-[0-9A-F]{4}){3} → [0-9A-F]{4}(-[0-9A-F]{4}){3}\./).waitFor({ timeout: CLICK }); if (await go.isEnabled()) throw new Error("publishes without the comparison"); await tick.check({ timeout: CLICK }); if (!(await go.isEnabled())) throw new Error("does not publish with the tick"); } }],
      // The access list: started from nothing, no computer refused; a list with an unknown key, reports and an older relay.
      ["access-none", "manage", "/", { page: "Team", act: (p) => btn(p, "Set up an access list") }],
      ["access", "manage", "/?access", { page: "Team", act: async (p) => { const c = p.getByText(/^Reported by 2 of 6 computers/); await c.waitFor({ timeout: CLICK }); await p.getByText("Unknown key").waitFor({ timeout: CLICK }); await p.getByText(/^Anna Berger: no use at a relay seen/).waitFor({ timeout: CLICK }); await p.getByRole("heading", { name: "Who may connect to which computer" }).scrollIntoViewIfNeeded(); } }],
      // Whoever reaches a relay can send such a report: the computers are named.
      ["access-ahead", "manage", "/?access=ahead", { page: "Team", act: async (p) => { const a = p.getByRole("alert").filter({ hasText: "1 computer reports access list serial 9" }); await a.getByText("Show 1 computer").click({ timeout: CLICK }); await a.scrollIntoViewIfNeeded(); } }],
      // Nobody with everything is left: a tick of its own.
      ["access-nobody", "manage", "/?access&signed", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"), go = d.getByRole("button", { name: /^Sign and publish · 2/ }); await btn(p, "Change what Anna Berger may connect to"); await d.getByRole("radio", { name: "No computer" }).click({ timeout: CLICK }); await btn(p, "Use this"); await p.getByLabel("Tether, all others: who gets in").selectOption("required", { timeout: CLICK }); await btn(p, "Sign and publish…"); await d.getByRole("checkbox", { name: /I checked these points/ }).check({ timeout: CLICK }); await d.getByText(/no key may connect to everything, while/).waitFor({ timeout: CLICK }); if (await go.isEnabled()) throw new Error("locks everybody out without the tick"); await d.getByRole("checkbox", { name: /I want that no key/ }).check({ timeout: CLICK }); if (!(await go.isEnabled())) throw new Error("does not publish with the tick"); } }],
      ["access-rules", "manage", "/?access", { page: "Team", act: async (p) => { await p.getByLabel("Group of Tether computers with an own line").fill("servers*"); await btn(p, "Own line"); await p.getByLabel("Tether, group servers*: who gets in").selectOption("required", { timeout: CLICK }); await p.getByLabel("Tether, group servers*: who gets in").scrollIntoViewIfNeeded(); } }],
      ["access-contrast", "manage", "/?access", { page: "Team", contrast: true, act: async (p) => { await p.getByText("Unknown key").waitFor({ timeout: CLICK }); await p.getByRole("heading", { name: "Who may connect to which computer" }).scrollIntoViewIfNeeded(); }, expect: contrast }],
      ["access-area", "manage", "/?access", { page: "Team", act: async (p) => { await btn(p, "Change what Ben Kraus may connect to"); await p.getByRole("dialog").getByText(/^Covers now: front-desk \(1\); together 1 computer\./).waitFor({ timeout: CLICK }); } }],
      // The terminal right: off until it is ticked, security-relevant in the review, on the page ever since, also while the published list is read.
      ["access-terminal", "manage", "/?access&signed", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"), tick = d.getByRole("checkbox", { name: /^Terminal: may open a command line/ }), open = () => btn(p, "Change what Ben Kraus may connect to"); await open(); if (await tick.isChecked()) throw new Error("ticked by default"); await tick.check({ timeout: CLICK }); await btn(p, "Use this"); await btn(p, "Sign and publish…"); await d.getByText("Ben Kraus may open a command line on front-desk, acme*").waitFor({ timeout: CLICK }); await p.evaluate(() => new MutationObserver(() => { const row = document.querySelector("[aria-label='Change what Ben Kraus may connect to']")?.closest("tr"); if (row && !row.textContent.includes("Terminal")) window.rightLost = true; }).observe(document.body, { subtree: true, childList: true, characterData: true })); await d.getByRole("button", { name: /^Sign and publish · 2/ }).click({ timeout: CLICK }); await d.getByText(/Access list: Not found/).waitFor({ timeout: CLICK }); await btn(p, "Done"); await p.getByRole("row", { name: /Ben Kraus.*Terminal, where the policy allows it/ }).waitFor({ timeout: CLICK }); await open(); if (!(await tick.isChecked()) || (await p.evaluate(() => window.rightLost))) throw new Error("not ticked after the publish"); } }],
      // Somebody who left the team, but not yet the list, is added again: what the entry still allows is new to review.
      ["access-readded", "manage", "/?access&signed", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"); await p.getByText("Unknown key").waitFor({ timeout: CLICK }); await btn(p, "Add key entry"); await d.getByLabel("Name").fill("Xaver Old"); await d.getByLabel("Public key").fill("QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1xdXl8="); await d.getByRole("button", { name: "Add", exact: true }).click({ timeout: CLICK }); await btn(p, "Sign and publish…"); const l = d.getByRole("region", { name: "Access list" }); for (const t of [/^security.*Xaver Old, key .*may connect to: Everything/is, /^security.*Xaver Old may open a command line on every computer/is]) await l.getByRole("listitem").filter({ hasText: t }).waitFor({ timeout: CLICK }); } }],
      // No relay has the list any more: this PC's copy goes back with every entry named.
      ["access-put-back", "manage", "/?access=lost&signed", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"); await btn(p, "Sign and publish…"); for (const t of [/last published access list goes back/, /Anna Berger, key .*may connect to: Everything/, /Ben Kraus, key .*may connect to: front-desk, acme\*/]) await d.getByText(t).first().waitFor({ timeout: CLICK }); } }],
      // Discarded is discarded, also for an edit made while a slow relay is read again.
      ["access-reload", "manage", "/?access=slow&signed", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"), tick = d.getByRole("checkbox", { name: /^Terminal: may open a command line/ }); await btn(p, "Change what Ben Kraus may connect to"); await tick.check({ timeout: CLICK }); await btn(p, "Use this"); await btn(p, "Reload from the relays"); await btn(p, "Change what Anna Berger may connect to"); await d.getByRole("radio", { name: "No computer" }).click({ timeout: CLICK }); await btn(p, "Use this"); await btn(p, "Sign and publish…"); await d.getByText(/Anna Berger, key .*may no longer connect with this key/).waitFor({ timeout: CLICK }); await sleep(5000); if (await d.getByText(/command line/).count()) throw new Error("the discarded tick is back"); } }],
      // Added areas are security-relevant, "required" needs its tick, an added key the comparison; the relay that cannot store it is named and the result is per relay.
      ["access-publish", "manage", "/?access&signed", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"), go = d.getByRole("button", { name: /^Sign and publish · 2/ }); await btn(p, "Change what Ben Kraus may connect to"); await d.getByRole("radio", { name: "Everything" }).click({ timeout: CLICK }); await btn(p, "Use this"); await p.getByLabel("Tether, all others: who gets in").selectOption("required", { timeout: CLICK }); await btn(p, "Sign and publish…"); for (const t of [/gains everything/, /older than 1\.0 and cannot store/, /run a version before 1\.0\.0/]) await d.getByText(t).first().waitFor({ timeout: CLICK }); if (await go.isEnabled()) throw new Error("publishes required without the tick"); await d.getByRole("checkbox", { name: /I checked these points/ }).check({ timeout: CLICK }); if (!(await go.isEnabled())) throw new Error("does not publish with the tick"); } }],
      ["access-publish-result", "manage", "/?access&signed", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"); await btn(p, "Change what Ben Kraus may connect to"); await d.getByRole("radio", { name: "No computer" }).click({ timeout: CLICK }); await btn(p, "Use this"); await btn(p, "Sign and publish…"); await d.getByRole("button", { name: /^Sign and publish · 2/ }).click({ timeout: CLICK }); await d.getByText(/Access list: Not found/).waitFor({ timeout: CLICK }); } }],
      ["access-new-key", "manage", "/", { page: "Team", act: async (p) => { const d = p.getByRole("dialog"), go = d.getByRole("button", { name: /^Sign and publish · 2/ }); await btn(p, "Set up an access list"); await btn(p, "Change what Ben Kraus may connect to"); await d.getByRole("radio", { name: "Everything" }).click({ timeout: CLICK }); await btn(p, "Use this"); await btn(p, "Sign and publish…"); await d.getByText(/Ben Kraus, key .*may connect to: Everything/).waitFor({ timeout: CLICK }); if (await go.isEnabled()) throw new Error("publishes without the comparison"); await d.getByRole("checkbox", { name: /I compared the fingerprint/ }).check({ timeout: CLICK }); if (!(await go.isEnabled())) throw new Error("does not publish with the tick"); } }],
      ["access-remove", "manage", "/?access&signed", { page: "Team", act: async (p) => { await btn(p, "Remove Ben Kraus"); await p.getByRole("dialog").getByText("Still to do by hand").waitFor({ timeout: CLICK }); } }],
      ["access-removed", "manage", "/?access&signed", { page: "Team", act: async (p) => { await btn(p, "Remove Ben Kraus"); const d = p.getByRole("dialog"), go = d.getByRole("button", { name: /^Remove and publish · 2/ }); await go.waitFor({ timeout: CLICK }); await d.getByText(/^Unknown key .* is dropped/).waitFor({ timeout: CLICK }); if (await go.isEnabled()) throw new Error("drops the unknown key without the tick"); await d.getByRole("checkbox", { name: /I read this/ }).check({ timeout: CLICK }); await go.click({ timeout: CLICK }); await d.getByText(/Access list: Not found/).waitFor({ timeout: CLICK }); await d.getByText("Still to do by hand").waitFor({ timeout: CLICK }); if (await p.getByRole("button", { name: "Change what Ben Kraus may connect to", includeHidden: true }).count()) throw new Error("still on the page"); } }],
      // One relay's devices are missing, and two relays know different keys for a computer.
      ["access-remove-partial", "manage", "/?access=partial&signed", { page: "Team", act: async (p) => { await btn(p, "Remove Ben Kraus"); const d = p.getByRole("dialog"); for (const t of [/^Change the passwords this person knew on at least 5 of 6 computers/, /^Computers of one relay are missing here.*timed out/]) await d.getByText(t).waitFor({ timeout: CLICK }); await d.getByText("Show 5 computers").click({ timeout: CLICK }); await d.getByText(/305 662 901 or 999 000 111 \(relays know different keys/).scrollIntoViewIfNeeded({ timeout: CLICK }); } }],
      ["access-stricter-partial", "manage", "/?access=partial&signed", { page: "Team", act: async (p) => { await p.getByText(/^Computers of one relay are missing here/).waitFor({ timeout: CLICK }); await p.getByLabel("Tether, all others: who gets in").selectOption("required", { timeout: CLICK }); await btn(p, "Sign and publish…"); await p.getByRole("dialog").getByText(/^Computers of one relay are missing here/).scrollIntoViewIfNeeded({ timeout: CLICK }); } }],
      ["access-devices-partial", "manage", "/?access=partial", { page: "Devices", act: (p) => p.getByRole("row", { name: /305 662 901 or 999 000 111.*Relays know different keys/ }).scrollIntoViewIfNeeded({ timeout: CLICK }) }],
      ["access-devices", "manage", "/?access", { page: "Devices", act: (p) => p.getByText(/access list 2 reported by 2 of 6/).waitFor({ timeout: CLICK }) }],
      ["custom-new", "manage", "/", { page: "Custom apps", act: (p) => btn(p, "New custom app") }],
      ["diag-created", "manage", "/", { page: "Diagnostics", act: async (p) => { const t = p.locator("main input, main textarea").first(); await t.fill(LONG); await btn(p, "Create ticket"); } }],
      ["diag-open", "manage", "/", { page: "Diagnostics", act: (p) => p.getByRole("button", { name: /^Open the upload/ }).first().click({ timeout: CLICK }) }],
      ["publish-sheet", "manage", "/", { act: (p) => p.getByRole("button", { name: /^Publish/ }).first().click() }],
      ["releases-publish", "manage", "/", { page: "Releases", act: (p) => p.getByRole("button", { name: /^Publish \d+ new build/ }).click({ timeout: CLICK }) }],
      ["releases-publish-silent", "manage", "/?silent", { page: "Releases", act: async (p) => { await p.getByRole("button", { name: /^Publish \d+ new build/ }).click({ timeout: CLICK }); await p.getByRole("dialog").getByRole("checkbox").check({ timeout: CLICK }); } }],
      ["releases-result-mixed", "manage", "/?mixed", { page: "Releases", act: async (p) => { await p.getByRole("button", { name: /^Publish \d+ new build/ }).click({ timeout: CLICK }); const d = p.getByRole("dialog"); await d.getByRole("button", { name: /^Sign and publish ·/ }).click({ timeout: CLICK }); await d.getByRole("button", { name: "Done" }).waitFor({ timeout: CLICK }); } }],
      // Publishing in progress (mock progress events): the progress is the sheet's content, the review form is gone, nothing cut at the edge of its scroll area, Cancel in view.
      ["releases-publishing", "manage", "/?uploading", { page: "Releases", act: async (p) => { await p.getByRole("button", { name: /^Publish \d+ new build/ }).click({ timeout: CLICK }); const d = p.getByRole("dialog"); await d.getByRole("button", { name: /^Sign and publish ·/ }).click({ timeout: CLICK }); await d.getByRole("progressbar").first().waitFor({ timeout: CLICK }); }, expect: publishing }],
      ["cleanup-silent", "manage", "/?silent", { page: "Releases", act: async (p) => { await p.getByRole("button", { name: /Clean up old releases/ }).click({ timeout: CLICK }); await p.getByText("Nothing can be deleted while a relay does not answer.").waitFor({ timeout: CLICK }); } }],
      ["download-review", "manage", "/", { page: "Download page", act: async (p) => { await p.getByRole("button", { name: "Publish…", exact: true }).last().click({ timeout: CLICK }); await p.getByRole("dialog", { name: "Publish the download page" }).waitFor({ timeout: CLICK }); } }],
      ["proposal-stale", "manage", "/?stale", { page: "Policy", act: async (p) => { await btn(p, "Review…"); await btn(p, "Publish…"); await p.getByRole("dialog").getByText(/can undo a newer change/).scrollIntoViewIfNeeded(); } }],
      ["proposal-stale-team", "manage", "/?stale", { page: "Team", act: async (p) => { await btn(p, "Review…"); await btn(p, "Sign and publish…"); await p.getByRole("dialog").getByText(/can undo a newer change/).scrollIntoViewIfNeeded(); } }],
      ["proposal-release", "manage", "/?stale", { page: "Releases", act: async (p) => { await btn(p, "Review…"); await p.evaluate(() => (window.__TAURI_INTERNALS__ = { invoke: async () => "C:/build/TetherQS.exe" })); await p.getByRole("textbox", { name: "File", exact: true }).locator("..").getByRole("button").click(); await p.getByText("Not verified: the proposer says").evaluate((e) => e.scrollIntoView({ block: "center" })); } }],
      ["proposal-release-publish", "manage", "/?stale", { page: "Releases", act: async (p) => { await btn(p, "Review…"); await p.evaluate(() => (window.__TAURI_INTERNALS__ = { invoke: async () => "C:/build/TetherQS.exe" })); await p.getByRole("textbox", { name: "File", exact: true }).locator("..").getByRole("button").click(); await btn(p, "Review and publish…"); await p.getByRole("dialog").getByText(/SHA256SUMS/).scrollIntoViewIfNeeded(); } }],
      ["propose-stale", "manage", "/?signin=policy-editor&stale", { noUnlock: true, act: async (p) => { await btn(p, "Propose…"); await p.getByRole("dialog").getByText(/can undo a newer change/).waitFor({ timeout: CLICK }); } }],
      ["signed-in", "manage", "/?signin=policy-editor", { noUnlock: true }],
      ["proposal-start", "manage", "/?signin=policy-editor", { noUnlock: true, page: "Policy", act: async (p) => { await btn(p, "Start from this"); await btn(p, "Propose…"); await p.getByRole("dialog").getByText(/already waiting, from/).waitFor({ timeout: CLICK }); } }],
    ],
  },
  // Tether Manage as a service: its own build, served by a stand-in under the real headers. `as`: who signs in.
  service: {
    dir: "manage", port: 5234, mock: "e2e/service-mock.mjs", build: ["build", "--mode", "service"],
    scenarios: [
      ["signin", "manage", "/"],
      ["signin-refused", "manage", "/", { as: "nobody" }],
      ["signin-pending", "manage", "/", { as: "nina", act: (p) => p.getByText(/^Read this fingerprint/).waitFor({ timeout: CLICK }) }],
      ["enrol", "manage", "/enrol#good-link"],
      ["enrol-short", "manage", "/enrol#good-link", { act: async (p) => { await p.getByRole("textbox", { name: /^Password/ }).fill("short"); await p.getByRole("textbox", { name: "Repeat password" }).fill("short"); await p.getByRole("textbox", { name: /^Code/ }).fill("123456"); await btn(p, "Set up the account"); await p.getByRole("alert").scrollIntoViewIfNeeded(); } }],
      ["enrol-done", "manage", "/enrol#layout-audit", { act: async (p) => { for (const n of [/^Password/, "Repeat password"]) await p.getByRole("textbox", { name: n }).fill("correct horse battery"); await p.getByRole("textbox", { name: /^Code/ }).fill("123456"); await btn(p, "Set up the account"); await p.getByText(/^Read this fingerprint/).waitFor({ timeout: CLICK }); } }],
      ["enrol-used", "manage", "/enrol#used-link"],
      ...["Status and relays", "Policy", "Devices", "Sessions", "Team activity", "Team", "Releases"].map((n) => [`page-${n.replace(/ and.*/, "").replace(" ", "-").toLowerCase()}`, "manage", "/", { as: "erika", page: n }]),
      ["page-diagnostics", "manage", "/", { as: "otto", page: "Diagnostics" }],
      ["page-releases-publisher", "manage", "/", { as: "rita", page: "Releases" }],
      ...["Policy", "Team", "Releases"].map((n) => [`key-holder-${n.toLowerCase()}`, "manage", "/", { as: "karl", page: n }]),
      ["warning", "manage", "/", { as: "vera" }],
      ["session-ending", "manage", "/", { as: "ida", act: async (p) => { await p.clock.install(); await p.reload(); await p.getByRole("navigation", { name: "Sections" }).waitFor({ timeout: CLICK }); await sleep(1500); await p.clock.fastForward(61_000); await p.getByText(/^You will be signed out in/).waitFor({ timeout: CLICK }); } }],
      ["session-ended", "manage", "/", { as: "erika", act: async (p) => { await p.context().clearCookies(); await btn(p, "Check the live policy again"); await p.getByRole("dialog", { name: "Your session has ended" }).waitFor({ timeout: CLICK }); } }],
      ["other-tab", "manage", "/", { as: "paul", page: "Policy", act: async (p) => { const q = await p.context().newPage(); await q.goto(p.url()); await q.getByRole("navigation", { name: "Sections" }).waitFor({ timeout: CLICK }); await sleep(1500); await p.getByRole("main").getByRole("radio", { name: "Off", exact: true }).first().click({ timeout: CLICK }); await p.getByRole("button", { name: "Load it again" }).waitFor({ timeout: CLICK }); } }],
    ],
  },
};

/** In-page check for a publish sheet while publishing: what the generic audit cannot tell (a
 *  heading cut at the bottom of a scroll area is normal scrolling there). */
function publishing() {
  const d = document.querySelector("[role=dialog]");
  if (!d) return [["publishing", "no dialog"]];
  const out = [], shown = (el) => el.getClientRects().length > 0;
  if ([...d.querySelectorAll("textarea,input,[role=radio],[role=switch]")].some(shown)) out.push(["publishing-form", "the review form is still shown while publishing (it can no longer change)"]);
  if (![...d.querySelectorAll("[role=progressbar]")].some(shown)) out.push(["publishing-progress", "no upload progress shown"]);
  const cancel = [...d.querySelectorAll("button")].find((b) => b.innerText.trim() === "Cancel");
  if (!cancel || cancel.getBoundingClientRect().bottom > innerHeight) out.push(["publishing-cancel", "Cancel not in view"]);
  for (const el of d.querySelectorAll("h2,h3,p,li")) {
    if (!shown(el)) continue;
    for (let a = el.parentElement; a && a !== d; a = a.parentElement) {
      if (!/auto|scroll/.test(getComputedStyle(a).overflowY)) continue;
      const r = el.getBoundingClientRect(), s = a.getBoundingClientRect();
      if ((r.top < s.bottom - 1 && r.bottom > s.bottom + 1) || (r.top < s.top - 1 && r.bottom > s.top + 1)) out.push(["publishing-cut", `"${el.innerText.slice(0, 50)}" cut at the edge of the sheet's scroll area`]);
    }
  }
  return out;
}

// ---- in-page audit
function audit() {
  const vw = innerWidth, vh = innerHeight, out = [];
  const label = (el) => {
    const t = (el.getAttribute("aria-label") || el.getAttribute("title") || el.innerText || el.getAttribute("placeholder") || "").trim().replace(/\s+/g, " ").slice(0, 40);
    const c = typeof el.className === "string" ? el.className.split(" ").filter(Boolean).slice(0, 4).join(".") : "";
    return `${t} <${el.tagName.toLowerCase()}${c ? "." + c : ""}>`;
  };
  const shown = (el) => { for (let a = el; a; a = a.parentElement) { const s = getComputedStyle(a); if (s.display === "none" || s.visibility === "hidden" || +s.opacity < 0.05) return false; } return true; };
  const layer = (el) => { for (let a = el; a; a = a.parentElement) { const s = getComputedStyle(a); if (s.position === "fixed" || a.getAttribute("role") === "dialog" || a.getAttribute("role") === "menu") return a; } return document.body; };
  const IA = "button,a[href],input:not([type=hidden]),select,textarea,[role=switch],[role=tab],[role=menuitem],[role=checkbox],[role=radio]";
  const els = [...document.querySelectorAll("body *")].filter((el) => !(el.closest("svg") && el.tagName.toLowerCase() !== "svg"));
  const de = document.scrollingElement;
  if (de.scrollWidth > vw + 1) out.push(["page-hscroll", `document scrollWidth ${de.scrollWidth} > ${vw}`]);
  // Scrollers: a table or a control that only fits by scrolling sideways is cut in view; a scroll area squeezed to (almost) nothing hides its content.
  for (const el of els) {
    const s = getComputedStyle(el);
    const sx = /auto|scroll/.test(s.overflowX) && el.scrollWidth > el.clientWidth + 1;
    const sy = /auto|scroll/.test(s.overflowY) && el.scrollHeight > el.clientHeight + 1;
    if ((!sx && !sy) || !shown(el) || el.getBoundingClientRect().width < 2) continue;
    if (sx && el.clientWidth > 0 && el !== de && el.querySelector(`table,${IA}`)) out.push(["hscroll", `${label(el)} scrolls sideways ${el.clientWidth}/${el.scrollWidth}: content cut at its edge`]);
    if (sy && el.clientHeight < 60 && el.querySelector(`${IA},p,li,span`)) out.push(["scroll-tiny", `${label(el)} scroll area only ${el.clientHeight}px tall for ${el.scrollHeight}px of content`]);
  }
  for (const el of els) {
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) continue;
    const ia = el.matches(IA);
    const hasText = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
    if (!ia && !hasText && !el.matches("svg,img")) continue;
    if (!shown(el)) continue;
    const cs = getComputedStyle(el);
    // clipped by a non-scrolling ancestor, or by the viewport
    let handled = false;
    for (let a = el.parentElement; a && a !== document.documentElement; a = a.parentElement) {
      const s = getComputedStyle(a);
      if (s.overflowX === "visible" && s.overflowY === "visible") { if (s.position === "fixed") break; continue; }
      const b = a.getBoundingClientRect();
      const outX = r.left < b.left - 1 || r.right > b.right + 1, outY = r.top < b.top - 1 || r.bottom > b.bottom + 1;
      if (!outX && !outY) { if (s.position === "fixed") break; continue; }
      if (s.textOverflow === "ellipsis") { handled = true; break; }
      const scrollY = /auto|scroll/.test(s.overflowY) && a.scrollHeight > a.clientHeight + 1;
      const scrollX = /auto|scroll/.test(s.overflowX) && a.scrollWidth > a.clientWidth + 1;
      if ((outY && !scrollY) || (outX && !scrollX)) {
        // Partly outside = clipped. Fully outside is hidden on purpose (moved off-canvas, a collapsed box)
        // only when something moved it there; content that simply flows past the box is unreachable.
        const inter = Math.max(0, Math.min(r.right, b.right) - Math.max(r.left, b.left)) * Math.max(0, Math.min(r.bottom, b.bottom) - Math.max(r.top, b.top));
        // A one-line box with the whole list in its tooltip (host tags) hides the rest on purpose too.
        let moved = b.width < 2 || b.height < 2 || !!a.title;
        for (let m = el; m && m !== a && !moved; m = m.parentElement) { const ms = getComputedStyle(m); moved = ms.transform !== "none" || ms.position === "absolute" || ms.position === "fixed"; }
        if (!inter && !moved && (r.top >= b.bottom - 1 || r.left >= b.right - 1)) out.push(["cut-off", `${label(el)} past the edge of ${label(a)}, which does not scroll (el ${Math.round(r.left)},${Math.round(r.top)} box ${Math.round(b.right)},${Math.round(b.bottom)})`]);
        if (inter > 0) out.push(["clipped", `${label(el)} clipped by ${label(a)} (el ${Math.round(r.left)},${Math.round(r.top)},${Math.round(r.right)},${Math.round(r.bottom)} box ${Math.round(b.left)},${Math.round(b.top)},${Math.round(b.right)},${Math.round(b.bottom)})`]);
      }
      handled = true;
      break;
    }
    if (!handled && (r.right > vw + 1 || r.bottom > vh + 1 || r.left < -1 || r.top < -1)) {
      const docScroll = de.scrollHeight > vh + 1 && getComputedStyle(document.body).overflowY !== "hidden";
      if (!(docScroll && r.bottom > vh && r.left >= 0 && r.right <= vw)) out.push(["offscreen", `${label(el)} at ${Math.round(r.left)},${Math.round(r.top)},${Math.round(r.right)},${Math.round(r.bottom)} viewport ${vw}x${vh}`]);
    }
    // text that does not fit its own box
    if (hasText && el.clientWidth > 0 && el.scrollWidth > el.clientWidth + 1 && cs.display !== "inline") {
      // Cut with "…" is fine when a tooltip shows the whole text; without one the text is lost.
      if (cs.textOverflow === "ellipsis") out.push([el.title || el.closest("[title]") ? "ellipsis" : "ellipsis-notitle", `${label(el)} ${el.scrollWidth}>${el.clientWidth}`]);
      else if (cs.overflowX !== "visible") out.push(["text-cut", `${label(el)} ${el.scrollWidth}>${el.clientWidth}`]);
      else out.push(["text-spill", `${label(el)} ${el.scrollWidth}>${el.clientWidth}`]);
    }
    // placeholder wider than its empty field
    if (el.matches("input[placeholder]:placeholder-shown")) {
      const ps = getComputedStyle(el, "::placeholder");
      const ctx = (audit.c ??= document.createElement("canvas").getContext("2d"));
      ctx.font = `${ps.fontStyle} ${ps.fontWeight} ${ps.fontSize} ${ps.fontFamily}`;
      const room = el.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
      if (ctx.measureText(el.placeholder).width > room + 1) out.push(["placeholder-cut", `${label(el)} placeholder ${Math.round(ctx.measureText(el.placeholder).width)}>${Math.round(room)}`]);
    }
    if (hasText && el.clientHeight > 0 && el.scrollHeight > el.clientHeight + 2 && cs.overflowY !== "visible" && !/auto|scroll/.test(cs.overflowY)) out.push(["text-cut-v", `${label(el)} ${el.scrollHeight}>${el.clientHeight}`]);
    // a control whose label wraps past its own (fixed) height: the extra line spills out of the button
    if (ia && hasText && el.clientHeight > 0 && el.scrollHeight > el.clientHeight + 2 && cs.overflowY === "visible") out.push(["label-spill", `${label(el)} label ${el.scrollHeight}px tall in a ${el.clientHeight}px control`]);
    // interactive element covered by something else in the same layer
    if (ia && r.left >= 0 && r.top >= 0 && r.right <= vw && r.bottom <= vh) {
      const x = r.left + r.width / 2, y = r.top + r.height / 2;
      let inView = true;
      for (let a = el.parentElement; a; a = a.parentElement) { const s = getComputedStyle(a); if (s.overflowY !== "visible" || s.overflowX !== "visible") { const b = a.getBoundingClientRect(); if (x < b.left || x > b.right || y < b.top || y > b.bottom) { inView = false; break; } } }
      const hit = inView && document.elementFromPoint(x, y);
      if (hit && hit !== el && !el.contains(hit) && !hit.contains(el) && !(el.labels && [...el.labels].some((l) => l.contains(hit))) && layer(hit) === layer(el) && cs.pointerEvents !== "none") out.push(["covered", `${label(el)} covered by ${label(hit)}`]);
    }
  }
  // Two notes on top of each other (they let clicks through, so nothing counts as covered).
  const notes = [...document.querySelectorAll("[role=status]")].filter((el) => shown(el) && el.innerText.trim());
  notes.forEach((x, i) => notes.slice(i + 1).forEach((y) => {
    const a = x.getBoundingClientRect(), b = y.getBoundingClientRect();
    if (!x.contains(y) && layer(x) === layer(y) && Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1) out.push(["notes-overlap", `${label(x)} and ${label(y)}`]);
  }));
  return out;
}

// Found and not fixed yet: [app, scenarios, start of the finding]. Reported, but they do not fail the run.
const KNOWN = [
  ["manage", /^(page-)?team-activity/, "hscroll: Time Relay Person"], // the table is wider than its card
  ["manage", /^gate-error$/, "clipped: Sign in"], // at 1366x768, 150 %
  ["service", /^page-team-activity$/, "hscroll: Time Relay Person"],
  ["manage", /policy/, "placeholder-cut: Customer reference for the grant"],
  ["desktop", /^hosts-tag-rules$/, "placeholder-cut: Rule tag"], // by a pixel or two
  ["desktop", /^hosts-tag-rules-de$/, "placeholder-cut: Tag der Regel"],
];

// ---- run
const cfg = APPS[app];
const cwd = `${CLONE}/apps/${cfg.dir}`;
if (process.env.UIAUDIT_PORT) cfg.port = +process.env.UIAUDIT_PORT; // a second run next to another one
const VITE = `${cwd}/node_modules/vite/bin/vite.js`;
if (cfg.build) execFileSync(process.execPath, [VITE, ...cfg.build], { cwd, stdio: ["ignore", "ignore", "inherit"] });
const vite = spawn(process.execPath, cfg.mock ? [`${cwd}/${cfg.mock}`, String(cfg.port)] : [VITE, "--port", String(cfg.port), "--strictPort"], { cwd, stdio: ["ignore", "pipe", "pipe"] });
await new Promise((ok, fail) => { vite.stdout.on("data", (d) => String(d).includes("Local") && ok()); setTimeout(() => fail(new Error("vite timeout")), 60000); });
const browser = await chromium.launch({ channel: "msedge" });
const findings = [];
let total = 0;
try {
  for (const [name, set, path, o = {}] of cfg.scenarios) {
    if (filter && !new RegExp(filter).test(name)) continue;
    const combos = SIZES[set].flatMap((s) => ["light", "dark"].map((t) => [...s, t]));
    await Promise.all(combos.map(async ([sz, w, h, dpr, theme]) => {
        const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: dpr, colorScheme: theme, reducedMotion: "reduce", forcedColors: o.contrast ? "active" : "none" });
        await ctx.addInitScript(() => { window.__mockCalls = []; window.open = () => null; try { localStorage.setItem("tether.mock.seen", "1"); } catch {} });
        if (o.state) await ctx.addInitScript(fakeTauri, o.state);
        const p = await ctx.newPage();
        p.setDefaultTimeout(CLICK);
        const errs = [];
        p.on("pageerror", (e) => errs.push(String(e).slice(0, 200)));
        let note = "";
        try {
          await p.goto(`http://localhost:${cfg.port}${path}`, { timeout: 120000 });
          await p.locator("#root > *").first().waitFor({ state: "attached", timeout: 60000 }); // the first load compiles the app
          await sleep(app === "desktop" && set === "adv" ? 2500 : 900);
          if (app === "manage" && !o.noUnlock) {
            await p.locator("input[type=password]").first().fill("x");
            await p.locator("input[type=password]").first().press("Enter");
            await sleep(500);
          }
          if (o.as) {
            await p.getByRole("textbox", { name: "Name", exact: true }).fill(o.as);
            await p.getByRole("textbox", { name: "Password", exact: true }).fill("correct horse battery");
            await p.getByRole("textbox", { name: /^Code/ }).fill("123456");
            await btn(p, "Sign in");
            await sleep(900);
          }
          if (o.page) { await p.getByRole("navigation", { name: "Sections" }).getByRole("button", { name: new RegExp(`^${o.page}( ?\\d+)?$`) }).click(); await sleep(700); }
          if (o.emit) await p.waitForFunction(() => window.__listeners?.cm !== undefined, null, { timeout: 60000 });
          if (o.emit) for (const ev of o.emit) { await p.evaluate((ev) => window.__cbs[window.__listeners.cm]({ event: "cm", id: 1, payload: ev }), ev); await sleep(200); }
          if (o.act) await o.act(p);
          await sleep(600);
        } catch (e) { note = `act failed: ${String(e.message).split("\n")[0]}`; }
        const file = `${name}__${sz}__${theme}.png`;
        await p.screenshot({ path: `${OUT}/${file}` });
        const issues = await p.evaluate(audit).catch((e) => [["audit-error", String(e)]]);
        if (o.expect) issues.push(...(await p.evaluate(o.expect).catch((e) => [["audit-error", String(e)]])));
        findings.push({ name, size: sz, theme, file, note, errs, issues });
        const bad = issues.filter((i) => i[0] !== "ellipsis");
        // A state that was not reached was not checked.
        if (note) bad.push(["act", note]);
        for (const e of errs) bad.push(["pageerror", e]);
        const lines = bad.map((i) => i.join(": ")).map((t) => [t, KNOWN.some(([a, re, start]) => a === app && re.test(name) && t.startsWith(start))]);
        const count = lines.filter(([, known]) => !known).length;
        total += count;
        console.log(`${name} ${sz} ${theme}: ${count} issues${lines.map(([t, known]) => `\n    ${known ? "known: " : ""}${t}`).join("")}`);
        await ctx.close();
    }));
  }
} finally {
  writeFileSync(`${OUT}/findings${filter ? "-" + filter.replace(/\W/g, "_") : ""}.json`, JSON.stringify(findings, null, 1));
  await browser.close();
  vite.kill();
}
if (!findings.length) throw new Error("no scenario matches");
console.log(`${findings.length} combinations, ${total} issues`);
if (total) process.exitCode = 1;
