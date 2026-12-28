// Runs other VM scripts with a test build: starts the relay in WSL and the VM, opens the VM's way to that relay, runs the
// command with VM_IP set, puts everything back and turns the VM off. Fails when the command fails or the VM differs.
//   node e2e/vm-relay.mjs <program> [arguments…]
// vm-service-e2e.mjs then takes --no-checkpoint --keep. Env: see vm-programs.mjs, and what the command needs.
import { spawn } from "node:child_process";
import { check, ip, openTunnel, startRelay, test } from "./vm-programs.mjs";

const [program, ...args] = process.argv.slice(2);
if (!program) throw new Error("usage: node e2e/vm-relay.mjs <program> [arguments…]");
await test(async () => {
  await startRelay();
  await openTunnel();
  const code = await new Promise((ok, no) => spawn(program, args, { stdio: "inherit", env: { ...process.env, VM_IP: ip } }).on("error", no).on("exit", ok));
  check(`${[program, ...args].join(" ")}`, code === 0, `exit code ${code}`);
});
