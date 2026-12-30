// The terminal with the real programs, everything on this PC as in access-e2e.mjs: Tether and TetherQS as computers
// without unattended access refuse it with neither, one or both of its switches (the right in the access list, policy
// `permission.terminal`), before a password and without asking anybody. A terminal that opens needs the Windows service:
// not here. Takes about 3 minutes.
//   node e2e/terminal-e2e.mjs
// Env: QS_EXE, TECH_EXE, KEYS, TEST_INDEX, BIN as for invite-real-e2e.mjs.
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { adminCall, check, closeSession, open, picture, ps, put, putPolicy, run, says, session, setUp, sleep, T, test, typePassword, until, work } from "./real-programs.mjs";

const { KEYS, TEST_INDEX } = process.env;
const REFUSED = "This computer does not allow a terminal.", SECRET = "E2e-Windows-Password-7291";
let list = 0, policy = 1;
async function publish(mode, staff) {
  const rules = ["technician", "customer"].map((profile) => ({ profile, groups: ["*"], mode }));
  writeFileSync(join(work, "draft.json"), JSON.stringify({ serial: ++list, issued_at: 1, org: "Example IT", staff, rules }));
  await put("/api/admin/access", (await run(TEST_INDEX, ["access", KEYS, join(work, "draft.json")])).stdout.trim());
}
const terminal = () => T.pages().find((p) => /\/session\/.*conn=terminal/.test(p.url()));
/** Shells started by a program of this test. Not `cmd`: a session looks for Windows' administrator prompt with it, and a
 *  terminal takes it only on a PC without PowerShell. */
const shells = () => ps(`$all = Get-CimInstance Win32_Process; $our = ($all | ? { $_.ExecutablePath -like '${work}\\*' }).ProcessId; ($all | ? { $our -contains $_.ParentProcessId -and ($_.Name -match '^(powershell|pwsh)' -or $_.CommandLine -match 'terminal-helper') } | % { $_.Name + ' ' + $_.CommandLine }) -join ' | '`);
/** Every file in `dir`, also below, that holds `text`. */
const holds = (dir, text) =>
  readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).map((e) => join(e.parentPath, e.name)).filter((f) => {
    try { const b = readFileSync(f); return b.includes(text) || b.includes(Buffer.from(text, "utf16le")); } catch { return false; }
  });

async function refused(host, what) {
  const asked = [], watch = setInterval(() => host.clients().then((cs) => asked.push(...cs.filter((c) => !c.disconnected)), () => {}), 200);
  await T.ipc("open_session", { peer: host.id, conn: "terminal" });
  const t = await until("the terminal's window", terminal);
  const said = await until("the refusal", async () => (await says(t)).includes(REFUSED) && says(t), 60000).catch(() => says(t));
  await sleep(1000);
  clearInterval(watch);
  check(`${host.kind}, ${what}: refused before a password`, said.includes(REFUSED) && !(await t.locator("input").count()), said.replace(/\s+/g, " ").slice(-200));
  const shell = await shells();
  check(`${host.kind}, ${what}: nobody is asked, no shell is started`, !asked.length && !shell, `${JSON.stringify(asked[0] ?? "")} ${shell}`);
  return t;
}
async function closeTerminal() {
  const t = terminal();
  await t.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: window.__TAURI_INTERNALS__.metadata.currentWindow.label })).catch(() => {});
  await until("the terminal's window to close", () => !terminal(), 20000);
}

async function main() {
  const { H, Q } = await setUp();
  const { key } = await T.ipc("team_identity");
  const anna = (terminal) => ({ key, name: "Anna Berg", scope: ["*"], terminal });
  /** Both computers use the list and the policy published last. */
  const arrived = async () => {
    for (const p of [T, H]) await until("the policy", async () => (await p.ipc("policy_refresh")).serial === policy, 60000, 1000);
    if (list) for (const h of [H, Q]) await until(`the list at ${h.kind}`, async () => (await (await adminCall("GET", "/api/admin/devices")).json()).find((d) => d.id === h.id)?.access?.serial === list, 200000, 2000);
  };
  const allow = (on) => putPolicy(++policy, on ? { "permission.terminal": { state: "locked", value: "Y" } } : {});
  const both = async (what) => { for (const h of [H, Q]) { await refused(h, what); await closeTerminal(); } };

  await both("neither switch");
  await allow(true);
  await arrived();
  await both("only the policy");
  await publish("off", [anna(true)]);
  await arrived();
  check("the technician's app knows the right", (await T.ipc("team_identity")).access?.terminal === true);
  await both("right and policy, but no unattended access");

  // The same in a session that runs: no button, and its login does not help either.
  for (const h of [H, Q]) {
    const s = await open(h);
    await typePassword(s, h);
    check(`${h.kind}: a session opens`, /^\d+x\d+/.test(await until("the picture", () => picture(s), 60000).catch((e) => e.message)));
    check(`${h.kind}: no Terminal button in it`, (await s.locator('button[aria-label="Transfer files"]').count()) === 1 && !(await s.locator('button[aria-label="Terminal"]').count()));
    await T.ipc("open_session", { peer: h.id, conn: "terminal", from: new URL(s.url()).hash.match(/session\/([^?]+)/)[1] });
    const t = await until("the terminal's window", terminal);
    const said = await until("the refusal", async () => (await says(t)).includes(REFUSED) && says(t), 60000).catch(() => says(t));
    check(`${h.kind}: nor a terminal with its login`, said.includes(REFUSED) && (await shells()) === "", said.replace(/\s+/g, " ").slice(-200));
    await closeTerminal();
    check(`${h.kind}: the session goes on`, !!(await picture(s)) && (await h.clients()).some((c) => c.authorized));
    await closeSession();
  }

  await allow(false);
  await publish("required", [anna(true)]);
  await arrived();
  await both("only the right");

  // What was typed as a Windows password stays out of every file, also with "remember".
  await T.ipc("open_session", { peer: H.id, conn: "terminal" });
  const t = await until("the terminal's window", terminal);
  await until("the refusal", async () => (await says(t)).includes(REFUSED), 60000).catch(() => {});
  const sent = await T.call(t, "session_admin_login", { key: new URL(t.url()).hash.match(/session\/([^?]+)/)[1], user: "admin", userPassword: SECRET, password: "", remember: true }).then(() => "", String);
  await sleep(2000);
  const found = [work, join(T.config, ".."), join(H.config, "..")].flatMap((d) => holds(d, SECRET));
  check("the Windows password is in no file of either program", !sent && !found.length, sent || found.join(" "));
  await closeTerminal();

  // From the command line, in a program of its own.
  await T.stop();
  await T.start(`--terminal ${H.id}`);
  const said = await until("the refusal", async () => (await says(T.p)).includes(REFUSED) && says(T.p), 60000).catch(() => says(T.p));
  check("tether --terminal opens the window and is refused the same way", T.p.url().includes("conn=terminal") && said.includes(REFUSED), said.replace(/\s+/g, " ").slice(-200));
}

await test(main);
