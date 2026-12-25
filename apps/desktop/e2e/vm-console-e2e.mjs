// End-to-end: "Type clipboard text" into console windows, Windows Terminal and a normal text field of
// the test VM, with a German and an English keyboard layout there. The text goes through
// session_type_text, the command behind the menu entry, so the clipboard of this PC is not touched.
//   node e2e/vm-console-e2e.mjs
// Env: TECH_EXE, VM_IP, QS_CDP, ONLY (line-de,terminal-us,...), SHOTS (folder for pictures). Technician on an invisible desktop.
import { execFileSync } from "node:child_process";
import { join, resolve } from "node:path";
import { chromium } from "playwright-core";

const TECH = process.env.TECH_EXE;
if (!TECH || !process.env.VM_IP) throw new Error("TECH_EXE and VM_IP are needed");
const CDP_PORT = 9247;
const HIDDEN = resolve(import.meta.dirname, "hidden-run.ps1");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = (b) => b.contexts().flatMap((c) => c.pages());
const ipc = (p, cmd, args = {}) => p.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
let failed = 0;
const record = (name, ok, d) => (ok || failed++, console.log(`${ok ? "PASS" : "FAIL"}  ${name}${d ? `  ${JSON.stringify(d)}` : ""}`));
async function until(what, fn, timeout = 30000, every = 300) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const vm = (...a) => {
  const out = execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), "vm-console.ps1", ...a], { encoding: "utf8" });
  const m = out.match(/^RESULT ?(.*)$/m);
  if (!m) throw new Error(`vm-console ${a.join(" ")}: ${out.slice(-300)}`);
  return m[1].trim();
};
// The page has several canvases; an unused one is 0 or 300 wide.
const pictureWidth = (v) => v.evaluate(() => Math.max(0, ...[...document.querySelectorAll("canvas")].map((c) => c.width).filter((w) => w > 300)));
const arrived = () => Buffer.from(vm("-Action", "read"), "base64").toString("utf8");
const killTech = () => execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -eq '${resolve(TECH)}' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`], { stdio: "ignore" });

// What each layout has on its keys, dead keys included; no quote, the prompt test puts it into quotes.
const TEXT = {
  de: "Aa Zz Yy 0189 @\\{}[]|~€ ^`´ äöüß ÄÖÜ é À !\"§$%&/()=?+*#-_<>,;.:",
  us: "Aa Zz Yy 0189 @\\{}[]|~ ^` !\"#$%&/()=?+*-_<>,;.:",
};
const LACKS = { de: "ñ ø", us: "ä ß é €" }; // typed another way
const PASSWORD = "xK9@vL{2}m\\Q~7[w]Pz|".repeat(10);

let b;
try {
  const qsB = await until("TetherQS in the VM", () => chromium.connectOverCDP(`http://${process.env.VM_IP}:${process.env.QS_CDP || 9334}`), 60000, 1000);
  const qs = await until("TetherQS page", () => pages(qsB).find((p) => !p.url().startsWith("devtools")));
  await until("TetherQS ready", async () => (await qs.locator('[data-testid="qs-status"]').innerText()).includes("Ready"), 90000, 1000);
  const id = (await qs.locator('[data-testid="qs-id"]').innerText()).replace(/\s/g, "");
  const pw = await qs.locator('[data-testid="qs-password"]').getAttribute("data-password");
  killTech();
  const env = { ...process.env, TETHER_PROFILE: "console-tech", TETHER_E2E_PW: pw, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` };
  execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", HIDDEN, "-Exe", TECH, "-Args", `--connect ${id} --password-env TETHER_E2E_PW`], { env, stdio: "ignore" });
  b = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`), 60000);
  const v = await until("session window", () => pages(b).find((p) => p.url().includes("/session/")), 40000);
  const key = v.url().match(/session\/([0-9a-f]{32})/)[1];
  await until("first frame", async () => {
    const accept = qs.getByRole("button", { name: "Accept" });
    if (await accept.isVisible().catch(() => false)) await accept.click();
    return pictureWidth(v);
  }, 60000);
  const width = await pictureWidth(v);
  const mouse = (mask, x, y) => ipc(v, "session_mouse", { key, mask, x, y, alt: false, ctrl: false, shift: false, command: false });
  const type = (text) => ipc(v, "session_type_text", { key, text });

  const kinds = ["line", "psreadline", "terminal", "form"].flatMap((k) => ["de", "us"].map((l) => [k, l]));
  for (const [kind, layout] of kinds.filter(([k, l]) => !process.env.ONLY || process.env.ONLY.split(",").includes(`${k}-${l}`))) {
    const lines = [TEXT[layout], PASSWORD, LACKS[layout]];
    try {
      const st = vm("-Action", "start", "-Kind", kind, "-Layout", layout);
      const x = Math.round(width / 2);
      for (const m of [0, 1 | 8, 2 | 8]) await mouse(m, x, 200), await sleep(120);
      await sleep(800);
      for (const l of lines) await type(kind === "psreadline" ? `put '${l}'\n\n` : `${l}\n\n`), await sleep(1500);
      if (process.env.SHOTS) await v.screenshot({ path: join(process.env.SHOTS, `${kind}-${layout}.png`) });
      const want = lines.join("\n");
      let got = "";
      for (let i = 0; i < 6; i++) {
        got = arrived().split("\n").filter(Boolean).join("\n");
        if (got === want) break;
        await sleep(1500);
      }
      const g = got.split("\n");
      ["layout's own characters", "200 characters in order", "characters the layout lacks"].forEach((n, i) =>
        record(`${kind}, ${layout}: ${n}`, g[i] === lines[i], g[i] === lines[i] ? undefined : { want: lines[i], got: g[i] ?? "", st }));
    } catch (e) {
      record(`${kind}, ${layout}`, false, { error: String(e.message).slice(0, 300) });
    }
  }
} catch (e) {
  record("run", false, { error: String(e.message).slice(0, 300) });
} finally {
  await b?.close().catch(() => {});
  killTech();
  try { vm("-Action", "stop"); } catch (e) { console.log(String(e.message)); }
}
process.exit(failed ? 1 : 0);
