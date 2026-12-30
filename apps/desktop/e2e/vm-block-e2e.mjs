// End-to-end: Session options > Block remote mouse and keyboard, on the installed app in the test VM. Proven
// there: the PC's own mouse and keyboard and another program's input do nothing while blocked, the technician's
// mouse still works; all is back after unblock, after a reconnect and soon after the technician's program hangs or
// is gone; the menu says what the host does. Off until the host allows it.
//   node e2e/vm-block-e2e.mjs
// Env: TECH_EXE, NEW_SETUP (Tether_x.y.z_x64-setup.exe). Technician on an invisible desktop.
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { rmSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "playwright-core";
process.env.TETHER_LANG ??= "en"; // the texts looked for here

const { TECH_EXE: TECH, NEW_SETUP } = process.env;
if (!TECH || !NEW_SETUP) throw new Error("TECH_EXE and NEW_SETUP are needed");
const CDP_PORT = 9251;
const PW = `Aa1-${randomBytes(12).toString("hex")}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
const record = (name, ok, d) => (ok || failed++, console.log(`${ok ? "PASS" : "FAIL"}  ${name}${d ? `  ${JSON.stringify(d).slice(0, 300)}` : ""}`));
async function until(what, fn, timeout = 30000, every = 300) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const ps = (args, env = process.env) => execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...args], { encoding: "utf8", env });
const vm = (script, mark, ...a) => {
  const out = ps(["-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), script, "-Action", ...a]);
  const m = out.match(new RegExp(`^${mark} ?(.*)$`, "m"));
  if (!m) throw new Error(`${script} ${a[0]}: ${out.slice(-300)}`);
  return m[1].trim();
};
const host = (...a) => JSON.parse(vm("vm-host.ps1", "STATE", ...a));
/** What gets through on the host right now; the pointer before is returned. */
const input = (name, on) => {
  const i = JSON.parse(vm("vm-restart.ps1", "RESULT", "input"));
  record(`${name}: mouse, keyboard and other programs there ${on ? "do nothing" : "work"}`, [i.mouse, i.key, i.program].every((x) => x === !on), i);
  return i.at;
};
const both = async (name, shows, on) => (record(`${name}: shown as ${on ? "" : "not "}blocked`, await shows(on)), input(name, on));

/** The technician's program stands still: the connection stays, but nothing comes any more. */
const freeze = (pid, on) => ps(["-Command", `$t = Add-Type -PassThru -Name N${on ? 1 : 0} -MemberDefinition '[DllImport("ntdll.dll")] public static extern int Nt${on ? "Suspend" : "Resume"}Process(IntPtr h);'; exit $t::Nt${on ? "Suspend" : "Resume"}Process((Get-Process -Id ${pid}).Handle)`]);

/** A session with the open "Session options" menu; `use` gets the page and the block line. */
async function session(id, use, n = 0) {
  const env = { ...process.env, TETHER_PROFILE: `block-tech${n || ""}`, TETHER_E2E_PW: PW, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT + n}` };
  const pid = ps(["-File", join(import.meta.dirname, "hidden-run.ps1"), "-Exe", TECH, "-Args", `--connect ${id} --password-env TETHER_E2E_PW`], env).trim();
  let b;
  try {
    b = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT + n}`, { timeout: 5000 }), 120000);
    const v = await until("session window", () => b.contexts().flatMap((c) => c.pages()).find((p) => p.url().includes("/session/")), 40000);
    await until("first frame", () => v.evaluate(() => [...document.querySelectorAll("canvas")].some((c) => c.width > 300)), 60000);
    await v.evaluate(() => document.querySelector('[aria-label="Show toolbar"]')?.click());
    await v.getByRole("button", { name: "Pin toolbar" }).click();
    await v.getByRole("button", { name: "Session options" }).click();
    const line = v.getByRole("menuitemcheckbox", { name: /^Block remote mouse and keyboard/ });
    await line.waitFor({ timeout: 10000 });
    await use(v, line, (on) => until(`shown ${on}`, async () => (await line.getAttribute("aria-checked")) === String(on), 10000).then(() => true, () => false), pid);
  } finally {
    await b?.close().catch(() => {});
    ps(["-Command", `Stop-Process -Id ${pid} -Force -ErrorAction SilentlyContinue; exit 0`]);
    await sleep(3000);
  }
}

let mine = false;
// The computer is installed anew in each run: with a new key the known one of the last run would stop the technician.
for (const n of ["", 1]) rmSync(join(process.env.APPDATA, `Tether-block-tech${n}`, "config/peers"), { recursive: true, force: true });
try {
  if (host("state").version) throw new Error("Tether is already installed in the VM; uninstall it first");
  mine = true;
  host("install", "-Installer", NEW_SETUP);
  host("service");
  const { id } = host("password", "-Value", PW);
  input("before", false);
  await session(id, async (_, line) => record("not allowed on the host: greyed out, says so", (await line.isDisabled()) && /Turned off on the remote computer/.test(await line.innerText())));
  vm("vm-restart.ps1", "RESULT", "option", "-Value", "Y");
  await session(id, async (v, line, shows, pid) => {
    await line.click();
    await both("blocked", shows, true);
    await v.keyboard.press("Escape"); // the open menu takes the pointer
    const c = await v.evaluate(() => [...document.querySelectorAll("canvas")].sort((a, b) => b.width - a.width)[0].getBoundingClientRect().toJSON());
    const spots = [];
    for (const f of [0.4, 0.6]) {
      await v.mouse.move(c.x + c.width * f, c.y + c.height * f, { steps: 4 });
      await sleep(1000);
      spots.push(input("still blocked", true));
    }
    record("the technician's own mouse works while blocked", spots[0] !== spots[1], spots);
    await v.getByRole("button", { name: "Session options" }).click();
    const key = v.url().match(/session\/([0-9a-f]{32})/)[1];
    await v.evaluate((key) => window.__TAURI_INTERNALS__.invoke("session_reconnect", { key, forceRelay: false }), key);
    await sleep(10000);
    await both("after a reconnect", shows, false);
    await line.click();
    await both("blocked again", shows, true);
    await line.click();
    await both("unblocked", shows, false);
    await line.click();
    await shows(true);
    await session(id, async (_, line2) => {
      await both("a second technician ends the block", shows, false);
      await line.click();
      await sleep(2000);
      await both("and none can start while both are connected", shows, false);
      record("the second technician sees no block either", (await line2.getAttribute("aria-checked")) === "false");
    }, 1);
    // The second session's connection ends on the host a moment after its window.
    await until("blocked again alone", async () => (await line.click(), await shows(true)), 60000, 3000);
    freeze(pid, true);
    try {
      await sleep(7000); // the host waits 5 s for a sign of life
      input("the technician's program hangs", false);
    } finally {
      freeze(pid, false);
    }
    // On a slow PC it hung for longer than the host waits (30 s): the session is a new one then, its menu closed.
    await sleep(3000);
    if (!(await line.isVisible())) {
      await v.evaluate(() => document.querySelector('[aria-label="Show toolbar"]')?.click());
      await v.getByRole("button", { name: "Session options" }).click();
    }
    record("it goes on: shown as not blocked", await shows(false));
    await until("blocked once more", async () => (await line.click(), await shows(true)), 60000, 3000);
  });
  await sleep(4000); // without TCP the host only notices that nothing comes any more
  input("the session ended while blocked", false);
} catch (e) {
  record("run", false, { error: e.message });
} finally {
  // The uninstall keeps the settings: the next run would find it allowed.
  if (mine) try { vm("vm-restart.ps1", "RESULT", "option", "-Value", "N"); } finally { host("uninstall"); }
}
process.exit(failed ? 1 : 0);
