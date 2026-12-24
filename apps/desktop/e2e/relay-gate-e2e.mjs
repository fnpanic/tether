// Gate before a relay rollout: real apps against a new relay build. Two profiles of one debug exe on
// this PC, forced over the relay: picture, a file up and down (same bytes), reconnect after hbbr
// restarts. The relay's own byte counter proves that the traffic went through it.
//
//   node e2e/relay-gate-e2e.mjs --exe <tether.exe> --metrics http://<relay>:<port>/metrics [--mb 64]
//        [--restart "<command that restarts hbbr>"]
//
// The exe is a debug build (TETHER_DEV_PASSWORD) of the RELEASED app version, with TETHER_SERVER and
// TETHER_PUB_KEY of that relay; apps accept a relay without TLS only as 127.0.0.1:<port>. Runs on an invisible desktop; stops only processes of this exe.
import { execFileSync, execSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { chromium } from "playwright-core";

const { values: opt } = parseArgs({ options: { exe: { type: "string" }, metrics: { type: "string" }, mb: { type: "string", default: "64" }, restart: { type: "string" } } });
if (!opt.exe || !opt.metrics) throw new Error("--exe and --metrics are required");
opt.exe = resolve(opt.exe); // backslashes: the clean-up compares it with the process path
const HIDDEN = resolve(import.meta.dirname, "hidden-run.ps1");
const PW = "Gate-" + randomBytes(6).toString("hex") + "!";
const work = mkdtempSync(join(tmpdir(), "relay-gate-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0, keep = false;
const check = (what, ok) => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}`);
  if (!ok) failures++;
};
async function until(what, fn, timeout = 60000, every = 300) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (e) { last = e; }
    await sleep(every);
  }
  throw new Error(`timeout: ${what}${last ? ` (${last.message})` : ""}`);
}
const pages = (b) => b.contexts().flatMap((c) => c.pages());
const ipc = (p, cmd, args) => p.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
const sha = (f) => createHash("sha256").update(readFileSync(f)).digest("hex");
const relayed = async () => +(await (await fetch(opt.metrics)).text()).match(/^hbbr_relayed_bytes_total (\S+)/m)[1];
const key = (p) => p.url().match(/[0-9a-f]{32}/)[0];
const picture = (p) => p.evaluate(() => (document.querySelector("canvas")?.width ?? 0) > 0);

async function app(profile, port, env = {}) {
  const dir = join(process.env.APPDATA, `Tether-${profile}`, "config");
  mkdirSync(dir, { recursive: true });
  // Every profile on one PC derives the same machine ID: give each its own.
  if (!existsSync(join(dir, `Tether-${profile}.toml`))) writeFileSync(join(dir, `Tether-${profile}.toml`), `id = '${600000000 + Math.floor(Math.random() * 99999999)}'\n`);
  execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", `& '${HIDDEN}' -Exe '${opt.exe}' -Desktop tether-relay-gate`], {
    env: { ...process.env, TETHER_PROFILE: profile, WEBVIEW2_USER_DATA_FOLDER: join(work, profile), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`, ...env }, stdio: ["ignore", openSync(join(work, `${profile}.log`), "a"), openSync(join(work, `${profile}.err`), "a")],
  });
  const b = await until(`${profile} started`, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`), 120000);
  const main = await until(`${profile} main window`, () => pages(b).find((p) => p.url().includes("index.html")));
  let s;
  await until(`${profile} online`, async () => ((s = await ipc(main, "status")), s.status === 1 && s.key_confirmed && s.id), 90000).catch((e) => { throw new Error(`${e.message}: ${JSON.stringify(s)}`); });
  return { b, main, id: s.id };
}

async function open(viewer, id, conn) {
  const k = await ipc(viewer.main, "open_session", { peer: id, conn });
  const p = await until(`${conn} window`, () => pages(viewer.b).find((x) => x.url().includes(k)));
  const field = p.locator('input[type="password"]');
  // The file window may take over the running session's login.
  if (await until("password prompt", () => field.count(), 15000).catch(() => 0)) {
    await field.fill(PW);
    await field.press("Enter");
  } else if (conn === "default") throw new Error("no password prompt");
  return p;
}

async function main() {
  const host = await app("gate-host", 9481, { TETHER_DEV_PASSWORD: PW });
  const viewer = await app("gate-view", 9482);
  await sleep(4000); // the dev password is set 3 s after start
  check(`registered: ${host.id}, ${viewer.id}`, host.id !== viewer.id);

  const s = await open(viewer, host.id, "default");
  await until("first picture", () => picture(s));
  await ipc(s, "session_reconnect", { key: key(s), forceRelay: true });
  const before = await relayed();
  check("picture over the relay", await until("relayed bytes", async () => (await relayed()) > before + 50_000).then(() => picture(s), () => false));

  const ft = await open(viewer, host.id, "file-transfer");
  await sleep(4000);
  await ipc(ft, "session_reconnect", { key: key(ft), forceRelay: true });
  await sleep(6000);
  const n = +opt.mb * 1024 * 1024 + 123;
  const [src, up, back] = ["src.bin", "up.bin", "back.bin"].map((f) => join(work, f));
  writeFileSync(src, randomBytes(n));
  for (const [what, id, path, to, isRemote] of [["upload", 9001, src, up, false], ["download", 9002, up, back, true]]) {
    const r0 = await relayed(), t0 = Date.now();
    await ipc(ft, "fs_transfer", { key: key(ft), id, path, to, hidden: false, isRemote, resume: false });
    const done = await until(what, () => existsSync(to) && statSync(to).size === n, 180000).then(() => true, () => false);
    const mbs = (n / 1e6 / ((Date.now() - t0) / 1000)).toFixed(1);
    check(`${what} ${opt.mb} MB, same bytes (${mbs} MB/s)`, done && (await until("content", () => sha(to) === sha(src), 10000).then(() => true, () => false)));
    check(`${what} went through the relay`, (await relayed()) - r0 >= n * 0.9);
  }

  if (opt.restart) {
    execSync(opt.restart, { stdio: "ignore" });
    await until("relay back", relayed);
    check("session reconnects after hbbr restarted", await until("relayed again", async () => (await relayed()) > 50_000, 90000).then(() => picture(s), () => false));
  }
}

main()
  .catch((e) => { console.error(e); console.error(`logs kept in ${work}`); failures++; keep = true; })
  .finally(() => {
    execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -eq '${opt.exe}' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`], { stdio: "ignore" });
    if (!keep) try { rmSync(work, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }); } catch {}
    console.log(failures ? `${failures} FAILED` : "ALL PASSED");
    process.exit(failures ? 1 : 0);
  });
