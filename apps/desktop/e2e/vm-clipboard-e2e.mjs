// Clipboard between two Windows users of the test VM, each with a clipboard of their own: text and files by copy and
// paste, both ways, through a session of Tether (the customer's Windows session) with TetherQS (the second user's).
// Nothing opens on this PC and its clipboard is not touched.
//   VM_IP=<address> node e2e/vm-clipboard-e2e.mjs
// Env: TECH_EXE, QS_EXE; RDP as for vm-two-users-e2e.mjs, but without a shared clipboard (xfreerdp -clipboard), <ip> becomes the VM's address. The start state is saved already
// (vm-relay.mjs, or vm-service.ps1 -NoCheckpoint -Action save).
import { execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";

const { TECH_EXE, QS_EXE, VM_IP, RDP } = process.env;
if (!TECH_EXE || !QS_EXE || !VM_IP || !RDP) throw new Error("TECH_EXE, QS_EXE, VM_IP and RDP are needed");
const TMP = mkdtempSync(join(tmpdir(), "vm-clipboard-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
const record = (name, ok, d) => (ok || failed++, console.log(`${ok ? "PASS" : "FAIL"}  ${name}${d ? `  ${JSON.stringify(d).slice(0, 400)}` : ""}`));
async function until(what, fn, timeout = 30000, every = 500) {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(every)) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
  }
  throw new Error(`timeout waiting for ${what}`);
}
const vm = (script, ...a) => {
  const out = execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "../../../tools/vm/vm-run.ps1"), script, ...a], { encoding: "utf8", maxBuffer: 1 << 26 });
  if (/^FAILED/m.test(out)) throw new Error(`${script}: failed`); // its output may hold a password
  return out;
};
const second = (...a) => { const o = vm("vm-second-user.ps1", "-Action", ...a); return o.slice(o.indexOf("RESULT") + 6).trim(); };
/** A script in that user's Windows session, where their clipboard is. */
function as(user, script) {
  const f = join(TMP, "s.ps1");
  writeFileSync(f, `\ufeff$ProgressPreference = 'SilentlyContinue'; Add-Type -AssemblyName System.Windows.Forms; $d = 'C:\\Users\\Public\\tether-clip'\n${script}`);
  const o = vm("vm-service.ps1", "-NoCheckpoint", "-Action", ...(user ? ["user", "-User", user] : ["exec"]), "-File", f);
  return o.slice(o.search(/^RESULT\r?$/m) + 6).trim();
}
const page = (b, f = () => true) => b.contexts().flatMap((c) => c.pages()).find((p) => !p.url().startsWith("devtools") && f(p));
/** Takes the files from the clipboard as Explorer does; its own "Paste" needs a desktop somebody looks at. */
const PASTE = String.raw`using System; using System.IO; using System.Runtime.InteropServices; using System.Runtime.InteropServices.ComTypes; using System.Text; using System.Windows.Forms;
public static class Paste {
  public static void To(string dir) {
    var o = Clipboard.GetDataObject();
    var list = ((MemoryStream)o.GetData("FileGroupDescriptorW")).ToArray(); // a count, then a FILEDESCRIPTORW of 592 bytes for each
    for (int i = 0; i < BitConverter.ToInt32(list, 0); i++) {
      var name = Encoding.Unicode.GetString(list, 4 + 592 * i + 72, 520).Split('\0')[0];
      var f = new FORMATETC { cfFormat = (short)DataFormats.GetFormat("FileContents").Id, dwAspect = DVASPECT.DVASPECT_CONTENT, lindex = i, tymed = TYMED.TYMED_ISTREAM };
      STGMEDIUM m; ((System.Runtime.InteropServices.ComTypes.IDataObject)o).GetData(ref f, out m);
      var from = (IStream)Marshal.GetObjectForIUnknown(m.unionmember);
      var buf = new byte[65536]; var n = Marshal.AllocHGlobal(4);
      using (var to = File.Create(Path.Combine(dir, Path.GetFileName(name)))) while (true) { from.Read(buf, buf.Length, n); int got = Marshal.ReadInt32(n); if (got == 0) break; to.Write(buf, 0, got); }
    }
  }
}`;
/** Copies in one session and pastes in the other. */
async function both(from, to, what) {
  const n = randomBytes(4).toString("hex"), text = `Grüße € ${n}\r\nzweite Zeile`, b64 = Buffer.from(text, "utf16le").toString("base64");
  as(from, `[Windows.Forms.Clipboard]::SetText([Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('${b64}')))`);
  let got;
  await until("the text", () => (got = as(to, "[Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes([Windows.Forms.Clipboard]::GetText()))")) === b64, 20000, 1000).catch(() => {});
  record(`${what}: text with umlauts and two lines`, got === b64, { got: Buffer.from(got, "base64").toString("utf16le").slice(0, 80) });
  const sums = "Sort-Object Name | ForEach-Object { \"$($_.Name) $($_.Length) $((Get-FileHash $_.FullName).Hash)\" }";
  const src = as(from, `$s = "$d\\src-${n}"; New-Item -ItemType Directory $s | Out-Null
    $b = New-Object byte[] 6000000; (New-Object Random).NextBytes($b); [IO.File]::WriteAllBytes("$s\\big ${n}.bin", $b); [IO.File]::WriteAllText("$s\\$([char]0xDC)bersicht ${n}.txt", 'content')
    $c = New-Object Collections.Specialized.StringCollection; Get-ChildItem $s | ForEach-Object { [void]$c.Add($_.FullName) }; [Windows.Forms.Clipboard]::SetFileDropList($c)
    Get-ChildItem $s | ${sums}`);
  let formats;
  await until("the files on the other clipboard", () => /FileGroupDescriptorW|FileDrop/.test(formats = as(to, "[Windows.Forms.Clipboard]::GetDataObject().GetFormats() -join ','")), 20000, 1000).catch(() => {});
  const dst = as(to, `$t = "$d\\dst-${n}"; New-Item -ItemType Directory $t | Out-Null
    Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
${PASTE}
'@
    [Paste]::To($t)
    Get-ChildItem $t | ${sums}`);
  record(`${what}: two files, 6 MB, with their names and contents`, src.split("\n").length === 2 && dst === src, { formats, dst, src });
}

let rdp;
try {
  as(null, "New-Item -ItemType Directory -Force $d | Out-Null; icacls $d /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null");
  vm("vm-p2p.ps1", "-Qs", QS_EXE);
  vm("vm-tech-run.ps1", "-Exe", TECH_EXE);
  const pass = second("setup").split(/\s/)[0];
  rdp = spawn(RDP.replace("<ip>", VM_IP), { shell: true, stdio: ["pipe", "ignore", "ignore"] });
  rdp.stdin.write(`${pass}\n`);
  await until("the second user's session", () => /second\s.*Active/.test(second("state")), 150000, 5000);
  await sleep(20000); // first sign-in: the profile is made
  second("start");
  const qsB = await until("TetherQS", () => chromium.connectOverCDP(`http://${VM_IP}:9336`, { timeout: 5000 }), 120000, 2000);
  const qs = await until("its page", () => page(qsB));
  const state = () => qs.evaluate(() => window.__TAURI_INTERNALS__.invoke("state"));
  const { id, password } = await until("Ready", async () => { const s = await state(); return s.status === 1 && s.password && s; }, 120000, 1000).catch(async (e) => { const { status, password: p, ...r } = await state(); throw new Error(`${e.message}: status ${status}, password ${p ? "there" : "missing"}, ${Object.keys(r)}`); });
  vm("vm-tech-run.ps1", "-Connect", String(id).replace(/\s/g, ""), "-Password", password);
  const vB = await until("the technician", () => chromium.connectOverCDP(`http://${VM_IP}:9235`, { timeout: 5000 }), 90000);
  const v = await until("the session window", () => page(vB, (p) => p.url().includes("/session/")), 40000);
  await until("the picture", () => v.evaluate(() => [...document.querySelectorAll("canvas")].some((c) => c.width > 300)), 60000);
  record("(two Windows sessions: the technician's and the TetherQS)", (await state()).clients.length === 1, { sessions: second("state").match(/^\s*>?(customer|second)\s.*$/gm) });
  await sleep(3000);
  await both("second", "customer", "from the remote PC");
  await both("customer", "second", "to the remote PC");
  // The check must be able to fail: without the permission nothing arrives.
  await qs.getByRole("switch", { name: /clipboard/i }).click();
  await sleep(2000);
  const n = randomBytes(4).toString("hex");
  as("customer", `[Windows.Forms.Clipboard]::SetText('blocked ${n}')`);
  await sleep(6000);
  record("clipboard switched off in TetherQS: text does not arrive any more", !as("second", "[Windows.Forms.Clipboard]::GetText()").includes(n));
} catch (e) {
  record("run", false, { error: String(e.message).slice(0, 400) });
} finally {
  try { vm("vm-tech-run.ps1", "-Stop"); second("stop"); } catch (e) { console.log(e.message); }
  rdp?.kill();
  rmSync(TMP, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
