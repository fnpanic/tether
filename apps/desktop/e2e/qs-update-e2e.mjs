// An update of TetherQS that does not start (docs/updates.md): the customer keeps the version that works.
// Everything on this PC: a debug TetherQS with test keys, a local web server with a signed test index and
// small stand-ins for the broken new version. Nothing opens on the screen. One case after the other (about
// five minutes): TetherQS runs once per Windows session, so close your own first.
//   node e2e/qs-update-e2e.mjs [case…]
// Env: QS_EXE (debug build with the public keys that `test_index keys <KEYS>` prints), KEYS (that folder),
//      TEST_INDEX (test_index.exe, crates/tether-trust/examples).
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { chromium } from "playwright-core";

const { QS_EXE, KEYS, TEST_INDEX } = process.env;
if (!QS_EXE || !KEYS || !TEST_INDEX) throw new Error("QS_EXE, KEYS and TEST_INDEX are needed");
const run = promisify(execFile);
const HERE = import.meta.dirname, VERSION = "9.0.0";
const work = mkdtempSync(join(tmpdir(), "qs-update-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sha = (f) => createHash("sha256").update(readFileSync(f)).digest("hex");
async function until(what, fn, timeout = 30000, every = 250) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const ps = async (...a) => (await run("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...a])).stdout.trim();
const quote = (s) => s.replace(/'/g, "''");
/** Process IDs of the program at `exe`. */
const pids = async (exe) => (await ps("-Command", `Get-CimInstance Win32_Process -Filter "Name='TetherQS.exe'" | ? ExecutablePath -eq '${quote(exe)}' | % ProcessId; exit 0`)).split(/\s+/).filter(Boolean).map(Number);

// The broken versions: ends at once, never answers, is no program at all (a file a scanner has damaged).
const stub = (name, body) => {
  writeFileSync(join(work, `${name}.rs`), `#![windows_subsystem = "windows"]\nfn main() { ${body} }`);
  execFileSync("rustc", ["-o", join(work, `${name}.exe`), join(work, `${name}.rs`)], { cwd: work });
};
stub("exits", "std::process::exit(3)");
stub("hangs", "std::thread::sleep(std::time::Duration::from_secs(600))");
writeFileSync(join(work, "damaged.exe"), Buffer.alloc(200_000, 7));
copyFileSync(QS_EXE, join(work, "good.exe"));
appendFileSync(join(work, "good.exe"), "a new version"); // the same program with another checksum

const web = createServer((q, r) => {
  const f = join(work, ...decodeURIComponent(q.url.split("?")[0]).split("/").filter((x) => x && x !== ".."));
  if (!f.includes("www") || !existsSync(f) || !/\.(json|exe)$/.test(f)) return r.writeHead(404).end();
  const b = readFileSync(f);
  r.writeHead(200, { "Content-Length": b.length }).end(b);
});
await new Promise((r) => web.listen(0, "127.0.0.1", r));

const CASES = {
  "ends at once": { file: "exits", error: /did not start.*ended at once/ },
  "never answers": { file: "hangs", error: /did not start.*no answer within 45 s/ },
  "is damaged": { file: "damaged", error: /did not start/ },
  "never answers, window closed meanwhile": { file: "hangs", leave: "button" },
  "never answers, closed from the taskbar meanwhile": { file: "hangs", leave: "close" },
  "never answers, Windows signs out meanwhile": { file: "hangs", leave: "signout" },
  "ends at once, required to install by itself": { file: "exits", forced: true, error: /did not start/ },
  "works": { file: "good", works: true },
};
const base = 9500 + 10 * Math.floor(Math.random() * 40), stamp = Date.now().toString(36);
async function one(name, c, i) {
  const dir = join(work, `c${i}`), exe = join(dir, "TetherQS.exe"), profile = `upd${stamp}${i}`;
  mkdirSync(join(dir, "Local"), { recursive: true });
  for (const k of ["test-admin.key", "test-updater.key"]) copyFileSync(join(KEYS, k), join(dir, k));
  copyFileSync(QS_EXE, exe);
  const before = sha(exe), offered = sha(join(work, `${c.file}.exe`));
  await run(TEST_INDEX, ["publish", dir, "windows-x86_64", join(work, `${c.file}.exe`), VERSION, "quick", ...(c.forced ? ["forced"] : [])]);
  const env = { ...process.env, TETHER_LANG: "en", TETHER_PROFILE: profile, LOCALAPPDATA: join(dir, "Local"), WEBVIEW2_USER_DATA_FOLDER: join(dir, "wv"),
    TETHER_DEV_API: `http://127.0.0.1:${web.address().port}/c${i}/www`, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${base + i}` };
  let b;
  try {
    // No pipes: the debug build has a console and would keep them open.
    await new Promise((r) => spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(HERE, "hidden-run.ps1"), "-Exe", exe], { env, stdio: "ignore" }).on("exit", r));
    const pid = (await until("the program to start", async () => { const l = await pids(exe); return l.length ? l : null; }))[0];
    b = await until("the window", () => chromium.connectOverCDP(`http://127.0.0.1:${base + i}`, { timeout: 5000 }), 90000, 1000);
    const p = await until("the page", () => b.contexts().flatMap((x) => x.pages())[0]);
    const update = () => p.evaluate(() => window.__TAURI_INTERNALS__.invoke("state")).then((s) => s.update);
    await until("the offer", async () => (await update()).available === VERSION, 90000);
    await until("the finished download", async () => (await update()).phase === "staged", 60000);
    const t0 = Date.now(), s = () => Math.round((Date.now() - t0) / 1000);
    if (!c.forced) await p.evaluate(() => window.__TAURI_INTERNALS__.invoke("update_install"));
    if (c.works) {
      await until("the old version to end", async () => !(await pids(exe)).includes(pid), 60000, 1000);
      await sleep(3000);
      const now = await pids(exe);
      if (!now.length || sha(exe) !== offered) throw new Error(`running ${now}, new file ${sha(exe) === offered}`);
      return `new version runs after ${s()} s`;
    }
    if (c.leave) {
      await until("the new version in its place", () => sha(exe) === offered, 30000);
      await until("the new version to start", async () => (await pids(exe)).length > 1, 20000);
      await sleep(2000);
      if (c.leave === "button") await p.getByRole("button", { name: "Close", exact: true }).click({ timeout: 5000 });
      else await ps("-File", join(HERE, "hidden-run.ps1"), "-Exe", `${process.env.SystemRoot}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe`, "-Args", `-NoProfile -ExecutionPolicy Bypass -File "${join(HERE, "win-msg.ps1")}" -Id ${pid} -What ${c.leave}`);
      await until("both to end", async () => (await pids(exe)).length === 0, 25000, 500);
      if (s() > 40) throw new Error("ended by the 45 s limit, not by leaving");
    } else {
      const error = await until("the message", async () => (await update()).error, 130000);
      if (!c.error.test(error)) throw new Error(`message: ${error}`);
      await until("the message in the window", () => p.evaluate((e) => document.body.innerText.includes(e), error), 10000);
      if (String(await pids(exe)) !== String(pid)) throw new Error(`running: ${await pids(exe)}, expected only ${pid}`);
      if (c.forced) {
        await sleep(75000); // longer than the countdown of 60 s: it must not try again by itself
        const u = await update();
        if (u.forced_at || u.installing || String(await pids(exe)) !== String(pid)) throw new Error(`tries again: ${JSON.stringify(u)}`);
      }
    }
    if (sha(exe) !== before) throw new Error("the previous version did not get its name back");
    if (existsSync(`${exe}.old`)) throw new Error("the previous version is still there as .old");
    return `previous version back after ${s()} s`;
  } finally {
    await b?.close().catch(() => {});
    for (const id of await pids(exe)) await ps("-Command", `Stop-Process -Id ${id} -Force -ErrorAction SilentlyContinue; exit 0`);
    // The profile's own config folder: it lies in the real roaming profile.
    rmSync(join(process.env.APPDATA, `Tether-QS-${profile}`), { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
  }
}
const only = process.argv.slice(2);
const list = Object.entries(CASES).filter(([n]) => !only.length || only.includes(n));
const ok = [];
for (const [i, [n, c]] of list.entries())
  ok.push(await one(n, c, i).then((d) => (console.log(`PASS  new version ${n}: ${d}`), true), (e) => (console.log(`FAIL  new version ${n}: ${e.message}`), false)));
web.close();
try { rmSync(work, { recursive: true, force: true, maxRetries: 20, retryDelay: 500 }); } catch (e) { console.log(`left behind: ${e.message}`); }
console.log(`${ok.filter(Boolean).length}/${ok.length} passed`);
process.exit(ok.every(Boolean) ? 0 : 1);
