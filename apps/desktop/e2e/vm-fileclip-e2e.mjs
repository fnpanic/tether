// Copy and paste of files between two Windows PCs through a session, both ways, like Ctrl+C / Ctrl+V in Explorer.
// Technician window on this PC's normal desktop (minimised at once): on a hidden desktop Explorer never asks for
// the file contents. This PC's clipboard is used; a text on it is put back at the end.
//   node e2e/vm-fileclip-e2e.mjs        Env: TECH_EXE, VM_IP, QS_CDP (9334)
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "playwright-core";
process.env.TETHER_LANG ??= "en"; // the texts looked for here (debug builds)

const { TECH_EXE: TECH, VM_IP, QS_CDP = 9334 } = process.env;
if (!TECH || !VM_IP) throw new Error("TECH_EXE and VM_IP are needed");
const CDP_PORT = 9248;
const DIR = mkdtempSync(join(tmpdir(), "tether-fclip-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const ps = (cmd) => execFileSync("powershell", ["-NoProfile", "-STA", "-Command", `Add-Type -AssemblyName System.Windows.Forms; ${cmd}`], { encoding: "utf8", timeout: 90000 }).trim();
const vm = (action, token) => execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), "vm-fileclip.ps1", "-Action", action, "-Token", token], { encoding: "utf8" });
const results = [];
const record = (name, ok, d = {}) => (results.push({ name, ok, ...d }), console.log(`${ok ? "PASS" : "FAIL"}  ${name}`, JSON.stringify(d)));
async function until(what, fn, timeout = 30000, every = 300) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const page = (b, f = () => true) => b.contexts().flatMap((c) => c.pages()).find(f);
const SAVED = `${DIR}.saved.txt`;
const kind = ps(`$t = [Windows.Forms.Clipboard]::GetText(); if ($t) { [IO.File]::WriteAllText('${SAVED}', $t); 'text' } elseif (@([Windows.Forms.Clipboard]::GetDataObject().GetFormats()).Count) { 'other' } else { 'empty' }`);
if (kind === "other") {
  console.log("FAIL  run: this PC's clipboard holds something other than text, which could not be put back; copy any text first");
  process.exit(1);
}
let tech;
try {
  const qsB = await until("TetherQS devtools", () => chromium.connectOverCDP(`http://${VM_IP}:${QS_CDP}`), 60000);
  const qs = page(qsB);
  const status = () => qs.locator('[data-testid="qs-status"]').innerText();
  await until("TetherQS ready", async () => (await status()).includes("Ready"), 90000);
  const id = await until("the ID", async () => (await qs.locator('[data-testid="qs-id"]').innerText()).replace(/\s/g, "").match(/^\d{9,}$/)?.[0]);
  const pw = await until("one-time password", () => qs.locator('[data-testid="qs-password"]').getAttribute("data-password"), 20000);
  tech = spawn(TECH, ["--connect", id, "--password-env", "TETHER_E2E_PW"], { stdio: "ignore", env: { ...process.env, TETHER_PROFILE: "fclip-tech", TETHER_E2E_PW: pw, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` } });
  const vB = await until("technician devtools", () => chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`, { timeout: 5000 }), 120000);
  const v = await until("session window", () => page(vB, (p) => p.url().includes("/session/")), 40000);
  const key = v.url().match(/session\/([0-9a-f]{32})/)[1];
  await until("first frame", () => v.evaluate(() => { const c = document.querySelector("canvas"); return !!c && c.width !== 300; }), 40000);
  await v.evaluate((label) => window.__TAURI_INTERNALS__.invoke("plugin:window|minimize", { label }), `s-${key}`).catch(() => {});
  await sleep(2000);

  // Remote PC -> this PC.
  const a = `r2l${Date.now()}`;
  vm("set", a);
  await until("the remote file on this clipboard", () => /FileGroupDescriptorW|FileDrop/.test(ps("[Windows.Forms.Clipboard]::GetDataObject().GetFormats() -join ','")), 20000).catch(() => {});
  ps(`$sh = New-Object -ComObject Shell.Application; $sh.Open('${DIR}'); $w = $null; for ($i=0; $i -lt 40 -and -not $w; $i++) { Start-Sleep -Milliseconds 250; $w = $sh.Windows() | Where-Object { $_.Document.Folder.Self.Path -eq '${DIR}' } | Select-Object -First 1 }; if (-not $w) { throw 'no Explorer window' }; $w.Document.Folder.Self.InvokeVerb('paste'); for ($i=0; $i -lt 60 -and -not (Test-Path '${DIR}\\${a}.txt'); $i++) { [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 300 }; Start-Sleep 1; $w.Quit()`);
  const got = readdirSync(DIR).includes(`${a}.txt`) ? readFileSync(join(DIR, `${a}.txt`), "utf8") : null;
  record("a file copied on the remote PC pastes here with its content", got === `content-${a}`, { got });

  // This PC -> remote PC.
  const b = `l2r${Date.now()}`;
  const f = join(DIR, `${b}.txt`);
  writeFileSync(f, `content-${b}`);
  ps(`$c = New-Object System.Collections.Specialized.StringCollection; [void]$c.Add('${f}'); [Windows.Forms.Clipboard]::SetFileDropList($c)`);
  await sleep(3000);
  const out = vm("paste", b);
  record("a file copied here pastes on the remote PC with its content", out.includes(`content-${b}`), { out: out.trim().slice(-250) });
} catch (e) {
  record("run", false, { error: e.message });
} finally {
  tech?.kill();
  if (kind === "text") {
    ps(`[Windows.Forms.Clipboard]::SetText([IO.File]::ReadAllText('${SAVED}'))`);
    rmSync(SAVED, { force: true });
  }
  rmSync(DIR, { recursive: true, force: true });
  console.log(`${results.filter((r) => r.ok).length}/${results.length} passed`);
  process.exit(results.every((r) => r.ok) ? 0 : 1);
}
