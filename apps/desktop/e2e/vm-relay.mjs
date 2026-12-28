// Runs other VM scripts with a test build: starts the relay in WSL and the VM, opens the VM's way to that relay, runs the
// command with VM_IP set, puts everything back and turns the VM off. Fails when the command fails or the VM differs.
//   node e2e/vm-relay.mjs <program> [arguments…]
// Setting a password asks the relay for the policy: a debug build finds it through TETHER_DEV_API, a release build has it stored.
// The technician's program must be a release build: a console would keep hidden-run.ps1 from ending.
// vm-service-e2e.mjs then takes --no-checkpoint --keep. Env: see vm-programs.mjs, and what the command needs.
import { spawn } from "node:child_process";
import { BASE, check, inVm, ip, openTunnel, policy, redial, startRelay, storePolicy, test, vm } from "./vm-programs.mjs";

const [program, ...args] = process.argv.slice(2);
if (!program) throw new Error("usage: node e2e/vm-relay.mjs <program> [arguments…]");
await test(async () => {
  await startRelay();
  await policy(1, {}, {}); // nothing set
  await openTunnel();
  await storePolicy();
  await inVm(`[Environment]::SetEnvironmentVariable('TETHER_DEV_API', '${BASE}', 'Machine')`);
  await vm("restart"); // services and the user's programs see it only after a start
  await inVm("for ($i = 0; $i -lt 90 -and -not (Get-Process TetherQS -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }"); // the VM's own: a later start would lock the program a script replaces
  redial();
  const code = await new Promise((ok, no) => spawn(program, args, { stdio: "inherit", env: { ...process.env, VM_IP: ip } }).on("error", no).on("exit", ok));
  check(`${[program, ...args].join(" ")}`, code === 0, `exit code ${code}`);
});
