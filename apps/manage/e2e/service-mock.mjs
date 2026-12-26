// A stand-in for Tether Manage's service: its routes, headers and answers with the preview's sample
// data, for e2e/service.e2e.mjs, src/lib/web-shell.test.ts and tools/ui-audit.mjs. No relay, no
// crypto, nothing leaves this PC. By hand (after npm run build:service, or npm run test:ui):
//   node e2e/service-mock.mjs [port]     names below, password "correct horse battery", code 123456
import { createServer } from "node:http";
import { readFileSync } from "node:fs";
import { extname, resolve } from "node:path";
import { pathToFileURL } from "node:url";

// What the preview's data asks of a browser.
globalThis.location ??= { search: "" };
globalThis.document ??= { createElement: () => ({ getContext: () => ({ fillRect() {}, fillText() {} }), toDataURL: () => "data:image/png;base64," }) };
export const { mockInvoke } = await import("../src/lib/mock.ts");

const DIST = resolve(import.meta.dirname, "../dist-service");
/** The commands the service offers, from its own table. */
const COMMANDS = [...readFileSync(resolve(import.meta.dirname, "../src-tauri/src/service.rs"), "utf8").match(/pub const COMMANDS: [^=]*= &\[([^\]]*)\]/)[1].matchAll(/"(\w+)"/g)].map((m) => m[1]).concat("diag_zip");
const ADMIN = ["POST /api/admin/diag-ticket", "GET /api/admin/releases"];
/** What the relays allow a role (server/api main.rs `session_may`), as far as a command needs one. */
const NEEDS = {
  team_load: ["policy-editor", "key-holder"],
  proposal_put: (a) => [a.kind === "release" ? "publisher" : "policy-editor"],
  proposals_list: (a) => [a.kind === "release" ? "publisher" : "policy-editor", "key-holder"],
  proposal_delete: (a) => [a.kind === "release" ? "publisher" : "policy-editor", "key-holder"],
  admin: (a) => (a.method === "POST" ? ["operator"] : null),
  diag_open: ["operator"], diag_list: ["operator"], diag_close: ["operator"], diag_delete: ["operator"], diag_zip: ["operator"],
};
export const PASSWORD = "correct horse battery";
export const CODE = "123456";
export const PEOPLE = {
  anna: { name: "Anna Auditor", roles: ["auditor"], key: "0A11-0000-0000-0001" },
  otto: { name: "Otto Operator", roles: ["operator"], key: "0A11-0000-0000-0002" },
  erika: { name: "Erika Editor", roles: ["policy-editor"], key: "0A11-0000-0000-0003" },
  paul: { name: "Paul Planner", roles: ["policy-editor"], key: "0A11-0000-0000-0004" },
  rita: { name: "Rita Release", roles: ["publisher"], key: "0A11-0000-0000-0005" },
  karl: { name: "Karl Keys", roles: ["key-holder"], key: "0A11-0000-0000-0006" },
  // The layout audit shows the service's warning with this one.
  vera: { name: "Vera Viewer", roles: ["auditor"], key: "0A11-0000-0000-0008", warning: "The audit log of this server cannot be written: sign-ins and changes are refused until there is room again." },
  // Its session is always about to end: the notice for the layout audit.
  ida: { name: "Ida Idle", roles: ["auditor"], key: "0A11-0000-0000-0009", idle: 100 },
  nina: { name: "Nina New", roles: [], key: "0A11-0000-0000-0007", pending: true },
};
/** The headers of every answer (front.rs `reply`): files of its own only, no inline script or style, no framing. */
export const HEADERS = {
  "Content-Security-Policy": "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  "X-Frame-Options": "DENY",
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "no-referrer",
  "Cache-Control": "no-store",
  "Strict-Transport-Security": "max-age=31536000",
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Resource-Policy": "same-origin",
};
const TYPES = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".svg": "image/svg+xml" };
const now = () => Math.floor(Date.now() / 1000);

/** `log`: every request; `endSessions(why)`; `warning`, `answer(cmd, args, person)` (an own [status, body]): set by a test. */
export async function startService(port = 0) {
  const s = { url: "", log: [], warning: null, answer: () => null, sessions: new Map(), ended: new Map(), endSessions: (why) => { for (const id of s.sessions.keys()) s.ended.set(id, why); s.sessions.clear(); }, stop: () => (server.closeAllConnections(), server.close()) };
  // Everybody has an own policy draft, the tab that last loaded it, and one opened support file for all tabs.
  const drafts = {}, tabs = {}, uploads = {}, tokens = new Set(["good-link", "layout-audit"]);

  const me = (who, why) => ({
    signed_in: !!who, version: "0.8.0", methods: ["local"], why,
    ...(who && { person: { name: PEOPLE[who].name, roles: PEOPLE[who].roles, source: "local", key: PEOPLE[who].key }, idle_s: PEOPLE[who].idle ?? 900, ends_at: now() + 36_000, ends_in: 36_000, renew_at: null, warning: s.warning ?? PEOPLE[who].warning ?? null }),
  });
  const run = async (who, cmd, args, tab) => {
    const own = await s.answer(cmd, args, who);
    if (own) return own;
    if (!COMMANDS.includes(cmd)) return [404, { error: "Not offered by this service." }];
    if (cmd === "admin" && !ADMIN.includes(`${args.method} ${args.path}`)) return [400, { error: "only admin endpoints" }];
    const needs = typeof NEEDS[cmd] === "function" ? NEEDS[cmd](args) : NEEDS[cmd];
    if (needs && !needs.some((r) => PEOPLE[who].roles.includes(r))) return [400, { error: "The relay refused the request: your role does not allow it. (HTTP 403)" }];
    if (cmd === "policy_draft") {
      tabs[who] = tab;
      if (args.live || !drafts[who]) {
        const l = await mockInvoke("policy_live");
        drafts[who] = [structuredClone(l.bundle), l.hash];
      }
      return [200, drafts[who]];
    }
    if (cmd === "policy_save_draft") {
      if (tabs[who] && tabs[who] !== tab) return [409, { error: "Changed in another tab. Load it again.", code: "tab" }];
      drafts[who] = [args.bundle, args.base];
      return [200, null];
    }
    if (cmd === "diag_zip") return uploads[who] ? [200, uploads[who], { "Content-Disposition": `attachment; filename="diagnostics-${/[A-Z0-9]{8}/.exec(uploads[who].toString("latin1"))[0]}.zip"` }] : [400, { error: "Open a diagnostics upload first." }];
    const v = structuredClone(await mockInvoke(cmd, args));
    if (cmd === "state") return [200, { ...v, exists: false, unlocked: false, admin_pub: null, updater_pub: null, signin: {}, data_dir: "" }];
    if (cmd === "diag_open") {
      // An empty zip with the ticket as its comment, and another size for each relay.
      const text = `${args.ticket} ${args.relay}`;
      uploads[who] = Buffer.from(`PK\x05\x06${"\0".repeat(16)}${String.fromCharCode(text.length)}\0${text}`, "latin1");
      v.size = uploads[who].length;
    }
    if (cmd === "proposal_put") (await mockInvoke("proposals_list", { kind: args.kind })).proposals.at(-1).author = { name: PEOPLE[who].name, key_fingerprint: PEOPLE[who].key.replace(/-/g, "").toLowerCase() };
    if (cmd === "team_activity") {
      v.relays.push({ server: "This service", ok: true, head: "cd".repeat(32), more: false, broken: false, chain: "ok", warnings: [] });
      v.records.unshift({ ts: now(), event: "sign-in", actor: { key_fingerprint: "0a11000000000003", name: "Erika Editor" }, ip: "10.1.2.3", result: 200, relay: "This service" });
    }
    return [200, v ?? null];
  };

  const server = createServer(async (req, res) => {
    const { pathname } = new URL(req.url, "http://x");
    const body = await new Promise((ok) => { let b = ""; req.on("data", (d) => (b += d)).on("end", () => ok(b)); });
    const sid = /(?:^|; )tether-manage=(\w+)/.exec(req.headers.cookie ?? "")?.[1];
    const who = s.sessions.get(sid);
    const entry = { method: req.method, path: pathname, who, tab: req.headers["x-tether-tab"], active: req.headers["x-tether-active"], status: 0 };
    s.log.push(entry);
    const send = (status, v, headers = {}) => {
      entry.status = status;
      const raw = Buffer.isBuffer(v);
      res.writeHead(status, { ...HEADERS, "Content-Type": raw ? "application/zip" : "application/json", ...headers }).end(raw || typeof v === "string" ? v : JSON.stringify(v));
    };
    if (req.method === "GET") {
      if (pathname === "/healthz") return send(200, "ok", { "Content-Type": "text/plain" });
      if (pathname === "/api/me") return send(200, me(who, s.ended.get(sid)));
      const file = pathname === "/" || pathname === "/enrol" ? "index.html" : pathname.slice(1);
      try {
        const data = readFileSync(resolve(DIST, file.replace(/\.\./g, "")));
        entry.status = 200;
        return res.writeHead(200, { ...HEADERS, "Content-Type": TYPES[extname(file)] ?? "application/octet-stream" }).end(data);
      } catch {
        return send(404, { error: "Not found." });
      }
    }
    if (req.method !== "POST" || req.headers.origin !== s.url || !/^application\/json/.test(req.headers["content-type"] ?? "")) return send(403, { error: "Refused." });
    const a = JSON.parse(body);
    entry.args = a;
    if (pathname === "/api/signin") {
      const name = Object.hasOwn(PEOPLE, a.name) ? a.name : null;
      if (a.name === "slow") return send(429, { error: "Too many tries. Try again in 60 s.", retry_s: 60 });
      if (!name || a.password !== PASSWORD || a.code !== CODE) return send(401, { error: "Name, password or code is wrong. Each code works once." });
      if (PEOPLE[name].pending) return send(403, { error: "No key holder has approved this account yet.", pending: true, key: PEOPLE[name].key });
      const id = crypto.randomUUID().replace(/-/g, "");
      s.sessions.set(id, name);
      return send(200, me(name), { "Set-Cookie": `tether-manage=${id}; Path=/; HttpOnly; SameSite=Strict` });
    }
    if (pathname === "/api/signout") return s.sessions.delete(sid), send(200, {}, { "Set-Cookie": "tether-manage=; Path=/; Max-Age=0" });
    if (pathname === "/api/enrol/begin" || pathname === "/api/enrol/finish") {
      if (!tokens.has(a.token)) return send(a.token === "used-link" ? 410 : 404, { error: a.token === "used-link" ? "This link was already used." : "This link is not valid." });
      if (pathname.endsWith("begin")) return send(200, { name: "nina", secret: "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP", otpauth: "otpauth://totp/Tether%20Manage:nina?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Tether%20Manage" });
      if (a.code !== CODE) return send(400, { error: "The code is wrong. Check the clock of your phone, then type the next code." });
      if (a.token !== "layout-audit") tokens.delete(a.token); // the audit opens it in ten windows
      return send(200, { name: "nina", key: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=", fingerprint: PEOPLE.nina.key });
    }
    if (!pathname.startsWith("/api/cmd/")) return send(404, { error: "Not found." });
    if (!who) return send(401, { error: s.ended.get(sid) ?? "You are not signed in.", ended: true });
    try {
      send(...(await run(who, pathname.slice(9), a, entry.tab)));
    } catch (e) {
      send(400, { error: e.message });
    }
  });
  await new Promise((ok) => server.listen(port, "127.0.0.1", ok));
  s.url = `http://localhost:${server.address().port}`;
  return s;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) console.log(`Local: ${(await startService(+(process.argv[2] ?? 1431))).url}`);
