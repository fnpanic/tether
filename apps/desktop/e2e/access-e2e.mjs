// Access list (docs/management.md, "Who may connect to which computer") with the real programs, everything on this
// PC: tether-api, hbbs and hbbr in WSL behind a small stand-in for Caddy, and debug builds: Tether as the technician,
// a second Tether and a TetherQS as computers. Signed with test keys. Nothing opens on the screen (hidden
// desktop, driven over DevTools); a test policy switches off clipboard, files, mouse, keyboard and direct
// connections. TetherQS runs once per Windows session: close your own first. Takes about 8 minutes, as the computers
// ask the relay once a minute.
//   node e2e/access-e2e.mjs
// Env: QS_EXE, TECH_EXE, KEYS, TEST_INDEX, BIN as for invite-real-e2e.mjs.
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { chromium } from "playwright-core";

const { QS_EXE, TECH_EXE, KEYS, TEST_INDEX, BIN } = process.env;
if (!QS_EXE || !TECH_EXE || !KEYS || !TEST_INDEX || !BIN) throw new Error("QS_EXE, TECH_EXE, KEYS, TEST_INDEX and BIN are needed");
const PORT = 24316, API = PORT + 11, PROXY = PORT + 12, HEALTH = PORT + 10; // hbbs and hbbr take PORT-1 to PORT+3
const BASE = `http://127.0.0.1:${PROXY}`;
const stamp = Date.now().toString(36), PW = `Acc-${randomBytes(6).toString("hex")}!`;
const work = mkdtempSync(join(tmpdir(), "access-")), linux = `/tmp/access-${stamp}`;
const run = promisify(execFile);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0, passed = 0;
const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}${detail ? `  (${detail})` : ""}`);
  ok ? passed++ : failures++;
};
async function until(what, fn, timeout = 30000, every = 250) {
  let last;
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch((e) => ((last = e), null));
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}${last ? `: ${last.message}` : ""}`);
}
const ps = async (c) => (await run("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", `${c}; exit 0`])).stdout.trim();
const wsl = (script) => ["-d", "Ubuntu-22.04", "--exec", "bash", "-c", script];
const wslPath = (p) => "/mnt/" + p[0].toLowerCase() + p.slice(2).replace(/\\/g, "/");
/** Running programs started from `work` (only these are ever stopped). */
const ours = async () => (await ps(`Get-CimInstance Win32_Process | ? { $_.ExecutablePath -like '${work}\\*' } | % ProcessId`)).split(/\s+/).filter(Boolean);

// ---- relay ----
const pkcs8 = (seed) => createPrivateKey({ key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), seed]), format: "der", type: "pkcs8" });
const pub = (k) => createPublicKey(k).export({ format: "der", type: "spki" }).subarray(-32).toString("base64");
const admin = pkcs8(readFileSync(join(KEYS, "test-admin.key"))), adminPub = pub(admin);
async function adminCall(method, path, body = "") {
  const ts = Math.floor(Date.now() / 1000), nonce = randomBytes(16).toString("hex");
  const msg = `tether-admin-v2\n127.0.0.1\n${method}\n${path}\n${ts}\n${nonce}\n${createHash("sha256").update(body).digest("hex")}`;
  return fetch(BASE + path, { method, body: body || undefined, headers: { "Tether-Sig": `v2 host=127.0.0.1 ts=${ts} nonce=${nonce} sig=${sign(null, Buffer.from(msg), admin).toString("base64")}` } });
}
async function put(path, body) {
  const r = await adminCall("PUT", path, body);
  if (r.status !== 204) throw new Error(`PUT ${path}: ${r.status} ${await r.text()}`);
}
let serial = 0;
/** What Tether Manage does: signs and publishes the next list. */
async function publish(mode, staff) {
  const rules = ["technician", "customer"].map((profile) => ({ profile, groups: ["*"], mode }));
  writeFileSync(join(work, "draft.json"), JSON.stringify({ serial: ++serial, issued_at: 1, org: "Example IT", staff, rules }));
  await put("/api/admin/access", (await run(TEST_INDEX, ["access", KEYS, join(work, "draft.json")])).stdout.trim());
}
/** What the hosting process of a computer reports about the list. */
const report = async (c) => (await (await adminCall("GET", "/api/admin/devices")).json()).find((d) => d.id === c.id)?.access;
let hidden = false; // the relay keeps new lists from TetherQS
const proxy = createServer((q, r) => {
  if (hidden && q.url === "/api/access" && /TetherQS/.test(q.headers["user-agent"])) return r.writeHead(304).end();
  const up = request({ host: "127.0.0.1", port: API, path: q.url, method: q.method, headers: { ...q.headers, "x-forwarded-for": "203.0.113.7" }, agent: false }, (a) => (r.writeHead(a.statusCode, a.headers), a.pipe(r)));
  up.on("error", (e) => (r.headersSent ? r.destroy() : r.writeHead(502).end(String(e))));
  q.pipe(up);
});
let serverLog = "";
async function startRelay() {
  const start = (name, cmd) => `(echo $BASHPID > ${name}.pid; exec env ${cmd}) 2>&1 &`;
  const p = spawn("wsl", wsl(`mkdir -p ${linux}/www && cd ${linux} && cp '${wslPath(KEYS)}'/id_ed25519* . && chmod 600 id_ed25519
    ${start("hbbr", `HEALTH_PORT=0 ${BIN}/hbbr -p ${PORT + 1} -k _`)}
    ${start("hbbs", `HEALTH_PORT=${HEALTH} ${BIN}/hbbs -p ${PORT} -r 127.0.0.1:${PORT + 1} -k _`)}
    ${start("api", `ADMIN_PUB_KEY='${adminPub}' RELAY_HOST=127.0.0.1 HBBS_PEER_URL=http://127.0.0.1:${HEALTH} ${BIN}/tether-api --data ${linux}/www --listen 127.0.0.1:${API}`)}
    wait`), { stdio: ["ignore", "pipe", "pipe"] });
  for (const s of [p.stdout, p.stderr]) s.on("data", (d) => (serverLog += d));
  await new Promise((ok, no) => proxy.on("error", no).listen(PROXY, "127.0.0.1", ok));
  await until("the relay", async () => serverLog.includes("Listening on websocket") && (await fetch(`${BASE}/api/access`)).status === 404);
}

// ---- programs ----
let nextCdp = 9600 + 10 * Math.floor(Math.random() * 30);
const profiles = [];
/** `exe` with its own profile, ID and key: its browser, main page and ID. */
async function app(exe, prefix, name, more = {}) {
  const profile = `acc${stamp}${name}`, app = `${prefix}-${profile}`, port = nextCdp++;
  const id = String(600000000 + Math.floor(Math.random() * 99999999)); // every profile on one PC derives the same one
  const own = join(work, `${name}.exe`), config = join(process.env.APPDATA, app, "config");
  copyFileSync(exe, own);
  mkdirSync(config, { recursive: true });
  writeFileSync(join(config, `${app}.toml`), `id = '${id}'\n`);
  mkdirSync(join(work, `local-${name}`));
  profiles.push(join(process.env.APPDATA, app), join(process.env.LOCALAPPDATA, `app.tether.desktop.${profile}`));
  const env = { ...process.env, ...more, TETHER_LANG: "en", TETHER_PROFILE: profile, TETHER_DEV_API: BASE, LOCALAPPDATA: join(work, `local-${name}`), WEBVIEW2_USER_DATA_FOLDER: join(work, `wv-${name}`), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` };
  // No pipes: the debug build has a console and would keep them open.
  await new Promise((r) => spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "hidden-run.ps1"), "-Exe", own, "-Desktop", "tether-access-test"], { env, stdio: "ignore" }).on("exit", r));
  const b = await until(`the window of ${name}`, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`, { timeout: 5000 }), 90000, 1000);
  const pages = () => b.contexts().flatMap((c) => c.pages()).filter((p) => !p.isClosed());
  const p = await until("its page", () => pages().find((x) => !/\/(session|cm)/.test(x.url())));
  await until("its backend", () => p.evaluate(() => !!window.__TAURI_INTERNALS__));
  const call = (page, c, a = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [c, a]);
  return { b, p, id, name, pages, call, config, ipc: (c, a) => call(p, c, a) };
}
let T; // the technician
const session = () => T.pages().find((p) => p.url().includes("/session/"));
/** The remote screen is drawn: its size, and more than one colour in it. */
const picture = (p) => p.evaluate(() => {
  const c = document.querySelector("canvas");
  if (!c?.width) return null;
  const o = new OffscreenCanvas(64, 64).getContext("2d");
  o.drawImage(c, 0, 0, 64, 64);
  const n = new Set(new Uint32Array(o.getImageData(0, 0, 64, 64).data.buffer)).size;
  return n > 1 ? `${c.width}x${c.height}, ${n} colours in 64x64` : null;
});
const says = (p) => p.evaluate(() => document.body.innerText);
async function open(host) {
  await T.p.getByLabel("Remote device ID").fill(host.id);
  await T.p.getByLabel("Remote device ID").blur(); // its suggestions cover the button
  await sleep(300);
  await T.p.getByRole("button", { name: "Connect", exact: true }).click();
  return until("the session window", session);
}
/** Clicked in the DOM: the toolbar may be slid away. */
async function closeSession() {
  await session()?.evaluate(() => (document.querySelector('button[aria-label="Disconnect"]') ?? [...document.querySelectorAll("button")].find((b) => b.innerText === "Close")).click());
  await until("the session window to close", () => !session(), 20000);
  await sleep(2000);
}
async function typePassword(s, host) {
  await s.locator("#pw").fill(await host.password(), { timeout: 60000 });
  await s.locator("#pw").press("Enter");
}
/** Connects with the password; answers the picture and the computer's own entry for the caller. */
async function byPassword(host, what) {
  const s = await open(host);
  await typePassword(s, host);
  const pic = await until("the picture", () => picture(s), 60000).catch((e) => e.message);
  const [c] = await host.clients();
  check(`${host.kind}: ${what}`, /^\d+x\d+/.test(pic) && c?.authorized === true, pic);
  return c;
}
const REFUSED = "This computer accepts only listed staff of its organisation.", ENDED = "The session was ended because your access to this computer is not allowed any more.";

async function main() {
  await startRelay();
  const off = { state: "off" }, on = { state: "locked", value: "Y" };
  const quiet = { "permission.clipboard": off, "permission.file-transfer": off, "permission.control": off, "network.direct": { state: "locked", value: "off" }, "policy.fast-apply": on, "security.verification-method": { state: "locked", value: "both" } };
  const payload = Buffer.from(JSON.stringify({ serial: 1, issued_at: 1, profiles: { technician: quiet, customer: quiet } }));
  await put("/api/admin/policy", JSON.stringify({ payload: payload.toString("base64"), sig: sign(null, payload, admin).toString("base64"), key: adminPub }));

  const others = await ps(`Get-CimInstance Win32_Process -Filter "Name like 'TetherQS%'" | % ExecutablePath`);
  if (others) throw new Error(`TetherQS runs already: ${others}`);
  T = await app(TECH_EXE, "Tether", "tech");
  const H = await app(TECH_EXE, "Tether", "host", { TETHER_DEV_PASSWORD: PW });
  const Q = await app(QS_EXE, "Tether-QS", "customer");
  const state = () => Q.ipc("state");
  Object.assign(Q, { kind: "TetherQS", password: async () => (await state()).password, clients: async () => (await state()).clients });
  // Its connection window is a process of its own that shares the browser.
  const cm = () => H.pages().find((p) => p.url().includes("/cm"));
  Object.assign(H, { kind: "Tether", password: async () => PW, clients: async () => (cm() ? H.call(cm(), "cm_clients") : []) });
  await until("Tether online", async () => (await T.ipc("status")).status === 1 && (await H.ipc("status")).status === 1, 90000, 500);
  await until("the policy", async () => (await T.ipc("policy_refresh")).serial === 1 && (await H.ipc("policy_refresh")).serial === 1);
  await until("TetherQS ready", async () => { const s = await state(); return s.status === 1 && s.branding.perms.some((x) => x.name === "clipboard" && !x.allowed); }, 90000, 500);
  const { key, fingerprint, access } = await T.ipc("team_identity");
  const anna = { key, name: "Anna Berg", scope: ["*"] };
  const spare = { key: pub(generateKeyPairSync("ed25519").privateKey), name: "Spare PC", scope: ["*"] };
  const hosts = [Q, H];
  const reported = (h, mode) => until(`the report of ${h.kind}`, async () => { const a = await report(h); return a?.serial === serial && a.mode === mode; }, 200000, 2000).then(() => true, (e) => (console.log(e.message), false));

  // No list.
  for (const h of hosts) {
    const c = await byPassword(h, "without a list the password opens a session, nobody is called verified");
    check(`${h.kind}: no claim about the caller`, c && !c.verified);
    await closeSession();
  }
  check("without a list nothing is reported or shown", access === null && !(await report(Q)) && !(await report(H)));

  // Listed, only listed staff.
  await publish("required", [anna, spare]);
  await T.ipc("policy_refresh");
  check("the technician's app knows its area", JSON.stringify((await T.ipc("team_identity")).access) === '{"org":"Example IT","scope":["*"]}');
  for (const h of hosts) {
    check(`${h.kind} reports the list and "required"`, await reported(h, "required"));
    const c = await byPassword(h, "a listed technician gets in with the password");
    check(`${h.kind}: shown as verified`, c?.name === "Anna Berg" && c.verified?.name === "Anna Berg" && c.verified.org === "Example IT" && c.verified.in_area === true, JSON.stringify(c?.verified));
    // Removed while the session runs.
    const s = session(), t = Date.now();
    await publish("required", [spare]);
    const ended = await until("the end of the session", async () => (await says(s)).includes(ENDED), 100000).then(() => true, () => false);
    check(`${h.kind}: a removed technician loses the running session`, ended && !(await says(s)).includes("Try again"), `${Math.round((Date.now() - t) / 1000)} s after publishing`);
    await until("no connection", async () => !(await h.clients()).some((x) => x.authorized), 20000).catch(() => {});
    await closeSession();
    // And does not come back.
    await T.ipc("policy_refresh");
    const seen = [], s2 = await open(h), watch = setInterval(() => h.clients().then((cs) => seen.push(...cs.filter((x) => x.peer_id === T.id && !x.disconnected)), () => {}), 200);
    const said = await until("the refusal", async () => (await says(s2)).includes(REFUSED) && says(s2), 60000).catch(() => says(s2));
    await sleep(2000);
    clearInterval(watch);
    check(`${h.kind}: then refused before any password, with the fingerprint to pass on`, said.includes(REFUSED) && (await says(s2)).includes(fingerprint) && !(await s2.locator("#pw").count()), said.replace(/\s+/g, " ").slice(-260));
    check(`${h.kind}: nobody at the computer is asked`, seen.length === 0, JSON.stringify(seen[0] ?? ""));
    await closeSession();
    await publish("required", [anna, spare]);
    await T.ipc("policy_refresh");
  }

  // Others need a click; this computer is not in her area.
  await publish("accept", [{ ...anna, scope: ["other*"] }, spare]);
  check('TetherQS reports "accept"', await reported(Q, "accept"));
  let s = await open(Q);
  const card = await until("the card", () => Q.p.getByTestId("qs-request-text").innerText({ timeout: 1000 }), 60000).catch((e) => e.message);
  check("outside the area: the card names the person and says so", card.includes("Verified: Anna Berg, Example IT") && card.includes("This computer is not in this person's area."), card.replace(/\n/g, " "));
  await sleep(4000);
  check("outside the area: no picture before Accept", !(await picture(s)) && (await Q.clients())[0]?.authorized === false);
  await Q.p.getByRole("button", { name: "Accept", exact: true }).click();
  const pic = await until("the picture", () => picture(s), 60000).catch((e) => e.message);
  check("after Accept the picture arrives", /^\d+x\d+/.test(pic), pic);
  await closeSession();

  // The relay hides the next list from TetherQS; the technician brings it.
  hidden = true;
  await publish("required", [anna]);
  await T.ipc("policy_refresh");
  await sleep(65000);
  const before = await report(Q);
  await byPassword(Q, "a list hidden by the relay comes with the technician");
  const stored = JSON.parse(Buffer.from(JSON.parse(readFileSync(join(Q.config, "access.json"), "utf8")).payload, "base64"));
  check("TetherQS keeps that list", before.serial === serial - 1 && stored.serial === serial && stored.rules[1].mode === "required", `${before.serial} -> ${stored.serial}`);
  await closeSession();
}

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
