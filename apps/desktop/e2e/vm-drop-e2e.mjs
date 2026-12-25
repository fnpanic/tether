// End-to-end: the network of the customer's PC fails in the middle of a session (the VM's network cable
// is unplugged). The technician sees "Reconnecting" and gets back in by itself, with no password and no Accept,
// although the one-time password has changed; Disconnect on TetherQS still ends the session for good.
// Technician app on this PC on an invisible desktop -> TetherQS in the Hyper-V VM.
//   node e2e/vm-drop-e2e.mjs        Env: TECH_EXE, VM_IP, QS_CDP (9334), DROP_S (15)
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { chromium } from "playwright-core";
process.env.TETHER_LANG ??= "en"; // the texts looked for here

const { TECH_EXE: TECH, VM_IP, QS_CDP = 9334, DROP_S = 15 } = process.env;
if (!TECH || !VM_IP) throw new Error("TECH_EXE and VM_IP are needed");
const CDP_PORT = 9247;
const OUT = resolve(import.meta.dirname, "../../../tools/bench/results/vm-drop-e2e.json");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const ps = (...a) => execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...a], { encoding: "utf8" });
const cable = (cmd) => ps("-Command", cmd === "out" ? "Disconnect-VMNetworkAdapter -VMName tether-bench" : "Connect-VMNetworkAdapter -VMName tether-bench -SwitchName 'Default Switch'");
const results = [];
const record = (name, ok, d = {}) => (results.push({ name, ok, ...d }), console.log(`${ok ? "PASS" : "FAIL"}  ${name}`, JSON.stringify(d)));
async function until(what, fn, timeout = 30000, every = 200) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const text = (p) => p.evaluate(() => document.body.innerText);
let qsB;
// Fresh each time: a devtools connection does not survive the unplugged cable.
async function quick() {
  await qsB?.close().catch(() => {});
  qsB = await until("TetherQS devtools", () => chromium.connectOverCDP(`http://${VM_IP}:${QS_CDP}`, { timeout: 5000 }), 60000, 1000);
  return qsB.contexts().flatMap((c) => c.pages())[0];
}
const status = (qs) => qs.locator('[data-testid="qs-status"]').innerText();
let pid;
try {
  let qs = await quick();
  await until("TetherQS ready", async () => (await status(qs)).includes("Ready"), 90000);
  const id = await until("the ID", async () => (await qs.locator('[data-testid="qs-id"]').innerText()).replace(/\s/g, "").match(/^\d{9,}$/)?.[0]);
  const pw = await until("one-time password", () => qs.locator('[data-testid="qs-password"]').getAttribute("data-password"), 20000);
  const env = { ...process.env, TETHER_PROFILE: "drop-tech", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}`, TETHER_E2E_PW: pw };
  pid = execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "hidden-run.ps1"), "-Exe", TECH, "-Args", `--connect ${id} --password-env TETHER_E2E_PW`], { env, encoding: "utf8" }).trim();
  const vB = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`, { timeout: 5000 }), 120000);
  const v = await until("session window", () => vB.contexts().flatMap((c) => c.pages()).find((p) => p.url().includes("/session/")), 40000);
  await until("first frame", () => v.evaluate(() => { const c = document.querySelector("canvas"); return !!c && c.width !== 300; }), 40000);
  await until("session active", async () => (await status(qs)).includes("Session active"));

  const t0 = Date.now();
  cable("out");
  const seen = await until("Reconnecting", async () => /Reconnecting/.test(await text(v)), 45000).then(() => Date.now() - t0, () => null);
  record("unplugged: the technician sees Reconnecting", seen != null, { ms: seen });
  await sleep(Math.max(0, DROP_S * 1000 - (Date.now() - t0)));
  const askedBefore = await v.locator("#pw").count();
  const t1 = Date.now();
  cable("in");
  let asked = askedBefore ? "password screen" : null;
  const back = await until("session back", async () => {
    if (await v.locator("#pw").count()) asked = "password screen";
    return !/Reconnecting|Connecting…/.test(await text(v)) && !asked;
  }, 90000).then(() => Date.now() - t1, () => null);
  qs = await quick();
  if (/wants to see and control/.test(await text(qs))) asked = "Accept on TetherQS";
  const active = await until("active on TetherQS", async () => (await status(qs)).includes("Session active"), 20000).catch(() => false);
  // Without a seen interruption "back" proves nothing.
  record("plugged in: back by itself, no password, no Accept", seen != null && back != null && !asked && !!active, { ms: back, asked, active: !!active });

  await qs.getByRole("button", { name: "Disconnect" }).click();
  await until("Ready", async () => (await status(qs)).includes("Ready"), 15000);
  await sleep(8000);
  record("Disconnect on TetherQS still ends it for good", (await status(qs)).includes("Ready") && !/wants to see/.test(await text(qs)));
} catch (e) {
  record("run", false, { error: e.message });
} finally {
  cable("in");
  if (pid) ps("-Command", `Stop-Process -Id ${pid} -Force -ErrorAction SilentlyContinue; exit 0`);
  writeFileSync(OUT, JSON.stringify({ when: new Date().toISOString(), results }, null, 2));
  console.log(`${results.filter((r) => r.ok).length}/${results.length} passed`);
  process.exit(results.every((r) => r.ok) ? 0 : 1);
}
