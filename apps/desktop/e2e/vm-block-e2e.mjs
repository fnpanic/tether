// End-to-end: Session options > Block remote mouse and keyboard, on the installed app in the test VM. Proven
// there: another program's mouse input is refused while blocked and works again after unblock, after the
// session ended and after a reconnect; the menu says what the host does. Off until the host allows it.
//   node e2e/vm-block-e2e.mjs
// Env: TECH_EXE, NEW_SETUP (Tether_x.y.z_x64-setup.exe). Technician on an invisible desktop.
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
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
const free = () => vm("vm-restart.ps1", "RESULT", "input") === "1";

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
    await use(v, line, (on) => until(`shown ${on}`, async () => (await line.getAttribute("aria-checked")) === String(on), 10000).then(() => true, () => false));
  } finally {
    await b?.close().catch(() => {});
    ps(["-Command", `Stop-Process -Id ${pid} -Force -ErrorAction SilentlyContinue; exit 0`]);
    await sleep(3000);
  }
}

let mine = false;
try {
  if (host("state").version) throw new Error("Tether is already installed in the VM; uninstall it first");
  mine = true;
  host("install", "-Installer", NEW_SETUP);
  host("service");
  const { id } = host("password", "-Value", PW);
  record("input works before", free());
  await session(id, async (_, line) => record("not allowed on the host: greyed out, says so", (await line.isDisabled()) && /Turned off on the remote computer/.test(await line.innerText())));
  vm("vm-restart.ps1", "RESULT", "option", "-Value", "Y");
  await session(id, async (v, line, shows) => {
    await line.click();
    record("blocked: shown, and other programs' input is refused", (await shows(true)) && !free());
    const key = v.url().match(/session\/([0-9a-f]{32})/)[1];
    await v.evaluate((key) => window.__TAURI_INTERNALS__.invoke("session_reconnect", { key, forceRelay: false }), key);
    await sleep(10000);
    record("after a reconnect: not blocked, and shown so", (await shows(false)) && free());
    await line.click();
    record("blocked again", (await shows(true)) && !free());
    await line.click();
    record("unblocked", (await shows(false)) && free());
    await line.click();
    await shows(true);
    await session(id, async (_, line2) => {
      record("a second technician ends the block, shown so", (await shows(false)) && free());
      await line.click();
      await sleep(2000);
      record("and none can start while both are connected", (await shows(false)) && (await line2.getAttribute("aria-checked")) === "false" && free());
    }, 1);
    // The second session's connection ends on the host a moment after its window.
    await until("blocked again alone", async () => (await line.click(), await shows(true)), 60000, 3000);
  });
  record("the session ended while blocked: input works", free());
} catch (e) {
  record("run", false, { error: e.message });
} finally {
  if (mine) host("uninstall");
}
process.exit(failed ? 1 : 0);
