// End-to-end: TetherQS opens once more after a restart from the session, only if the customer switched that
// on, and leaves no start entry behind (docs/quick-support.md). In the test VM, whose customer signs in by
// itself: agreed (back with the same ID, a new password, no entry), restarted once more (not back), not
// agreed (not back), and an entry whose restart never came (signed out and in: not back, no entry).
//   node e2e/vm-restart-e2e.mjs
// Env: TECH_EXE, VM_IP, QS_CDP. Technician on an invisible desktop. Restarts the VM twice.
import { execFileSync } from "node:child_process";
import { join, resolve } from "node:path";
import { chromium } from "playwright-core";
process.env.TETHER_LANG ??= "en"; // the texts looked for here

const TECH = process.env.TECH_EXE;
if (!TECH || !process.env.VM_IP) throw new Error("TECH_EXE and VM_IP are needed");
const CDP_PORT = 9250;
const QS = `http://${process.env.VM_IP}:${process.env.QS_CDP || 9334}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = (b) => b.contexts().flatMap((c) => c.pages());
let failed = 0;
const record = (name, ok, d) => (ok || failed++, console.log(`${ok ? "PASS" : "FAIL"}  ${name}${d ? `  ${JSON.stringify(d).slice(0, 300)}` : ""}`));
async function until(what, fn, timeout = 30000, every = 300) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const run = (script, ...a) => execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), script, ...a], { encoding: "utf8", timeout: 120000 });
const vm = (action) => {
  const out = run("vm-restart.ps1", "-Action", action);
  const m = out.match(/^RESULT ?(.*)$/m);
  if (!m) throw new Error(`vm-restart ${action}: ${out.slice(-300)}`);
  return m[1].trim();
};
const state = () => JSON.parse(vm("state"));
const killTech = () => execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -eq '${resolve(TECH)}' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`], { stdio: "ignore" });

/** The open TetherQS: its page, ID and one-time password. */
async function customer() {
  const b = await until("TetherQS in the VM", () => chromium.connectOverCDP(QS), 90000, 1000);
  const qs = await until("TetherQS page", () => pages(b).find((p) => !p.url().startsWith("devtools")));
  await until("TetherQS ready", async () => (await qs.locator('[data-testid="qs-status"]').innerText()).includes("Ready"), 120000, 1000);
  const id = (await qs.locator('[data-testid="qs-id"]').innerText()).replace(/\s/g, "");
  return { b, qs, id, pw: await qs.locator('[data-testid="qs-password"]').getAttribute("data-password") };
}

/** A session whose technician restarts the VM; the state once the customer is signed in again. */
async function restart({ b, qs, id, pw }, agree) {
  const before = state();
  killTech();
  const env = { ...process.env, TETHER_PROFILE: "restart-tech", TETHER_E2E_PW: pw, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` };
  execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", resolve(import.meta.dirname, "hidden-run.ps1"), "-Exe", TECH, "-Args", `--connect ${id} --password-env TETHER_E2E_PW`], { env, stdio: "ignore" });
  const t = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`), 60000);
  const v = await until("session window", () => pages(t).find((p) => p.url().includes("/session/")), 40000);
  await until("the session", async () => {
    const accept = qs.getByRole("button", { name: "Accept" });
    if (await accept.isVisible().catch(() => false)) await accept.click();
    return v.evaluate(() => [...document.querySelectorAll("canvas")].some((c) => c.width > 300));
  }, 60000);
  const sw = qs.getByRole("switch", { name: "Open TetherQS again after the restart" });
  record(`${agree ? "agreed" : "not agreed"}: the switch is there and off`, (await sw.getAttribute("aria-checked")) === "false");
  // The window is minimized in a session: a click in the page, not with the mouse.
  if (agree) await sw.evaluate((e) => e.click());
  if (agree) await until("the switch on", async () => (await sw.getAttribute("aria-checked")) === "true", 5000);
  record("no start entry before the restart", state().entries.length === 0);
  await v.evaluate(() => document.querySelector('[aria-label="Show toolbar"]')?.click());
  await v.getByRole("button", { name: "Remote actions" }).click();
  await v.getByRole("button", { name: /^Restart…/ }).click();
  await v.getByRole("button", { name: "Restart anyway" }).click();
  await sleep(5000);
  await t.close().catch(() => {});
  await b.close().catch(() => {});
  killTech();
  return signedInAgain((s) => s.boot > before.boot + 5);
}
async function signedInAgain(ok) {
  await until("the customer signed in again", () => { const s = state(); return s.signedin && ok(s); }, 300000, 5000);
  // Windows runs the start entries when it finds the time: measured 10 to 70 s after the sign-in.
  await until("the start entry used", () => !state().entries.length, 180000, 5000).catch(() => {});
  await sleep(30000);
  return state();
}

try {
  if (vm("prepare") !== "prepared") throw new Error("prepare");
  run("vm-uac-qs.ps1", "-Action", "restart");
  const first = await customer();
  let s = await restart(first, true);
  record("agreed: TetherQS is open again and no start entry is left", s.runs && s.entries.length === 0, s);
  const again = await customer();
  record("with the same ID and a new password", again.id === first.id && !!again.pw && again.pw !== first.pw, { same_id: again.id === first.id, new_password: again.pw !== first.pw });
  s = await restart(again, false);
  record("not agreed: TetherQS stays closed, no start entry", !s.runs && s.entries.length === 0, s);
  vm("signout");
  await sleep(10000);
  s = await signedInAgain(() => true);
  record("a restart that never came: signing out and in opens nothing, no start entry", !s.runs && s.entries.length === 0, s);
} catch (e) {
  record("run", false, { error: e.message });
} finally {
  killTech();
  try {
    vm("restore");
    run("vm-uac-qs.ps1", "-Action", "restart");
  } catch (e) { console.log(e.message.slice(0, 300)); }
}
process.exit(failed ? 1 : 0);
