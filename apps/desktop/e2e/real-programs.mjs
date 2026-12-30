// For tests with the real programs, everything on this PC: tether-api, hbbs and hbbr in WSL behind a small stand-in
// for Caddy, and debug builds of Tether and TetherQS on a hidden desktop, driven over DevTools (access-e2e.mjs,
// audit-e2e.mjs, key-change-e2e.mjs). Env: QS_EXE, TECH_EXE, KEYS, TEST_INDEX, BIN as for invite-real-e2e.mjs.
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash, createPrivateKey, createPublicKey, randomBytes, sign } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { chromium } from "playwright-core";

const { QS_EXE, TECH_EXE, KEYS, TEST_INDEX, BIN } = process.env;
if (!QS_EXE || !TECH_EXE || !KEYS || !TEST_INDEX || !BIN) throw new Error("QS_EXE, TECH_EXE, KEYS, TEST_INDEX and BIN are needed");
const PORT = 24316, API = PORT + 11, PROXY = PORT + 12, HEALTH = PORT + 10; // hbbs and hbbr take PORT-1 to PORT+3
export const BASE = `http://127.0.0.1:${PROXY}`;
const stamp = Date.now().toString(36);
const PW = `Acc-${randomBytes(6).toString("hex")}!`;
export const work = mkdtempSync(join(tmpdir(), "tether-e2e-")), linux = `/tmp/tether-e2e-${stamp}`;
export const run = promisify(execFile);
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0, passed = 0;
export const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}${detail ? `  (${detail})` : ""}`);
  ok ? passed++ : failures++;
};
export async function until(what, fn, timeout = 30000, every = 250) {
  let last;
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch((e) => ((last = e), null));
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}${last ? `: ${last.message}` : ""}`);
}
export const ps = async (c) => (await run("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", `${c}; exit 0`])).stdout.trim();
export const wsl = (script) => ["-d", "Ubuntu-22.04", "--exec", "bash", "-c", script];
const wslPath = (p) => "/mnt/" + p[0].toLowerCase() + p.slice(2).replace(/\\/g, "/");
/** Running programs started from `work` (only these are ever stopped). */
const ours = async (exe = "*") => (await ps(`Get-CimInstance Win32_Process | ? { $_.ExecutablePath -like '${work}\\${exe}' } | % ProcessId`)).split(/\s+/).filter(Boolean);

// ---- relay ----
const pkcs8 = (seed) => createPrivateKey({ key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), seed]), format: "der", type: "pkcs8" });
export const pub = (k) => createPublicKey(k).export({ format: "der", type: "spki" }).subarray(-32).toString("base64");
const admin = pkcs8(readFileSync(join(KEYS, "test-admin.key"))), adminPub = pub(admin);
export async function adminCall(method, path, body = "") {
  const ts = Math.floor(Date.now() / 1000), nonce = randomBytes(16).toString("hex");
  const msg = `tether-admin-v2\n127.0.0.1\n${method}\n${path}\n${ts}\n${nonce}\n${createHash("sha256").update(body).digest("hex")}`;
  return fetch(BASE + path, { method, body: body || undefined, headers: { "Tether-Sig": `v2 host=127.0.0.1 ts=${ts} nonce=${nonce} sig=${sign(null, Buffer.from(msg), admin).toString("base64")}` } });
}
export async function put(path, body) {
  const r = await adminCall("PUT", path, body);
  if (r.status !== 204) throw new Error(`PUT ${path}: ${r.status} ${await r.text()}`);
}
/** Set by a test: `hides`: a request the relay answers with "nothing new"; `before`: waits, or answers itself;
 *  `admins`: more admin keys the relay accepts (before `setUp`). */
export const relay = { hides: () => false, before: async (q, r) => {}, admins: [] };
const proxy = createServer(async (q, r) => {
  if (relay.hides(q)) return r.writeHead(304).end();
  await relay.before(q, r);
  if (r.writableEnded) return;
  const up = request({ host: "127.0.0.1", port: API, path: q.url, method: q.method, headers: { ...q.headers, "x-forwarded-for": "203.0.113.7" }, agent: false }, (a) => (r.writeHead(a.statusCode, a.headers), a.pipe(r)));
  up.on("error", (e) => (r.headersSent ? r.destroy() : r.writeHead(502).end(String(e))));
  q.pipe(up);
});
let serverLog = "";
const start = (name, cmd) => `(echo $BASHPID > ${name}.pid; exec env ${cmd}) 2>&1 &`;
const hbbr = start("hbbr", `HEALTH_PORT=0 ${BIN}/hbbr -p ${PORT + 1} -k _`);
/** hbbr is gone for `ms`: every session through it loses its connection. */
export async function relayGap(ms) {
  await run("wsl", wsl(`kill $(cat ${linux}/hbbr.pid)`));
  await sleep(ms);
  spawn("wsl", wsl(`cd ${linux} && ${hbbr} wait`), { stdio: "ignore" });
}
/** What an admin key signs: a policy, a team document, an enrolment token. */
export function signed(doc) {
  const payload = Buffer.from(JSON.stringify(doc));
  return { payload: payload.toString("base64"), sig: sign(null, payload, admin).toString("base64"), key: adminPub };
}
/** The policy of every test (nothing of this PC is touched), with `more` rules for technicians. */
export function putPolicy(serial, more = {}) {
  const off = { state: "off" }, on = { state: "locked", value: "Y" };
  const quiet = { "permission.clipboard": off, "permission.file-transfer": off, "permission.control": off, "network.direct": { state: "locked", value: "off" }, "policy.fast-apply": on, "security.verification-method": { state: "locked", value: "both" } };
  return put("/api/admin/policy", JSON.stringify(signed({ serial, issued_at: 1, profiles: { technician: { ...quiet, ...more }, customer: quiet } })));
}
async function startRelay() {
  const p = spawn("wsl", wsl(`mkdir -p ${linux}/www && cd ${linux} && cp '${wslPath(KEYS)}'/id_ed25519* . && chmod 600 id_ed25519
    ${hbbr}
    ${start("hbbs", `HEALTH_PORT=${HEALTH} ${BIN}/hbbs -p ${PORT} -r 127.0.0.1:${PORT + 1} -k _`)}
    ${start("api", `ADMIN_PUB_KEY='${[adminPub, ...relay.admins].join(",")}' RELAY_HOST=127.0.0.1 HBBS_PEER_URL=http://127.0.0.1:${HEALTH} ${BIN}/tether-api --data ${linux}/www --listen 127.0.0.1:${API}`)}
    wait`), { stdio: ["ignore", "pipe", "pipe"] });
  for (const s of [p.stdout, p.stderr]) s.on("data", (d) => (serverLog += d));
  await new Promise((ok, no) => proxy.on("error", no).listen(PROXY, "127.0.0.1", ok));
  await until("the relay", async () => serverLog.includes("Listening on websocket") && (await fetch(`${BASE}/api/access`)).status === 404);
  await putPolicy(1);

  const others = await ps(`Get-CimInstance Win32_Process -Filter "Name like 'TetherQS%'" | % ExecutablePath`);
  if (others) throw new Error(`TetherQS runs already: ${others}`);
}

// ---- programs ----
let nextCdp = 9600 + 10 * Math.floor(Math.random() * 30);
const profiles = [];
/** Starts `own` (a copy in `work`, so that it is stopped at the end) on the hidden desktop; answers its browser. */
export async function hidden(own, what, env, args = "") {
  const port = nextCdp++;
  // No pipes: the debug build has a console and would keep them open.
  await new Promise((r) => spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "hidden-run.ps1"), "-Exe", own, "-Desktop", "tether-e2e", ...(args ? ["-Args", args] : [])], { env: { ...process.env, ...env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` }, stdio: "ignore" }).on("exit", r));
  const connect = async () => Object.assign(await chromium.connectOverCDP(`http://127.0.0.1:${port}`, { timeout: 5000 }), { again: connect });
  return until(`the window of ${what}`, connect, 90000, 1000);
}
/** The technician. */
export let T;
/** `exe` with its own profile, ID and key, started: `b` its browser, `p` its main page. The first one named "tech" is T. */
async function app(exe, prefix, name, more = {}) {
  const profile = `e2e${stamp}${name}`, app = `${prefix}-${profile}`;
  const id = String(600000000 + Math.floor(Math.random() * 99999999)); // every profile on one PC derives the same one
  const own = join(work, `${name}.exe`), config = join(process.env.APPDATA, app, "config"), file = join(config, `${app}.toml`);
  copyFileSync(exe, own);
  mkdirSync(config, { recursive: true });
  writeFileSync(file, `id = '${id}'\n`);
  mkdirSync(join(work, `local-${name}`));
  profiles.push(join(process.env.APPDATA, app), join(process.env.LOCALAPPDATA, `app.tether.desktop.${profile}`));
  const a = { id, name, config, file };
  a.pages = () => a.b.contexts().flatMap((c) => c.pages()).filter((p) => !p.isClosed());
  a.call = (page, c, args = {}) => page.evaluate(([c, args]) => window.__TAURI_INTERNALS__.invoke(c, args), [c, args]);
  a.ipc = (c, args) => a.call(a.p, c, args);
  /** `args`: a session only (`--connect …`), without the main window; `p` is its page then. */
  a.start = async (args = "", env = {}) => {
    a.b = await hidden(own, name, { ...more, ...env, TETHER_LANG: "en", TETHER_PROFILE: profile, TETHER_DEV_API: BASE, LOCALAPPDATA: join(work, `local-${name}`), WEBVIEW2_USER_DATA_FOLDER: join(work, `wv-${name}`) }, args);
    a.p = await until("its page", () => a.pages().find((x) => (args ? /\/session\// : /^(?!.*\/(session|cm))/).test(x.url())));
    await until("its backend", () => a.p.evaluate(() => !!window.__TAURI_INTERNALS__));
  };
  /** WebView2 ends with a program's last window and starts anew with its next one. */
  a.attach = async () => { if (!a.b.isConnected()) a.b = await a.b.again(); };
  a.runs = async () => !!(await ours(`${name}.exe`)).length;
  /** Quit in its tray menu. */
  a.quit = async () => {
    for (const id of await ours(`${name}.exe`)) await ps(`& '${join(import.meta.dirname, "hidden-run.ps1")}' -Exe "$env:SystemRoot\\System32\\WindowsPowerShell\\v1.0\\powershell.exe" -Desktop tether-e2e -Args '-NoProfile -ExecutionPolicy Bypass -File "${join(import.meta.dirname, "win-msg.ps1")}" -Id ${id} -What quit'`);
  };
  /** Ended the hard way, with its browser. */
  a.stop = async () => {
    for (const id of await ours(`${name}.exe`)) await run("taskkill", ["/PID", id, "/T", "/F"]).catch(() => {});
    await until(`${name} to end`, async () => !(await a.runs()) && !(await ps(`Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | ? { $_.CommandLine -like '*${join(work, `wv-${name}`)}*' } | % ProcessId`)));
    await a.b.close().catch(() => {});
  };
  await a.start();
  if (name === "tech") T = a;
  return a;
}
/** The technician's session or file window. */
export const session = () => T.pages().find((p) => p.url().includes("/session/"));
/** The relay, the technician T, and as computers a second Tether (`hostExe`, password from its environment) and a TetherQS. */
export async function setUp(hostExe = TECH_EXE) {
  await startRelay();
  await app(TECH_EXE, "Tether", "tech");
  const H = await app(hostExe, "Tether", "host", { TETHER_DEV_PASSWORD: PW });
  const Q = await app(QS_EXE, "Tether-QS", "customer");
  const state = () => Q.ipc("state");
  Object.assign(Q, { kind: "TetherQS", password: async () => (await state()).password, clients: async () => (await state()).clients });
  // Its connection window is a process of its own that shares the browser.
  const cm = () => H.pages().find((p) => p.url().includes("/cm"));
  Object.assign(H, { kind: "Tether", password: async () => PW, clients: async () => (cm() ? H.call(cm(), "cm_clients") : []) });
  await until("Tether online", async () => (await T.ipc("status")).status === 1 && (await H.ipc("status")).status === 1, 90000, 500);
  await until("the policy", async () => (await T.ipc("policy_refresh")).serial === 1 && (await H.ipc("policy_refresh")).serial === 1);
  await until("TetherQS ready", async () => { const s = await state(); return s.status === 1 && s.branding.perms.some((x) => x.name === "clipboard" && !x.allowed); }, 90000, 500);
  return { H, Q };
}
/** The remote screen is drawn: its size, and more than one colour in it. */
export const picture = (p) => p.evaluate(() => {
  const c = document.querySelector("canvas");
  if (!c?.width) return null;
  const o = new OffscreenCanvas(64, 64).getContext("2d");
  o.drawImage(c, 0, 0, 64, 64);
  const n = new Set(new Uint32Array(o.getImageData(0, 0, 64, 64).data.buffer)).size;
  return n > 1 ? `${c.width}x${c.height}, ${n} colours in 64x64` : null;
});
export const says = (p) => p.evaluate(() => document.body.innerText);
export async function open(host) {
  await T.p.getByLabel("Remote device ID").fill(host.id);
  await T.p.getByLabel("Remote device ID").blur(); // its suggestions cover the button
  await sleep(300);
  await T.p.getByRole("button", { name: "Connect", exact: true }).click();
  return until("the session window", session);
}
/** Clicked in the DOM: the toolbar may be slid away. */
export async function closeSession() {
  await session()?.evaluate(() => (document.querySelector('button[aria-label="Disconnect"]') ?? [...document.querySelectorAll("button")].find((b) => /^(Close|Cancel)$/.test(b.innerText))).click());
  await until("the session window to close", () => !session(), 20000);
  await sleep(2000);
}
export async function typePassword(s, host) {
  await s.locator("#pw").fill(await host.password(), { timeout: 60000 });
  await s.locator("#pw").press("Enter");
}
/** Runs `main`, then stops and removes everything this module started. */
export async function test(main) {
  try {
    await main();
  } catch (e) {
    check("no unexpected error", false, String(e.stack ?? e));
    if (process.env.VERBOSE) console.log(serverLog.slice(-3000));
  } finally {
    for (const id of await ours()) await run("taskkill", ["/PID", id, "/T", "/F"]).catch(() => {});
    await T?.b.close().catch(() => {});
    try { execFileSync("wsl", wsl(`cd ${linux} && kill $(cat *.pid); rm -rf ${linux}`), { stdio: "ignore" }); } catch {}
    proxy.closeAllConnections();
    proxy.close();
    if (process.env.KEEP) console.log(`kept: ${work}`, profiles.join(" "));
    // The profiles' own folders lie in the real user profile.
    else for (const d of [work, ...profiles]) {
      try { rmSync(d, { recursive: true, force: true, maxRetries: 20, retryDelay: 500 }); } catch (e) { console.log(`left behind: ${e.message}`); }
    }
  }
  console.log(`${passed}/${passed + failures} passed`);
  process.exit(failures ? 1 : 0);
}
