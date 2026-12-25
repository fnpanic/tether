// Invitation links (docs/invitations.md) with the real programs, everything on this PC: tether-api, hbbs and
// hbbr in WSL behind a small stand-in for Caddy, the invitation page in a headless browser, a debug Tether and
// debug TetherQS (one after the other: it runs once per Windows session, so close your own first).
// Nothing opens on the screen: hidden desktop, driven over DevTools. The clipboard and the "is ready"
// notification belong to the user of this PC and are replaced in the page. A test policy switches off
// clipboard, files, mouse and keyboard (both ends share this PC's) and direct connections (firewall question).
//   node e2e/invite-real-e2e.mjs
// Env: QS_EXE, TECH_EXE (debug builds with TETHER_SERVER=127.0.0.1:24316, TETHER_PUB_KEY=<KEYS>/id_ed25519.pub
//      and the two keys `test_index keys <KEYS>` prints), KEYS (that folder, with the key pair `hbbs -k _` makes),
//      TEST_INDEX (test_index.exe, crates/tether-trust/examples), BIN (WSL folder with tether-api, hbbs, hbbr,
//      written '~/…': Git Bash changes a path that starts with /).
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash, createPrivateKey, createPublicKey, randomBytes, sign } from "node:crypto";
import { copyFileSync, createReadStream, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { hostname, tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { chromium } from "playwright-core";

const { QS_EXE, TECH_EXE, KEYS, TEST_INDEX, BIN } = process.env;
if (!QS_EXE || !TECH_EXE || !KEYS || !TEST_INDEX || !BIN) throw new Error("QS_EXE, TECH_EXE, KEYS, TEST_INDEX and BIN are needed");
const PORT = 24316, API = PORT + 11, PROXY = PORT + 12, HEALTH = PORT + 10; // hbbs and hbbr take PORT-1 to PORT+3
const BASE = `http://127.0.0.1:${PROXY}`;
const VERSION = JSON.parse(readFileSync(join(import.meta.dirname, "../../quick/src-tauri/tauri.conf.json"), "utf8")).version;
const stamp = Date.now().toString(36), cdpBase = 9600 + 10 * Math.floor(Math.random() * 30);
const work = mkdtempSync(join(tmpdir(), "invite-real-")), linux = `/tmp/invite-real-${stamp}`;
const run = promisify(execFile);
const NAME = new RegExp(`\\b${hostname()}\\b`, "i"); // Tether writes the PC's name in lower case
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
const stop = async (id) => { await run("taskkill", ["/PID", String(id), "/T", "/F"]).catch(() => {}); };

// ---- relay ----
const seed = readFileSync(join(KEYS, "test-admin.key"));
const admin = createPrivateKey({ key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), seed]), format: "der", type: "pkcs8" });
const adminPub = createPublicKey(admin).export({ format: "der", type: "spki" }).subarray(-32).toString("base64");
async function adminPut(path, doc) {
  const body = JSON.stringify(doc), ts = Math.floor(Date.now() / 1000), nonce = randomBytes(16).toString("hex");
  const msg = `tether-admin-v2\n127.0.0.1\nPUT\n${path}\n${ts}\n${nonce}\n${createHash("sha256").update(body).digest("hex")}`;
  const r = await fetch(BASE + path, { method: "PUT", body, headers: { "Tether-Sig": `v2 host=127.0.0.1 ts=${ts} nonce=${nonce} sig=${sign(null, Buffer.from(msg), admin).toString("base64")}` } });
  if (r.status !== 204) throw new Error(`PUT ${path}: ${r.status} ${await r.text()}`);
}
const requests = [];
let bodies = "";
const aboutInvites = () => requests.filter((r) => /invite|\/q\/i/.test(r));
const data = join(work, "www");
const proxy = createServer((q, r) => {
  const path = q.url.split("?")[0];
  requests.push(`${q.method} ${q.url}`);
  q.on("data", (d) => (bodies += d));
  const file = join(data, ...path.split("/").filter((x) => x && x !== ".."));
  if (/^\/download\/.*\.exe$/.test(path) && existsSync(file)) {
    r.writeHead(200, { "Content-Length": statSync(file).size, "Content-Type": "application/octet-stream" });
    return createReadStream(file).pipe(r);
  }
  const up = request({ host: "127.0.0.1", port: API, path: q.url, method: q.method, headers: { ...q.headers, "x-forwarded-for": "203.0.113.7" }, agent: false }, (a) => (r.writeHead(a.statusCode, a.headers), a.pipe(r)));
  up.on("error", (e) => (r.headersSent ? r.destroy() : r.writeHead(502).end(String(e))));
  q.pipe(up);
});
let serverLog = "";
async function startRelay() {
  copyFileSync(join(KEYS, "test-admin.key"), join(work, "test-admin.key"));
  copyFileSync(join(KEYS, "test-updater.key"), join(work, "test-updater.key"));
  await run(TEST_INDEX, ["publish", work, "windows-x86_64", QS_EXE, VERSION, "quick"]);
  const rel = "download/stable/customer/windows-x86_64";
  writeFileSync(join(data, rel, "latest.json"), JSON.stringify({ version: VERSION, platforms: { "windows-x86_64": { url: `https://127.0.0.1/${rel}/TetherQS-${VERSION}.exe`, signature: "" } } }));
  const start = (name, cmd) => `(echo $BASHPID > ${name}.pid; exec env ${cmd}) 2>&1 &`;
  const p = spawn("wsl", wsl(`mkdir -p ${linux} && cd ${linux} && cp '${wslPath(KEYS)}'/id_ed25519* . && chmod 600 id_ed25519
    ${start("hbbr", `HEALTH_PORT=0 ${BIN}/hbbr -p ${PORT + 1} -k _`)}
    ${start("hbbs", `HEALTH_PORT=${HEALTH} ${BIN}/hbbs -p ${PORT} -r 127.0.0.1:${PORT + 1} -k _`)}
    ${start("api", `ADMIN_PUB_KEY='${adminPub}' RELAY_HOST=127.0.0.1 HBBS_PEER_URL=http://127.0.0.1:${HEALTH} ${BIN}/tether-api --data '${wslPath(data)}' --listen 127.0.0.1:${API}`)}
    wait`), { stdio: ["ignore", "pipe", "pipe"] });
  for (const s of [p.stdout, p.stderr]) s.on("data", (d) => (serverLog += d));
  await new Promise((ok, no) => proxy.on("error", no).listen(PROXY, "127.0.0.1", ok));
  await until("the relay", async () => serverLog.includes("Listening on websocket") && (await fetch(`${BASE}/api/policy`)).status === 404, 30000);
}

// ---- programs ----
let nextCdp = cdpBase;
const ids = {}; // by profile
// No pipes: the debug build has a console and would keep them open.
const launch = (exe, env) => new Promise((r) => spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "hidden-run.ps1"), "-Exe", exe, "-Desktop", "tether-invite-test"], { env, stdio: "ignore" }).on("exit", r));
/** `exe` (in `work`) with the profile `name`, its ID and key (kept when started again): its browser, first page, process and ID. */
async function app(exe, prefix, name) {
  const profile = `inv${stamp}${name}`, app = `${prefix}-${profile}`, port = nextCdp++;
  if (!ids[app]) {
    // Every profile on one PC derives the same ID: each gets its own.
    ids[app] = String(600000000 + Math.floor(Math.random() * 99999999));
    mkdirSync(join(process.env.APPDATA, app, "config"), { recursive: true });
    writeFileSync(join(process.env.APPDATA, app, "config", `${app}.toml`), `id = '${ids[app]}'\n`);
    mkdirSync(join(work, `local-${name}`));
  }
  const id = ids[app];
  const env = { ...process.env, TETHER_LANG: "en", TETHER_PROFILE: profile, TETHER_DEV_API: BASE, LOCALAPPDATA: join(work, `local-${name}`), WEBVIEW2_USER_DATA_FOLDER: join(work, `wv-${name}`), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` };
  await launch(exe, env);
  const b = await until(`the window of ${name}`, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`, { timeout: 5000 }), 90000, 1000);
  const p = await until("its page", () => b.contexts().flatMap((c) => c.pages()).find((x) => !x.url().includes("/session/")));
  await until("its backend", () => p.evaluate(() => !!window.__TAURI_INTERNALS__));
  const pid = await ps(`Get-CimInstance Win32_Process | ? ExecutablePath -eq '${exe}' | % ProcessId`);
  return { b, p, id, pid, env, ipc: (c, a = {}) => p.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [c, a]) };
}
async function quick(exe, name) {
  const others = await ps(`Get-CimInstance Win32_Process -Filter "Name like 'TetherQS%'" | % ExecutablePath`);
  if (others) throw new Error(`TetherQS runs already: ${others}`);
  const q = await app(exe, "Tether-QS", name);
  await until(`TetherQS ${name} ready`, async () => {
    const s = await q.ipc("state");
    // The test policy has arrived (clipboard off), and the relay knows this ID.
    return s.status === 1 && s.id === q.id && s.branding.perms.some((x) => x.name === "clipboard" && !x.allowed);
  }, 90000, 500);
  q.says = () => q.p.getByTestId("qs-invite").innerText();
  q.close = async () => {
    await q.b.close().catch(() => {});
    for (const id of q.pid.split(/\s+/)) await stop(id);
  };
  return q;
}
let T; // Tether
const session = () => T.b.contexts().flatMap((c) => c.pages()).find((p) => !p.isClosed() && p.url().includes("/session/"));
/** The remote screen is drawn: its size, and more than one colour in it. */
const picture = (p) => p.evaluate(() => {
  const c = document.querySelector("canvas");
  if (!c?.width) return null;
  const o = new OffscreenCanvas(64, 64).getContext("2d");
  o.drawImage(c, 0, 0, 64, 64);
  const d = new Uint32Array(o.getImageData(0, 0, 64, 64).data.buffer), n = new Set(d).size;
  return n > 1 ? `${c.width}x${c.height}, ${n} colours in 64x64` : null;
});
/** Clicked in the DOM: the toolbar may be slid away. */
async function disconnect() {
  await session().evaluate(() => document.querySelector('button[aria-label="Disconnect"]').click());
  await until("the session window to close", () => !session(), 20000);
  await sleep(2000);
}
async function byPassword(q, when) {
  await T.p.getByLabel("Remote device ID").fill(q.id);
  await T.p.getByLabel("Remote device ID").blur(); // its suggestions cover the button
  await sleep(300);
  await T.p.getByRole("button", { name: "Connect", exact: true }).click();
  const s = await until("the session window", session, 30000);
  await s.locator("#pw").fill((await q.ipc("state")).password, { timeout: 60000 });
  await s.locator("#pw").press("Enter");
  const pic = await until("the picture", () => picture(s), 60000).catch((e) => e);
  const c = (await q.ipc("state")).clients;
  check(`ID and one-time password, invitations ${when}: picture without Accept`, typeof pic === "string" && c.length === 1 && c[0].authorized, String(pic.message ?? pic));
  await disconnect();
}
const dialog = () => T.p.getByRole("dialog");
const inviteButton = () => T.p.getByRole("button", { name: /Invite customer/ });
const rows = (phase) => dialog().locator(`li[data-phase=${phase}]`);
async function openDialog() {
  await inviteButton().click();
  await dialog().getByRole("heading", { name: "Invite customer" }).waitFor();
}
const closeDialog = () => dialog().getByRole("button", { name: "Close", exact: true }).click();
async function createLink(label) {
  await dialog().getByLabel(/For whom/).fill(label);
  await dialog().getByRole("button", { name: "Create link" }).click();
  const row = rows("open").filter({ hasText: label });
  const link = (await row.locator("div.font-mono").innerText({ timeout: 20000 })).trim();
  return { link, code: link.split("#")[1], row };
}
async function settings(on) {
  await T.p.getByRole("button", { name: "Settings", exact: true }).click();
  const sw = T.p.getByRole("switch", { name: "Invitation links" });
  const was = await sw.getAttribute("aria-checked");
  if (on !== undefined) {
    await sw.click();
    await until("the switch", async () => (await sw.getAttribute("aria-checked")) === String(on), 20000);
  }
  await T.p.getByRole("button", { name: "Close settings" }).click();
  return was;
}
let web;
async function page(link) {
  const p = await (await web.newContext({ locale: "en-US", acceptDownloads: true })).newPage();
  await p.goto(link);
  await p.waitForFunction(() => !/…$/.test(document.getElementById("message").textContent));
  return p;
}
async function typeCode(q, code) {
  await q.p.getByTestId("qs-invite-link").click();
  await q.p.getByTestId("qs-invite-code").fill(code);
  await q.p.getByRole("button", { name: "OK", exact: true }).click();
}

async function main() {
  await startRelay();
  const off = { state: "off" }, quiet = { "permission.clipboard": off, "permission.file-transfer": off, "permission.control": off, "network.direct": { state: "locked", value: "off" } };
  const payload = Buffer.from(JSON.stringify({ serial: 1, issued_at: 1, profiles: { technician: quiet, customer: quiet } }));
  await adminPut("/api/admin/policy", { payload: payload.toString("base64"), sig: sign(null, payload, admin).toString("base64"), key: adminPub });

  const tech = join(work, "tether.exe"), plain = join(work, "TetherQS.exe");
  copyFileSync(TECH_EXE, tech);
  copyFileSync(QS_EXE, plain);
  T = await app(tech, "Tether", "tech");
  await until("Tether online", async () => (await T.ipc("status")).status === 1, 90000, 500);
  await adminPut("/api/admin/team", { members: [{ name: "Anna", key: (await T.ipc("team_identity")).key, write: false, audit: false }] });
  await until("the policy in Tether", async () => (await T.ipc("policy_refresh")).serial === 1);
  const told = [], copied = [];
  const answer = (r) => r.fulfill({ status: 200, contentType: "application/json", headers: { "Access-Control-Allow-Origin": "*", "Access-Control-Expose-Headers": "*", "Tauri-Response": "ok" }, body: "null" });
  await T.p.route(/^http:\/\/ipc\.localhost\/(health_notify|e2e_probe)/, (r) => (told.push(r.request().postDataJSON()?.body), answer(r)));
  await T.ipc("e2e_probe"); // rejects when the route does not work: no notification on the user's screen then
  told.length = 0;
  await T.p.exposeFunction("e2eCopied", (t) => void copied.push(t));
  await T.p.evaluate(() => (Clipboard.prototype.writeText = async (t) => window.e2eCopied(t)));

  // Off by default.
  let q = await quick(plain, "c1");
  check("off by default: no Invite customer button", (await inviteButton().count()) === 0);
  check("off by default: the switch in Settings is off", (await settings()) === "false");
  await byPassword(q, "off");
  check("off: no request about invitations", aboutInvites().length === 0, aboutInvites().join(", "));

  // On.
  await settings(true);
  check("switched on in Settings: Invite customer appears", await inviteButton().waitFor({ timeout: 5000 }).then(() => true, () => false));
  await byPassword(q, "on");
  await q.close();
  await openDialog();
  const one = await createLink("First customer");
  check("a link is created and copied", one.link.startsWith(`${BASE}/q/i#`) && /^[A-Z2-9]{4}(-[A-Z2-9]{4}){2}$/.test(one.code) && copied.at(-1) === one.link);

  // The page.
  web = await chromium.launch();
  let p = await page(one.link);
  const [d] = await Promise.all([p.waitForEvent("download"), p.getByRole("link", { name: "Download TetherQS for Windows" }).click()]);
  const named = join(work, d.suggestedFilename());
  await d.saveAs(named);
  check("the page offers TetherQS, named after the code", d.suggestedFilename() === `TetherQS-${one.code}.exe` && readFileSync(named).equals(readFileSync(QS_EXE)), d.suggestedFilename().replace(one.code, "<code>"));
  p = await page(one.link);
  const list = (await T.ipc("invites_list", { all: true })).rows;
  check("opening the page and downloading do not use it up", (await p.locator("#get").isVisible()) && list.length === 1 && !list[0].claim);

  // The downloaded file.
  q = await quick(named, "c2");
  const said = await until("TetherQS to report in", async () => /Invitation from/.test(await q.says()) && q.says(), 60000).catch(() => q.says());
  check("TetherQS takes the code from its file name", said.startsWith("Invitation from Anna.") && NAME.test(said.split("called: ")[1]), said.replace(NAME, "<name>"));
  const fmt = (id) => id.replace(/(\d{3})(?=\d)/g, "$1 ");
  const ready = await rows("ready").innerText({ timeout: 30000 }).catch(() => "");
  check("Tether shows it ready with name and ID", NAME.test(ready) && NAME.exec(ready)[0] === NAME.exec(said)?.[0] && ready.includes(fmt(q.id)) && ready.includes(`TetherQS ${VERSION}`), ready.split("\n").find((l) => l.includes("TetherQS "))?.replace(NAME, "<name>"));

  // Closed and started again before the technician connects: the same computer, not a second one.
  await q.close();
  q = await quick(named, "c2");
  const again = await until("TetherQS to report in", async () => /Invitation from/.test(await q.says()) && q.says(), 60000).catch(() => q.says());
  const [claimed] = (await T.ipc("invites_list", { all: true })).rows;
  check("the same computer starts the file again: still invited, no warning", again === said && claimed.claim?.tether_id === q.id && claimed.refused === 0, again.replace(NAME, "<name>"));
  await rows("ready").getByRole("button", { name: "The name matches, connect" }).click();
  const s = await until("the session window", session);
  await until("the request in TetherQS", async () => (await q.ipc("state")).clients.length === 1, 60000);
  await sleep(5000);
  const c = (await q.ipc("state")).clients;
  check("the customer has to accept: no picture before", c.length === 1 && !c[0].authorized && c[0].peer_id === T.id && !(await picture(s)));
  await q.p.getByRole("button", { name: "Accept", exact: true }).click();
  const pic = await until("the picture", () => picture(s), 60000).catch((e) => e);
  check("after Accept the picture arrives", typeof pic === "string", String(pic.message ?? pic));
  await disconnect();
  await q.close();

  // The same file on another computer (another profile: other ID, other key).
  q = await quick(named, "c3");
  const no = await until("the refusal", async () => (await q.says()).includes("already been used") && q.says(), 60000).catch(() => q.says());
  check("a second computer with the same link is refused", no.startsWith("This invitation has already been used."), no);
  await closeDialog();
  await openDialog();
  check("Tether warns of the second computer", await rows("done").getByText("Another computer tried to use this link later and was refused.").waitFor({ timeout: 15000 }).then(() => true, () => false));
  p = await page(one.link);
  check("the page of a used link offers nothing", (await p.locator("#message").innerText()).includes("already been used") && !(await p.locator("#open").isVisible()));

  // Typed, as somebody writes it down.
  const two = await createLink("Second customer");
  await typeCode(q, two.code.toLowerCase().replace(/-/g, " "));
  const typed = await until("TetherQS to report in", async () => (await q.says()).includes("Invitation from Anna.") && q.says(), 60000).catch(() => q.says());
  const second = await rows("ready").innerText({ timeout: 30000 }).catch(() => "");
  check("TetherQS takes a typed code", typed.includes("Invitation from Anna.") && second.includes("Second customer") && second.includes(fmt(q.id)));
  await q.close();

  // Withdrawn.
  const three = await createLink("Third customer");
  await three.row.getByRole("button", { name: "Withdraw" }).click();
  await until("the row to go", async () => (await three.row.count()) === 0);
  p = await page(three.link);
  check("withdrawn: the page says not valid", (await p.locator("#message").innerText()).includes("not valid or has expired") && !(await p.locator("#open").isVisible()));
  q = await quick(plain, "c4");
  await typeCode(q, three.code);
  const gone = await until("the refusal", async () => (await q.says()).includes("not valid") && q.says(), 60000).catch(() => q.says());
  check("withdrawn: TetherQS says not valid", gone.startsWith("This invitation is not valid or has expired."), gone);

  // A new link, its file started while TetherQS is open.
  const four = await createLink("Fourth customer");
  const newer = join(work, `TetherQS-${four.code} (1).exe`);
  copyFileSync(QS_EXE, newer);
  await launch(newer, q.env);
  const took = await until("TetherQS to report in", async () => (await q.says()).includes("Invitation from Anna.") && q.says(), 60000).catch(() => q.says());
  const fourth = await rows("ready").filter({ hasText: "Fourth customer" }).innerText({ timeout: 30000 }).catch(() => "");
  const extra = await until("the second program to end", async () => !(await ps(`Get-CimInstance Win32_Process | ? ExecutablePath -eq '${newer}' | % ProcessId`)), 20000).catch(() => false);
  check("a file started while TetherQS is open hands its code over", took.startsWith("Invitation from Anna.") && fourth.includes(fmt(q.id)) && extra, took.replace(NAME, "<name>"));

  // Off again.
  const five = await createLink("Fifth customer");
  await closeDialog();
  await settings(false);
  p = await page(five.link);
  check("switched off: the open link is withdrawn, the button is gone", (await p.locator("#message").innerText()).includes("not valid or has expired") && (await inviteButton().count()) === 0);
  const before = aboutInvites().length;
  await byPassword(q, "off again");
  await sleep(15000); // longer than the 10 s between two looks at the relay
  check("switched off: no more requests", aboutInvites().length === before, aboutInvites().slice(before).join(", "));
  await q.close();
  // "Second customer" stayed ready while the list was read again: only that shows the fourth one as ready.
  check("Tether tells each ready customer once", told.map((t) => t.split(" is ready")[0]).join() === "First customer,Second customer,Fourth customer", told.join(" | "));
  // As shown (with hyphens), as sent (without) or as typed.
  const holds = (text) => [one, two, three, four, five].filter((x) => text.toUpperCase().replace(/[\s-]|%20/g, "").includes(x.code.replace(/-/g, ""))).length;
  check("the codes that were used are found in request bodies (the next check can see them)", holds(bodies) === 5, `${holds(bodies)} of 5`);
  check("no code in a request line or in the servers' logs", holds(requests.join("\n")) === 0 && holds(serverLog) === 0);
}

try {
  await main();
} catch (e) {
  check("no unexpected error", false, String(e.stack ?? e));
  if (process.env.VERBOSE) console.log(serverLog.slice(-3000), requests.slice(-30).join("\n"));
} finally {
  await web?.close();
  await T?.b.close().catch(() => {});
  for (const id of await ours()) await stop(id);
  try { execFileSync("wsl", wsl(`cd ${linux} && kill $(cat *.pid); rm -rf ${linux}`), { stdio: "ignore" }); } catch {}
  proxy.closeAllConnections();
  proxy.close();
  // The profiles' own folders lie in the real user profile.
  for (const d of [work, join(process.env.LOCALAPPDATA, `app.tether.desktop.inv${stamp}tech`), ...Object.keys(ids).map((a) => join(process.env.APPDATA, a))]) {
    try { rmSync(d, { recursive: true, force: true, maxRetries: 20, retryDelay: 500 }); } catch (e) { console.log(`left behind: ${e.message}`); }
  }
}
console.log(`${passed}/${passed + failures} passed`);
process.exit(failures ? 1 : 0);
