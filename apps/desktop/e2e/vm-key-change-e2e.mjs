// Changed key of a known computer (docs/encryption.md, section 7) with the installed Windows service in the test VM.
// Never a stop: the update from an older version, also with a session open; at the logon screen with nobody signed in;
// with two Windows users signed in; when a service follows the window that hosted. A reinstalled computer stops the
// technician before anybody is asked, until the first line of its own fingerprint is typed. Each over LAN, WebRTC and the
// relay. key-change-e2e.mjs has the rest (TetherQS, a session open during the change), vm-service-e2e.mjs the service
// removed and installed again.
//   node e2e/vm-key-change-e2e.mjs [--only update,logon,users,reinstalled,later]
// Env: OLD_SETUP (a setup before 1.0), NEW_SETUP and TECH_EXE (its tether.exe), debug builds made with the same keys;
// RDP as for vm-service-e2e.mjs; the rest and how the VM and the relay are used: see vm-programs.mjs. Takes about 30 minutes.
import { spawn } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { app, call, check, close, closeWindow, fingerprint, getsIn, installHost, installService, inVm, ip, linux, nobodySignedIn, noListener, only, open, openWindow, picture, policy, prepareHost, ps, PW, redial, removeAll, run, runSetup, says, sleep, startRelay, test, toLogonScreen, until, viaOk, vm, WAYS, wsl } from "./vm-programs.mjs";

const { OLD_SETUP, NEW_SETUP, TECH_EXE, RDP } = process.env;
if (![OLD_SETUP, NEW_SETUP, TECH_EXE, RDP].every(Boolean)) throw new Error("OLD_SETUP, NEW_SETUP, TECH_EXE and RDP are needed");
const STOPPED = "The key of this computer has changed";
const field = (s) => s.getByLabel("First line of the fingerprint (16 characters)");
const plain = (fp) => fp.replaceAll(" ", "");
const line = (fp) => plain(fp).slice(0, 16);
let T, V;
const peerFile = () => join(T.home, "config", "peers", `${V.id}.toml`);
/** What the technician's app keeps about the computer. */
const kept = () => (existsSync(peerFile()) ? readFileSync(peerFile(), "utf8") : "");
const knownKey = () => /^host_key = ['"]([0-9a-f]*)/m.exec(kept())?.[1] ?? "";
/** What the computer reported to the relay about connections: connect, login, disconnect. A release build reports nothing here: "nobody is asked" then fails. */
const records = async () =>
  (await run("wsl", wsl(`cat ${linux}/www/audit/*.jsonl 2>/dev/null || true`))).stdout.split("\n").filter(Boolean).map((l) => JSON.parse(l)).filter((r) => r.id === V.id).map((r) => r.action);
const version = () => inVm("(Get-Item $exe).VersionInfo.ProductVersion");
const cards = async () => Number(await inVm("@(Get-Tether '--cm').Count"));
/** The saved password logs in by each way, without a stop. */
async function everyWay(what) {
  for (const way of Object.keys(WAYS)) {
    await only(way);
    await getsIn(T, V, `${what}, ${way}: the saved password logs in, no stop`, { way });
  }
  await only("LAN");
}
/** The connection ends at the form: nobody at the computer is asked, no login, nothing it said is stored or shown. */
async function stops(what, now, { way, conn } = {}) {
  await closeWindow();
  const file = kept(), old = await records(), n = T.ways().length, s = await open(T, V, conn);
  const shown = await until("the form", () => field(s).isVisible(), 90000).then(() => true, () => false);
  await sleep(4000);
  const text = await says(s), via = T.ways().slice(n).at(-1), asked = await cards();
  const news = await until("its records", async () => { const r = (await records()).slice(old.length); return r.includes("disconnect") && r; }, 30000, 1000).catch(() => []);
  check(`${what}: stopped, no "Try again", the received fingerprint is not shown`, shown && viaOk(via, way) && text.includes(STOPPED) && !/Try again|Reconnect/.test(text) && !plain(text).includes(line(now)) && !(await picture(s)), `by ${via}; ${shown ? "" : text.slice(-300)}`);
  check(`${what}: nobody is asked, no login, the known key and the saved password stay`, !asked && news.includes("connect") && !news.includes("login") && kept() === file, `cards ${asked}; ${news.join(" ")}`);
  return s;
}
async function type(s, text) {
  await field(s).fill(text);
  await field(s).press("Enter");
}
/** The computer shows `now`: the old line is refused, this one lets it in. The saved password belongs to the old configuration. */
async function trust(s, what, before, now) {
  await type(s, line(before));
  check(`${what}: the line of the old key is refused`, await until("the refusal", async () => (await says(s)).includes("This does not match the computer that answered.")).then(() => true, () => false));
  await type(s, now.slice(0, 19).toUpperCase());
  await s.locator("#pw").waitFor({ timeout: 60000 }).catch(() => {});
  await s.getByRole("checkbox").check();
  await s.locator("#pw").fill(PW);
  await s.locator("#pw").press("Enter");
  const got = await until("the picture", () => picture(s), 60000).catch(async (e) => `${e.message} | ${await says(s)}`);
  check(`${what}: the line it shows lets it in, with the password typed`, /^\d+x\d+/.test(got) && knownKey() === plain(now), got);
  await close(T);
}
async function secondUser(...a) {
  const out = await ps(["-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), "vm-second-user.ps1", "-Action", ...a]);
  if (!/^RESULT/m.test(out)) throw new Error(`vm-second-user ${a[0]} failed`); // its output may hold the password
  return out.slice(out.indexOf("RESULT") + 6).trim();
}

const PARTS = {
  async update() {
    V = await installHost(OLD_SETUP);
    const old = await version(), print = await fingerprint();
    await only("LAN");
    await getsIn(T, V, `${old}: the technician logs in`, { first: true, way: "LAN" });
    check(`${old}: and remembers the key the computer shows`, knownKey() === plain(print));
    await everyWay(old);
    const n = T.ways().length, s = await getsIn(T, V, "(a session is open during the update)", { keep: true });
    await runSetup();
    await installService(); // keeps the one that is there, which only gets the test relay again
    const back = await until("the session to come back", async () => T.ways().length > n + 1 && (await picture(s)) && !/Reconnecting|Try again/.test(await says(s)), 120000).then(() => true, () => false);
    check("updated: the open session comes back without a stop", back && !(await field(s).count()), back ? "" : await says(s));
    await close(T);
    const now = await version();
    check("updated: another version, the same ID and key", now !== old && (await fingerprint()) === print, `${old} -> ${now}`);
    await everyWay("updated");
  },

  async logon() {
    const print = knownKey();
    await toLogonScreen(T, V);
    await everyWay("logon screen");
    check("logon screen: still nobody signed in", await nobodySignedIn());
    await vm("restart");
    redial();
    check("signed in again: the computer shows the same key", plain(await fingerprint()) === print);
    await getsIn(T, V, "signed in again: no stop");
  },

  async users() {
    const print = knownKey(), pass = (await secondUser("setup")).split(/\s/)[0];
    const rdp = spawn(RDP.replace("<ip>", ip), { shell: true, stdio: ["pipe", "ignore", "ignore"] });
    try {
      rdp.stdin.write(`${pass}\n`);
      await until("the second user's session", async () => /second\s.*Active/.test(await secondUser("state")), 150000, 5000);
      await sleep(20000); // first sign-in: the profile is made
      // The service answers the window of the session that is in use: the first user's comes after the second one has gone.
      check("two Windows users: the second one sees the same fingerprint", plain(await fingerprint("second")) === print);
      await everyWay("two Windows users, the second one active");
    } finally {
      rdp.kill();
      await secondUser("stop");
    }
    check("the second user is gone: the first one sees the same fingerprint", plain(await fingerprint()) === print);
    await getsIn(T, V, "the second user is gone: no stop");
  },

  async reinstalled() {
    const before = knownKey(), id = V.id;
    await removeAll();
    V = await installHost(NEW_SETUP);
    const now = await fingerprint();
    check("reinstalled: the same ID with another key", V.id === id && plain(now) !== before, `${id} -> ${V.id}`);
    await only("LAN");
    const s = await stops("reinstalled, a file transfer", now, { conn: "file-transfer" });
    await close(T);
    const file = kept();
    for (const way of Object.keys(WAYS)) {
      writeFileSync(peerFile(), file); // each way meets a technician who knows only the old key
      await only(way);
      await trust(await stops(`reinstalled, ${way}`, now, { way }), `reinstalled, ${way}`, before, now);
    }
    await everyWay("reinstalled, the line typed once");
  },

  /** The window hosts at first; then another account installs the service by the command of docs/mass-deployment.md. */
  async later() {
    const old = knownKey();
    await removeAll();
    await runSetup();
    const w = await openWindow();
    await until("the window to host", async () => { const s = await call(w, "status"); return s.status === 1 && s.key_confirmed; }, 120000, 1000);
    await call(w, "set_permanent_password", { password: PW });
    const now = await call(w, "device_fingerprint");
    await only("LAN");
    const s = await open(T, V);
    await until("the form", () => field(s).isVisible(), 60000);
    await trust(s, "the window hosts with a key of its own", old, now);
    await closeWindow();
    V = await installHost(NEW_SETUP);
    const then = await fingerprint();
    // By design: another account installs, so the service does not take over the key of the user who hosted.
    check("service installed by another account after the window hosted: a new key", then !== now, `${line(now)} -> ${line(then)}`);
    const p = await open(T, V);
    await until("the form", () => field(p).isVisible(), 60000);
    await trust(p, "service installed by another account: stopped until the new line is typed", now, then);
    await getsIn(T, V, "service installed by another account, the line typed once: no stop");
  },
};

const parts = process.argv.includes("--only") ? process.argv.at(-1).split(",") : Object.keys(PARTS);
await test(async () => {
  await startRelay();
  await policy(1, {});
  T = await app(TECH_EXE, "tech");
  await noListener();
  await prepareHost();
  if (!parts.includes("update")) {
    V = await installHost();
    await only("LAN");
    await getsIn(T, V, "(the technician knows the computer)", { first: true });
  }
  for (const [name, part] of Object.entries(PARTS).filter(([n]) => parts.includes(n))) {
    console.log(`--- ${name}`);
    try {
      await part();
    } catch (e) {
      check(`${name}: run`, false, String(e.stack ?? e));
      if (name === "update") throw e;
      await close(T).catch(() => {});
    }
  }
});
