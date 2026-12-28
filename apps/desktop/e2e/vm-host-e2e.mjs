// The installed app as an unattended host in the VM: old version, silent update to the new one, sessions
// between both versions in both directions, uninstall. The technician runs here on an invisible desktop.
//   node e2e/vm-host-e2e.mjs
// Env: OLD_SETUP, NEW_SETUP (Tether_x.y.z_x64-setup.exe), OLD_EXE, TECH_EXE (tether.exe of both versions).
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { rmSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "playwright-core";
process.env.TETHER_LANG ??= "en"; // the texts looked for here

const { OLD_SETUP, NEW_SETUP, OLD_EXE, TECH_EXE: NEW_EXE } = process.env;
if (!OLD_SETUP || !NEW_SETUP || !OLD_EXE || !NEW_EXE) throw new Error("OLD_SETUP, NEW_SETUP, OLD_EXE and TECH_EXE are needed");
const CDP_PORT = 9249;
const PW = `Aa1-${randomBytes(12).toString("hex")}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
const record = (name, ok, d = {}) => (results.push({ name, ok, ...d }), console.log(`${ok ? "PASS" : "FAIL"}  ${name}`, JSON.stringify(d)));
const ps = (args, env = process.env) => execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...args], { encoding: "utf8", env });
function host(...a) {
  const out = ps(["-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), "vm-host.ps1", "-Action", ...a]);
  const m = out.match(/^STATE (.*)$/m);
  if (!m) throw new Error(`vm-host ${a[0]}: ${out.slice(-300)}`);
  return JSON.parse(m[1]);
}
async function until(what, fn, timeout = 30000, every = 300) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
/** Connects with the unattended password; ok = a picture without any question to the technician. */
async function connect(name, exe, id) {
  const env = { ...process.env, TETHER_PROFILE: "host-tech", TETHER_E2E_PW: PW, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` };
  const t0 = Date.now();
  const pid = ps(["-File", join(import.meta.dirname, "hidden-run.ps1"), "-Exe", exe, "-Args", `--connect ${id} --password-env TETHER_E2E_PW`], env).trim();
  let b;
  try {
    b = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`, { timeout: 5000 }), 120000);
    const v = await until("session window", () => b.contexts().flatMap((c) => c.pages()).find((p) => p.url().includes("/session/")), 40000);
    const text = () => v.evaluate(() => document.body.innerText);
    const frame = await until("first frame", () => v.evaluate(() => { const c = document.querySelector("canvas"); return !!c && c.width !== 300; }), 40000).catch(() => false);
    await sleep(3000);
    const t = await text();
    const alive = !/Reconnecting|Password required|Connecting…/.test(t);
    record(name, !!frame && alive, { ms: Date.now() - t0 - 3000, ...(frame && alive ? {} : { text: t.replace(/\s+/g, " ").slice(0, 250) }) });
  } catch (e) {
    record(name, false, { error: e.message });
  } finally {
    await b?.close().catch(() => {});
    ps(["-Command", `Stop-Process -Id ${pid} -Force -ErrorAction SilentlyContinue; exit 0`]);
    await sleep(2000);
  }
}
let mine = false;
// The computer is installed anew in each run: with a new key the known one of the last run would stop the technician.
rmSync(join(process.env.APPDATA, "Tether-host-tech/config/peers"), { recursive: true, force: true });
try {
  if (host("state").version) throw new Error("Tether is already installed in the VM; uninstall it first");
  mine = true;
  host("install", "-Installer", OLD_SETUP);
  host("service");
  const old = host("password", "-Value", PW);
  if (old.service !== "Running" || !/^\d{9,}$/.test(old.id)) throw new Error(`old version: ${JSON.stringify(old)}`);
  await connect(`new technician -> old host (${old.version})`, NEW_EXE, old.id);
  const now = host("install", "-Installer", NEW_SETUP);
  record("silent update over the old version: service runs, same ID", now.version !== old.version && now.service === "Running" && now.id === old.id, { from: old.version, to: now.version, service: now.service, same_id: now.id === old.id });
  await connect(`new technician -> updated host (${now.version}), password kept`, NEW_EXE, now.id);
  await connect(`old technician -> updated host (${now.version})`, OLD_EXE, now.id);
} catch (e) {
  record("run", false, { error: e.message });
} finally {
  if (mine) {
    const end = host("uninstall");
    record("silent uninstall removes the app and the service", !end.version && !end.service, end);
  }
  console.log(`${results.filter((r) => r.ok).length}/${results.length} passed`);
  process.exit(results.every((r) => r.ok) ? 0 : 1);
}
