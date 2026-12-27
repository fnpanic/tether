// Access list (docs/management.md, "Who may connect to which computer") on an installed Windows service in the test VM,
// before "Only listed staff" is recommended to anybody. Computers: the service, group "servers", and a second Tether on
// this PC's hidden desktop, group "office". Proven at the service: nothing changes without a list; "accept"; "required",
// each over LAN, WebRTC and the relay; the area, also with the right password; at the logon screen with nobody signed in;
// a removed technician loses session and files and gets back in by no way; an older program without a proof; a damaged
// access.json stays strict. access-e2e.mjs has the rest (TetherQS, a list the relay hides).
//   node e2e/vm-access-e2e.mjs
// Env: NEW_SETUP (Tether_x.y.z_x64-setup.exe) and TECH_EXE (its tether.exe), debug builds, KEYS, TEST_INDEX, BIN as for
// invite-real-e2e.mjs; OLD_TECH: a tether.exe before 1.0 made with the same keys; START_STATE as for vm-service-e2e.mjs.
// The VM must be off: the start state is saved, put back and compared at the end (vm-service.ps1 -NoCheckpoint).
// The relay runs in WSL on this PC. The VM reaches it as 127.0.0.1 through connections this PC opens to the VM, so
// nothing on this PC listens for the network. Takes about 30 minutes: computers ask the relay once a minute.
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, randomBytes, randomUUID, sign } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { chromium } from "playwright-core";

const { NEW_SETUP, TECH_EXE, OLD_TECH, KEYS, TEST_INDEX, BIN } = process.env;
if (![NEW_SETUP, TECH_EXE, OLD_TECH, KEYS, TEST_INDEX, BIN].every(Boolean)) throw new Error("NEW_SETUP, TECH_EXE, OLD_TECH, KEYS, TEST_INDEX and BIN are needed");
const START_STATE = process.env.START_STATE || join(tmpdir(), "vm-access-start.json");
const PORT = 24316, API = PORT + 11, PROXY = PORT + 12, VM_PROXY = PORT + 13, HEALTH = PORT + 10, TUNNEL = PORT - 6; // hbbs and hbbr take PORT-1 to PORT+3
const BASE = `http://127.0.0.1:${PROXY}`;
const stamp = Date.now().toString(36), PW = `Acc-${randomBytes(6).toString("hex")}!`;
const work = mkdtempSync(join(tmpdir(), "vm-access-")), linux = `/tmp/vm-access-${stamp}`;
const run = promisify(execFile);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const hide = (s) => String(s).replaceAll(PW, "***");
let failures = 0, passed = 0;
const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}${detail ? `  (${hide(detail).replace(/\s+/g, " ").slice(0, 400)})` : ""}`);
  ok ? passed++ : failures++;
};
async function until(what, fn, timeout = 30000, every = 250) {
  let last;
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch((e) => ((last = e), null));
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}${last ? `: ${hide(last.message).slice(0, 300)}` : ""}`);
}
const ps = async (args) => (await run("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...args], { maxBuffer: 1 << 26 })).stdout;
const wsl = (script) => ["-d", "Ubuntu-22.04", "--exec", "bash", "-c", script];
const wslPath = (p) => "/mnt/" + p[0].toLowerCase() + p.slice(2).replace(/\\/g, "/");
/** Running programs started from `work` (only these are ever stopped). */
const ours = async () => (await ps(["-Command", `Get-CimInstance Win32_Process | ? { $_.ExecutablePath -like '${work}\\*' } | % ProcessId; exit 0`])).split(/\s+/).filter(Boolean);

// ---- the VM ---- (never the synchronous calls: this process also carries the VM's connections)
async function vm(...a) {
  const out = await ps(["-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), "vm-service.ps1", "-NoCheckpoint", "-Action", ...a]);
  if (!/^RESULT\r?$/m.test(out)) throw new Error(`vm-service ${a[0]}: ${hide(out).slice(-3000)}`);
  return out.slice(out.search(/^RESULT\r?$/m) + 6).trim();
}
const LIB = String.raw`$ProgressPreference = 'SilentlyContinue'
$exe = 'C:\Program Files\Tether\tether.exe'; $config = 'C:\Windows\ServiceProfiles\LocalService\AppData\Roaming\Tether\config'
function Wait-For($what, $s = 60) { for ($i = 0; $i -lt $s; $i++) { if (& $what) { return }; Start-Sleep 1 }; throw "not within $s s: $what" }
function Get-Tether($role) { Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.CommandLine -match $role } }
$hosting = { (Get-Service Tether -ErrorAction SilentlyContinue).Status -eq 'Running' -and (Get-Tether '--server') }
# Whoever is at the screen: their windows of Tether and the VM's own TetherQS would take the port of the next one.
function Close-Windows { Get-CimInstance Win32_Process -Filter "Name='tether.exe' or Name='TetherQS.exe'" | Where-Object { $_.CommandLine -notmatch '--(service|server)' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } }
`;
async function inVm(script) {
  const f = join(work, `${randomBytes(4).toString("hex")}.ps1`);
  writeFileSync(f, `\ufeff${LIB}\n${script}`);
  try { return await vm("exec", "-File", f); } finally { rmSync(f); }
}
const AUTO_LOGON = String.raw`Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' AutoAdminLogon`;
const TUNNEL_CS = String.raw`using System; using System.Collections.Concurrent; using System.Net; using System.Net.Sockets; using System.Threading;
public static class Tunnel {
  static BlockingCollection<Socket> idle = new BlockingCollection<Socket>();
  static void Listen(IPAddress a, int port, Action<Socket> f) { var l = new TcpListener(a, port); l.Start(); new Thread(() => { while (true) { var s = l.AcceptSocket(); s.NoDelay = true; f(s); } }).Start(); }
  static void Pump(Socket a, Socket b) { var buf = new byte[65536]; try { int n; while ((n = a.Receive(buf)) > 0) b.Send(buf, n, SocketFlags.None); b.Shutdown(SocketShutdown.Send); } catch { a.Close(); b.Close(); } }
  static void Join(Socket s, int port) {
    Socket t; do { if (!idle.TryTake(out t, 10000)) { s.Close(); return; } } while (t.Poll(0, SelectMode.SelectRead)); // readable: closed, the PC never speaks first
    try { t.Send(new[] { (byte)(port >> 8), (byte)port }); } catch { s.Close(); return; }
    var back = new Thread(() => Pump(t, s)); back.Start(); Pump(s, t); back.Join(); s.Close(); t.Close();
  }
  public static void Run(int from, int[] ports) {
    Listen(IPAddress.Any, from, idle.Add);
    foreach (var p in ports) { var port = p; Listen(IPAddress.Loopback, port, s => new Thread(() => Join(s, port)).Start()); }
    Thread.Sleep(-1);
  }
}`;
let ip;
const lines = new Set(); // connections to the VM
let tunnelled = true;
/** Idle connections to the VM; each one becomes a connection the VM makes to this PC's relay. */
function dial() {
  if (!tunnelled) return;
  const s = connect({ host: ip, port: TUNNEL, allowHalfOpen: true });
  let used = false;
  lines.add(s);
  s.setNoDelay(true);
  s.on("error", () => {});
  s.on("close", () => { lines.delete(s); if (!used) setTimeout(dial, 1000); });
  s.once("data", (d) => {
    used = true;
    dial();
    const port = d.readUInt16BE(0), o = connect({ host: "127.0.0.1", port: port === PROXY ? VM_PROXY : port, allowHalfOpen: true });
    o.setNoDelay(true);
    o.on("error", () => s.destroy());
    s.on("close", () => o.destroy());
    if (d.length > 2) o.write(d.subarray(2));
    s.pipe(o).pipe(s);
  });
}
/** The connections from before a restart of the VM are dead without saying so. */
const redial = () => { const n = lines.size; for (const s of lines) s.destroy(); if (!n) for (let i = 0; i < 8; i++) dial(); };
async function installHost() {
  await vm("copy", "-File", NEW_SETUP, "-To", "C:\\Users\\Public\\new-setup.exe");
  await inVm(String.raw`$ErrorActionPreference = 'Stop'
    New-Item 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments' -Force | Set-ItemProperty -Name 'tether.exe' -Value '--remote-debugging-port=9238'
    netsh interface portproxy add v4tov4 listenport=9237 listenaddress=0.0.0.0 connectport=9238 connectaddress=127.0.0.1 | Out-Null
    New-NetFirewallRule -DisplayName 'Test access' -Direction Inbound -Protocol TCP -LocalPort 9237, ${TUNNEL} -RemoteAddress LocalSubnet -Action Allow | Out-Null
    $d = 'C:\Users\Public\tether-access'; New-Item -ItemType Directory $d | Out-Null
    Set-Content "$d\tunnel.ps1" -Encoding UTF8 @'
Add-Type -TypeDefinition @"
${TUNNEL_CS}
"@
[Tunnel]::Run(${TUNNEL}, @(${[PORT - 1, PORT, PORT + 1, PORT + 2, PORT + 3, PROXY]}))
'@
    # As SYSTEM and at every start: at the logon screen nobody is signed in who could run it.
    Register-ScheduledTask access-tunnel -Trigger (New-ScheduledTaskTrigger -AtStartup) -Action (New-ScheduledTaskAction -Execute powershell.exe -Argument "-NoProfile -ExecutionPolicy Bypass -File $d\tunnel.ps1") -Principal (New-ScheduledTaskPrincipal -UserId SYSTEM -RunLevel Highest) -Settings (New-ScheduledTaskSettingsSet -ExecutionTimeLimit 0 -AllowStartIfOnBatteries) | Out-Null
    Start-ScheduledTask access-tunnel
    Wait-For { Get-NetTCPConnection -State Listen -LocalPort ${TUNNEL} -ErrorAction SilentlyContinue }
    # What earlier versions left here holds a newer policy; "restore" brings it back.
    Close-Windows; Start-Sleep 2; Remove-Item (Split-Path $config), C:\Users\*\AppData\Roaming\Tether -Recurse -Force -ErrorAction SilentlyContinue
    $p = Start-Process C:\Users\Public\new-setup.exe '/S' -Wait -PassThru; if ($p.ExitCode) { throw "setup: $($p.ExitCode)" }
    Start-Process $exe '--install-service'; Wait-For $hosting
    # The service hands its environment on to the process that hosts.
    New-ItemProperty HKLM:\SYSTEM\CurrentControlSet\Services\Tether Environment -PropertyType MultiString -Value 'TETHER_DEV_API=${BASE}', 'TETHER_LANG=en' | Out-Null`);
  redial();
  await restartService();
  // Asks the relay for the policy first. A debug build writes its log to stderr.
  const [id, uuid] = (await inVm(String.raw`$env:TETHER_DEV_API = '${BASE}'; $o = '${PW}' | & $exe --set-password 2>&1 | Out-String; if ($LASTEXITCODE) { throw "--set-password: $LASTEXITCODE $o" }
    Wait-For { (Get-Content "$config\Tether2.toml" -Raw) -match "tether-install-uuid\s*=\s*'([0-9a-f-]{36})'" }
    "$((& $exe --get-id 2>$null | Out-String).Trim()) $((Select-String "$config\Tether2.toml" -Pattern "tether-install-uuid\s*=\s*'([0-9a-f-]{36})'").Matches[0].Groups[1].Value)"`)).split(/\s+/);
  return { id, uuid };
}
const restartService = (meanwhile = "") => inVm(`Stop-Service Tether -Force; Wait-For { -not (Get-Tether '--server') }; ${meanwhile}\nStart-Service Tether; Wait-For $hosting; Start-Sleep 3; Close-Windows`);
/** Only this way is left between this PC and the VM; the relay goes through the VM's own 127.0.0.1. */
const WAYS = {
  LAN: "'Inbound', 'Outbound' | ForEach-Object { Block $_ UDP '1-21118', '21120-65535' }", // 21119: "who has this ID?"
  WebRTC: "Block Inbound TCP 21118; Block Inbound UDP 21119",
  Relay: "Block Inbound Any; Block Outbound Any",
};
async function only(way) {
  await inVm(`function Block($dir, $proto, $port) { $p = if ($port) { @{ LocalPort = $port } } else { @{} }; New-NetFirewallRule -DisplayName 'Test access way' -Direction $dir -Protocol $proto @p -Program $exe -Action Block | Out-Null }
    Remove-NetFirewallRule -DisplayName 'Test access way' -ErrorAction SilentlyContinue\n${WAYS[way]}`);
}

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
const off = { state: "off" }, on = { state: "locked", value: "Y" };
/** Mouse, keyboard and clipboard belong to the user of this PC; its own computer takes no direct connection (firewall question). */
function policy(serial, assignments) {
  const technician = { "permission.clipboard": off, "permission.control": off, "permission.audio": off, "network.direct": { state: "locked", value: "auto" }, "policy.fast-apply": on, "security.verification-method": { state: "locked", value: "both" } };
  const groups = { servers: { profile: "technician" }, office: { profile: "technician", overrides: { "permission.file-transfer": off, "network.direct": { state: "locked", value: "off" } } } };
  const payload = Buffer.from(JSON.stringify({ serial, issued_at: 1, profiles: { technician }, groups, assignments }));
  return put("/api/admin/policy", JSON.stringify({ payload: payload.toString("base64"), sig: sign(null, payload, admin).toString("base64"), key: adminPub }));
}
let serial = 0;
/** What Tether Manage does: signs and publishes the next list; the technician's app has it at once. */
async function publish(mode, staff) {
  writeFileSync(join(work, "draft.json"), JSON.stringify({ serial: ++serial, issued_at: 1, org: "Example IT", staff, rules: [{ profile: "technician", groups: ["*"], mode }] }));
  await put("/api/admin/access", (await run(TEST_INDEX, ["access", KEYS, join(work, "draft.json")])).stdout.trim());
}
/** What the hosting process of a computer reports about the list. */
const report = async (c) => (await (await adminCall("GET", "/api/admin/devices")).json()).find((d) => d.id === c.id)?.access;
const reported = (h, mode, n = serial) => until(`the report of ${h.kind}`, async () => { const a = await report(h); return a?.serial === n && a.mode === mode; }, 200000, 2000);
let hidden = false; // the relay keeps the list from the VM
const front = (fromVm) => createServer((q, r) => {
  if (fromVm && hidden && q.url === "/api/access") return r.writeHead(304).end();
  const up = request({ host: "127.0.0.1", port: API, path: q.url, method: q.method, headers: { ...q.headers, "x-forwarded-for": fromVm ? "203.0.113.8" : "203.0.113.7" }, agent: false }, (a) => (r.writeHead(a.statusCode, a.headers), a.pipe(r)));
  up.on("error", (e) => (r.headersSent ? r.destroy() : r.writeHead(502).end(String(e))));
  q.pipe(up);
});
const proxies = [front(false), front(true)];
let serverLog = "";
async function startRelay() {
  const start = (name, cmd) => `(echo $BASHPID > ${name}.pid; exec env ${cmd}) 2>&1 &`;
  const p = spawn("wsl", wsl(`mkdir -p ${linux}/www && cd ${linux} && cp '${wslPath(KEYS)}'/id_ed25519* . && chmod 600 id_ed25519
    ${start("hbbr", `HEALTH_PORT=0 ${BIN}/hbbr -p ${PORT + 1} -k _`)}
    ${start("hbbs", `HEALTH_PORT=${HEALTH} ${BIN}/hbbs -p ${PORT} -r 127.0.0.1:${PORT + 1} -k _`)}
    ${start("api", `ADMIN_PUB_KEY='${adminPub}' RELAY_HOST=127.0.0.1 HBBS_PEER_URL=http://127.0.0.1:${HEALTH} ${BIN}/tether-api --data ${linux}/www --listen 127.0.0.1:${API}`)}
    wait`), { stdio: ["ignore", "pipe", "pipe"] });
  for (const s of [p.stdout, p.stderr]) s.on("data", (d) => (serverLog += d));
  for (const [i, port] of [PROXY, VM_PROXY].entries()) await new Promise((ok, no) => proxies[i].on("error", no).listen(port, "127.0.0.1", ok));
  await until("the relay", async () => serverLog.includes("Listening on websocket") && (await fetch(`${BASE}/api/access`)).status === 404);
}

// ---- programs on this PC ----
let nextCdp = 9600 + 10 * Math.floor(Math.random() * 30);
const profiles = [];
const pagesOf = (b) => b.contexts().flatMap((c) => c.pages()).filter((p) => !p.isClosed());
const call = (page, c, a = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [c, a]);
/** `exe` with its own profile, ID and key, on the hidden desktop. */
async function app(exe, name, more = {}, uuid = randomUUID()) {
  const profile = `vma${stamp}${name}`, app = `Tether-${profile}`, port = nextCdp++;
  const id = String(600000000 + Math.floor(Math.random() * 99999999)); // every profile on one PC derives the same ID
  const own = join(work, `${name}.exe`), home = join(process.env.APPDATA, app), config = join(home, "config");
  copyFileSync(exe, own);
  mkdirSync(config, { recursive: true });
  writeFileSync(join(config, `${app}.toml`), `id = '${id}'\n`);
  // Never a listener for the network, which would raise a firewall question here: Windows itself holds port 445.
  writeFileSync(join(config, `${app}2.toml`), "[options]\ndirect-access-port = '445'\n");
  writeFileSync(join(config, "install-uuid"), uuid);
  mkdirSync(join(work, `local-${name}`));
  profiles.push(home, join(process.env.LOCALAPPDATA, `app.tether.desktop.${profile}`));
  const env = { ...process.env, ...more, TETHER_LANG: "en", TETHER_PROFILE: profile, TETHER_DEV_API: BASE, LOCALAPPDATA: join(work, `local-${name}`), WEBVIEW2_USER_DATA_FOLDER: join(work, `wv-${name}`), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` };
  // No pipes: the debug build has a console and would keep them open.
  await new Promise((r) => spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "hidden-run.ps1"), "-Exe", own, "-Desktop", "tether-access-test"], { env, stdio: "ignore" }).on("exit", r));
  const b = await until(`the window of ${name}`, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`, { timeout: 5000 }), 90000, 1000);
  const p = await until("its page", () => pagesOf(b).find((x) => !/\/(session|cm)/.test(x.url())));
  await until("its backend", () => p.evaluate(() => !!window.__TAURI_INTERNALS__));
  const ipc = (c, a) => call(p, c, a);
  await until(`${name} online with the policy`, async () => (await ipc("status")).status === 1 && (await ipc("policy_refresh")).serial === 1, 90000, 500);
  /** The core's words for the way each connection took, oldest first. */
  const ways = () => readdirSync(join(home, "log"), { recursive: true, withFileTypes: true }).filter((f) => f.isFile()).flatMap((f) => [...readFileSync(join(f.parentPath, f.name), "utf8").matchAll(/used to establish (\w+) connection/g)].map((m) => m[1]));
  return { b, p, id, uuid, name, ipc, ways };
}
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
const keyOf = (s) => s.url().match(/session\/([0-9a-f]{32})/)[1];
async function open(t, host, conn, from) {
  const key = await t.ipc("open_session", { peer: host.id, conn, from });
  return until("the session window", () => pagesOf(t.b).find((p) => p.url().includes(key)));
}
async function close(t) {
  const windows = () => pagesOf(t.b).filter((p) => p.url().includes("/session/"));
  for (const s of windows()) s.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: window.__TAURI_INTERNALS__.metadata.currentWindow.label })).catch(() => {}); // the page is gone before it can answer
  await until("the session windows to close", () => !windows().length, 20000);
  await sleep(3000);
}
const REFUSED = "This computer accepts only listed staff of its organisation.", ENDED = "The session was ended because your access to this computer is not allowed any more.";
const around = (x) => x.slice(Math.max(0, x.indexOf(REFUSED))).slice(0, 240);
const viaOk = (via, way) => !way || (way === "Relay" ? /^(Relay|WebSocket)$/.test(via) : via === way);
/** The password signs in: typed and remembered the first time, from then on the saved one. */
async function getsIn(t, host, what, { way, first, keep } = {}) {
  const n = t.ways().length, s = await open(t, host);
  let asked = false;
  const got = await until("the picture", async () => {
    if (!asked && (await s.locator("#pw").isVisible())) {
      asked = true;
      await s.getByRole("checkbox").check();
      await s.locator("#pw").fill(PW);
      await s.locator("#pw").press("Enter");
    }
    return picture(s);
  }, 60000).catch(async (e) => `${e.message} | ${await says(s)}`);
  const via = t.ways().slice(n).at(-1);
  check(what, /^\d+x\d+/.test(got) && asked === !!first && viaOk(via, way), `${got}; by ${via}; password ${asked ? "typed" : "saved"}`);
  if (!keep) await close(t);
  return s;
}
/** Refused with the organisation's words although the saved password is right; nobody at the computer is asked. */
async function isRefused(t, host, what, { way, conn } = {}) {
  if (host.closeWindows) await host.closeWindows();
  const n = t.ways().length, s = await open(t, host, conn);
  const said = await until("the refusal", async () => { const x = await says(s); return x.includes(REFUSED) && x; }, 60000).catch(() => says(s));
  await sleep(2000);
  const via = t.ways().slice(n).at(-1), asked = await host.cards(), now = await says(s);
  check(what, said.includes(REFUSED) && !(await picture(s)) && !(await s.locator("#pw, input[type=password]").count()) && !asked && viaOk(via, way) && (!t.print || now.includes(t.print)), `by ${via}; cards ${asked}; ${around(now)}`);
  await close(t);
}
/** A card at the computer, no picture before Accept, one after it. */
async function needsAccept(t, host, what, words) {
  if (host.closeWindows) await host.closeWindows();
  const s = await open(t, host), card = await until("the card", () => host.card(), 60000, 500);
  const text = await says(card);
  await sleep(4000);
  const before = await picture(s);
  await card.getByRole("button", { name: "Accept", exact: true }).click();
  const got = await until("the picture", () => picture(s), 60000).catch((e) => e.message);
  check(what, words(text) && !before && /^\d+x\d+/.test(got), `${text.slice(0, 260)} -> ${got}`);
  await close(t);
}

async function main() {
  await startRelay();
  const office = randomUUID();
  await policy(1, { [office]: "office" });
  const H = await app(TECH_EXE, "office", { TETHER_DEV_PASSWORD: PW }, office);
  const T = await app(TECH_EXE, "tech"), O = await app(OLD_TECH, "old");
  const listening = await ps(["-Command", `Get-NetTCPConnection -State Listen | ? { $_.OwningProcess -in ${(await ours()).join(",")} -and $_.LocalAddress -notin '127.0.0.1','::1' } | % { "$($_.LocalAddress):$($_.LocalPort)" }; exit 0`]);
  if (listening.trim()) throw new Error(`a program here listens for the network: ${listening}`);
  const V = { kind: "the service", ...(await installHost()) };
  V.closeWindows = () => inVm("Close-Windows");
  V.cards = async () => Number(await inVm("@(Get-Tether '--cm').Count"));
  let vb;
  V.card = async () => {
    await vb?.close().catch(() => {});
    vb = await chromium.connectOverCDP(`http://${ip}:9237`, { timeout: 5000 });
    const p = pagesOf(vb).find((x) => x.url().includes("/cm"));
    return p && (await p.getByRole("button", { name: "Accept", exact: true }).isVisible()) && p;
  };
  const cm = () => pagesOf(H.b).find((p) => p.url().includes("/cm"));
  H.kind = "the office PC";
  H.cards = async () => (cm() ? (await call(cm(), "cm_clients")).filter((c) => !c.disconnected).length : 0);
  H.card = async () => cm() && (await cm().getByRole("button", { name: "Accept", exact: true }).isVisible()) && cm();
  await policy(2, { [V.uuid]: "servers", [H.uuid]: "office" });
  const { key, fingerprint } = await T.ipc("team_identity");
  T.print = fingerprint;
  const anna = (...scope) => ({ key, name: "Anna Berg", scope });
  const spare = { key: pub(generateKeyPairSync("ed25519").privateKey), name: "Spare PC", scope: ["*"] };
  const list = async (mode, ...staff) => {
    await publish(mode, [...staff, spare]);
    await T.ipc("policy_refresh");
    await Promise.all([reported(V, mode), reported(H, mode)]);
  };

  console.log("--- no list");
  await only("LAN");
  await getsIn(T, V, "no list: the password opens a session with the service", { first: true, way: "LAN" });
  await getsIn(T, H, "no list: and with the office PC", { first: true });
  await getsIn(O, V, "no list: also from the older program", { first: true });
  await getsIn(O, H, "no list: and from there with the office PC", { first: true });
  check("no list: neither reports one", !(await report(V)) && !(await report(H)));

  console.log("--- off");
  await list("off", anna("servers"));
  await getsIn(O, V, "off: the older program works as before");
  await getsIn(T, H, "off: so does a technician outside the area");

  console.log("--- accept");
  await list("accept", anna("servers"));
  for (const way of Object.keys(WAYS)) {
    await only(way);
    await getsIn(T, V, `accept, ${way}: listed for its group, the password alone is enough`, { way });
  }
  await only("LAN");
  await needsAccept(T, H, "accept: outside the area the right password is not enough, the card names the person and says so", (x) => x.includes("Verified: Anna Berg, Example IT") && x.includes("This computer is not in this person's area."));
  await needsAccept(O, V, "accept: nor is it from the older program, whose card says nothing of verified", (x) => !x.includes("Verified"));

  console.log("--- required");
  await list("required", anna("serv*"));
  for (const way of Object.keys(WAYS)) {
    await only(way);
    await getsIn(T, V, `required, ${way}: listed for its group gets in`, { way });
    await isRefused(O, V, `required, ${way}: the older program does not, with the right password`, { way });
  }
  await isRefused(T, H, "required: listed for another group does not get into the office PC");
  await isRefused(O, H, "required: nor does the older program");
  await list("required", anna("office"));
  await getsIn(T, H, "required, the other way round: now the office PC lets in");
  for (const way of Object.keys(WAYS)) {
    await only(way);
    await isRefused(T, V, `required, ${way}: and the service refuses`, { way });
  }
  await only("LAN");

  console.log("--- removed");
  for (const way of Object.keys(WAYS)) {
    await list("required", anna("*"));
    await only(way);
    const s = await getsIn(T, V, `(a session by ${way})`, { way, keep: true });
    const f = await open(T, V, "file-transfer", keyOf(s));
    const folder = await until("the files of the service", async () => (await says(f)).match(/C:\\Users\\customer/)?.[0], 60000).catch(() => says(f));
    check("(and a file transfer from it)", folder === "C:\\Users\\customer", folder);
    await publish("required", [spare]); // not refreshed here: her app does not know yet
    const t = Date.now();
    const over = (p) => until("the end", async () => (await says(p)).includes(ENDED), 100000).then(() => Math.round((Date.now() - t) / 1000), () => null);
    const [a, b] = await Promise.all([over(s), over(f)]);
    check(`removed, ${way}: session and file transfer end within the next minute's check`, a !== null && b !== null && a <= 75 && b <= 75 && !(await says(s)).includes("Try again"), `${a} s and ${b} s after publishing; ${await says(f)}`);
    await call(s, "session_reconnect", { key: keyOf(s), forceRelay: false });
    const again = await until("the refusal", async () => { const x = await says(s); return x.includes(REFUSED) && x; }, 60000).catch(() => says(s));
    check(`removed, ${way}: reconnecting is refused`, again.includes(REFUSED), around(again));
    await call(f, "session_reconnect", { key: keyOf(f), forceRelay: false });
    const files = await until("the refusal", async () => { const x = await says(f); return x.includes(REFUSED) && x; }, 60000).catch(() => says(f));
    check(`removed, ${way}: also the file transfer's`, files.includes(REFUSED), around(files));
    await close(T);
    await isRefused(T, V, `removed, ${way}: a new session with the saved password`, { way });
    await isRefused(T, V, `removed, ${way}: new file transfer with it`, { way, conn: "file-transfer" });
  }
  await only("LAN");
  await reported(H, "required");

  console.log("--- logon screen");
  await inVm(`${AUTO_LOGON} '0'; shutdown /r /t 1 | Out-Null`);
  await sleep(20000);
  const nobody = () => inVm("Wait-For $hosting 1; \"$([bool](Get-Process LogonUI -ErrorAction SilentlyContinue)) $([bool](Get-Process explorer -ErrorAction SilentlyContinue)) $(@(query user 2>$null).Count)\"");
  await until("the logon screen", async () => (await nobody()) === "True False 0", 300000, 5000);
  await inVm(`${AUTO_LOGON} '1'`); // read at the start only
  redial();
  await reported(V, "required");
  await isRefused(T, V, "logon screen: not listed, refused with the right password");
  await isRefused(O, V, "logon screen: the older program too");
  await list("required", anna("servers"));
  await getsIn(T, V, "logon screen: listed gets in");
  await list("required", anna("office"));
  await isRefused(T, V, "logon screen: outside the area is refused");
  check("logon screen: still nobody signed in at the end", (await nobody()) === "True False 0");

  console.log("--- damaged access.json");
  await list("required", anna("servers"));
  hidden = true;
  await restartService("Set-Content \"$config\\access.json\" 'damaged'");
  const kept = await until("the report", async () => { const a = await report(V); return a?.serial === 0 && a; }, 200000, 2000).catch(() => report(V));
  check('damaged list, hidden by the relay, after a restart: "required" stays, with nobody listed', kept?.serial === 0 && kept.mode === "required", JSON.stringify(kept));
  await isRefused(O, V, "damaged list: the right password alone is refused");
  await getsIn(T, V, "damaged list: a listed technician brings the list along and gets in");
  const stored = async () => { const s = await inVm('Get-Content "$config\\access.json" -Raw'); return JSON.parse(Buffer.from(JSON.parse(s).payload, "base64")).serial; };
  check("damaged list: it is stored again", (await stored()) === serial);
  await restartService("Set-Content \"$config\\access.json\" 'damaged'");
  hidden = false;
  await reported(V, "required");
  check("damaged list: the relay's is stored too", (await stored()) === serial);
}

let saving = false;
try {
  ip = (await vm("start")).split(/\s+/).pop();
  // Fails while anything differs: this run would take that for the start state.
  const left = await vm("restore", "-File", START_STATE);
  if (!/^nothing to undo/.test(left)) console.log(`the last run was interrupted; cleaned up now:\n${left}`);
  saving = true;
  console.log(await vm("save", "-File", START_STATE));
  await main();
} catch (e) {
  check("no unexpected error", false, String(e.stack ?? e));
  if (process.env.VERBOSE) console.log(serverLog.slice(-3000));
} finally {
  tunnelled = false;
  for (const s of lines) s.destroy();
  for (const id of await ours()) await run("taskkill", ["/PID", id, "/T", "/F"]).catch(() => {});
  try { execFileSync("wsl", wsl(`cd ${linux} && kill $(cat *.pid); rm -rf ${linux}`), { stdio: "ignore" }); } catch {}
  for (const p of proxies) p.closeAllConnections(), p.close();
  if (saving) try {
    await inVm(`${AUTO_LOGON} '1'`);
    await vm("restart"); // somebody signed in again, and nothing of the test runs any more
    const left = await vm("restore", "-File", START_STATE);
    console.log(left);
    check("the VM is as before (services, programs, files, registry, firewall, users, credentials)", /^differences: 0\r?$/m.test(left));
  } catch (e) {
    check("the VM is as before", false, e.message);
    console.log(hide(e.message));
  }
  console.log(await vm("stop").catch((e) => e.message));
  // The profiles' own folders lie in the real user profile.
  if (process.env.KEEP) console.log(`kept: ${work}`, profiles.join(" "));
  else for (const d of [work, ...profiles]) {
    try { rmSync(d, { recursive: true, force: true, maxRetries: 20, retryDelay: 500 }); } catch (e) { console.log(`left behind: ${e.message}`); }
  }
}
console.log(`${passed}/${passed + failures} passed`);
process.exit(failures ? 1 : 0);
