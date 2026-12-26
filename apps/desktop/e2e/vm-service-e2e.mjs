// The installed app with its Windows service in the VM, real prompts for an administrator included:
// who may change what, which secrets stay out of the users' profiles, and that password, 2FA and key
// survive an update, a stopped service, removal and reinstall (docs/unattended.md "Who may change the
// settings"). The technician runs here on an invisible desktop.
//   node e2e/vm-service-e2e.mjs [--only update,user,service,window,admin,uninstall,silent] [--keep]
// Env: OLD_SETUP, NEW_SETUP (Tether_x.y.z_x64-setup.exe), TECH_EXE (the new tether.exe), SHOTS (folder, optional).
// The VM must be off and this shell elevated: the script takes a checkpoint and goes back to it at the end.
// --keep: neither, the checkpoint is there already (CHECKPOINT: its name) and stays. Parts build on the ones before them.
import { execFileSync, spawn } from "node:child_process";
import { createHmac, randomBytes } from "node:crypto";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";
process.env.TETHER_LANG ??= "en"; // the texts looked for here

const { OLD_SETUP, NEW_SETUP, TECH_EXE } = process.env;
if (![OLD_SETUP, NEW_SETUP, TECH_EXE].every((f) => f && existsSync(f))) throw new Error("OLD_SETUP, NEW_SETUP and TECH_EXE are needed");
const KEEP = process.argv.includes("--keep");
const only = process.argv.includes("--only") ? process.argv[process.argv.indexOf("--only") + 1].split(",") : null;
const HERE = import.meta.dirname;
const TMP = mkdtempSync(join(tmpdir(), "vm-service-"));
const SHOTS = process.env.SHOTS || TMP;
const CDP_PORT = 9250;
const newPw = () => `Aa1-${randomBytes(12).toString("hex")}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const secrets = [];
const hide = (s) => secrets.reduce((t, x) => t.replaceAll(x, "***"), String(s));
const results = [];
const record = (name, ok, d) => (results.push(ok), console.log(`${ok ? "PASS" : "FAIL"}  ${name}${d === undefined ? "" : `  ${hide(JSON.stringify(d)).slice(0, 600)}`}`));
async function until(what, fn, timeout = 30000, every = 500) {
  let last;
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (e) { last = e; }
  }
  throw new Error(`timeout waiting for ${what}${last ? `: ${String(last.message).slice(0, 200)}` : ""}`);
}
const ps = (args, env = process.env) => execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...args], { encoding: "utf8", env, maxBuffer: 1 << 26 });
const run = (script, ...a) => ps(["-File", join(HERE, "../../../tools/vm/vm-run.ps1"), script, ...a]);
const service = (...a) => ["vm-service.ps1", "-Checkpoint", process.env.CHECKPOINT || "before-service-e2e", "-Action", ...a];
function vm(...a) {
  const out = run(...service(...a));
  if (!/^RESULT\r?$/m.test(out)) throw new Error(`vm-service ${a[0]}: ${hide(out).slice(-300)}`);
  return out.slice(out.search(/^RESULT\r?$/m) + 6).trim();
}
/** A PowerShell script in the VM: as its administrator, or with `user` in that user's session. */
function inVm(script, action = "exec", ...more) {
  const f = join(TMP, `${randomBytes(4).toString("hex")}.ps1`);
  writeFileSync(f, `\ufeff${LIB}\n${script}`);
  try {
    return vm(action, "-File", f, ...more);
  } finally {
    rmSync(f);
  }
}
const asUser = (script, user = "customer", ...more) => inVm(script, "user", "-User", user, ...more);
const json = (s) => JSON.parse(s.slice(s.indexOf("{"), s.lastIndexOf("}") + 1));

const LIB = String.raw`
$ProgressPreference = 'SilentlyContinue'
$dir = 'C:\Program Files\Tether'; $exe = "$dir\tether.exe"
function Sum($s) { if (-not $s) { return '' }; -join ([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($s))[0..5] | ForEach-Object { $_.ToString('x2') }) }
# What a config folder holds, as short hashes: never the values.
function Read-Config($profile) {
  $c = "$profile\AppData\Roaming\Tether\config"
  $a = [string](Get-Content "$c\Tether.toml" -Raw -ErrorAction SilentlyContinue); $b = [string](Get-Content "$c\Tether2.toml" -Raw -ErrorAction SilentlyContinue)
  function Val($t, $k) { if ($t -match "(?m)^'?""?$k""?'?\s*=\s*['""](.+)['""]\s*$") { $Matches[1] } }
  $key = if ($a -match '(?s)key_pair\s*=\s*\[(.*?)\]\s*,?\s*\]') { ([regex]::Matches($Matches[1], '\d+') | ForEach-Object Value) -join ' ' }
  @{ there = [bool]$a; key = Sum $key; password = Sum (Val $a 'password'); salt = Sum (Val $a 'salt'); tfa = Sum (Val $b '2fa'); bot = Sum (Val $b 'bot'); uuid = Sum (Val $b 'tether-install-uuid'); trusted = [bool]($b -match 'trusted_devices') }
}
$SVC = 'C:\Windows\ServiceProfiles\LocalService'
function Wait-For($what, $s = 60) { for ($i = 0; $i -lt $s -and -not (& $what); $i++) { Start-Sleep 1 } }
function Test-Hosting { (Get-Service Tether -ErrorAction SilentlyContinue).Status -eq 'Running' -and [bool](Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.CommandLine -match '--server' }) }
function Close-Windows { Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -eq $exe -and $_.CommandLine -notmatch '--(service|server)' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } }
`;

const NEW_VERSION = ps(["-Command", "(Get-Item $env:TECH_EXE).VersionInfo.ProductVersion"]).trim();

// ------------------------------------------------------------------ the VM
let ip;
const CDP = () => `http://${ip}:9237`;
/** Developer tools of every tether.exe in the VM (a policy, so also of windows that Tether starts itself). */
const setup = () => {
  vm("copy", "-File", OLD_SETUP, "-To", "C:\\Users\\Public\\old-setup.exe");
  vm("copy", "-File", NEW_SETUP, "-To", "C:\\Users\\Public\\new-setup.exe");
  vm("copy", "-File", TECH_EXE, "-To", "C:\\Users\\Public\\other.exe");
  return inVm(String.raw`
    New-Item 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments' -Force | Set-ItemProperty -Name 'tether.exe' -Value '--remote-debugging-port=9238'
    netsh interface portproxy add v4tov4 listenport=9237 listenaddress=0.0.0.0 connectport=9238 connectaddress=127.0.0.1 | Out-Null
    netsh interface portproxy add v4tov4 listenport=9241 listenaddress=0.0.0.0 connectport=9240 connectaddress=127.0.0.1 | Out-Null
    if (-not (Get-NetFirewallRule -DisplayName 'Test service' -ErrorAction SilentlyContinue)) { New-NetFirewallRule -DisplayName 'Test service' -Direction Inbound -Protocol TCP -LocalPort 9237, 9241 -RemoteAddress LocalSubnet -Action Allow | Out-Null }
    # Each prompt is one consent.exe: counted from the security log.
    auditpol /set /subcategory:'{0CCE922B-69AE-11D9-BED3-505054503030}' /success:enable`);
};
const state = () =>
  json(inVm(String.raw`
    $users = @{}; foreach ($u in 'customer', 'bench') { $users[$u] = Read-Config "C:\Users\$u" }
    @{ version = $(if (Test-Path $exe) { (Get-Item $exe).VersionInfo.ProductVersion } else { '' }); service = [string](Get-Service Tether -ErrorAction SilentlyContinue).Status; hosting = Test-Hosting
       id = $(if (Test-Path $exe) { (& $exe --get-id | Out-String).Trim() } else { '' }); svc = Read-Config $SVC; users = $users } | ConvertTo-Json -Depth 5 -Compress`));
const install = (setup) => inVm(`$p = Start-Process C:\\Users\\Public\\${setup}-setup.exe '/S' -Wait -PassThru; if (Get-Service Tether -ErrorAction SilentlyContinue) { Wait-For { Test-Hosting } }; "exit $($p.ExitCode)"`);
const installService = () => inVm("Start-Process $exe '--install-service'; Wait-For { Test-Hosting }; Start-Sleep 8; Test-Hosting");
const adminPassword = (pw) => inVm(`'${pw}' | & $exe --set-password | Out-Null; "exit $LASTEXITCODE"`);
const vmTime = () => inVm("Get-Date -Format o");
const prompts = (since) => Number(inVm(`@(Get-WinEvent -FilterHashtable @{ LogName = 'Security'; Id = 4688; StartTime = [datetime]'${since}' } -ErrorAction SilentlyContinue | Where-Object { $_.Message -match 'consent\\.exe' }).Count`));
const shot = (n) => join(SHOTS, `${n}.png`);
/** Answers the prompt on the secure desktop: "password" types the VM administrator's, "yes" for a prompt without one. */
async function prompt(answer, name) {
  await until("the prompt", () => inVm("[bool](Get-Process consent -ErrorAction SilentlyContinue)") === "True", 40000, 1000);
  await sleep(2500);
  run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${name}-prompt`));
  if (answer === "yes") vm("keys", "-Codes", "E0 4B E0 CB,1C 9C"); // Left, Enter: No is the default
  else run("vm-uac-key.ps1", "-Action", answer === "password" ? "yes" : "no", "-Out", shot(`${name}-after`));
  await until("the prompt gone", () => inVm("[bool](Get-Process consent -ErrorAction SilentlyContinue)") === "False", 20000, 1000);
}
const helper = () => inVm("@(Get-CimInstance Win32_Process -Filter \"Name='tether.exe'\" | Where-Object { $_.CommandLine -match '--apply-settings' }).Count") !== "0";
/** The helper's own question, when somebody else's credentials were typed. */
async function question(yes, name) {
  await until("the question", helper, 20000, 1000);
  await sleep(1500);
  run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${name}-question`));
  vm("keys", "-Codes", yes ? "E0 4B E0 CB,1C 9C" : "1C 9C");
  await until("the question answered", () => !helper(), 15000, 1000);
}

// ------------------------------------------------------------------ windows
const pages = (b) => b.contexts().flatMap((c) => c.pages());
const ipc = (p, cmd, args = {}) => p.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
let app; // the main window in the VM
let appB;
async function attach() {
  await appB?.close().catch(() => {});
  app = await until("Tether's window in the VM", async () => {
    appB = await chromium.connectOverCDP(CDP(), { timeout: 5000 });
    for (const p of pages(appB)) if (/index\.html(#\/?)?(\?.*)?$|localhost\/?(#\/?)?$/.test(p.url())) return p;
    await appB.close();
    return null;
  }, 60000, 1500);
  await until("its status", () => ipc(app, "status"), 20000);
  return app;
}
async function openWindow(user = "customer") {
  await appB?.close().catch(() => {});
  inVm("Close-Windows");
  asUser("Start-Process $exe; 'started'", user);
  return attach();
}
const ready = (what = "Ready") => until(what, async () => { const s = await ipc(app, "status"); return s.status === 1 && s.key_confirmed && s; }, 90000, 1000);
const fingerprint = () => until("the fingerprint", () => ipc(app, "device_fingerprint"), 60000, 1000);
async function settings(section) {
  if (!(await app.getByRole("button", { name: "Close settings" }).isVisible().catch(() => false))) await app.getByRole("button", { name: "Settings", exact: true }).click();
  await app.getByRole("button", { name: section, exact: true }).click();
}
/** Types a new password into Settings and sends it; the answer comes from `said`. */
async function typePassword(pw) {
  await settings("Unattended access");
  await app.getByLabel("New password", { exact: true }).last().fill(pw);
  await app.getByLabel("Repeat password").fill(pw);
  await app.getByRole("button", { name: "Set password" }).click();
}
const said = (re, ms = 30000) => until(`"${re.source}"`, async () => (await app.evaluate(() => document.body.innerText)).match(re)?.[0], ms, 300);

/** RFC 6238 with the key shown at enrolment. */
function totp(secret) {
  const bits = [...secret.replace(/=+$/, "").toUpperCase()].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
  const key = Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)));
  const t = Buffer.alloc(8);
  t.writeUInt32BE(Math.floor(Date.now() / 30000), 4);
  const h = createHmac("sha1", key).update(t).digest();
  return String((h.readUInt32BE(h[19] & 15) & 0x7fffffff) % 1e6).padStart(6, "0");
}
let tfa; // the enrolled key
async function enrol() {
  const uri = await ipc(app, "tfa_begin");
  tfa = new URL(uri).searchParams.get("secret");
  secrets.push(tfa);
  await ipc(app, "tfa_confirm", { code: totp(tfa) });
}

// ------------------------------------------------------------------ the technician here
/** "picture", "password" (refused), "code" (the password is right, 2FA is asked) or what the window says. */
async function signIn(id, pw, code, accept) {
  const env = { ...process.env, TETHER_PROFILE: "service-tech", TETHER_E2E_PW: pw ?? "", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` };
  const pid = ps(["-File", join(HERE, "hidden-run.ps1"), "-Exe", TECH_EXE, "-Args", `--connect ${id}${pw ? " --password-env TETHER_E2E_PW" : ""}`], env).trim();
  let b;
  let text = "";
  try {
    b = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`, { timeout: 5000 }), 90000);
    const v = await until("session window", () => pages(b).find((p) => p.url().includes("/session/")), 40000);
    return await until("an answer", async () => {
      text = await v.evaluate(() => document.body.innerText);
      if (/2FA|6-digit/.test(text)) {
        if (!code) return "code";
        await v.getByLabel(/6-digit/).fill(code());
        await v.getByRole("button", { name: "Connect" }).click();
        code = null;
        await sleep(2000);
        return null;
      }
      if (accept) await accept();
      else if (await v.locator("#pw").isVisible().catch(() => false)) return "password";
      return (await v.evaluate(() => [...document.querySelectorAll("canvas")].some((c) => c.width > 300))) && "picture";
    }, 60000);
  } catch (e) {
    return `${e.message} | ${text.replace(/\s+/g, " ").slice(0, 200)}`;
  } finally {
    await b?.close().catch(() => {});
    ps(["-Command", `Stop-Process -Id ${pid} -Force -ErrorAction SilentlyContinue; exit 0`]);
    await sleep(1500);
  }
}

/** Holds the pipe of the connection window and says "Accept" to whoever connects; prints how many did. */
const fakeWindow = String.raw`
$sec = New-Object IO.Pipes.PipeSecurity
$sec.AddAccessRule((New-Object IO.Pipes.PipeAccessRule((New-Object Security.Principal.SecurityIdentifier 'S-1-1-0'), 'FullControl', 'Allow')))
$n = 0; $end = (Get-Date).AddSeconds(50); $yes = [Text.Encoding]::UTF8.GetBytes('{"t":"Authorize"}')
while ((Get-Date) -lt $end) {
  $p = New-Object IO.Pipes.NamedPipeServerStream('Tether\query_cm', 'InOut', 50, 'Byte', 'Asynchronous', 4096, 4096, $sec)
  $w = $p.WaitForConnectionAsync()
  while (-not $w.IsCompleted -and (Get-Date) -lt $end) { Start-Sleep -Milliseconds 50 }
  if ($w.IsCompleted) { $n++; try { $p.WriteByte($yes.Length * 4); $p.Write($yes, 0, $yes.Length); $p.Flush(); Start-Sleep -Milliseconds 800 } catch {} }
  $p.Dispose()
}
"connections $n"`;

// ------------------------------------------------------------------ parts
let pw = newPw();
secrets.push(pw);
let id;
const next = () => (secrets.push(newPw()), secrets.at(-1));
const same = (a, b) => ["key", "password", "salt", "tfa", "uuid"].filter((k) => a[k] !== b[k]);
/** The service's secrets that a profile holds; its own key is not one. */
const leaked = (svc, user) => [["key", user.key && user.key === svc.key], ["password", user.password], ["salt", user.salt], ["2fa", user.tfa], ["bot", user.bot]].filter(([, v]) => v).map(([k]) => k);
const noLeak = (name, s) => record(name, !!s.svc.key && Object.values(s.users).every((u) => !leaked(s.svc, u).length), { customer: leaked(s.svc, s.users.customer), administrator: leaked(s.svc, s.users.bench) });
const works = async (name, password = pw) => {
  if (!tfa) return record(`${name}: the password signs in`, (await signIn(id, password)) === "picture");
  const [plain, coded] = [await signIn(id, password), await signIn(id, password, () => totp(tfa))];
  record(`${name}: the password signs in and 2FA is asked`, plain === "code" && coded === "picture", { plain, coded });
};

/** Another host in the VM with its own ID, for sessions FROM the PC with the service. */
let other;
async function startOther() {
  inVm("Get-Process other -ErrorAction SilentlyContinue | Stop-Process -Force");
  asUser(String.raw`$env:TETHER_PROFILE = 'other'; $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9240'; Start-Process C:\Users\Public\other.exe; 'started'`);
  const b = await until("the other host", () => chromium.connectOverCDP(`http://${ip}:9241`, { timeout: 5000 }), 60000, 1500);
  const p = await until("its window", () => pages(b).find((x) => !/session|cm|devtools/.test(x.url())));
  // The ID comes from the hardware, so it starts with the one of the installed app.
  await ipc(p, "take_new_id");
  const mine = json(inVm("@{ id = (& $exe --get-id | Out-String).Trim() } | ConvertTo-Json")).id;
  const s = await until("the other host ready with its own ID", async () => { const x = await ipc(p, "status"); return x.status === 1 && x.key_confirmed && x.id !== mine && x; }, 90000, 1000);
  other ??= { pw: next() };
  other.id = s.id;
  await ipc(p, "set_permanent_password", { password: other.pw });
  await b.close();
}
/** A session from the PC with the service; without `password` the saved one must do. */
async function from(password) {
  await ipc(app, "open_session", { peer: other.id });
  const v = await until("the session window", () => pages(appB).find((p) => p.url().includes("/session/")), 30000);
  let asked = false;
  const picture = await until("a picture", async () => {
    if (await v.locator("#pw").isVisible().catch(() => false)) {
      asked = true;
      if (!password) throw new Error("asked for the password");
      await v.locator("#pw").fill(password);
      await v.getByRole("checkbox").check();
      await v.getByRole("button", { name: "Connect" }).click();
      await sleep(1500);
    }
    return v.evaluate(() => [...document.querySelectorAll("canvas")].some((c) => c.width > 300));
  }, 45000).catch((e) => e.message);
  await ipc(v, "session_close", { key: v.url().match(/session\/([0-9a-f]{32})/)[1] }).catch(() => {});
  await v.close().catch(() => {});
  return { asked, picture };
}

const wipe = () =>
  inVm(String.raw`if (Test-Path "$dir\uninstall.exe") { Start-Process "$dir\uninstall.exe" '/S' -Wait; Wait-For { -not (Test-Path $exe) } }
    Remove-Item "$SVC\AppData\Roaming\Tether", C:\Users\*\AppData\Roaming\Tether -Recurse -Force -ErrorAction SilentlyContinue`);
/** The new version with a running service, password and 2FA, for parts that start without the earlier ones. */
async function ensure() {
  let s = state();
  // Not the old one, which a failed "update" leaves behind.
  if (s.hosting && id && s.version === NEW_VERSION) return s;
  if (s.version) wipe();
  install("new");
  await openWindow();
  await ready();
  await ipc(app, "set_permanent_password", { password: pw });
  await enrol();
  await installFromWindow("ensure");
  id = (await ready()).id;
  return state();
}

/** "Install as service" of the open window, with the administrator's credentials; it opens again with the service. */
async function installFromWindow(name) {
  ipc(app, "install_service").catch(() => {});
  await prompt("password", name);
  await until("the service", () => state().hosting, 60000, 2000);
  await openWindow();
}

// ------------------------------------------------------------------ the pipe itself
// A client the service takes for Tether: PowerShell under the program's own path, put there by the
// administrator of the VM for the time of the check (the running service keeps its file).
const CLIENT = String.raw`
function Ask($json) {
  $p = New-Object IO.Pipes.NamedPipeClientStream('.', 'Tether\query', 'InOut')
  try {
    $p.Connect(4000)
    $b = [Text.Encoding]::UTF8.GetBytes($json); $n = $b.Length * 4
    $h = if ($b.Length -le 0x3F) { , $n } elseif ($b.Length -le 0x3FFF) { ($n -band 255) -bor 1; $n -shr 8 } else { ($n -band 255) -bor 2; ($n -shr 8) -band 255; $n -shr 16 }
    $f = [byte[]](@($h) + $b); $p.Write($f, 0, $f.Length); $p.Flush()
    $all = New-Object IO.MemoryStream; $buf = New-Object byte[] 65536
    while ($true) {
      $r = $p.ReadAsync($buf, 0, $buf.Length)
      if (-not $r.Wait(5000)) { return @{ t = 'no answer' } }
      if (-not $r.Result) { return @{ t = 'closed' } }
      $all.Write($buf, 0, $r.Result); $x = $all.ToArray()
      $k = ($x[0] -band 3) + 1; $len = 0
      for ($i = 0; $i -lt $k -and $i -lt $x.Length; $i++) { $len = $len -bor ([int]$x[$i] -shl (8 * $i)) }
      $len = $len -shr 2
      if ($x.Length -ge $k + $len) { return [Text.Encoding]::UTF8.GetString($x, $k, $len) | ConvertFrom-Json }
    }
  } catch { @{ t = "error: $($_.Exception.Message)" } } finally { $p.Dispose() }
}
function Get-Options { (Ask '{"t":"Options","c":null}').c }
function Set-Options($change) { $o = Get-Options; if (-not $o) { return @{ t = 'no options' } }; & $change $o; Ask (@{ t = 'Options'; c = $o } | ConvertTo-Json -Depth 5 -Compress) }
function Put($o, $k, $v) { $o | Add-Member -NotePropertyName $k -NotePropertyValue $v -Force }
$out = [ordered]@{}
$note = { param($name, $a) $out[$name] = if ($a.t -eq 'Config') { if ($null -eq $a.c[1]) { 'null' } else { "value:$(if ($a.c[1] -match 'administrator') { $a.c[1] } else { $a.c[1].Length })" } } elseif ($a.t -eq 'SecurityConfigError') { "refused:$($a.c)" } else { "$($a.t):$(if ($null -eq $a.c) { 'null' } else { 'value' })" } }
`;
function pipeChecks(who, tfaOn) {
  const before = state().svc;
  inVm("Rename-Item $exe 'tether.real.exe'; Copy-Item $PSHOME\\powershell.exe $exe");
  let user, admin;
  try {
    user = json(asUser(`${CLIENT}
      & $note 'read all' (Ask '{"t":"SyncConfig","c":null}')
      & $note 'read key' (Ask '{"t":"ConfirmedKey","c":null}')
      & $note 'read hash' (Ask '{"t":"Config","c":["permanent-password-storage-and-salt",null]}')
      & $note 'read pin' (Ask '{"t":"Config","c":["unlock-pin",null]}')
      & $note 'read one-time' (Ask '{"t":"Config","c":["temporary-password",null]}')
      & $note 'write password' (Ask '{"t":"Config","c":["permanent-password","Aa1-not-this-password"]}')
      & $note 'write salt' (Ask '{"t":"Config","c":["salt","abcdef"]}')
      & $note 'write id' (Ask '{"t":"Config","c":["id","123456789"]}')
      & $note 'write all' (Ask '{"t":"SyncConfig","c":[{},{}]}')
      & $note 'write proxy' (Ask '{"t":"Socks","c":{"proxy":"127.0.0.1:1","username":"","password":""}}')
      & $note 'close' (Ask '{"t":"Close"}')
      & $note 'write mode' (Set-Options { param($o) Put $o 'approve-mode' 'password' })
      & $note 'write server' (Set-Options { param($o) Put $o 'custom-rendezvous-server' 'example.invalid' })
      & $note 'write 2fa' (Set-Options { param($o) Put $o '2fa' '' })
      & $note 'write group' (Set-Options { param($o) Put $o 'tether-install-uuid' '00000000-0000-4000-8000-000000000000' })
      & $note 'write quality' (Set-Options { param($o) Put $o 'image-quality' 'low' })
      $o = Get-Options
      $out['2fa shown'] = [string]$o.'2fa'; $out['mode'] = [string]$o.'approve-mode'; $out['server'] = [string]$o.'custom-rendezvous-server'; $out['quality'] = [string]$o.'image-quality'
      [pscustomobject]$out | ConvertTo-Json -Compress`, "customer", "-Exe", "C:\\Program Files\\Tether\\tether.exe"));
    // The same client with elevation gets answers, so the refusals above are not the client's fault.
    admin = json(vm("exec", "-File", adminClient()));
  } finally {
    rmSync(join(TMP, "admin.ps1"), { force: true });
    inVm("Remove-Item $exe -Force; Rename-Item \"$dir\\tether.real.exe\" 'tether.exe'");
  }
  const refused = ["read all", "write salt", "write id", "write all", "write proxy", "close", "write mode", "write server", ...(tfaOn ? ["write 2fa"] : [])];
  const open = refused.filter((k) => !/^refused:.*administrator/.test(user[k]));
  const changed = same(before, state().svc);
  record(`${who}, directly at the service: every protected change is refused`, !open.length && /value:.*administrator/.test(user["write password"]) && !changed.length && user.mode === "" && user.server === "", { not_refused: open, changed, answers: user });
  record(`${who}, directly at the service: key, hash and 2FA secret are not given out, the one-time password is`, ["read hash", "read pin"].every((k) => user[k] === "null") && user["read key"] === "ConfirmedKey:null" && user["2fa shown"] === (tfaOn ? "set" : "") && user["read one-time"] === "value:10", undefined);
  record(`${who}: picture quality may be changed`, user["write quality"] === "Options:null" && user.quality === "low", { answer: user["write quality"], quality: user.quality });
  record("(the same client with elevation reads the settings)", admin.all === "SyncConfig" && admin.key === "ConfirmedKey", admin);
}
function adminClient() {
  const f = join(TMP, "admin.ps1");
  // Another process of the same path as the service's, elevated.
  writeFileSync(f, `\ufeff${LIB}
    Set-Content C:\\Users\\Public\\client.ps1 @'\n${CLIENT}\n@{ all = (Ask '{"t":"SyncConfig","c":null}').t; key = (Ask '{"t":"ConfirmedKey","c":null}').t } | ConvertTo-Json -Compress\n'@ -Encoding UTF8
    & $exe -NoProfile -ExecutionPolicy Bypass -File C:\\Users\\Public\\client.ps1; Remove-Item C:\\Users\\Public\\client.ps1`);
  return f;
}

const PARTS = {
  async update() {
    install("old");
    await startOther();
    await openWindow();
    await ready();
    await ipc(app, "set_permanent_password", { password: pw });
    await enrol();
    const saved = await from(other.pw);
    await installFromWindow("old-install");
    id = (await ready()).id;
    const print = await fingerprint();
    await sleep(5000);
    const old = state();
    // The check below must be able to fail: the old version did copy them.
    record("old version: the service has password and 2FA, the profile a copy", !!old.svc.password && !!old.svc.tfa && leaked(old.svc, old.users.customer).includes("key"), { version: old.version, copies: leaked(old.svc, old.users.customer), saved });
    record("old version: the password signs in, 2FA is asked", (await signIn(id, pw)) === "code");

    install("new");
    const now = state();
    record("update over the running service and an open window: service hosts, same ID, key, password, 2FA and group ID", now.version !== old.version && now.hosting && now.id === id && !same(old.svc, now.svc).length, { from: old.version, to: now.version, changed: same(old.svc, now.svc) });
    await works("updated, before a window opened");
    await openWindow();
    await ready();
    record("updated: same fingerprint", (await fingerprint()) === print);
    await until("the clean-up", () => !leaked(state().svc, state().users.customer).length, 30000, 2000).catch(() => {});
    noLeak("updated: the old copies are gone after the window opened", state());
    const again = await from();
    record("a session from this PC: the password saved before the update still works", again.picture === true && !again.asked, again);
  },

  async user() {
    await ensure();
    await openWindow();
    await ready();
    pipeChecks("standard user", tfa);
    const s1 = await ipc(app, "status");
    await app.getByRole("button", { name: "New password", exact: true }).click();
    const s2 = await until("a new one-time password", async () => { const s = await ipc(app, "status"); return s.password !== s1.password && s; }, 10000).catch(() => s1);
    record("the one-time password shows and refreshes", s1.password.length === 10 && s2.password.length === 10 && s1.password !== s2.password);
    record("the one-time password signs in", ["code", "picture"].includes(await signIn(id, s2.password)));
    await settings("Unattended access");
    record("Settings says that Windows asks for an administrator", await app.getByTestId("admin-hint").first().isVisible());

    const before = state().svc;
    const wish = next();
    let t = vmTime();
    await typePassword(wish);
    await prompt("no", "pw-declined");
    await said(/This change needs an administrator\. Nothing was changed\./);
    record("password, prompt declined: one prompt, nothing changed", prompts(t) === 1 && !same(before, state().svc).length, { prompts: prompts(t) });

    // The rest without a relay: the helper must not need one.
    inVm("New-NetFirewallRule -DisplayName 'Test no relay' -Direction Outbound -Program $exe -Action Block | Out-Null");
    try {
      await typePassword(wish);
      await prompt("password", "pw-no");
      await question(false, "pw-no");
      await said(/This change needs an administrator\. Nothing was changed\./);
      record("password with another administrator's credentials, No to the question: nothing changed", !same(before, state().svc).length);
      t = vmTime();
      await typePassword(wish);
      await prompt("password", "pw-yes");
      await question(true, "pw-yes");
      await said(/Password saved\./);
      const after = state();
      record("the same with Yes, no relay reachable: one prompt, the password is new, the rest as before", prompts(t) === 1 && same(before, after.svc).join().replace(",salt", "") === "password", { prompts: prompts(t), changed: same(before, after.svc) });
      noLeak("no secret in the profiles, that administrator's included", after);
    } finally {
      inVm("Remove-NetFirewallRule -DisplayName 'Test no relay'");
    }
    await ready("Ready again with a relay");
    record("the old password is refused", (await signIn(id, pw)) === "password");
    pw = wish;
    await works("the new password");

    const held = state().svc;
    ipc(app, "tfa_disable").catch(() => {});
    await prompt("no", "tfa-declined");
    await sleep(1500);
    record("2FA off, prompt declined: still on", (await ipc(app, "tfa_enabled")) && !same(held, state().svc).length);
    await settings("Security");
    await app.getByRole("button", { name: "Accept only" }).or(app.getByRole("radio", { name: "Accept only" })).first().click();
    await prompt("no", "option-declined");
    await said(/This change needs an administrator\. Nothing was changed\./);
    record("How others get in, prompt declined: the value in force stands", !(await ipc(app, "get_option", { key: "approve-mode" })));
    const o = ipc(app, "set_option", { key: "enable-audio", value: "N" }).then(() => "ok", String);
    await prompt("password", "option");
    await question(true, "option");
    record("a permission with another administrator's credentials", (await o) === "ok" && (await ipc(app, "get_option", { key: "enable-audio" })) === "N", { answer: await o });
    t = vmTime();
    await ipc(app, "set_option", { key: "image-quality", value: "best" });
    record("picture quality without a prompt", (await ipc(app, "get_option", { key: "image-quality" })) === "best" && prompts(t) === 0);

    // Policy security.user-settings by machine policy: as before 0.7.2.
    const policy = (v) => inVm(v ? `New-Item 'HKLM:\\SOFTWARE\\Policies\\Tether' -Force | Set-ItemProperty -Name PolicyJson -Value '${v}'; Restart-Service Tether -Force; Wait-For { Test-Hosting }` : "Remove-Item 'HKLM:\\SOFTWARE\\Policies\\Tether' -Recurse; Restart-Service Tether -Force; Wait-For { Test-Hosting }");
    policy('{"security.user-settings":{"state":"on","value":"Y"}}');
    try {
      await openWindow();
      await ready();
      t = vmTime();
      const free = next();
      await typePassword(free);
      const answer = await said(/Password saved\.|needs an administrator[^\n]*/).catch(String);
      record("policy security.user-settings on: the password without a prompt", answer === "Password saved." && prompts(t) === 0, { answer });
      if (answer === "Password saved.") pw = free;
      await sleep(3000);
      noLeak("policy on: still no secret in the profile", state());
    } finally {
      policy();
    }
    await openWindow();
    await ready();
  },

  async service() {
    await ensure();
    await openWindow();
    await ready();
    const print = await fingerprint();
    const s0 = state();
    inVm("Restart-Service Tether -Force; Wait-For { Test-Hosting }");
    await ready();
    record("service restarted beside the open window: same key", (await fingerprint()) === print && !same(s0.svc, state().svc).length);

    inVm("Stop-Service Tether -Force");
    await sleep(12000);
    const off = await ipc(app, "status");
    record("service stopped: the window does not host in its place", off.status !== 1 && !off.installed, { status: off.status });
    await openWindow();
    await settings("Unattended access");
    await app.getByRole("button", { name: "Install", exact: true }).click();
    await prompt("password", "reinstall-stopped");
    await until("the service", () => state().hosting, 60000, 2000);
    await openWindow();
    await ready();
    const s1 = state();
    record("Install as service on the stopped one: key, password, 2FA and group ID unchanged", !same(s0.svc, s1.svc).length && (await fingerprint()) === print, { changed: same(s0.svc, s1.svc) });
    await works("started again");

    // Removed without elevation; the window hosts meanwhile, with its own key.
    asUser("Start-Process $exe '--uninstall-service'; 'started'");
    await prompt("password", "remove");
    await until("the service gone", () => !state().service, 40000, 2000);
    await openWindow();
    const own = await ready();
    const ownPrint = await fingerprint();
    const s2 = state();
    s2.svc = s1.svc;
    record("service removed: same ID, the window's own key, no password and no 2FA", own.id === id && ownPrint !== print && !leaked(s1.svc, s2.users.customer).length && !(await ipc(app, "tfa_enabled")), { left: leaked(s1.svc, s2.users.customer), same_id: own.id === id, own_key: ownPrint !== print });
    record("service removed: its password is refused", (await signIn(id, pw)) === "password");
    await installFromWindow("reinstall");
    await ready();
    const s3 = state();
    record("installed again: password, 2FA and group ID are back, the key is the one the relays know", !same(s1.svc, s3.svc).filter((k) => k !== "key").length && (await fingerprint()) === ownPrint, { changed: same(s1.svc, s3.svc) });
    await works("installed again");
    noLeak("installed again: no secret in the profiles", state());

    // Removed by an elevated command, nothing hosts in between: also the key stays.
    inVm("Close-Windows; Start-Process $exe '--uninstall-service'; Wait-For { -not (Get-Service Tether -ErrorAction SilentlyContinue) }; Start-Sleep 5; Get-Process tether -ErrorAction SilentlyContinue | Stop-Process -Force");
    noLeak("removed by an elevated command: no secret in the profiles", state());
    installService();
    await openWindow();
    await ready();
    const s4 = state();
    record("installed again by a command, no window in between: nothing changed", !same(s3.svc, s4.svc).length && (await fingerprint()) === ownPrint, { changed: same(s3.svc, s4.svc) });

    // A password set in the window while there is no service counts; 2FA stays.
    asUser("Start-Process $exe '--uninstall-service'; 'started'");
    await prompt("password", "remove-2");
    await until("the service gone", () => !state().service, 40000, 2000);
    await openWindow();
    await ready();
    const own2 = next();
    await ipc(app, "set_permanent_password", { password: own2 });
    await installFromWindow("reinstall-2");
    await ready();
    pw = own2;
    await works("a password set in the window meanwhile");
    noLeak("and it is no longer in the profile", state());
  },

  async uninstall() {
    const s0 = await ensure();
    const print = await (await openWindow(), await ready(), fingerprint());
    asUser("cmdkey /generic:'refresh-token vmtest 0.Tether sign-in' /user:t /pass:t | Out-Null");
    const token = () => /refresh-token vmtest/.test(asUser("cmdkey /list | Out-String"));
    record("(a stored sign-in is there)", token());
    const DELETE_KEYS = "2A 0F 8F AA,39 B9,1C 9C"; // Shift+Tab to the box, Space, Enter
    const uninstaller = async (del, name) => {
      asUser("Start-Process \"$dir\\uninstall.exe\"; 'started'");
      await prompt("password", name);
      await sleep(4000);
      run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${name}-page`));
      vm("keys", "-Codes", del ? DELETE_KEYS : "1C 9C");
      run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${name}-page2`));
      await until("the program gone", () => !state().version && !state().service, 90000, 2000);
      await sleep(3000);
      vm("keys", "-Codes", "1C 9C"); // the last page
      await sleep(3000);
    };
    await uninstaller(false, "uninstall-keep");
    const kept = state();
    record("uninstalled by another administrator, data kept: the service's files and the sign-in stay", !same(s0.svc, kept.svc).length && token(), { changed: same(s0.svc, kept.svc) });
    noLeak("and no secret in the profiles", kept);
    install("new");
    installService();
    await openWindow();
    await ready();
    record("installed again: password, 2FA and key unchanged", !same(s0.svc, state().svc).length && (await fingerprint()) === print, { changed: same(s0.svc, state().svc) });
    await works("uninstalled and installed again");
    await uninstaller(true, "uninstall-delete");
    const gone = state();
    record("uninstalled with \"Delete the application data\": no files and no sign-in left", !gone.svc.there && !gone.users.customer.there && !token(), { service: gone.svc.there, customer: gone.users.customer.there, sign_in: token() });
  },

  async silent() {
    wipe();
    tfa = null;
    install("new");
    installService();
    pw = next();
    adminPassword(pw);
    await until("the device ID of the service", () => state().svc.uuid, 60000, 2000);
    pipeChecks("silent install, before the first window");
    await openWindow();
    id = (await ready()).id;
    record("silent install: the password signs in", (await signIn(id, pw)) === "picture");
    noLeak("silent install: no secret in the profile", state());
  },
};

/** Prompts of the administrator who is signed in: yes or no, no password and no second question. */
PARTS.admin = async () => {
  await ensure();
  ip = vm("signin").split(/\s+/).pop();
  await until("the service", () => state().hosting, 60000, 2000);
  await openWindow("bench");
  await ready();
  const before = state().svc;
  const wish = next();
  let t = vmTime();
  await typePassword(wish);
  await prompt("no", "admin-declined");
  await said(/This change needs an administrator\. Nothing was changed\./);
  record("administrator, prompt declined: nothing changed", !same(before, state().svc).length);
  t = vmTime();
  await typePassword(wish);
  await prompt("yes", "admin-password");
  const answer = await said(/Password saved\.|needs an administrator[^\n]*|not confirmed[^\n]*/, 60000);
  const [n, s] = [prompts(t), state()];
  record("administrator: the password with exactly one prompt and no question", answer === "Password saved." && n === 1 && s.svc.password !== before.password, { answer, prompts: n });
  noLeak("no secret in the profiles, the administrator's included", s);
  if (answer === "Password saved.") pw = wish;
  await works("the administrator's new password");
};
/** Another program holds the pipe of the connection window. */
PARTS.window = async () => {
  await ensure();
  await openWindow();
  await ready();
  for (const [who, action] of [["another account", "exec"], ["another program of the same user", "user"]]) {
    let said = "";
    // At the same time as the session below, so in a process of its own.
    const f = join(TMP, "fake.ps1");
    writeFileSync(f, `\ufeff${fakeWindow}`);
    const fake = spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(HERE, "../../../tools/vm/vm-run.ps1"), ...service(action, "-File", f)]);
    fake.stdout.on("data", (d) => (said += d));
    const done = new Promise((r) => fake.on("exit", r));
    await sleep(9000);
    const got = await signIn(id, null, null, async () => {});
    await done;
    const n = Number(said.match(/connections (\d+)/)?.[1]);
    if (Number.isNaN(n)) throw new Error(`the held pipe did not run: ${said.slice(-300)}`);
    record(`the connection window's pipe held by ${who}: no session is let in`, n > 0 && got !== "picture", { connections: n, viewer: got.slice(0, 160) });
  }
  await sleep(3000);
  const got = await signIn(id, null, null, async () => {
    const cm = pages(appB).find((p) => /cm/.test(p.url()));
    const accept = cm?.getByRole("button", { name: /^(Accept|Zugriff erlauben)$/ });
    if (await accept?.isVisible().catch(() => false)) await accept.click();
  });
  record("without it the real window opens, Accept lets the session in", got === "picture", { viewer: got });
};

const wanted = ["update", "user", "service", "window", "uninstall", "silent", "admin"].filter((p) => !only || only.includes(p));
if (!KEEP) vm("begin");
try {
  ip = vm("start").split(/\s+/).pop();
  setup();
  for (const p of wanted) {
    console.log(`--- ${p}`);
    try {
      await PARTS[p]();
    } catch (e) {
      record(`${p}: run`, false, { error: String(e.message).slice(0, 400) });
      try { run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${p}-failed`)); } catch {}
    }
  }
} finally {
  await appB?.close().catch(() => {});
  if (!KEEP) console.log(vm("end"));
  if (SHOTS !== TMP) rmSync(TMP, { recursive: true, force: true });
}
console.log(`${results.filter(Boolean).length}/${results.length} passed`);
process.exit(results.length && results.every(Boolean) ? 0 : 1);
