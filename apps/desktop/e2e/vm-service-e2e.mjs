// The installed app with its Windows service in the VM, real prompts for an administrator included:
// who may change what, which secrets stay out of the users' profiles, and that password, 2FA and key
// survive an update, a stopped service, removal and reinstall (docs/unattended.md "Who may change the
// settings"), so that a technician who knows the computer is never stopped by a changed key without one. The technician runs here on an invisible desktop.
//   node e2e/vm-service-e2e.mjs [--only update,code,user,service,window,uninstall,silent,admin] [--no-checkpoint | --keep]
// Env: OLD_SETUP, NEW_SETUP (Tether_x.y.z_x64-setup.exe), OLD_TECH, TECH_EXE (tether.exe of both versions), SHOTS (folder,
// optional), RDP (for "admin": signs the temporary administrator in, see vm-two-users-e2e.mjs; <ip> becomes the VM's address).
// The VM must be off and this shell elevated: the script takes a checkpoint and goes back to it at the end.
// --keep: neither, the checkpoint is there already (CHECKPOINT: its name) and stays. Parts build on the ones before them.
// --no-checkpoint: for an account that may not write one. The start state goes into the file START_STATE on this PC and
// Tether's data aside in the VM; at the end, or first thing after an interrupted run, everything goes back and is compared.
// While anything differs, the copies and the start state stay and no new run starts.
// --no-checkpoint --keep: vm-relay.mjs has saved the start state and puts it back.
// Not undone then: Windows' event logs and caches, and the registrations at the relays.
import { execFileSync, spawn } from "node:child_process";
import { createHash, createHmac, randomBytes } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";
process.env.TETHER_LANG ??= "en"; // the texts looked for here

const { OLD_SETUP, NEW_SETUP, OLD_TECH, TECH_EXE, RDP } = process.env;
if (![OLD_SETUP, NEW_SETUP, OLD_TECH, TECH_EXE].every((f) => f && existsSync(f))) throw new Error("OLD_SETUP, NEW_SETUP, OLD_TECH and TECH_EXE are needed");
const KEEP = process.argv.includes("--keep");
const NO_CHECKPOINT = process.argv.includes("--no-checkpoint");
const OLD_071 = /_0\.7\.1_/.test(process.env.OLD_SETUP || ""); // before the fixes of 0.7.2
const START_STATE = process.env.START_STATE || join(tmpdir(), "vm-service-start.json");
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
const service = (...a) => ["vm-service.ps1", ...(NO_CHECKPOINT ? ["-NoCheckpoint"] : ["-Checkpoint", process.env.CHECKPOINT || "before-service-e2e"]), "-Action", ...a];
function vm(...a) {
  const out = run(...service(...a));
  if (!/^RESULT\r?$/m.test(out)) throw new Error(`vm-service ${a[0]}: ${hide(out).slice(-3000)}`);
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
  # The same value may be written "{\"a\":1}" or '{"a":1}': 1.0 writes the first, older versions the second.
  function Val($t, $k) { if ($t -match "(?m)^'?""?$k""?'?\s*=\s*['""](.+)['""]\s*$") { $Matches[1] -replace '\\(.)', '$1' } }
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
    $ErrorActionPreference = 'Stop'
    New-Item 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments' -Force | Set-ItemProperty -Name 'tether.exe' -Value '--remote-debugging-port=9238'
    netsh interface portproxy add v4tov4 listenport=9237 listenaddress=0.0.0.0 connectport=9238 connectaddress=127.0.0.1 | Out-Null
    netsh interface portproxy add v4tov4 listenport=9241 listenaddress=0.0.0.0 connectport=9240 connectaddress=127.0.0.1 | Out-Null
    if (-not (Get-NetFirewallRule -DisplayName 'Test service' -ErrorAction SilentlyContinue)) { New-NetFirewallRule -DisplayName 'Test service' -Direction Inbound -Protocol TCP -LocalPort 9237, 9241 -RemoteAddress LocalSubnet -Action Allow | Out-Null }
    # No question of the firewall and no browser in front: a prompt behind them waits in the taskbar.
    New-NetFirewallRule -DisplayName 'Test service other' -Direction Inbound -Program C:\Users\Public\other.exe -Action Block | Out-Null
    Get-Process msedge -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    # Each prompt is one consent.exe: counted from the security log.
    auditpol /set /subcategory:'{0CCE922B-69AE-11D9-BED3-505054503030}' /success:enable
    if ($LASTEXITCODE) { throw 'auditpol' }`);
};
const salts = new Set(); // every salt the service had
const state = () => {
  const s = json(inVm(String.raw`
    $users = @{}; foreach ($u in 'customer', 'bench', 'second') { $users[$u] = Read-Config "C:\Users\$u" }
    @{ version = $(if (Test-Path $exe) { (Get-Item $exe).VersionInfo.ProductVersion } else { '' }); service = [string](Get-Service Tether -ErrorAction SilentlyContinue).Status; hosting = Test-Hosting
       id = $(if (Test-Path $exe) { (& $exe --get-id | Out-String).Trim() } else { '' }); svc = Read-Config $SVC; users = $users } | ConvertTo-Json -Depth 5 -Compress`));
  if (s.svc.salt) salts.add(s.svc.salt);
  return s;
};
/** A failed one ends the run: what comes after it would start from an unknown state. */
const setupStep = (fn) => async (...a) => {
  try {
    return await fn(...a);
  } catch (e) {
    throw Object.assign(e, { setup: true });
  }
};
const install = setupStep((setup) => inVm(`$p = Start-Process C:\\Users\\Public\\${setup}-setup.exe '/S' -Wait -PassThru; if (Get-Service Tether -ErrorAction SilentlyContinue) { Wait-For { Test-Hosting } }; if (-not $p -or $p.ExitCode) { throw "${setup}-setup.exe: $($p.ExitCode)" }`));
const installService = setupStep(() => inVm("Start-Process $exe '--install-service'; Wait-For { Test-Hosting }; Start-Sleep 8; if (-not (Test-Hosting)) { throw 'the service does not host' }"));
// vm-relay.mjs: a test build's relay cannot be asked for the policy, so it is put into the cache each time.
const adminPassword = setupStep((pw) => inVm(`$p = 'C:\\Users\\Public\\tether-access\\policy.json'; if (Test-Path $p) { New-Item -ItemType Directory -Force "$env:APPDATA\\Tether\\config" | Out-Null; Copy-Item $p "$env:APPDATA\\Tether\\config"; Remove-Item "$env:APPDATA\\Tether\\config\\policy-serial" -ErrorAction SilentlyContinue }
  '${pw}' | & $exe --set-password | Out-Null; if ($LASTEXITCODE) { throw "--set-password: $LASTEXITCODE" }`));
const vmTime = () => inVm("Get-Date -Format o");
const prompts = (since) => Number(inVm(`@(Get-WinEvent -FilterHashtable @{ LogName = 'Security'; Id = 4688; StartTime = [datetime]'${since}' } -ErrorAction SilentlyContinue | Where-Object { $_.Message -match 'consent\\.exe' }).Count`));
const shot = (n) => join(SHOTS, `${n}.png`);
const LOOK = String.raw`Add-Type -Namespace T -Name D -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr OpenInputDesktop(int f, bool i, uint a);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t);
[DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int i);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
public struct R { public int l, t, r, b; }
'@
`;
/** Windows shows a prompt at once only when it comes from the window in front, as after a click. CDP clicks are none. */
async function front() {
  const at = async (l) => (await l.isVisible().catch(() => false)) && l.boundingBox();
  const box = (await at(app.getByText(/^(Unattended access lets you|End-to-end encryption is always on)/).first())) || (await at(app.getByText("This device", { exact: true }).first()));
  const [x, y, r] = await app.evaluate(() => [window.screenX, window.screenY, window.devicePixelRatio]);
  vm("click", "-Codes", `${Math.round((x + box.x + 5) * r)} ${Math.round((y + box.y + 5) * r)}`);
  await sleep(500);
}
/** Answers the prompt on the secure desktop: "password" types the VM administrator's, "yes" for a prompt without one. */
async function prompt(answer, name) {
  await until("the prompt", () => inVm("[bool](Get-Process consent -ErrorAction SilentlyContinue)") === "True", 40000, 1000);
  await sleep(2500);
  run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${name}-prompt`));
  // Never types a password into anything else: only a user's program can say that the secure desktop is in front.
  if (asUser(`${LOOK} [T.D]::OpenInputDesktop(0, $false, 0x100) -eq [IntPtr]::Zero`, onScreen) !== "True") throw new Error("the prompt is not in front");
  if (answer === "yes") vm("keys", "-Codes", "E0 4B E0 CB,1C 9C"); // Left, Enter: No is the default
  else run("vm-uac-key.ps1", "-Action", answer === "password" ? "yes" : "no", "-Out", shot(`${name}-after`));
  await until("the prompt gone", () => inVm("[bool](Get-Process consent -ErrorAction SilentlyContinue)") === "False", 20000, 1000);
}
const helper = () => inVm("@(Get-CimInstance Win32_Process -Filter \"Name='tether.exe'\" | Where-Object { $_.CommandLine -match '--apply-settings' }).Count") !== "0";
/** The helper's own question, when somebody else's credentials were typed: in front and with the focus, so keys reach it. */
async function question(yes, name, mouse) {
  const [x, y] = await until("the question", () => {
    const at = asUser(`${LOOK} $h = [T.D]::FindWindowEx([IntPtr]::Zero, [IntPtr]::Zero, '#32770', 'Tether')
      if ([T.D]::IsWindowVisible($h)) { $r = New-Object T.D+R; [void][T.D]::GetWindowRect([T.D]::GetDlgItem($h, ${yes ? 6 : 7}), [ref]$r); "at $(($r.l + $r.r) / 2 -as [int]) $(($r.t + $r.b) / 2 -as [int])" }`, onScreen);
    return at.match(/at (\d+) (\d+)/)?.slice(1);
  }, 40000, 1000);
  run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${name}-question`));
  await sleep(1000); // looking from inside the VM took the focus for a moment
  if (mouse) vm("click", "-Codes", `${x} ${y}`);
  else vm("keys", "-Codes", yes ? "E0 4B E0 CB,1C 9C" : "1C 9C"); // Left, Enter: No is the default
  await until("the question answered", () => !helper(), 15000, 1000);
}

// ------------------------------------------------------------------ windows
const pages = (b) => b.contexts().flatMap((c) => c.pages());
const ipc = (p, cmd, args = {}) => p.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
let app; // the main window in the VM
let onScreen = "customer";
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
async function openWindow(user = onScreen) {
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
  await front();
  await app.getByRole("button", { name: "Set password" }).click();
}
const said = (re, ms = 30000) => until(`"${re.source}"`, async () => (await app.evaluate(() => (window.heard ?? "") + document.body.innerText)).match(re)?.[0], ms, 300);
/** Messages that go away by themselves are heard from now on. */
const listen = () =>
  app.evaluate(() => {
    window.heard = "";
    window.ear?.disconnect();
    window.ear = new MutationObserver((l) => l.forEach((m) => (window.heard += `${m.target.innerText ?? m.target.data ?? ""}\n`)));
    window.ear.observe(document.body, { childList: true, subtree: true, characterData: true });
  });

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
/** A session window of this technician app, on an invisible desktop, for `fn`; its error comes back as text. */
async function technician(exe, args, pw, fn) {
  const env = { ...process.env, TETHER_PROFILE: "service-tech", TETHER_E2E_PW: pw ?? "", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` };
  const pid = ps(["-File", join(HERE, "hidden-run.ps1"), "-Exe", exe, "-Args", `--connect ${args}${pw ? " --password-env TETHER_E2E_PW" : ""}`], env).trim();
  let b;
  let v;
  try {
    b = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`, { timeout: 5000 }), 90000);
    v = await until("session window", () => pages(b).find((p) => p.url().includes("/session/")), 40000);
    return await fn(v);
  } catch (e) {
    return `${e.message} | ${(await v?.evaluate(() => document.body.innerText).catch(() => ""))?.replace(/\s+/g, " ").slice(0, 200)}`;
  } finally {
    await b?.close().catch(() => {});
    ps(["-Command", `Stop-Process -Id ${pid} -Force -ErrorAction SilentlyContinue; exit 0`]);
    await sleep(1500);
  }
}
// It knows the computers of earlier runs and their keys. Only this run counts.
const PROFILE = join(process.env.APPDATA, "Tether-service-tech");
const forget = () => rmSync(join(PROFILE, "config/peers"), { recursive: true, force: true });
/** The key the technician's app remembers for the computer. */
const knownKey = () => readFileSync(join(PROFILE, "config/peers", `${id}.toml`), "utf8").match(/^host_key = ['"]([0-9a-f]+)/m)?.[1];
const plain = (print) => print.replaceAll(" ", "");
const hasPicture = (v) => v.evaluate(() => [...document.querySelectorAll("canvas")].some((c) => c.width > 300));
const codeField = (v) => v.getByLabel(/6-digit/);
async function sendCode(v, code) {
  await codeField(v).fill(code);
  await v.getByRole("button", { name: "Connect" }).click();
}
/** "picture", "password" (refused), "code" (the password is right, 2FA is asked), "key" (another key than the known
 *  one, unless `print` holds the fingerprint of the computer) or what the window says. */
const signIn = (id, pw, code, accept, print) =>
  technician(TECH_EXE, id, pw, (v) =>
    until("an answer", async () => {
      const key = v.getByLabel("First line of the fingerprint (16 characters)");
      if (await key.isVisible()) {
        if (!print) return "key";
        await key.fill(print.slice(0, 19));
        await key.press("Enter");
        await sleep(2000);
        return null;
      }
      if (await codeField(v).isVisible()) {
        if (!code) return "code";
        await sendCode(v, code());
        code = null;
        await sleep(2000);
        return null;
      }
      if (accept) await accept();
      else if (await v.locator("#pw").isVisible().catch(() => false)) return "password";
      return (await hasPicture(v)) && "picture";
    }, 60000));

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
/** The service's secrets that a profile holds; its own key and an unused salt of its own are none. */
const leaked = (svc, user) => [["key", user.key && user.key === svc.key], ["password", user.password], ["salt", salts.has(user.salt)], ["2fa", user.tfa], ["bot", user.bot]].filter(([, v]) => v).map(([k]) => k);
const noLeak = (name, s) => record(name, !!s.svc.key && Object.values(s.users).every((u) => !leaked(s.svc, u).length), { customer: leaked(s.svc, s.users.customer), administrators: [...leaked(s.svc, s.users.bench), ...leaked(s.svc, s.users.second)] });
const works = async (name, password = pw) => {
  if (!tfa) return record(`${name}: the password signs in`, (await signIn(id, password)) === "picture");
  const [plain, coded] = [await signIn(id, password), await signIn(id, password, () => totp(tfa))];
  record(`${name}: the password signs in and 2FA is asked`, plain === "code" && coded === "picture", { plain, coded });
};

/** Another host in the VM with its own ID, for sessions FROM the PC with the service. */
let other;
const startOther = setupStep(async () => {
  inVm("Get-Process other -ErrorAction SilentlyContinue | Stop-Process -Force");
  asUser(String.raw`$env:TETHER_PROFILE = 'other'; $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9240'; Start-Process C:\Users\Public\other.exe; 'started'`);
  const b = await until("the other host", () => chromium.connectOverCDP(`http://${ip}:9241`, { timeout: 5000 }), 60000, 1500);
  const p = await until("its window", () => pages(b).find((x) => !/session|cm|devtools/.test(x.url())));
  await until("its status", () => ipc(p, "status"), 30000);
  // The ID comes from the hardware, so it starts with the one of the installed app.
  await ipc(p, "take_new_id");
  const mine = json(inVm("@{ id = (& $exe --get-id | Out-String).Trim() } | ConvertTo-Json")).id;
  const s = await until("the other host ready with its own ID", async () => { const x = await ipc(p, "status"); return x.status === 1 && x.key_confirmed && x.id !== mine && x; }, 90000, 1000);
  other ??= { pw: next() };
  other.id = s.id;
  await ipc(p, "set_permanent_password", { password: other.pw });
  await b.close();
});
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

const wipe = setupStep(() => {
  forget(); // its next key is a new one
  inVm(String.raw`if (Test-Path "$dir\uninstall.exe") { Start-Process "$dir\uninstall.exe" '/S' -Wait; Wait-For { -not (Test-Path $exe) } }
    Remove-Item "$SVC\AppData\Roaming\Tether", C:\Users\*\AppData\Roaming\Tether -Recurse -Force -ErrorAction SilentlyContinue
    if ((Test-Path $exe) -or (Test-Path "$SVC\AppData\Roaming\Tether")) { throw 'Tether is still there' }`);
});
/** The new version with a running service, password and 2FA, for parts that start without the earlier ones. */
const ensure = setupStep(async () => {
  let s = state();
  // Not the old one, which a failed "update" leaves behind.
  if (s.hosting && id && s.version === NEW_VERSION) return s;
  if (s.version) await wipe();
  await install("new");
  await openWindow();
  await ready();
  await ipc(app, "set_permanent_password", { password: pw });
  await enrol();
  await installFromWindow("ensure");
  id = (await ready()).id;
  return state();
});

/** "Install as service" of the open window, with the administrator's credentials; it opens again with the service. */
const installFromWindow = setupStep(async (name) => {
  await front();
  ipc(app, "install_service").catch(() => {});
  await prompt("password", name);
  await until("the service", () => state().hosting, 60000, 2000);
  await openWindow();
});

// ------------------------------------------------------------------ the pipe itself
// A client the service takes for Tether: PowerShell under the program's own path, put there by the
// administrator of the VM for the time of the check (the running service keeps its file).
const CLIENT = String.raw`
function Ask($json) {
  # The rights the service gives to everyone; 'InOut' asks for more and is turned away.
  $p = New-Object IO.Pipes.NamedPipeClientStream('.', 'Tether\query', [IO.Pipes.PipeAccessRights]'ReadData, WriteData, ReadAttributes, ReadExtendedAttributes, ReadPermissions, Synchronize', 'Asynchronous', 'Identification', 'None')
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
  record(`${who}, directly at the service: every protected change is refused`, !open.length && /value:.*administrator/.test(user["write password"]) && !changed.length && user.mode !== "password" && user.server !== "example.invalid", { not_refused: open, changed, answers: user });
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
    await install("old");
    await startOther();
    await openWindow();
    await ready();
    await ipc(app, "set_permanent_password", { password: pw });
    await enrol();
    const saved = await from(other.pw);
    id = (await ready()).id;
    const print = await fingerprint();
    const first = await signIn(id, pw);
    record("old version, the window hosts: the technician remembers its key", first === "code" && knownKey() === plain(print), { first });
    await installFromWindow("old-install");
    await ready();
    record("old version: the service has the same key", (await fingerprint()) === print);
    await sleep(5000);
    const old = state();
    // The check below must be able to fail: 0.7.1 did copy them.
    record(`old version: the service has password and 2FA, the profile ${OLD_071 ? "a" : "no"} copy`, !!old.svc.password && !!old.svc.tfa && leaked(old.svc, old.users.customer).includes("key") === OLD_071, { version: old.version, copies: leaked(old.svc, old.users.customer), saved });
    record("old version: the password signs in, 2FA is asked", (await signIn(id, pw)) === "code");
    record("(the technician app of the old version here is the published one)", inVm("(Get-FileHash $exe).Hash").toLowerCase() === createHash("sha256").update(readFileSync(OLD_TECH)).digest("hex"));

    // state() asked the old version for the ID as the administrator, who got a salt of the service with it.
    inVm("Remove-Item C:\\Users\\bench\\AppData\\Roaming\\Tether -Recurse -Force -ErrorAction SilentlyContinue");
    await install("new");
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

  /** The code of the two-factor sign-in, as the technician types it. */
  async code() {
    await ensure();
    await openWindow();
    await ready();
    const wrong = () => String((Number(totp(tfa)) + 123456) % 1e6).padStart(6, "0");
    const asked = (v) => until("the code field", () => codeField(v).isVisible(), 60000);
    const refusedThenRight = async (v, done) => {
      await asked(v);
      await sendCode(v, wrong());
      await until("wrong code", async () => /Wrong 6-digit code/.test(await v.evaluate(() => document.body.innerText)), 20000);
      if (await done(v)) return "let in by a wrong code";
      await sendCode(v, totp(tfa));
      return (await until("the session", () => done(v), 40000)) && "wrong code refused, right code lets in";
    };
    const ok = "wrong code refused, right code lets in";
    let got = await technician(TECH_EXE, id, pw, (v) => refusedThenRight(v, hasPicture));
    record("remote screen: a wrong code is refused, then the right one signs in", got === ok, { got });
    const files = (v) => v.evaluate(async () => !document.querySelector("#code") && /Users|\.\./.test(document.body.innerText) && document.querySelectorAll("button").length > 6);
    got = await technician(TECH_EXE, `${id} --file-transfer`, pw, (v) => refusedThenRight(v, files));
    record("file transfer: a wrong code is refused, then the right one signs in", got === ok, { got });

    // What the host's connection window lists: also a connection that is still waiting.
    const clients = async () => {
      const cm = pages(appB).find((p) => /cm/.test(p.url()));
      return cm ? (await ipc(cm, "cm_clients")).map((c) => c.authorized) : [];
    };
    const listed = (want, ms = 20000) => until(`the host's list ${want}`, async () => String(await clients()) === want, ms).then(() => want, async () => `not ${want}: ${await clients()}`);
    await listed("", 60000); // the sessions above were stopped with their app: the host notices a little later
    got = await technician(TECH_EXE, id, pw, async (v) => {
      await asked(v);
      const waiting = await listed("false");
      await v.getByRole("button", { name: "Close", exact: true }).click().catch(() => {}); // the page is gone before the click returns
      await until("the window closed", () => v.isClosed(), 10000);
      // Before the app itself is stopped, which would end any connection.
      const after = await listed("");
      await sleep(5000);
      return { waiting, after, later: String(await clients()) };
    });
    const again = await signIn(id, pw);
    record("cancelled at the code: the host lets nobody in, keeps no connection and asks the next one again", got.waiting === "false" && got.after === "" && got.later === "" && again === "code", { got, again });
    got = await technician(TECH_EXE, id, pw, async (v) => (await asked(v), await sendCode(v, totp(tfa)), listed("true", 40000)));
    record("(the same list shows a session that was let in)", got === "true", { got });

    got = await technician(OLD_TECH, id, pw, async (v) => {
      await sleep(25000);
      return { code_field: await codeField(v).isVisible(), picture: await hasPicture(v), window: (await v.evaluate(() => document.body.innerText)).replace(/\s+/g, " ").slice(0, 160) };
    });
    record(`(the technician app of the old version has ${OLD_071 ? "no" : "a"} field for the code and gets no session without it)`, got.code_field === !OLD_071 && got.picture === false, { got });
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
    const got = await signIn(id, s2.password);
    record("the one-time password signs in", ["code", "picture"].includes(got), { got });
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
    await front();
    ipc(app, "tfa_disable").catch(() => {});
    await prompt("no", "tfa-declined");
    await sleep(1500);
    record("2FA off, prompt declined: still on", (await ipc(app, "tfa_enabled")) && !same(held, state().svc).length);
    await settings("Security");
    await listen();
    const mode = await ipc(app, "get_option", { key: "approve-mode" });
    await front();
    await app.getByRole("button", { name: "Accept only" }).or(app.getByRole("radio", { name: "Accept only" })).first().click();
    await prompt("no", "option-declined");
    await said(/This change needs an administrator\. Nothing was changed\./);
    record("How others get in, prompt declined: the value in force stands", (await ipc(app, "get_option", { key: "approve-mode" })) === mode && !same(held, state().svc).length);
    await front();
    const o = ipc(app, "set_option", { key: "enable-clipboard", value: "N" }).then(() => "ok", String);
    await prompt("password", "option");
    await question(true, "option", true);
    record("a permission with another administrator's credentials", (await o) === "ok" && (await ipc(app, "get_option", { key: "enable-clipboard" })) === "N", { answer: await o });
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
    await front();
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
    record("service removed: the technician is stopped, as the window has another key", (await signIn(id, pw)) === "key");
    record("service removed: with the line the window shows, the service's password is refused", (await signIn(id, pw, null, null, ownPrint)) === "password");
    await installFromWindow("reinstall");
    await ready();
    const s3 = state();
    record("installed again: password, 2FA and group ID are back, the key is the one the relays know", !same(s1.svc, s3.svc).filter((k) => k !== "key").length && (await fingerprint()) === ownPrint, { changed: same(s1.svc, s3.svc) });
    await works("installed again");
    noLeak("installed again: no secret in the profiles", state());

    // Removed by an elevated command, nothing hosts in between: also the key stays.
    inVm("Close-Windows; Start-Process $exe '--uninstall-service'; Wait-For { -not (Get-Service Tether -ErrorAction SilentlyContinue) }; Start-Sleep 5; Get-Process tether -ErrorAction SilentlyContinue | Stop-Process -Force");
    noLeak("removed by an elevated command: no secret in the profiles", state());
    await installService();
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
    // The service took the window's key with it, so the window made another one: tell the technician.
    record("service removed again: the window has a new key once more", (await fingerprint()) !== ownPrint);
    forget();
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
    // The signed-in user's and the one of the administrator who confirms the prompt.
    const accounts = [asUser, inVm];
    const store = () => accounts.map((as) => as("cmd /c 'cmdkey /generic:\"refresh-token vmtest 0.Tether sign-in\" /user:t /pass:t'"));
    const stored = store();
    const tokens = () => accounts.filter((as) => /refresh-token vmtest/.test(as("cmdkey /list | Out-String"))).length;
    record("(a stored sign-in is there, for both accounts)", tokens() === 2, { stored });
    const DELETE_KEYS = "2A 0F 8F AA,39 B9,1C 9C"; // Shift+Tab to the box, Space, Enter
    const there = () => /True/.test(inVm("Test-Path $dir\\uninstall.exe"));
    const uninstaller = async (del, name, message) => {
      // Through the shell: started from here, it would wait for the answer to the prompt.
      asUser("Start-Process explorer.exe \"`\"$dir\\uninstall.exe`\"\"; 'started'");
      await prompt("password", name);
      await sleep(4000);
      run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${name}-page`));
      vm("keys", "-Codes", del ? DELETE_KEYS : "1C 9C");
      run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${name}-page2`));
      await message?.();
      await until("the program gone", () => !there() && !state().version && !state().service, 90000, 2000);
      await sleep(3000);
      vm("keys", "-Codes", "1C 9C"); // the last page
      await sleep(3000);
    };
    await uninstaller(false, "uninstall-keep");
    const kept = state();
    record("uninstalled by another administrator, data kept: the service's files and the sign-in stay", !same(s0.svc, kept.svc).length && tokens() === 2, { changed: same(s0.svc, kept.svc) });
    noLeak("and no secret in the profiles", kept);
    await install("new");
    await installService();
    await openWindow();
    await ready();
    record("installed again: password, 2FA and key unchanged", !same(s0.svc, state().svc).length && (await fingerprint()) === print, { changed: same(s0.svc, state().svc) });
    await works("uninstalled and installed again");
    await uninstaller(true, "uninstall-delete");
    const gone = state();
    record("uninstalled with \"Delete the application data\": no files and no sign-in left", !gone.svc.there && !gone.users.customer.there && !tokens(), { service: gone.svc.there, customer: gone.users.customer.there, sign_ins: tokens() });
    // Without tether.exe nothing deletes the sign-in: the uninstaller must say so, and waits for the answer.
    await install("new");
    store();
    inVm("Remove-Item $exe -Force -ErrorAction Stop");
    let waits;
    await uninstaller(true, "uninstall-no-exe", async () => {
      await sleep(25000);
      run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot("uninstall-no-exe-message"));
      waits = there();
      vm("keys", "-Codes", "1C 9C");
    });
    record("uninstalled without tether.exe: a message about the sign-in, then the rest is removed", waits && tokens() === 2, { waits, sign_ins: tokens() });
  },

  async silent() {
    await wipe();
    tfa = null;
    await install("new");
    await installService();
    pw = next();
    await adminPassword(pw);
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
  if (!RDP) throw new Error("RDP is needed");
  const user = (...a) => {
    const out = run("vm-second-user.ps1", "-Action", ...a);
    if (!/^RESULT/m.test(out)) throw new Error(`vm-second-user ${a[0]}: ${hide(out).slice(-300)}`);
    return out.slice(out.indexOf("RESULT") + 6).trim();
  };
  const pass = user("setup").split(/\s/)[0];
  secrets.push(pass);
  const rdp = spawn(RDP.replace("<ip>", ip), { shell: true, stdio: ["pipe", "ignore", "ignore"] });
  try {
    inVm("$ErrorActionPreference = 'Stop'; Add-LocalGroupMember -SID S-1-5-32-544 -Member second");
    // Windows' default; the VM lets administrators through without a prompt.
    inVm("Set-ItemProperty HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System ConsentPromptBehaviorAdmin 5");
    rdp.stdin.write(`${pass}\n`);
    await until("the administrator's session", () => /second\s.*Active/.test(user("state")), 150000, 5000);
    await sleep(20000); // first sign-in: the profile is made
    rdp.stdin.end();
    rdp.kill();
    // On the VM's screen, where the keys for the prompt go. Only SYSTEM may do that without the password.
    inVm(String.raw`query user | Select-String '^\s*second\s' | ForEach-Object { if ("$_" -match '\s(\d+)\s+(Active|Disc)') {
      Register-ScheduledTask -TaskName con2 -User SYSTEM -Action (New-ScheduledTaskAction -Execute tscon.exe -Argument "$($Matches[1]) /dest:console") -Force | Out-Null
      Start-ScheduledTask con2; Start-Sleep 5; Unregister-ScheduledTask con2 -Confirm:$false } }`);
    await until("the administrator on the VM's screen", () => /second\s+console\s.*Active/.test(user("state")), 20000, 2000);
    onScreen = "second";
    await adminChanges();
  } finally {
    onScreen = "customer";
    rdp.kill();
    await appB?.close().catch(() => {});
    inVm("Close-Windows");
    user("stop");
  }
};
async function adminChanges() {
  inVm("Get-Process TetherQS -ErrorAction SilentlyContinue | Stop-Process -Force"); // the VM starts one at every sign-in, in front
  await until("the service", () => state().hosting, 60000, 2000);
  await openWindow();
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
}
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

const wanted = ["update", "code", "user", "service", "window", "uninstall", "silent", "admin"].filter((p) => !only || only.includes(p));
if (!NO_CHECKPOINT && !KEEP) vm("begin");
let saving = false;
try {
  ip = vm("start").split(/\s+/).pop();
  if (NO_CHECKPOINT && !KEEP) {
    // Fails while anything differs: this run would take that for the start state.
    const left = vm("restore", "-File", START_STATE);
    if (!/^nothing to undo/.test(left)) console.log(`the last run was interrupted; cleaned up now:\n${left}`);
    saving = true;
    console.log(vm("save", "-File", START_STATE));
  }
  setup();
  await wipe(); // what earlier versions left in this VM would count as leaked
  for (const p of wanted) {
    console.log(`--- ${p}`);
    try {
      await PARTS[p]();
    } catch (e) {
      record(`${p}: run`, false, { error: String(e.message).slice(0, 400), at: e.stack?.match(/vm-service-e2e\.mjs:(\d+)/g)?.slice(0, 4).map((x) => x.split(":")[1]) });
      try { run("vm-uac-key.ps1", "-Action", "shot", "-Out", shot(`${p}-failed`)); } catch {}
      if (e.setup) throw e;
    }
  }
} finally {
  await appB?.close().catch(() => {});
  if (NO_CHECKPOINT && !KEEP) {
    if (saving) try {
      const left = vm("restore", "-File", START_STATE);
      console.log(left);
      record("the VM is as before (services, programs, files, registry, firewall, users, credentials)", /^differences: 0\r?$/m.test(left));
    } catch (e) {
      record("the VM is as before", false, { error: e.message });
      console.log(hide(e.message));
    }
    console.log(vm("stop"));
  } else if (!KEEP) console.log(vm("end"));
  if (SHOTS !== TMP) rmSync(TMP, { recursive: true, force: true });
}
console.log(`${results.filter(Boolean).length}/${results.length} passed`);
process.exit(results.length && results.every(Boolean) ? 0 : 1);
