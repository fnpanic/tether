// Release check with real sessions: one command, a pass/fail list at the end (docs/release-checks.md).
//   VM_IP=<VM address> node e2e/release-check.mjs <tether.exe> <TetherQS.exe> [--only pw,drop] [--windows]
// Puts both builds into the test VM and runs the VM scripts one after another (they share one TetherQS).
// Nothing opens on this PC, except with --windows (adds recording and copy and paste of files).
// Each script starts with a fresh TetherQS, so one failure does not spoil the next.
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";

const HERE = import.meta.dirname;
const flag = (n) => process.argv.includes(n);
const value = (n) => (flag(n) ? process.argv[process.argv.indexOf(n) + 1] : null);
const [tech, qs] = process.argv.slice(2).map((p) => resolve(p));
if (!process.env.VM_IP || !existsSync(tech ?? "") || !existsSync(qs ?? "")) {
  console.error("usage: VM_IP=<address> node e2e/release-check.mjs <tether.exe> <TetherQS.exe> [--only a,b] [--windows]");
  process.exit(2);
}
const vm = (...a) => {
  const r = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(HERE, "../../../tools/vm/vm-run.ps1"), ...a], { encoding: "utf8" });
  if (r.status || /^FAILED/m.test(r.stdout)) throw new Error(`${a[0]}: ${(r.stdout + r.stderr).slice(-400)}`);
  return r.stdout;
};
/** DependentLoadFlags of a 64-bit exe: 0x800 = the libraries it links are loaded from System32 only. */
function loadFlags(file) {
  const b = readFileSync(file);
  const opt = b.readUInt32LE(0x3c) + 24;
  const rva = b.readUInt32LE(opt + 112 + 10 * 8); // the load configuration directory
  for (let s = opt + b.readUInt16LE(opt - 4), n = b.readUInt16LE(opt - 18); n--; s += 40) {
    const at = rva - b.readUInt32LE(s + 12);
    if (at >= 0 && at < b.readUInt32LE(s + 16)) return b.readUInt16LE(b.readUInt32LE(s + 20) + at + 78);
  }
}
const SCRIPTS = [
  ["pw", "vm-pw-e2e.mjs"], // one-time password
  ["ft", "vm-ft-e2e.mjs"], // Accept, chat, remote actions, files both ways, permissions
  ["drop", "vm-drop-e2e.mjs"], // network failure in the middle of a session
  ["noremote", "vm-noremote-e2e.mjs"], // remote input never reaches Tether's own windows
  ["elevpol", "vm-elevpol-e2e.mjs"], // admin access switched off by policy
  ["uac", "vm-uac-e2e.mjs"], // UAC prompts: no, unanswered, yes
  ["console", "vm-console-e2e.mjs"], // Type clipboard text: consoles, German and English keyboard
  ["secure", "vm-secure-e2e.mjs"], // the same and the mouse in a browser, a UAC prompt and the lock screen; restarts the VM
  ["restart", "vm-restart-e2e.mjs"], // TetherQS back once after a restart; restarts the VM
  ...(flag("--windows") ? [["rec", "vm-e2e.mjs", "--skip-reconnect"], ["fileclip", "vm-fileclip-e2e.mjs"]] : []),
  ...(process.env.OLD_SETUP ? [["service", "vm-service-e2e.mjs", "--no-checkpoint"]] : []), // Windows service, real prompts; needs the env in its header, turns the VM off at the end
];
const only = value("--only")?.split(",");
const env = { ...process.env, QS_CDP: process.env.QS_CDP || "9334", TECH_EXE: tech, TECH_IN_VM: "1" };
const LOGS = join(HERE, "../../../tools/bench/results/release-check");
mkdirSync(LOGS, { recursive: true });

console.log(vm("vm-p2p.ps1", "-Qs", qs).trim().split(/\r?\n/).pop());
console.log(vm("vm-tech-run.ps1", "-Exe", tech).trim());
const rows = [];
for (const f of [tech, qs]) {
  const ok = loadFlags(f) === 0x800;
  rows.push(ok);
  console.log(`${ok ? "PASS" : "FAIL"}  ${basename(f)} loads its libraries from System32 only`);
}
for (const [name, file, ...args] of SCRIPTS.filter(([n]) => !only || only.includes(n))) {
  if (name !== "service") vm("vm-uac-qs.ps1", "-Action", "restart"); // that one wants none running
  const t0 = Date.now();
  const r = spawnSync("node", [join(HERE, file), ...args], { env, encoding: "utf8", timeout: name === "service" ? 3_600_000 : 900_000 });
  const out = `${r.stdout ?? ""}${r.stderr ?? ""}`;
  writeFileSync(join(LOGS, `${name}.log`), out);
  const count = (w) => (out.match(new RegExp(`^${w}  `, "gm")) ?? []).length;
  // A script that dies before its first check, or passes nothing, is a failure too.
  const ok = r.status === 0 && count("PASS") > 0 && count("FAIL") === 0;
  rows.push(ok);
  console.log(`${ok ? "PASS" : "FAIL"}  ${name.padEnd(9)} ${count("PASS")} passed, ${count("FAIL")} failed, ${Math.round((Date.now() - t0) / 1000)} s`);
  if (!ok) console.log((out.match(/^FAIL  .*/gm) ?? [out.slice(-400)]).map((l) => `      ${l.slice(0, 300)}`).join("\n"));
}
console.log(`${rows.filter(Boolean).length}/${rows.length} checks passed; logs in tools/bench/results/release-check`);
process.exit(rows.length && rows.every(Boolean) ? 0 : 1);
