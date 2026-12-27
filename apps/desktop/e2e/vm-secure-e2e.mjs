// End-to-end: "Type clipboard text" where a person would sign in: a browser field, the password field
// of an administrator prompt (UAC) and the lock screen of the test VM. Proven by the result there: the
// text in the page, the elevated program running, the user signed in. The text goes through
// session_type_text, so the clipboard of this PC is not touched; the VM's password is never printed.
//   node e2e/vm-secure-e2e.mjs
// Env: TECH_EXE, VM_IP, QS_CDP, SHOTS (folder for pictures). Technician on an invisible desktop.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { chromium } from "playwright-core";
process.env.TETHER_LANG ??= "en"; // the texts looked for here

const TECH = process.env.TECH_EXE;
if (!TECH || !process.env.VM_IP) throw new Error("TECH_EXE and VM_IP are needed");
const CDP_PORT = 9248;
const PW = JSON.parse(readFileSync("C:\\vms\\payload\\bench.json", "utf8").replace(/^\ufeff/, "")).password;
const HIDDEN = resolve(import.meta.dirname, "hidden-run.ps1");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = (b) => b.contexts().flatMap((c) => c.pages());
const ipc = (p, cmd, args = {}) => p.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
let failed = 0;
const hide = (s) => String(s).replaceAll(PW, "***").slice(0, 300);
const record = (name, ok, d) => (ok || failed++, console.log(`${ok ? "PASS" : "FAIL"}  ${name}${d ? `  ${hide(JSON.stringify(d))}` : ""}`));
async function until(what, fn, timeout = 30000, every = 300) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const run = (script, ...a) => execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), script, ...a], { encoding: "utf8" });
const vm = (action) => {
  const out = run("vm-secure.ps1", "-Action", action);
  const m = out.match(/^RESULT ?(.*)$/m);
  if (!m) throw new Error(`vm-secure ${action}: ${out.slice(-300)}`);
  return m[1].trim();
};
const killTech = () => execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -eq '${resolve(TECH)}' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`], { stdio: "ignore" });
const TEXT = "Aa Zz Yy 0189 @\\{}[]|~€ ^`´ äöüß ÄÖÜ é !\"§$%&/()=?+*#-_<>,;.: ñ ø";

let b;
try {
  run("vm-uac-qs.ps1", "-Action", "restart"); // without admin access again
  const qsB = await until("TetherQS in the VM", () => chromium.connectOverCDP(`http://${process.env.VM_IP}:${process.env.QS_CDP || 9334}`), 60000, 1000);
  const qs = await until("TetherQS page", () => pages(qsB).find((p) => !p.url().startsWith("devtools")));
  await until("TetherQS ready", async () => (await qs.locator('[data-testid="qs-status"]').innerText()).includes("Ready"), 90000, 1000);
  const id = (await qs.locator('[data-testid="qs-id"]').innerText()).replace(/\s/g, "");
  const pw = await qs.locator('[data-testid="qs-password"]').getAttribute("data-password");
  killTech();
  const env = { ...process.env, TETHER_PROFILE: "secure-tech", TETHER_E2E_PW: pw, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` };
  execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", HIDDEN, "-Exe", TECH, "-Args", `--connect ${id} --password-env TETHER_E2E_PW`], { env, stdio: "ignore" });
  b = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`), 60000);
  const v = await until("session window", () => pages(b).find((p) => p.url().includes("/session/")), 40000);
  const key = v.url().match(/session\/([0-9a-f]{32})/)[1];
  // The page has several canvases; an unused one is 0 or 300 wide.
  const width = () => v.evaluate(() => Math.max(0, ...[...document.querySelectorAll("canvas")].map((c) => c.width).filter((w) => w > 300)));
  await until("first frame", async () => {
    const accept = qs.getByRole("button", { name: "Accept" });
    if (await accept.isVisible().catch(() => false)) await accept.click();
    return width();
  }, 60000);
  // A real click on the picture (fractions of it): the window converts to the remote resolution.
  const click = async (fx = 0.5, fy = 0.35) => {
    const r = await v.evaluate(() => {
      const c = [...document.querySelectorAll("canvas")].sort((a, b) => b.width - a.width)[0].getBoundingClientRect();
      return { x: c.x, y: c.y, w: c.width, h: c.height };
    });
    await v.mouse.move(r.x + r.w * fx, r.y + r.h * fy);
    await sleep(400);
    await v.mouse.down();
    await sleep(120);
    await v.mouse.up();
  };
  const type = (text) => ipc(v, "session_type_text", { key, text });
  const shot = (n) => process.env.SHOTS && v.screenshot({ path: join(process.env.SHOTS, `${n}.png`) });
  const state = (what, re, ms = 20000) => until(what, () => re.test(vm("state")), ms, 1000);

  vm("browser");
  await sleep(3000);
  await click();
  await type(TEXT);
  let got = "";
  await until("the text in the page", () => (got = Buffer.from(vm("read"), "base64").toString("utf8")) === TEXT, 15000, 1500).catch(() => {});
  await shot("browser");
  record("browser field: every character", got === TEXT, got === TEXT ? undefined : { want: TEXT, got });

  await v.evaluate(() => document.querySelector('[aria-label="Show toolbar"]')?.click());
  await v.getByRole("button", { name: "Remote actions" }).click();
  await v.getByRole("button", { name: /Request admin access/ }).click();
  await state("the prompt of the request", /consent=True/, 40000);
  await sleep(2000);
  run("vm-uac-key.ps1", "-Action", "yes", "-Out", join(process.env.TEMP, "vm-secure.png"));
  await until("admin access", async () => (await ipc(qs, "state")).elevated, 30000, 1000);

  const prompt = async () => {
    run("vm-uac-qs.ps1", "-Action", "trigger");
    await state("the second prompt", /consent=True/, 40000);
    await sleep(4000);
  };
  await prompt();
  await shot("uac");
  // "No": Windows opens the prompt at one of two heights; the click for the lower one misses the higher one.
  const clickNo = async () => {
    for (const y of [0.785, 0.7235]) {
      await click(0.555, y);
      if (await state("the prompt closed", /consent=False admincmd=False/, 10000).catch(() => false)) return y;
    }
  };
  const no = await clickNo();
  record("administrator prompt: No clicked with the mouse", !!no);
  if (no) await prompt();
  await type(PW);
  await sleep(1000);
  await type("\n\n");
  const uac = await state("the elevated program", /consent=False admincmd=True/).catch(() => false);
  record("administrator prompt: password typed, the program runs as administrator", !!uac, uac ? undefined : { state: vm("state") });
  if (!uac) run("vm-uac-key.ps1", "-Action", "no", "-Out", join(process.env.TEMP, "vm-secure.png"));

  vm("lock");
  await state("the lock screen", /locked=True/);
  await sleep(3000);
  await click(); // lifts the curtain
  await sleep(2500);
  // The automatic sign-in's own password is not known here: the VM's administrator signs in instead.
  await click(0.045, 0.947); // the second name at the bottom left
  await sleep(3000);
  await shot("lock");
  await type(PW);
  await sleep(1000);
  await type("\n\n");
  const open = await state("the user signed in", /bench=True/, 90000).catch(() => false);
  await shot("unlocked");
  record("lock screen: another user chosen, password typed, signed in", !!open, open ? undefined : { state: vm("state") });
} catch (e) {
  record("run", false, { error: e.message });
} finally {
  await b?.close().catch(() => {});
  killTech();
  try {
    if (!/restart=True/.test(vm("stop"))) run("vm-uac-qs.ps1", "-Action", "restart");
    else await sleep(20000), await until("the VM again", () => fetch(`http://${process.env.VM_IP}:${process.env.QS_CDP || 9334}/json`).then((r) => r.ok), 240000, 3000);
  } catch (e) { console.log(hide(e.message)); }
}
process.exit(failed ? 1 : 0);
