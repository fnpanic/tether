// For tests with an installed Tether in the test VM and the relay in WSL on this PC (vm-access-e2e.mjs,
// vm-key-change-e2e.mjs, vm-machine-policy-e2e.mjs, vm-terminal-e2e.mjs, vm-two-monitors-e2e.mjs, vm-relay.mjs). Builds with debug assertions and
// test keys: Defender in the VM takes a plain debug setup for malware, one with the Cargo profile "profiling" not. The log
// files, which some checks read, need hbb_common without debug assertions:
//   npx tauri build --bundles nsis --config '{"version":"1.0.0"}' -- --profile profiling --config profile.profiling.package.hbb_common.debug-assertions=false
// The VM must be off: the start state is saved, put back and compared at the end (vm-service.ps1 -NoCheckpoint).
// The VM reaches the relay as 127.0.0.1 through connections this PC opens to the VM, so nothing on this PC listens
// for the network. Env: NEW_SETUP, KEYS, BIN as for invite-real-e2e.mjs; START_STATE as for vm-service-e2e.mjs;
// RELAY_PORT: the port of the builds' TETHER_SERVER (24316), another one lets two such tests run side by side.
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash, createPrivateKey, createPublicKey, randomBytes, randomUUID, sign } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { chromium } from "playwright-core";

const { NEW_SETUP, KEYS, BIN } = process.env;
if (!KEYS || !BIN) throw new Error("KEYS and BIN are needed");
const START_STATE = process.env.START_STATE || join(tmpdir(), "vm-access-start.json");
const PORT = Number(process.env.RELAY_PORT || 24316), API = PORT + 11, PROXY = PORT + 12, VM_PROXY = PORT + 13, HEALTH = PORT + 10, TUNNEL = PORT - 6; // hbbs and hbbr take PORT-1 to PORT+3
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
/** A PowerShell script in the VM: as its administrator, or with "user", "-User", <name> in that user's session. */
async function inVm(script, action = "exec", ...more) {
  const f = join(work, `${randomBytes(4).toString("hex")}.ps1`);
  writeFileSync(f, `\ufeff${LIB}\n${script}`);
  try { return await vm(action, "-File", f, ...more); } finally { rmSync(f); }
}
const AUTO_LOGON = String.raw`Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' AutoAdminLogon`;
const TUNNEL_CS = String.raw`using System; using System.Collections.Concurrent; using System.Net; using System.Net.Sockets; using System.Threading;
public static class Tunnel {
  static BlockingCollection<Socket> idle = new BlockingCollection<Socket>();
  // The line's speed. What it does not take waits at the sender, but for 100 ms at 2 Mbit/s here (as in a router).
  static int kbps; static double free; static readonly object line = new object(); static readonly System.Diagnostics.Stopwatch now = System.Diagnostics.Stopwatch.StartNew();
  // 30 ms may be caught up: Sleep takes up to 16 ms more than asked for.
  static void Pace(int n) { double wait; lock (line) { free = Math.Max(free, now.Elapsed.TotalMilliseconds - 30) + n * 8.0 / kbps; wait = free - now.Elapsed.TotalMilliseconds; } if (wait >= 1) Thread.Sleep((int)wait); }
  // Asked after 3 s, then every second: after an unplugged cable the idle ones are dead without saying so.
  static void Listen(IPAddress a, int port, Action<Socket> f) { var l = new TcpListener(a, port); if (kbps > 0) l.Server.ReceiveBufferSize = 25000; l.Start(); new Thread(() => { while (true) { var s = l.AcceptSocket(); s.NoDelay = true; s.IOControl(IOControlCode.KeepAliveValues, new byte[] { 1, 0, 0, 0, 184, 11, 0, 0, 232, 3, 0, 0 }, null); f(s); } }).Start(); }
  static void Pump(Socket a, Socket b, bool up) { var buf = new byte[65536]; try { int n; while ((n = a.Receive(buf, up && kbps > 0 ? 1400 : buf.Length, SocketFlags.None)) > 0) { if (up && kbps > 0) Pace(n); b.Send(buf, n, SocketFlags.None); } b.Shutdown(SocketShutdown.Send); } catch { a.Close(); b.Close(); } }
  static void Join(Socket s, int port) {
    Socket t; do { if (!idle.TryTake(out t, 10000)) { s.Close(); return; } } while (t.Poll(0, SelectMode.SelectRead)); // readable: closed, the PC never speaks first
    try { t.Send(new[] { (byte)(port >> 8), (byte)port }); } catch { s.Close(); return; }
    var back = new Thread(() => Pump(t, s, false)); back.Start(); Pump(s, t, true); back.Join(); s.Close(); t.Close();
  }
  public static void Run(int from, int[] ports, int speed) {
    kbps = speed;
    Listen(IPAddress.Any, from, idle.Add);
    foreach (var p in ports) { var port = p; Listen(IPAddress.Loopback, port, s => new Thread(() => Join(s, port)).Start()); }
    Thread.Sleep(-1);
  }
}`;
let ip;
const lines = new Set(); // connections to the VM
let tunnelled = true;
/** A slow line for the VM: what it sends to the relay in kbit/s, and milliseconds each way (0: as it is). */
const wire = { delay: 0, sent: 0 }; // sent: bytes that came from the VM since `slowLine`
async function slowLine(kbps, delay) {
  Object.assign(wire, { delay, sent: 0 });
  await inVm(`Set-Content C:\\Users\\Public\\tether-access\\kbps ${kbps}; Stop-ScheduledTask access-tunnel; Start-Sleep 2; Start-ScheduledTask access-tunnel; Wait-For { Get-NetTCPConnection -State Listen -LocalPort ${TUNNEL} -ErrorAction SilentlyContinue }`);
  redial();
}
/** Like `pipe`, every piece `wire.delay` later. */
function late(from, to) {
  from.on("data", (d) => void setTimeout(() => to.write(d), wire.delay));
  from.on("end", () => setTimeout(() => to.end(), wire.delay));
}
/** Idle connections to the VM; each one becomes a connection the VM makes to this PC's relay. */
function dial() {
  if (!tunnelled) return;
  const s = connect({ host: ip, port: TUNNEL, allowHalfOpen: true });
  let used = false;
  lines.add(s);
  s.setNoDelay(true);
  s.setKeepAlive(true, 5000); // a VM that restarts does not always say goodbye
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
    s.on("data", (d) => (wire.sent += d.length));
    if (wire.delay) late(s, o), late(o, s);
    else s.pipe(o).pipe(s);
  });
}
/** The connections from before a restart of the VM are dead without saying so. */
const redial = () => { const n = lines.size; for (const s of lines) s.destroy(); if (!n) for (let i = 0; i < 8; i++) dial(); };
/** The VM's end of the way to the relay, for everybody in it. */
async function openTunnel() {
  await inVm(String.raw`$ErrorActionPreference = 'Stop'
    New-NetFirewallRule -DisplayName 'Test tunnel' -Direction Inbound -Protocol TCP -LocalPort ${TUNNEL} -RemoteAddress LocalSubnet -Action Allow | Out-Null
    $d = 'C:\Users\Public\tether-access'; New-Item -ItemType Directory $d | Out-Null
    Set-Content "$d\tunnel.ps1" -Encoding UTF8 @'
Add-Type -TypeDefinition @"
${TUNNEL_CS}
"@
[Tunnel]::Run(${TUNNEL}, @(${[PORT - 1, PORT, PORT + 1, PORT + 2, PORT + 3, PROXY]}), [int](Get-Content $PSScriptRoot\kbps -ErrorAction SilentlyContinue))
'@
    # As SYSTEM and at every start: at the logon screen nobody is signed in who could run it.
    Register-ScheduledTask access-tunnel -Trigger (New-ScheduledTaskTrigger -AtStartup) -Action (New-ScheduledTaskAction -Execute powershell.exe -Argument "-NoProfile -ExecutionPolicy Bypass -File $d\tunnel.ps1") -Principal (New-ScheduledTaskPrincipal -UserId SYSTEM -RunLevel Highest) -Settings (New-ScheduledTaskSettingsSet -ExecutionTimeLimit 0 -AllowStartIfOnBatteries) | Out-Null
    Start-ScheduledTask access-tunnel
    Wait-For { Get-NetTCPConnection -State Listen -LocalPort ${TUNNEL} -ErrorAction SilentlyContinue }`);
  redial();
}
/** Developer tools of every tether.exe in the VM, also of windows that Tether starts itself, and nothing left of earlier versions. */
async function prepareHost() {
  await openTunnel();
  await inVm(String.raw`$ErrorActionPreference = 'Stop'
    New-Item 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments' -Force | Set-ItemProperty -Name 'tether.exe' -Value '--remote-debugging-port=9238'
    netsh interface portproxy add v4tov4 listenport=9237 listenaddress=0.0.0.0 connectport=9238 connectaddress=127.0.0.1 | Out-Null
    New-NetFirewallRule -DisplayName 'Test access' -Direction Inbound -Protocol TCP -LocalPort 9237 -RemoteAddress LocalSubnet -Action Allow | Out-Null
    # It holds a newer policy; "restore" brings it back.
    Close-Windows; Start-Sleep 2; Remove-Item (Split-Path $config), C:\Users\*\AppData\Roaming\Tether -Recurse -Force -ErrorAction SilentlyContinue`);
}
/** Runs the setup, also over an older version. */
async function runSetup(setup = NEW_SETUP) {
  await vm("copy", "-File", setup, "-To", "C:\\Users\\Public\\new-setup.exe");
  await inVm("$ErrorActionPreference = 'Stop'; $p = Start-Process C:\\Users\\Public\\new-setup.exe '/S' -Wait -PassThru; if ($p.ExitCode) { throw \"setup: $($p.ExitCode)\" }");
}
/** The service, hosting; it asks the test relay for policy and list. */
async function installService() {
  await inVm(String.raw`$ErrorActionPreference = 'Stop'
    if (-not (Get-Service Tether -ErrorAction SilentlyContinue)) { Start-Process $exe '--install-service' }; Wait-For $hosting
    # The service hands its environment on to the process that hosts.
    New-ItemProperty HKLM:\SYSTEM\CurrentControlSet\Services\Tether Environment -PropertyType MultiString -Force -Value 'TETHER_DEV_API=${BASE}', 'TETHER_LANG=en' | Out-Null`);
  await restartService();
}
/** The relay's policy as stored for the VM's administrator: --set-password needs one, and a release build asks no relay without TLS. */
async function storePolicy() {
  const r = await fetch(`${BASE}/api/policy`);
  if (!r.ok) throw new Error(`the relay's policy: ${r.status}`);
  await inVm(String.raw`$d = "$env:APPDATA\Tether\config"; New-Item -ItemType Directory -Force $d | Out-Null; Remove-Item "$d\policy-serial" -ErrorAction SilentlyContinue; [IO.File]::WriteAllBytes("$d\policy.json", [Convert]::FromBase64String('${Buffer.from(await r.arrayBuffer()).toString("base64")}')); Copy-Item "$d\policy.json" C:\Users\Public\tether-access`);
}
/** Version of the setup, service and password; its ID and uuid. */
async function installHost(setup) {
  await runSetup(setup);
  await installService();
  await storePolicy();
  // Asks the relay for the policy first. A debug build writes its log to stderr.
  const [id, uuid] = (await inVm(String.raw`$env:TETHER_DEV_API = '${BASE}'; $o = '${PW}' | & $exe --set-password 2>&1 | Out-String; if ($LASTEXITCODE) { throw "--set-password: $LASTEXITCODE $o" }
    Wait-For { (Get-Content "$config\Tether2.toml" -Raw) -match "tether-install-uuid\s*=\s*['\x22]([0-9a-f-]{36})" }
    "$((& $exe --get-id 2>$null | Out-String).Trim()) $((Select-String "$config\Tether2.toml" -Pattern "tether-install-uuid\s*=\s*['\x22]([0-9a-f-]{36})").Matches[0].Groups[1].Value)"`)).split(/\s+/);
  return { id, uuid };
}
/** Tether's main window in that user's session: its page. */
let windowB;
async function openWindow(user = "customer") {
  await closeWindow();
  await inVm(`$env:TETHER_DEV_API = '${BASE}'; $env:TETHER_LANG = 'en'; Start-Process $exe; 'started'`, "user", "-User", user);
  const p = await until("Tether's window in the VM", async () => {
    windowB = await chromium.connectOverCDP(`http://${ip}:9237`, { timeout: 5000 });
    return pagesOf(windowB).find((x) => !/\/(session|cm)/.test(x.url())) ?? (await windowB.close(), null);
  }, 90000, 1500);
  await until("its status", () => call(p, "status"), 30000);
  return p;
}
async function closeWindow() {
  await windowB?.close().catch(() => {});
  await inVm("Close-Windows; Start-Sleep 1");
}
/** What a person reads in Settings › Security. */
async function fingerprint(user) {
  const w = await openWindow(user), v = await until("the fingerprint", () => call(w, "device_fingerprint"), 90000, 1000);
  await closeWindow();
  return v;
}
/** Tether and all it knows, as on a new Windows. */
const removeAll = () => inVm(String.raw`$ErrorActionPreference = 'Stop'; $dir = Split-Path $exe
    if (Test-Path "$dir\uninstall.exe") { Start-Process "$dir\uninstall.exe" '/S' -Wait; Wait-For { -not (Test-Path $exe) } }
    Close-Windows; Start-Sleep 2; Remove-Item (Split-Path $config), C:\Users\*\AppData\Roaming\Tether -Recurse -Force -ErrorAction SilentlyContinue
    if ((Test-Path $exe) -or (Test-Path (Split-Path $config))) { throw 'Tether is still there' }`);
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
const RULES = { "permission.clipboard": off, "permission.control": off, "permission.audio": off, "network.direct": { state: "locked", value: "auto" }, "policy.fast-apply": on, "security.verification-method": { state: "locked", value: "both" } };
function policy(serial, assignments, technician = RULES) {
  const groups = { servers: { profile: "technician" }, office: { profile: "technician", overrides: { "permission.file-transfer": off, "network.direct": { state: "locked", value: "off" } } } };
  const payload = Buffer.from(JSON.stringify({ serial, issued_at: 1, profiles: { technician }, groups, assignments }));
  return put("/api/admin/policy", JSON.stringify({ payload: payload.toString("base64"), sig: sign(null, payload, admin).toString("base64"), key: adminPub }));
}
const relay = { hidden: false }; // the relay keeps the list from the VM
const front = (fromVm) => createServer((q, r) => {
  if (fromVm && relay.hidden && q.url === "/api/access") return r.writeHead(304).end();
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
  return { b, p, id, uuid, name, home, ipc, ways };
}
/** A listener for the network would raise a firewall question on this PC. */
async function noListener() {
  const l = await ps(["-Command", `Get-NetTCPConnection -State Listen | ? { $_.OwningProcess -in ${(await ours()).join(",")} -and $_.LocalAddress -notin '127.0.0.1','::1' } | % { "$($_.LocalAddress):$($_.LocalPort)" }; exit 0`]);
  if (l.trim()) throw new Error(`a program here listens for the network: ${l}`);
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
    // Two Windows users: Tether asks which one, after the password was right.
    const current = s.getByRole("button", { name: /Current/ });
    if (await current.isVisible()) await current.click();
    return picture(s);
  }, 60000).catch(async (e) => `${e.message} | ${await says(s)}`);
  const via = t.ways().slice(n).at(-1);
  check(what, /^\d+x\d+/.test(got) && asked === !!first && viaOk(via, way), `${got}; by ${via}; password ${asked ? "typed" : "saved"}`);
  if (!keep) await close(t);
  return s;
}

/** The VM's second Windows user, see tools/vm/vm-second-user.ps1. */
async function secondUser(...a) {
  const out = await ps(["-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), "vm-second-user.ps1", "-Action", ...a]);
  if (!/^RESULT/m.test(out)) throw new Error(`vm-second-user ${a[0]}: ${out.slice(-300)}`);
  return out.slice(out.indexOf("RESULT") + 6).trim();
}

/** At the logon screen with nobody signed in, after a restart; the next start signs somebody in again. */
async function toLogonScreen(t, host) {
  await inVm(`${AUTO_LOGON} '0'; shutdown /r /t 1 | Out-Null`);
  await sleep(20000);
  await until("the logon screen", nobodySignedIn, 300000, 5000);
  await inVm(`${AUTO_LOGON} '1'`); // read at the start only
  redial();
  // The service runs before it has told the relay that it is there: until then the computer is "offline".
  await until("the computer online again", async () => (await t.ipc("hosts_online", { ids: [host.id] })).includes(host.id), 90000, 1000);
}
const nobodySignedIn = async () => (await inVm("Wait-For $hosting 1; \"$([bool](Get-Process LogonUI -ErrorAction SilentlyContinue)) $([bool](Get-Process explorer -ErrorAction SilentlyContinue)) $(@(query user 2>$null).Count)\"")) === "True False 0";
/** Runs `main` in the started VM; whatever happens, VM and PC are as before afterwards. */
async function test(main) {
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
}
export { BASE, PW, WAYS, adminCall, app, call, check, close, closeWindow, fingerprint, getsIn, installHost, installService, inVm, ip, keyOf, linux, nobodySignedIn, noListener, only, open, openTunnel, openWindow, pagesOf, picture, policy, prepareHost, ps, pub, put, redial, relay, removeAll, restartService, run, runSetup, says, secondUser, sleep, slowLine, startRelay, storePolicy, test, toLogonScreen, until, viaOk, vm, wire, work, wsl, wslPath };
