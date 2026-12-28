// Machine policy in the registry (docs/policy.md, "Layers and validation") of an installed Windows service in the test VM:
// a rule that cannot be read costs only that rule. The computer still refuses files, its window shows the lock, the log
// names what was left out. An older version, which drops the whole machine policy, shows that these checks can fail.
//   node e2e/vm-machine-policy-e2e.mjs
// Env: OLD_SETUP (0.8.0), NEW_SETUP and TECH_EXE (its tether.exe), debug builds made with the same keys; the rest and
// how the VM and the relay are used: see vm-programs.mjs. Takes about 10 minutes.
import { app, call, check, close, closeWindow, getsIn, installHost, inVm, noListener, only, open, openWindow, policy, prepareHost, restartService, says, startRelay, test, until } from "./vm-programs.mjs";

const { OLD_SETUP, NEW_SETUP, TECH_EXE } = process.env;
if (![OLD_SETUP, NEW_SETUP, TECH_EXE].every(Boolean)) throw new Error("OLD_SETUP, NEW_SETUP and TECH_EXE are needed");
const WRONG = { "permission.file-transfer": { state: "off" }, "connect.outgoing": { state: "of" }, "no.such.rule": { state: "off" }, "permission.restart": { state: "off" } };
const LOG = "Get-ChildItem (Join-Path (Split-Path $config) 'log') -Recurse -Filter *.log | Get-Content";

await test(async () => {
  await startRelay();
  await policy(1, {});
  const T = await app(TECH_EXE, "tech");
  await noListener();
  await prepareHost();
  const V = await installHost(OLD_SETUP);
  await only("LAN");
  await getsIn(T, V, "(the technician logs in)", { first: true });
  /** "files", or what the file window says. */
  const files = async () => {
    const f = await open(T, V, "file-transfer");
    const got = await until("an answer", async () => { const x = await says(f); return /C:\\Users\\customer/.test(x) ? "files" : /not allowed|No permission|turned off|does not allow/i.test(x) && x; }, 45000).catch(() => says(f));
    await close(T);
    return got.replace(/\s+/g, " ").slice(0, 300);
  };
  /** The machine policy, a new start of the service, what the technician gets and the window there shows. */
  const with_ = async (rules) => {
    await restartService(`(${LOG.replace(" | Get-Content", "")}) | Clear-Content -ErrorAction SilentlyContinue
      New-Item 'HKLM:\\SOFTWARE\\Policies\\Tether' -Force | Set-ItemProperty -Name PolicyJson -Value '${JSON.stringify(rules)}'`);
    const p = await call(await openWindow(), "policy_state");
    await closeWindow();
    const locked = (id) => p.locked.includes(id);
    return { files: await files(), log: await inVm(`${LOG} | Select-String 'machine policy|not applied' | ForEach-Object Line | Select-Object -Last 8`), locked };
  };
  check("(without a machine policy the technician sees the files)", (await files()) === "files");
  let r = await with_(WRONG);
  check("(0.8.0: one wrong rule switches the whole machine policy off)", r.files === "files" && !r.locked("permission.file-transfer") && /machine policy ignored/.test(r.log), `${r.files}; ${r.log}`);

  await installHost(NEW_SETUP);
  r = await with_(WRONG);
  check("one wrong rule: the technician gets no files", r.files !== "files", r.files);
  check("one wrong rule: the rules beside it are locked in the window, the wrong one is not", r.locked("permission.file-transfer") && r.locked("permission.restart") && !r.locked("connect.outgoing"));
  check("one wrong rule: the service's log names it", /machine policy: rule "connect\.outgoing" left out: unknown variant `of`/.test(r.log), r.log);
  // Open: policy::init applies the policy before the log exists, and a later apply without a change says nothing.
  check("a rule nobody knows: the service's log names it", /not applied: .*no\.such\.rule/.test(r.log), r.log);
  await getsIn(T, V, "one wrong rule: a session still opens");
  r = await with_({ ...WRONG, "connect.outgoing": { state: "off" } });
  check("the rule repaired: it is locked too", r.locked("connect.outgoing") && r.locked("permission.file-transfer") && r.files !== "files", r.files);
});
