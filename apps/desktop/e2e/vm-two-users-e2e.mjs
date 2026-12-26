// End-to-end: two Windows users signed in to the test VM, each with their own TetherQS (docs/quick-support.md
// "Several users on one PC"). The second one starts with the ID both stored up to 0.7.0 and must move to its own.
//   TECH_EXE=<tether.exe> VM_IP=<address> RDP="<command>" node e2e/vm-two-users-e2e.mjs
// RDP signs the second user in without a window here: a command that gets the password on standard input and
// runs until it is ended, for example xfreerdp under xvfb-run in WSL. The technician runs on an invisible desktop.
import { execFileSync, spawn } from "node:child_process";
import { join, resolve } from "node:path";
import { chromium } from "playwright-core";

const { TECH_EXE: TECH, VM_IP, RDP } = process.env;
if (!TECH || !VM_IP || !RDP) throw new Error("TECH_EXE, VM_IP and RDP are needed");
const CDP_PORT = 9248;
const HERE = import.meta.dirname;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = (b) => b.contexts().flatMap((c) => c.pages());
let failed = 0;
const record = (name, ok, d) => (ok || failed++, console.log(`${ok ? "PASS" : "FAIL"}  ${name}${d ? `  ${JSON.stringify(d)}` : ""}`));
async function until(what, fn, timeout = 30000, every = 500) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const vm = (...a) => {
  const out = execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(HERE, "../../../tools/vm/vm-run.ps1"), "vm-second-user.ps1", ...a], { encoding: "utf8" });
  if (!/^RESULT/m.test(out)) throw new Error(`vm-second-user ${a.join(" ")}: ${out.slice(-300)}`);
  return out.slice(out.indexOf("RESULT") + 6).trim();
};
const killTech = () => execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -eq '${resolve(TECH)}' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`], { stdio: "ignore" });
async function qs(port) {
  const b = await until(`TetherQS on ${port}`, () => chromium.connectOverCDP(`http://${VM_IP}:${port}`), 120000, 2000);
  const p = await until("its page", () => pages(b).find((x) => !x.url().startsWith("devtools")));
  const state = () => p.evaluate(() => window.__TAURI_INTERNALS__.invoke("state"));
  await until("Ready", async () => (await state()).status > 0, 120000, 1000);
  return { p, state };
}
/** A session with this TetherQS: it reaches this one and not `other`; whether a picture came. */
async function connect(me, other) {
  const { id, password } = await me.state();
  killTech();
  const env = { ...process.env, TETHER_PROFILE: "two-users-tech", TETHER_E2E_PW: password, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` };
  execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(HERE, "hidden-run.ps1"), "-Exe", TECH, "-Args", `--connect ${id} --password-env TETHER_E2E_PW`], { env, stdio: "ignore" });
  const b = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`), 60000);
  try {
    const v = await until("session window", () => pages(b).find((p) => p.url().includes("/session/")), 40000);
    const clients = await until("a session at this TetherQS", async () => { const c = (await me.state()).clients; return c.length ? c.length : null; }, 40000);
    const accept = me.p.getByRole("button", { name: "Accept" });
    if (await accept.isVisible().catch(() => false)) await accept.click();
    const picture = await until("picture", () => v.evaluate(() => [...document.querySelectorAll("canvas")].some((c) => c.width > 300)), 25000).catch(() => false);
    return { clients, other: (await other.state()).clients.length, picture };
  } finally {
    await b.close().catch(() => {});
    killTech();
    await until("the session to end", async () => (await me.state()).clients.length === 0, 30000).catch(() => {});
  }
}

let rdp;
try {
  const first = await qs(process.env.QS_CDP || 9334);
  const before = (await first.state()).id;
  const pw = vm("-Action", "setup").split(/\s/)[0];
  rdp = spawn(RDP, { shell: true, stdio: ["pipe", "ignore", "ignore"] });
  rdp.stdin.write(`${pw}\n`);
  await until("the second user's session", () => /second\s.*Active/.test(vm("-Action", "state")), 150000, 5000);
  await sleep(20000); // first sign-in: the profile is made
  vm("-Action", "start", "-SameId");
  const second = await qs(9336);
  const [a, b] = [(await first.state()).id, (await second.state()).id];
  const st = vm("-Action", "state");
  record("each user has an ID of their own, the first one keeps theirs", a === before && b !== a, { before, a, b });
  record("the log of the second says that it moved", st.includes("moved to"));
  record("both are ready at the same time, in two Windows sessions", new Set(st.match(/^qs \d+ session \d+/gm).map((l) => l.split(" ")[3])).size === 2);
  const s2 = await connect(second, first);
  record("a session with the second user reaches only them, with a picture", s2.clients === 1 && s2.other === 0 && s2.picture, s2);
  const s1 = await connect(first, second);
  // Its Windows session has no screen while the other one is signed in: only where it lands counts.
  record("a session with the first user reaches only them", s1.clients === 1 && s1.other === 0, s1);
  record("neither shows admin access", !(await first.state()).elevated && !(await second.state()).elevated);
} catch (e) {
  record("run", false, { error: String(e.message).slice(0, 400) });
} finally {
  killTech();
  try { vm("-Action", "stop"); } catch (e) { console.log(String(e.message)); }
  rdp?.kill();
}
process.exit(failed ? 1 : 0);
