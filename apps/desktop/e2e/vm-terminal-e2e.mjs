// The terminal (SECURITY.md, "Terminal") on an installed Windows service in the test VM, opened by the real program on
// this PC's hidden desktop, typed into with keys. Refused with neither or one of its two switches; with both it is the
// signed-in user without elevation, also at the lock screen; SYSTEM only with a Windows administrator's name and
// password, not with a wrong one or somebody else's, also with nobody signed in. Two people signed in: the one who sees
// the card. A signed-in user whose programs all have full rights, and Tether without its service: refused. End session,
// the window, a pulled cable, the right and the policy leave no shell and no program in it. Start, end, person and account
// are at the relay.
//   node e2e/vm-terminal-e2e.mjs [switches,account,ends,full,locked,logon,two,elevated,noservice]
// Env: NEW_SETUP and TECH_EXE (its tether.exe), debug builds, KEYS, TEST_INDEX, BIN as for invite-real-e2e.mjs; RDP as for
// vm-service-e2e.mjs; START_STATE and how the VM and the relay are used: see vm-programs.mjs. Takes about 25 minutes.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { adminCall, app, call, check, close, installHost, inVm, ip, nobodySignedIn, noListener, only, open, openWindow, pagesOf, policy, prepareHost, ps, put, PW, redial, removeAll, run, runSetup, says, sleep, startRelay, test, toLogonScreen, until, vm, WAYS, work } from "./vm-programs.mjs";

const { NEW_SETUP, TECH_EXE, KEYS, TEST_INDEX, RDP } = process.env;
if (![NEW_SETUP, TECH_EXE, TEST_INDEX, RDP].every(Boolean)) throw new Error("NEW_SETUP, TECH_EXE, TEST_INDEX and RDP are needed");
const PARTS = ["switches", "account", "ends", "full", "locked", "logon", "two", "elevated", "noservice"];
const parts = process.argv[2]?.split(",") ?? PARTS;
if (!parts.every((p) => PARTS.includes(p))) throw new Error(`the parts are ${PARTS}`);
const ADMIN = "bench", ADMIN_PW = JSON.parse(readFileSync("C:/vms/payload/bench.json", "utf8").replace(/^\ufeff/, "")).password;
const RULES = { "permission.clipboard": { state: "off" }, "permission.control": { state: "off" }, "permission.audio": { state: "off" }, "network.direct": { state: "locked", value: "auto" }, "policy.fast-apply": { state: "locked", value: "Y" }, "security.verification-method": { state: "locked", value: "both" } };
const SYSTEM = "S-1-5-18", CLOSED = "The command line was closed.", LOST = "The connection was lost and the command line was closed.";
const REFUSED = "This computer does not allow a terminal.", RIGHT = "You may not open a terminal on this computer.", NOBODY = "Nobody is signed in on this computer.";
const LOGIN = "Windows did not accept this name and password, or the account is not an administrator.", ELEVATED = "Who is signed in there has full administrator rights.";
const line = (s) => s.replace(/\s+/g, " ").trim().slice(-300);
let T, V, keys, list = 0, rules = 1;

/** Both switches as given, and the service uses them. */
async function switches(right, allowed) {
  const staff = keys.map((key, i) => ({ key, name: i ? "Ben Carr" : "Anna Berg", scope: ["*"], terminal: right }));
  writeFileSync(join(work, "draft.json"), JSON.stringify({ serial: ++list, issued_at: 1, org: "Example IT", staff, rules: [{ profile: "technician", groups: ["*"], mode: "off" }] }));
  await put("/api/admin/access", (await run(TEST_INDEX, ["access", KEYS, join(work, "draft.json")])).stdout.trim());
  await policy(++rules, {}, allowed ? { ...RULES, "permission.terminal": { state: "locked", value: "Y" } } : RULES);
}
async function arrived() {
  await T.ipc("policy_refresh");
  await until("list and policy at the service", async () => {
    const [l, p] = JSON.parse(await inVm(`$n = foreach ($f in 'access', 'policy') { $p = (Get-Content "$config\\$f.json" -Raw | ConvertFrom-Json).payload; ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($p)) | ConvertFrom-Json).serial }; ConvertTo-Json @($n) -Compress`));
    return l === list && p === rules;
  }, 200000, 3000);
}
const allow = async (right, allowed) => (await switches(right, allowed), await arrived());

// ---- the terminal's window ----
/** What the shell has printed. */
const printed = (p) => p.evaluate(() => document.querySelector(".xterm-rows")?.innerText.replaceAll("\u00a0", " ") ?? "");
const isOpen = (p) => p.getByTestId("term-account").isVisible().then(async (v) => v && !/was closed/.test(await says(p)));
/** The words of a terminal that does not open; in a window that had a shell they stand above its output. */
const answer = (p) => until("an answer", () => p.locator("[role=alert], [role=status]:has(button)").innerText({ timeout: 500 }), 60000).catch(() => says(p));
/** A terminal's window once it asks for nothing more: open, or with the reason why not. Tether's password is typed once. */
async function terminal(t = T, host = V) {
  const p = await open(t, host, "terminal");
  await until("the shell or a reason", async () => {
    const pw = p.getByLabel("Password", { exact: true });
    if (await pw.isVisible()) {
      await p.getByRole("checkbox").check();
      await pw.fill(PW);
      await pw.press("Enter");
      await sleep(1000);
    }
    return (await isOpen(p)) || (await p.getByRole("alert").isVisible());
  }, 90000);
  return p;
}
async function type(p, command) {
  await p.locator("[data-testid=term] textarea").first().focus();
  await p.keyboard.type(command);
  await p.keyboard.press("Enter");
}
/** Who the shell is: "name", SID, an elevated administrator, its process. */
async function who(p) {
  await type(p, `$i = [Security.Principal.WindowsIdentity]::GetCurrent(); "<$(whoami)|$($i.User)|$(([Security.Principal.WindowsPrincipal]$i).IsInRole(544))|$PID>"`);
  const m = await until("the shell's answer", async () => (await printed(p)).replace(/\n/g, "").match(/<([^|<>$"]+)\|(S-[\d-]+)\|(True|False)\|(\d+)>/), 60000).catch(async (e) => [null, e.message, "", "", await printed(p)]);
  return { name: m[1], sid: m[2], elevated: m[3] === "True", pid: m[4], text: m.slice(1, 5).join(" ") };
}
/** A program in the shell that never ends by itself. */
async function busy(p) {
  await type(p, "ping -n 99999 127.0.0.77");
  await until("the program in the shell", async () => (await printed(p)).match(/(bytes|Bytes)=32/), 30000);
}
/** Shells, their helper and the program from `busy` that still run in the VM. */
const left = (...pids) => inVm(`(Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -in @(${pids.join(",")}) -or $_.CommandLine -match '127\\.0\\.0\\.77|terminal-helper' -or ($_.Name -match '^(powershell|pwsh|cmd)' -and $_.ParentProcessId -in @(Get-Tether '--server').ProcessId -and $_.CommandLine -notmatch 'findstr') } | ForEach-Object { "$($_.ProcessId) $($_.Name)" }) -join ', '`);
const gone = async (what, limit, ...pids) => {
  const t = Date.now(), over = await until("no shell", async () => (await left(...pids)) === "", limit * 1000, 1000).catch(() => false);
  check(`${what}: no shell and no program of it is left`, over, over ? `after ${Math.round((Date.now() - t) / 1000)} s` : await left(...pids));
};
/** Signs in with a Windows account in the window that asks for full rights. */
async function windowsLogin(p, user, password) {
  await p.getByLabel("Windows user name").fill(user);
  await p.getByLabel("Windows password").fill(password);
  await p.getByRole("button", { name: "Connect", exact: true }).click();
}
/** From an open terminal or a refusal to the form for the Windows login. */
async function askFull(p) {
  const running = await isOpen(p), button = p.getByRole("button", { name: "Open with full rights", exact: true });
  await button.first().click();
  if (running) await button.last().click(); // the question that the open one is closed
  await p.getByLabel("Windows user name").waitFor({ timeout: 60000 });
}
async function opensFull(p, what) {
  await askFull(p);
  await windowsLogin(p, ADMIN, ADMIN_PW);
  await until("the shell with full rights", async () => (await isOpen(p)) || (await p.getByRole("alert").isVisible()), 60000).catch(() => {});
  const w = await who(p);
  check(`${what}: with a Windows administrator's name and password the shell is SYSTEM`, w.sid === SYSTEM && (await says(p)).includes("Full rights (SYSTEM)"), w.sid ? w.text : `${w.text} ${line(await says(p))}`);
  return w;
}

// ---- the computer ----
let cm;
/** The connection window at the computer. */
async function card() {
  await cm?.close().catch(() => {});
  cm = await chromium.connectOverCDP(`http://${ip}:9237`, { timeout: 5000 });
  return pagesOf(cm).find((x) => x.url().includes("/cm"));
}
/** Whose connection window it is: the user of the Windows session. */
const cardOf = () => inVm("(Get-Tether '--cm' | ForEach-Object { (Invoke-CimMethod -InputObject $_ -MethodName GetOwner).User }) -join ','");
const user = async (...a) => {
  const out = await ps(["-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), "vm-second-user.ps1", "-Action", ...a]);
  if (!/^RESULT/m.test(out)) throw new Error(`vm-second-user ${a[0]}: ${out.slice(-300)}`);
  return out.slice(out.indexOf("RESULT") + 6).trim();
};
/** The user "second", signed in over Remote Desktop; the first one stays signed in, without a screen. */
async function signSecondIn() {
  const password = (await user("setup")).split(/\s/)[0];
  const rdp = spawn(RDP.replace("<ip>", ip), { shell: true, stdio: ["pipe", "ignore", "ignore"] });
  rdp.stdin.write(`${password}\n`);
  await until("the second user's session", async () => /second\s.*Active/.test(await user("state")), 150000, 5000);
  await sleep(20000); // first sign-in: the profile is made
  return { password, rdp };
}
const audit = async (host = V) => (await (await adminCall("GET", `/api/admin/audit?limit=200&device=${host.id}`)).json()).filter((r) => r.nonce).reverse();
/** The newest login of a terminal at the relay, and whether its end is there too. */
async function recorded(what, account, person = "Anna Berg") {
  const got = await until("the record", async () => {
    const all = await audit(), login = all.filter((r) => r.conn_type === "terminal" && r.account).at(-1);
    const of = (action) => all.some((r) => r.conn_id === login.conn_id && r.action === action);
    return login?.account === account && of("connect") && of("disconnect") && login;
  }, 60000, 2000).catch(async () => (await audit()).slice(-4));
  check(`${what}: start, end, person and account (${account}) are at the relay`, got.account === account && JSON.stringify(got).includes(person), JSON.stringify(got));
}

const RUN = {
  async switches() {
    for (const [what, right, allowed, words] of [["neither switch", false, false, RIGHT], ["only the policy", false, true, RIGHT], ["only the person's right", true, false, REFUSED]]) {
      // The first round is a computer without any list: nothing was ever published.
      if (right || allowed) await allow(right, allowed);
      const p = await open(T, V, "terminal"), said = await answer(p);
      await sleep(2000);
      check(`${what}: refused before a password`, [words, REFUSED, RIGHT].some((w) => said.includes(w)) && !(await p.locator("input").count()), line(said));
      check(`${what}: nobody is asked, no shell is started`, !(await cardOf()) && !(await left()), `${await cardOf()} ${await left()}`);
      await close(T);
    }
  },

  async account() {
    await allow(true, true);
    for (const way of Object.keys(WAYS)) {
      await only(way);
      const p = await terminal(), w = await who(p);
      check(`both switches, ${way}: the shell is the signed-in user, without elevation`, /\\customer$/i.test(w.name) && !w.elevated && (await says(p)).includes("Signed-in user"), w.sid ? w.text : `${w.text} ${line(await says(p))}`);
      const c = await until("the connection window", card, 30000, 1000), text = await until("its line", async () => (await c.getByTestId("cm-terminal").innerText({ timeout: 1000 })), 15000).catch(() => says(c));
      check(`both switches, ${way}: the user's window names the command line and the person`, text.includes("A command line is open under your account.") && (await says(c)).includes("Anna Berg"), line(text));
      await busy(p);
      await close(T);
      await gone(`${way}, the technician closes the window`, 20, w.pid);
      await recorded(way, "user");
    }
    await only("LAN");
  },

  async ends() {
    await allow(true, true);
    const start = async () => { const p = await terminal(), w = await who(p); await busy(p); return [p, w.pid]; };
    let [p, pid] = await start();
    await (await until("the connection window", card, 30000, 1000)).getByRole("button", { name: "End session" }).click();
    await gone("End session", 10, pid);
    check("End session: the technician reads that it was closed", await until("the words", async () => (await says(p)).includes("command line was closed"), 20000).catch(() => false), line(await says(p)));
    await close(T);

    for (const [what, right, allowed] of [["the right is taken away", false, true], ["the policy is switched off", true, false]]) {
      [p, pid] = await start();
      await switches(right, allowed);
      await gone(what, 90, pid);
      const words = await until("the words", async () => { const x = await says(p); return x.includes(CLOSED) && x; }, 20000).catch(() => says(p));
      check(`${what}: the technician reads why`, words.includes(CLOSED) && words.includes("not allowed any more"), line(words));
      await close(T);
      await allow(true, true);
    }

    [p, pid] = await start();
    const cable = (to) => ps(["-Command", to ? "Connect-VMNetworkAdapter -VMName tether-bench -SwitchName 'Default Switch'" : "Disconnect-VMNetworkAdapter -VMName tether-bench"]);
    await cable(false);
    try {
      await gone("the cable is pulled", 90, pid);
      const words = await until("the words", async () => { const x = await says(p); return x.includes(LOST) && x; }, 60000).catch(() => says(p));
      check("the cable is pulled: the technician reads that programs were ended", words.includes(LOST), line(words));
      await sleep(5000);
      check("the cable is pulled: what the shell printed stays readable, nothing reconnects", /=32/.test(await printed(p)) && !(await isOpen(p)));
    } finally { await cable(true); }
    await until("the network again", () => fetch(`http://${ip}:9237`).then(() => true, (e) => /ECONNREFUSED|ECONNRESET|other side/.test(String(e.cause)) || null), 90000, 2000);
    redial();
    await sleep(15000);
    await p.getByRole("button", { name: "Open a new one" }).click();
    await until("a new shell", () => isOpen(p), 90000, 1000).catch(() => {});
    const w = await who(p);
    check("plugged in: Open a new one gives a new shell", w.pid && w.pid !== pid && /\\customer$/i.test(w.name), w.text);
    await close(T);
    await gone("(closed)", 20, w.pid);
  },

  async full() {
    await allow(true, true);
    const p = await terminal(), first = await who(p);
    const w = await opensFull(p, "signed in");
    check("signed in: the shell of the user is gone", !(await left(first.pid)).includes(first.pid), await left(first.pid));
    const c = await until("the connection window", card, 30000, 1000), text = await until("its line", () => c.getByTestId("cm-terminal").innerText({ timeout: 1000 }), 15000).catch(() => says(c));
    check("signed in: the user's window names the full rights", text.includes("A command line is open with full administrator rights."), line(text));
    await busy(p);
    await c.getByRole("button", { name: "End session" }).click();
    await gone("full rights, End session", 10, w.pid);
    await recorded("full rights", "system");
    await close(T);
    const q = await terminal();
    await askFull(q);
    await windowsLogin(q, ADMIN, `wrong-${randomBytes(4).toString("hex")}`);
    const said = await answer(q);
    check("a wrong Windows password: refused, no shell", said.includes(LOGIN) && !(await left()), line(said));
    await close(T);
    // As somebody else might try it: the account of Windows itself, without a password.
    const r = await terminal();
    await askFull(r);
    await windowsLogin(r, "SYSTEM", "x");
    const no = await answer(r);
    check("the name SYSTEM: refused, no shell", no.includes(LOGIN) && !(await left()), line(no));
    await close(T);
  },

  async locked() {
    await allow(true, true);
    await inVm("rundll32.exe user32.dll,LockWorkStation; Start-Sleep 5; 'locked'", "user", "-User", "customer");
    const isLocked = async () => (await inVm("\"$([bool](Get-Process LogonUI -ErrorAction SilentlyContinue)) $([bool](Get-Process explorer -ErrorAction SilentlyContinue))\"")) === "True True";
    check("(the screen is locked)", await isLocked());
    const p = await terminal(), w = await who(p);
    check("locked screen: the shell is the signed-in user", /\\customer$/i.test(w.name) && !w.elevated && (await isLocked()), w.sid ? w.text : `${w.text} ${line(await says(p))}`);
    await close(T);
    await gone("locked screen, closed", 20, w.pid);
    await vm("restart");
    redial();
  },

  async logon() {
    await allow(true, true);
    await toLogonScreen();
    const p = await terminal(), said = await answer(p);
    check("nobody signed in: refused, with the way in", said.includes(NOBODY) && !(await left()), line(said));
    const w = await opensFull(p, "nobody signed in");
    check("nobody signed in: still nobody", await nobodySignedIn());
    await busy(p);
    await close(T);
    await gone("nobody signed in, closed", 20, w.pid);
    await recorded("nobody signed in", "system");
    await vm("restart");
    redial();
  },

  async two() {
    await allow(true, true);
    const { password, rdp } = await signSecondIn();
    try {
      let p = await terminal(), w = await who(p), owner = await cardOf();
      check("two people signed in, the second by Remote Desktop: the shell belongs to the one with the card", owner === "second" && /\\second$/i.test(w.name) && !w.elevated, `card ${owner}; ${w.text}`);
      await askFull(p);
      await windowsLogin(p, "second", password);
      const said = await answer(p);
      check("the right password of somebody who is no administrator: refused, no shell", said.includes(LOGIN) && !(await left(w.pid)), line(said));
      await close(T);
      // The first one at the screen again, the second still signed in, its Remote Desktop ended over there: ending the
      // client here ends only the shell around it. Only SYSTEM may take the screen without the password.
      await inVm(String.raw`query user | Select-String '^\s*second\s' | ForEach-Object { if ("$_" -match '\s(\d+)\s+Active') { tsdiscon $Matches[1] } }; Start-Sleep 3; query user | Select-String '^\s*customer\s' | ForEach-Object { if ("$_" -match '\s(\d+)\s+Disc') {
        Register-ScheduledTask -TaskName con1 -User SYSTEM -Action (New-ScheduledTaskAction -Execute tscon.exe -Argument "$($Matches[1]) /dest:console") -Force | Out-Null
        Start-ScheduledTask con1; Start-Sleep 5; Unregister-ScheduledTask con1 -Confirm:$false } }`);
      await until("both signed in, the first at the screen", async () => { const s = await user("state"); return /customer\s+console\s.*Active/.test(s) && /second\s.*Disc/.test(s); }, 30000, 3000);
      await sleep(15000); // the service moves to that session
      p = await terminal();
      w = await who(p);
      owner = await cardOf();
      check("the first one at the screen, the second signed in without one: the shell belongs to the one with the card", owner === "customer" && /\\customer$/i.test(w.name), `card ${owner}; ${w.text}`);
      await close(T);
      await gone("two people, closed", 20, w.pid);
    } finally {
      rdp.kill();
      await user("stop");
    }
  },

  async elevated() {
    await allow(true, true);
    const uac = (on) => inVm(`Set-ItemProperty HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System EnableLUA ${on}`);
    await uac(0);
    let rdp;
    try {
      await vm("restart");
      redial();
      await user("setup");
      await inVm("Add-LocalGroupMember -SID S-1-5-32-544 -Member second");
      ({ rdp } = await signSecondIn());
      const p = await terminal(), said = await answer(p);
      check("UAC off, an administrator signed in: no shell without the Windows login", (await cardOf()) !== "customer" && said.includes(ELEVATED) && !(await left()), `${line(said)} ${await left()}`);
      const w = await opensFull(p, "UAC off");
      await close(T);
      await gone("UAC off, closed", 20, w.pid);
    } finally {
      rdp?.kill();
      await user("stop");
      await uac(1);
      await vm("restart");
      redial();
    }
  },

  /** The window hosts by itself; a technician who has never seen the computer, whose key is another one now. */
  async noservice(other) {
    await allow(true, true);
    await removeAll();
    await runSetup();
    const w = await openWindow(), host = { id: "" };
    await until("the window to host with the policy", async () => { const s = await call(w, "status"); host.id = s.id; return s.status === 1 && s.key_confirmed && (await call(w, "policy_refresh")).serial === rules; }, 120000, 1000);
    check("(no service)", (await inVm("[bool](Get-Service Tether -ErrorAction SilentlyContinue)")) === "False");
    const p = await open(other, host, "terminal"), said = await answer(p);
    await sleep(2000);
    const shells = await inVm("$t = @(Get-CimInstance Win32_Process -Filter \"Name='tether.exe'\"); (Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'terminal-helper' -or ($_.Name -match '^(powershell|pwsh)' -and $_.ParentProcessId -in $t.ProcessId) } | ForEach-Object Name) -join ','");
    check("installed without the service, both switches: refused before a password, no shell", said.includes(REFUSED) && !(await p.locator("input").count()) && !shells, `${line(said)} ${shells}`);
    await close(other);
  },
};

await test(async () => {
  await startRelay();
  await policy(1, {});
  T = await app(TECH_EXE, "tech");
  const other = await app(TECH_EXE, "other");
  await noListener();
  await prepareHost();
  V = await installHost();
  keys = [];
  for (const t of [T, other]) keys.push((await t.ipc("team_identity")).key);
  await only("LAN");
  for (const part of parts) {
    console.log(`--- ${part}`);
    await RUN[part](other).catch(async (e) => {
      check(`${part}: got to its end`, false, String(e.stack ?? e));
      await close(T).catch(() => {});
    });
  }
});
