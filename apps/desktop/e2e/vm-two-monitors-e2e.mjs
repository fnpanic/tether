// Two real pictures at once: a second window (src-tauri/src/second.rs) with another monitor of the installed Windows
// service in the test VM. The VM has one monitor: its second user is signed in by Remote Desktop with two
// (rdp-monitors.py), which Windows treats as real ones with their own sizes and places. A window on each shows a bar code
// (a clock, the monitor's left edge) and motion, and logs mouse and keys. The technician runs on this PC's hidden desktop.
// Not here: the keyboard hook (Win, Alt+Tab), which works only on the visible desktop, TetherQS, and Macs.
//   node e2e/vm-two-monitors-e2e.mjs [both,clicks,change,record,keys,uac,cut,decoder,load,line,removed]
// Env: NEW_SETUP and TECH_EXE (its tether.exe), KEYS, TEST_INDEX, BIN as for vm-terminal-e2e.mjs; FREERDP as in
// rdp-monitors.py; ffprobe in PATH; START_STATE and how the VM and the relay are used: see vm-programs.mjs. Takes about 20 minutes.
import { spawn } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import { readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { adminCall, app, call, check, close, installHost, inVm, ip, noListener, only, open, pagesOf, policy, prepareHost, ps, pub, put, PW, redial, run, says, secondUser, sleep, slowLine, startRelay, test, until, wire, work, wslPath } from "./vm-programs.mjs";

const { NEW_SETUP, TECH_EXE, KEYS, TEST_INDEX, FREERDP = "~/t071-rdp/root" } = process.env;
if (![NEW_SETUP, TECH_EXE, TEST_INDEX].every(Boolean)) throw new Error("NEW_SETUP, TECH_EXE and TEST_INDEX are needed");
const PARTS = ["both", "clicks", "change", "record", "keys", "uac", "cut", "decoder", "load", "line", "removed"];
const parts = process.argv[2]?.split(",") ?? PARTS;
if (!parts.every((p) => PARTS.includes(p))) throw new Error(`the parts are ${PARTS}`);
const off = { state: "off" }, locked = (value) => ({ state: "locked", value });
const RULES = { "permission.clipboard": off, "permission.audio": off, "network.direct": locked("auto"), "policy.fast-apply": locked("Y"), "security.verification-method": locked("both"), "recording.folder": locked(join(work, "rec")) };
const LEFT = "1280x800+0+0 1024x768-1024+200";
const BOARD = "C:\\Users\\Public\\tether-board";
const BOARD_CS = String.raw`using System; using System.Collections.Generic; using System.Diagnostics; using System.Drawing; using System.IO; using System.Linq; using System.Runtime.InteropServices; using System.Windows.Forms;
public class Board : Form {
  [StructLayout(LayoutKind.Sequential)] struct R { public int l, t, r, b; }
  delegate bool Each(IntPtr m, IntPtr dc, ref R r, IntPtr p);
  [DllImport("user32")] static extern bool EnumDisplayMonitors(IntPtr dc, IntPtr clip, Each f, IntPtr p);
  [DllImport("user32")] static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32")] static extern short GetAsyncKeyState(int k);
  static string dir; static bool scroll; static Bitmap text; static Stopwatch clock = Stopwatch.StartNew(); // Windows' own time is set now and then
  static List<Board> all = new List<Board>(); static List<Rectangle> known = new List<Rectangle>();
  static void Log(string s) { File.AppendAllText(dir + "\\board.log", s + "\r\n"); }
  Board(Rectangle r) { FormBorderStyle = FormBorderStyle.None; StartPosition = FormStartPosition.Manual; AutoScaleMode = AutoScaleMode.None; TopMost = true; DoubleBuffered = true; KeyPreview = true; ShowInTaskbar = false; Bounds = r; }
  protected override void OnMouseDown(MouseEventArgs e) { var p = PointToScreen(e.Location); Log("down " + p.X + " " + p.Y); }
  protected override void OnMouseUp(MouseEventArgs e) { var p = PointToScreen(e.Location); Log("up " + p.X + " " + p.Y); }
  protected override void OnKeyDown(KeyEventArgs e) { Log("key " + e.KeyCode); e.Handled = true; }
  protected override void OnKeyUp(KeyEventArgs e) { Log("keyup " + e.KeyCode); e.Handled = true; }
  protected override void OnPaint(PaintEventArgs e) {
    var g = e.Graphics; long ms = clock.ElapsedMilliseconds;
    if (scroll) for (int y = -(int)(ms / 4 % 1024); y < Height; y += 1024) g.DrawImageUnscaled(text, 0, y);
    else { g.Clear(Bounds.Location.IsEmpty ? Color.SteelBlue : Color.SeaGreen); g.FillRectangle(Brushes.White, (int)(ms / 3 % Width), Height / 2, 60, 60); }
    uint v = (uint)ms; ushort x = (ushort)(short)Bounds.X; ulong bits = (ulong)v << 24 | (ulong)x << 8 | (byte)(v + (v >> 8) + (v >> 16) + (v >> 24) + x + (x >> 8) + 90);
    for (int i = 0; i < 56; i++) g.FillRectangle((bits >> (55 - i) & 1) == 1 ? Brushes.Black : Brushes.White, 40 + 12 * i, 40, 12, 40);
  }
  static void Look() {
    var now = new List<Rectangle>(); EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, (IntPtr m, IntPtr dc, ref R r, IntPtr p) => { now.Add(Rectangle.FromLTRB(r.l, r.t, r.r, r.b)); return true; }, IntPtr.Zero);
    if (now.Count > 0 && !now.SequenceEqual(known)) {
      known = now; foreach (var f in all) f.Dispose(); all.Clear();
      foreach (var r in now) { var f = new Board(r); all.Add(f); f.Show(); f.Bounds = r; }
      Log("monitors " + string.Join(" ", now.Select(r => r.Width + "x" + r.Height + (r.X < 0 ? "" : "+") + r.X + (r.Y < 0 ? "" : "+") + r.Y)));
    }
    scroll = File.Exists(dir + "\\scroll");
    if (File.Exists(dir + "\\held")) { File.Delete(dir + "\\held"); Log("held " + string.Join(" ", Enumerable.Range(1, 254).Where(k => (GetAsyncKeyState(k) & 0x8000) != 0))); }
  }
  public static void Run(string d) {
    dir = d; SetProcessDpiAwarenessContext((IntPtr)(-4));
    text = new Bitmap(3840, 1024); var rnd = new Random(1);
    using (var g = Graphics.FromImage(text)) using (var f = new Font("Consolas", 11)) { g.Clear(Color.White); for (int y = 0; y < 1024; y += 16) g.DrawString(string.Concat(Enumerable.Range(0, 480).Select(_ => (char)rnd.Next(33, 126))), f, Brushes.Black, 0, y); }
    var draw = new Timer { Interval = 15 }; draw.Tick += (s, e) => { foreach (var f in all) f.Invalidate(); }; draw.Start();
    var look = new Timer { Interval = 500 }; look.Tick += (s, e) => Look(); look.Start();
    Look(); Application.Run();
  }
}`;
let T, V, H, S, rdp, password; // technician, its first window, the second one's; the VM, its Remote Desktop
const J = JSON.stringify;

// ---- the monitors ----
const board = async (script) => (await inVm(script)).trim().split(/\r?\n/).filter(Boolean);
const logged = (what) => board(`Get-Content ${BOARD}\\board.log | Where-Object { $_ -match '${what}' }`);
const clear = () => inVm(`Clear-Content ${BOARD}\\board.log`);
const scroll = (yes) => inVm(yes ? `New-Item -Force ${BOARD}\\scroll | Out-Null` : `Remove-Item ${BOARD}\\scroll -ErrorAction SilentlyContinue`).then(() => sleep(1500));
/** Remote Desktop with these monitors, the main one first; a second one takes the Windows session over. */
async function connect(monitors, ...options) {
  const old = rdp;
  rdp = spawn("wsl", ["-d", "Ubuntu-22.04", "--", "env", `FREERDP=${FREERDP}`, "python3", wslPath(join(import.meta.dirname, "rdp-monitors.py")), ip, "second", ...options], { stdio: ["pipe", "ignore", process.env.VERBOSE ? "inherit" : "ignore"] });
  rdp.stdin.write(`${password}\n${monitors}\n`);
  if (old) await sleep(8000), old.stdin.end();
}
const same = (monitors) => until(`the monitors ${monitors}`, async () => (await logged("^monitors")).at(-1) === `monitors ${monitors}`, 40000, 1000);
/** As if somebody plugged, unplugged, moved or set up monitors at the computer. */
async function arrange(monitors) {
  rdp.stdin.write(`${monitors}\n`);
  await same(monitors);
}
async function signIn() {
  password = (await secondUser("setup")).split(/\s/)[0];
  await connect(LEFT);
  await until("the second user's session", async () => /second\s.*Active/.test(await secondUser("state")), 150000, 5000);
  await sleep(20000); // first sign-in: the profile is made
  await inVm(`New-Item -ItemType Directory -Force ${BOARD} | Out-Null; icacls ${BOARD} /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
Set-Content ${BOARD}\\board.cs -Encoding UTF8 @'
${BOARD_CS}
'@
Set-Content ${BOARD}\\board.ps1 -Encoding UTF8 'Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition (Get-Content ${BOARD}\\board.cs -Raw); [Board]::Run("${BOARD.replaceAll("\\", "\\\\")}")'`);
  await inVm(`Start-Process powershell -WindowStyle Hidden '-NoProfile -ExecutionPolicy Bypass -File ${BOARD}\\board.ps1'`, "user", "-User", "second");
  await same(LEFT);
  await sleep(5000);
  await inVm("Stop-Process -Name StartMenuExperienceHost -Force -ErrorAction SilentlyContinue"); // open after a first sign-in, over the bar code
}

// ---- the pictures ----
/** In the page: reads the bar code of every picture that is drawn, and counts the key frames that arrive. */
function meter() {
  if (window.__m) return;
  const m = (window.__m = { s: [], keys: 0, bad: 0 });
  const read = (ctx) => {
    if (!ctx.canvas.isConnected || ctx.canvas.width < 720) return;
    const d = ctx.getImageData(40, 60, 672, 1).data;
    const num = (from, n) => { let v = 0; for (let i = from; i < from + n; i++) v = v * 2 + (d[(12 * i + 6) * 4 + 1] < 128 ? 1 : 0); return v; };
    const v = num(0, 32), x = num(32, 16), sum = (v & 255) + ((v >>> 8) & 255) + ((v >>> 16) & 255) + (v >>> 24) + (x & 255) + (x >> 8) + 90;
    if (sum % 256 !== num(48, 8)) return void m.bad++;
    m.s.push([performance.timeOrigin + performance.now(), v, x > 32767 ? x - 65536 : x]);
  };
  const C = CanvasRenderingContext2D.prototype, { drawImage, putImageData } = C, { decode } = VideoDecoder.prototype;
  C.drawImage = function (...a) { drawImage.apply(this, a); if (a[0] instanceof VideoFrame) read(this); };
  C.putImageData = function (i, ...a) { putImageData.call(this, i, ...a); if (i.height === this.canvas.height) read(this); }; // decoded natively
  VideoDecoder.prototype.decode = function (c) { if (c.type === "key") m.keys++; return decode.call(this, c); };
}
let clock = Infinity; // PC minus VM clock with the fastest picture so far: ages are above that one
/** `ms` of a window's pictures: how many, of which monitor (its left edge), the longest time without a new one, their age. */
async function watch(p, ms) {
  await p.evaluate(meter);
  const { s, keys, bad, size } = await p.evaluate(async (ms) => {
    Object.assign(window.__m, { s: [], keys: 0, bad: 0 });
    await new Promise((r) => setTimeout(r, ms));
    const c = document.querySelector("canvas");
    return { ...window.__m, size: `${c.width}x${c.height}` };
  }, ms);
  const longest = (i) => Math.round(Math.max(0, ...s.slice(1).map((x, n) => x[i] - s[n][i])));
  for (const x of s) clock = Math.min(clock, x[0] - x[1]);
  const age = s.map((x) => Math.round(x[0] - x[1] - clock)), mid = (a) => [...a].sort((x, y) => x - y)[a.length >> 1];
  return { pictures: s.length, new: new Set(s.map((x) => x[1])).size, of: [...new Set(s.map((x) => x[2]))].join(), size, gap: longest(0), hostGap: longest(1), keys, bad, age: mid(age), oldest: Math.max(0, ...age), at: s.map((x) => x[0]), ages: age };
}
const short = ({ at, ages, ...r }) => J(r).replace(/"/g, "");
const both = (ms) => Promise.all([watch(H, ms), watch(S, ms)]);
const moves = (r, x, size) => r.new >= 8 && r.of === String(x) && r.size === size;
const click = (p, name) => p.evaluate((n) => [...document.querySelectorAll("button")].find((b) => b.ariaLabel === n).click(), name);
const findSecond = (t = T) => pagesOf(t.b).find((p) => /\/session\/[0-9a-f]+\/2/.test(p.url()));
async function openSecond(t = T, first = H) {
  await click(first, "Show display 2 in a second window");
  const p = await until("the second window", () => findSecond(t), 20000, 50);
  await until("its picture", async () => (await watch(p, 300)).pictures, 30000, 50);
  return p;
}
/** A session with the first window's picture. The password is typed once. */
async function session(t = T) {
  await t.p.evaluate(() => localStorage.setItem("tether.sharpen", "off")); // one pixel of the canvas is one of the monitor
  const p = await open(t, V);
  p.behind = 0; // how often the decoder here was too slow: then this side asks for a key frame
  p.on("console", (m) => /\[video\].*frames behind/.test(m.text()) && p.behind++);
  await until("the picture", async () => {
    const pw = p.locator("#pw"), current = p.getByRole("button", { name: /Current/ });
    if (await pw.isVisible()) await p.getByRole("checkbox").check(), await pw.fill(PW), await pw.press("Enter"), await sleep(1000);
    if (await current.isVisible()) await current.click(); // two people are signed in there
    return (await watch(p, 500)).pictures;
  }, 90000).catch(async (e) => { throw new Error(`${e.message}; the window says: ${(await says(p)).replace(/\s+/g, " ").slice(0, 300)}`); });
  return p;
}
async function start() {
  await close(T);
  H = await session();
  S = await openSecond();
}
/** The connection window at the computer. */
async function card() {
  const b = await chromium.connectOverCDP(`http://${ip}:9237`, { timeout: 5000 });
  return until("the card", () => pagesOf(b).find((x) => x.url().includes("/cm")), 15000);
}
const connects = async () => (await (await adminCall("GET", `/api/admin/audit?limit=200&device=${V.id}`)).json()).filter((r) => r.action === "connect").length;
const hostLog = (what) => board(`Get-ChildItem (Join-Path (Split-Path $config) log\\server) -Filter *.log | Sort-Object LastWriteTime | Select-String '${what}' | ForEach-Object Line`);

async function at(p, fx, fy) {
  const r = await p.locator("canvas").boundingBox();
  await p.mouse.move(r.x + r.width * fx, r.y + r.height * fy);
  await p.mouse.down();
  await p.mouse.up();
  await sleep(250);
}
/** Clicks at the corners and in the middle of both windows, compared with what Windows got. */
async function corners(what) {
  const mon = (await logged("^monitors")).at(-1).split(" ").slice(1).map((g) => g.match(/(\d+)x(\d+)([+-]\d+)([+-]\d+)/).slice(1).map(Number));
  for (const [name, p, [w, h, x, y]] of [["first", H, mon[0]], ["second", S, mon[1]]]) {
    await clear();
    const want = [];
    // The last one of each axis is the picture's very edge.
    for (const [fx, fy] of [[0, 0], [0.99999, 0], [0, 0.99999], [0.99999, 0.99999], [0.5, 0.5]]) {
      await at(p, fx, fy);
      const to = `${x + Math.min(w - 1, Math.round(fx * w))} ${y + Math.min(h - 1, Math.round(fy * h))}`;
      want.push(`down ${to}`, `up ${to}`);
    }
    await sleep(700);
    const got = await logged("^(down|up)");
    check(`${what}, ${name} window: clicks at the corners and in the middle arrive there, to the pixel`, J(got) === J(want), J(got) === J(want) ? `${w}x${h} at ${x},${y}` : `${got} instead of ${want}`);
  }
}

/** Env SHOTS, a folder: both windows as they are at the end of a part. */
const shots = async (part) => { if (process.env.SHOTS) for (const [n, p] of [[1, H], [2, S]]) await p?.screenshot({ path: join(process.env.SHOTS, `${part}-${n}.png`), timeout: 5000 }).catch(() => {}); };

const RUN = {
  async both() {
    const before = await connects();
    H = await session();
    // Opened and closed three times: the first picture goes on. `hostGap` is the time between two pictures at the computer.
    // The first time in a run the decoder here falls behind for about a second (2026-12-28, nearly every run).
    // Drawn gaps were 0.1 to 0.5 s then; a picture that is started anew pauses for about 2.2 s (measured in `change`).
    const goesOn = (r) => r.pictures > 0 && r.of === "0" && r.gap <= 1000 && r.keys <= H.behind;
    const detail = (r) => `${short(r)}${H.behind ? `; the decoder here was behind ${H.behind} times and asked for a key frame` : ""}`;
    for (let i = 1; i <= 3; i++) {
      H.behind = 0;
      let w = watch(H, 7000);
      await sleep(500);
      S = await openSecond();
      let r = await w;
      check(`second window opened (${i}): the first picture goes on, the computer does not start it anew`, goesOn(r), detail(r));
      if (i === 3) break;
      const events = async () => (await hostLog("(new|stop) video service: monitor1")).map((l) => l.match(/(new|stop) video service/)[1]), n = (await events()).length;
      H.behind = 0;
      w = watch(H, 5000);
      await sleep(500);
      await click(H, "Close the second window");
      r = await w;
      check(`second window closed (${i}): the first picture goes on, the computer does not start it anew`, goesOn(r) && !findSecond(), detail(r));
      check(`second window closed (${i}): the computer stops that monitor's picture`, await until("the stop", async () => { const e = await events(); return e.length > n && e.at(-1) === "stop"; }, 10000).then(() => true, () => false), (await events()).join(" "));
    }
    const [a, b] = await both(5000);
    check("both pictures move at the same time, each of its own monitor", moves(a, 0, "1280x800") && moves(b, -1024, "1024x768"), `${short(a)} ${short(b)}`);
    const entries = (await connects()) - before;
    check("one login, one entry at the relay", entries === 1, `${entries}`);
  },

  async clicks() {
    for (const [what, monitors] of [["second to the left, lower and smaller", LEFT], ["second to the right", "1280x800+0+0 1024x768+1280+100"], ["second above and larger", "1280x800+0+0 1600x900+0-900"]]) {
      await arrange(monitors);
      await sleep(3000);
      if (!findSecond()) S = await openSecond();
      await corners(what);
    }
    await connect(LEFT, "/scale-desktop:150", "/scale-device:140");
    await sleep(6000);
    const scale = await inVm("Add-Type 'using System; using System.Runtime.InteropServices; public static class Q { [DllImport(\"user32\")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v); [DllImport(\"user32\")] public static extern IntPtr MonitorFromPoint(long p, int f); [DllImport(\"shcore\")] public static extern int GetDpiForMonitor(IntPtr m, int t, out int x, out int y); }'; [void][Q]::SetProcessDpiAwarenessContext(-4); $x = $y = 0; [void][Q]::GetDpiForMonitor([Q]::MonitorFromPoint(0, 1), 0, [ref]$x, [ref]$y); $x", "user", "-User", "second");
    await same(LEFT);
    await start();
    check("(Windows scales to 150 %)", scale.trim() === "144", `${scale.trim()} dpi`);
    await corners("Windows scaling 150 %");
    await connect(LEFT);
    await sleep(6000);
    await start();
  },

  async change() {
    await arrange(LEFT);
    if (!findSecond()) S = await openSecond();
    for (const [w, h] of [[1600, 900], [800, 600], [1024, 768]]) {
      const x = -w, r = watch(H, 9000);
      await arrange(`1280x800+0+0 ${w}x${h}${x}+100`);
      const first = await r, [a, b] = await until("the new size", async () => { const r = await both(2000); return r[1].size === `${w}x${h}` && r; }, 20000);
      check(`the second monitor gets ${w}x${h}: its window shows it, the first keeps its own`, moves(b, x, `${w}x${h}`) && first.of === "0" && a.of === "0" && a.size === "1280x800", `first meanwhile ${short(first)}; second ${short(b)}`);
      await corners(`now ${w}x${h}`);
    }
    let r = watch(H, 12000);
    await arrange("1280x800+0+0");
    const closed = await until("the second window to close", () => !findSecond(), 15000).then(() => true, () => false);
    r = await r;
    const a = await watch(H, 3000);
    check("the second monitor is unplugged: its window closes, the first goes on", closed && moves(a, 0, "1280x800"), `meanwhile ${short(r)}; then ${short(a)}`);
    await arrange(LEFT);
    await until("the button", () => H.evaluate(() => !!document.querySelector('[aria-label="Show display 2 in a second window"]')), 20000);
    S = await openSecond();
    const [c, d] = await both(3000);
    check("plugged in again: it can be opened again", moves(c, 0, "1280x800") && moves(d, -1024, "1024x768"), `${short(c)} ${short(d)}`);
  },

  async record() {
    if (!findSecond()) S = await openSecond();
    const c = await card(), dir = join(work, "rec");
    const files = () => { try { return readdirSync(dir).sort(); } catch { return []; } };
    const old = files();
    await click(H, "Record session");
    await c.getByRole("button", { name: "Allow", exact: true }).click({ delay: 50, timeout: 20000 });
    await until("the recording", async () => /REC/.test(await says(H)), 20000).catch(async () => c.getByRole("button", { name: "Allow", exact: true }).click()); // it ignores the first half second
    await sleep(8000);
    await click(H, "Stop recording");
    await sleep(5000);
    const made = files().filter((f) => !old.includes(f)), about = [];
    for (const f of made) {
      const path = join(dir, f), one = async (...a) => (await run("ffprobe", ["-v", "error", ...a, "-of", "csv=p=0", path])).stdout.trim();
      const [w, h, frames] = (await one("-count_frames", "-show_entries", "stream=width,height,nb_read_frames")).split(","); // decodes all of it
      const [t, flags] = (await one("-read_intervals", "%+#1", "-show_entries", "packet=pts_time,flags")).split(/[,\r\n]/);
      about.push({ file: f, codec: await one("-show_entries", "stream=codec_name"), second: /_display1\./.test(f), size: `${w}x${h}`, frames: +frames, start: +t, key: flags?.startsWith("K") });
    }
    // When the computer starts a monitor's picture anew, its recording goes on in a further file (record.rs, check_pts): 2 of 7 runs.
    const [one, two] = [false, true].map((s) => about.filter((x) => x.second === s)), frames = (l) => l.reduce((n, x) => n + x.frames, 0);
    check("recording: files for each monitor, every one plays from its first second, no monitor misses a part", about.every((x) => x.frames > 8 && x.start < 1 && x.key) && one.length && one.every((x) => x.size === "1280x800") && two.every((x) => x.size === "1024x768") && Math.min(frames(one), frames(two)) > 0.85 * Math.max(frames(one), frames(two)), J(about));
  },

  async keys() {
    if (!findSecond()) S = await openSecond();
    const front = (p) => call(p, "plugin:window|set_focus");
    await at(H, 0.3, 0.3); // the board has the keyboard there
    await clear();
    const want = [];
    for (let i = 0; i < 10; i++) {
      const [p, other] = i % 2 ? [S, H] : [H, S], k = String.fromCharCode(65 + i);
      await front(p);
      await p.locator("canvas").focus();
      await p.keyboard.down("Control"); // held while the other window comes to the front
      await p.keyboard.press(`Key${k}`);
      await sleep(200);
      await front(other);
      await sleep(400);
      want.push("key ControlKey", `key ${k}`, `keyup ${k}`, "keyup ControlKey");
    }
    const got = await logged("^key");
    await inVm(`New-Item ${BOARD}\\held | Out-Null; Start-Sleep 2`);
    const held = (await logged("^held")).at(-1);
    check("ten changes between the windows with a key held: every key arrives, none stays down", J(got) === J(want) && held === "held", J(got) === J(want) ? held : `${got} | ${held}`);
    for (const p of [H, S]) await p.keyboard.up("Control");
  },

  async uac() {
    if (!findSecond()) S = await openSecond();
    const shown = (p) => p.evaluate(() => { const c = document.querySelector("canvas"), d = c.getContext("2d").getImageData(c.width >> 1, 260, 1, 1).data; return [...d].slice(0, 3).join(); });
    const before = await shown(H);
    await inVm("Start-Process powershell -WindowStyle Hidden '-NoProfile -Command Start-Process cmd -Verb RunAs'", "user", "-User", "second");
    await until("the administrator prompt", async () => (await inVm("[bool](Get-Process consent -ErrorAction SilentlyContinue)")) === "True", 20000, 1000);
    await sleep(4000);
    const during = await shown(H);
    await inVm("Stop-Process -Name consent -Force");
    await sleep(4000);
    const [a, b] = await both(3000);
    check("an administrator prompt: the first window shows it, afterwards both pictures go on", during !== before && moves(a, 0, "1280x800") && moves(b, -1024, "1024x768"), `middle of the picture ${before} -> ${during}; ${short(a)} ${short(b)}`);
  },

  async cut() {
    await only("Relay");
    await start();
    const via = T.ways().at(-1), logins = await connects(), t = Date.now();
    redial();
    const dark = await until("the second window's words", async () => (await says(S)).includes("No picture at the moment"), 15000, 50).then(() => true, () => false);
    await until("both pictures", async () => { const [a, b] = await both(1500); return a.new > 3 && b.new > 3; }, 60000) // the computer's own way back to the relay counts, too: 6 to 29 s in 24 cuts
      .catch(async (e) => { throw new Error(`${e.message}; the windows say: ${(await says(H)).replace(/\s+/g, " ").slice(0, 300)} | ${(await says(S)).replace(/\s+/g, " ").slice(0, 200)}`); });
    const back = Date.now() - t;
    const [a, b] = await both(3000);
    check(`the line (${via}) is cut: the second window says so, both come back with their monitors, nothing is typed`, /Relay|WebSocket/.test(via) && dark && moves(a, 0, "1280x800") && moves(b, -1024, "1024x768"), `after ${Math.round(back / 1000)} s; ${short(a)} ${short(b)}; ${(await connects()) - logins} new entry`);
    await only("LAN");
    await start();
  },

  async decoder() {
    const X = await app(TECH_EXE, "stall", { TETHER_DEV_VIDEO_STALL: "webcodecs" });
    const p = await session(X), q = await openSecond(X, p);
    const [a, b] = await Promise.all([watch(p, 4000), watch(q, 4000)]);
    check("a decoder that draws nothing: both windows show a picture by the other way", moves(a, 0, "1280x800") && moves(b, -1024, "1024x768"), `${short(a)} ${short(b)}`);
    await close(X);
  },

  /** CPU and frame rate with one and two monitors, for docs/performance.md. */
  async load() {
    await start();
    const host = async () => Number(await inVm("[int64]$n = 0; Get-Tether '--server' | ForEach-Object { $n += $_.KernelModeTime + $_.UserModeTime }; $n")) / 1e7;
    const here = async () => Number(await ps(["-Command", `$all = Get-CimInstance Win32_Process; [int64]$n = 0; $all | ? { $_.ProcessId -ne $PID -and ($_.ExecutablePath -like '${work}\\*' -or $_.CommandLine -like '*${work}*') } | % { $n += $_.KernelModeTime + $_.UserModeTime }; $n`])) / 1e7;
    for (const heavy of [false, true]) {
      await scroll(heavy);
      for (const two of [true, false]) {
        if (two && !findSecond()) S = await openSecond();
        if (!two) await click(H, "Close the second window");
        await sleep(5000);
        const [h, l, t] = [await host(), await here(), Date.now()];
        const r = await (two ? both(20000) : Promise.all([watch(H, 20000)]));
        const s = (Date.now() - t) / 1000, cpu = [((await host()) - h) / s, ((await here()) - l) / s].map((x) => Math.round(x * 100));
        console.log(`      ${heavy ? "scrolling text" : "small motion"}, ${two ? "two monitors" : "one monitor"}: CPU of one core, computer ${cpu[0]} %, technician ${cpu[1]} %; pictures/s ${r.map((x) => (x.new / 20).toFixed(1)).join(" and ")}; age ${r.map((x) => x.age).join(" and ")} ms`);
      }
    }
    await scroll(false);
  },

  /** 2 Mbit/s and 50 ms there and back, text scrolling on every monitor. */
  async line() {
    await only("Relay");
    await slowLine(2000, 25);
    await sleep(8000);
    try {
      for (const two of [false, true]) {
        await close(T);
        clock = Infinity;
        H = await session();
        if (two) S = await openSecond();
        await sleep(8000);
        await watch(H, 4000); // the clocks, on a quiet line
        await click(H, "Statistics");
        const t = Date.now(), delays = [], sent = wire.sent;
        await inVm(`New-Item -Force ${BOARD}\\scroll | Out-Null`);
        const look = setInterval(async () => delays.push([Date.now() - t, Number((await says(H).catch(() => "")).match(/(\d+) ms/)?.[1])]), 1000);
        const r = await (two ? both(45000) : Promise.all([watch(H, 45000)]));
        clearInterval(look);
        const rate = Math.round(((wire.sent - sent) * 8) / (Date.now() - t));
        await scroll(false);
        // Ages in steps of 5 s: the oldest picture drawn in each.
        const steps = r.map((x) => Array.from({ length: 9 }, (_, i) => Math.max(0, ...x.ages.filter((_, n) => Math.floor((x.at[n] - x.at[0]) / 5000) === i))));
        const after = r.map((x) => x.ages.filter((_, n) => x.at[n] - t > 15000).sort((a, b) => a - b)); // 15 s after the text began to move
        // Seconds from the start of the motion until the pictures are young again after the first jam.
        const young = r.map((x) => { const n = x.at.findIndex((v) => v - t > 15000), top = x.ages.indexOf(Math.max(...x.ages.slice(0, n))), i = x.ages.findIndex((v, i) => i >= top && v < 500); return +((x.at[i] - t) / 1000).toFixed(1); });
        check(`2 Mbit/s and 50 ms, ${two ? "two monitors" : "one monitor"}: pictures are less than 500 ms old again within 15 s`, young.every((x) => x <= 15), `after ${young.join(" and ")} s; oldest per 5 s ${J(steps)}; from 15 s on: middle ${after.map((a) => a[a.length >> 1]).join(" and ")} ms, older than 500 ms ${after.map((a) => Math.round((a.filter((v) => v > 500).length / a.length) * 100)).join(" and ")} %; pictures/s ${r.map((x) => (x.new / 45).toFixed(1)).join(" and ")}; ${rate} kbit/s on the line; delay shown ${delays.map((d) => d[1]).join(" ")}`);
      }
    } finally {
      await slowLine(0, 0);
      await sleep(5000);
      await only("LAN");
    }
  },

  /** Listed staff only; the technician is taken off the list while both windows are open. */
  async removed() {
    const list = async (serial, staff) => {
      writeFileSync(join(work, "draft.json"), J({ serial, issued_at: 1, org: "Example IT", staff, rules: [{ profile: "technician", groups: ["*"], mode: "required" }] }));
      await put("/api/admin/access", (await run(TEST_INDEX, ["access", KEYS, join(work, "draft.json")])).stdout.trim());
    };
    const { key } = await T.ipc("team_identity");
    const other = { key: pub(generateKeyPairSync("ed25519").privateKey), name: "Ben Carr", scope: ["*"] };
    await close(T);
    await list(1, [{ key, name: "Anna Berg", scope: ["*"] }, other]);
    await until("the list at the service", async () => (await inVm("Test-Path \"$config\\access.json\"")) === "True", 200000, 3000);
    await until("the list at the technician's program, which proves nothing without one", async () => (await T.ipc("team_identity")).access, 200000, 3000);
    await start();
    const [a, b] = await both(3000), t = Date.now();
    await list(2, [other]);
    const gone = await until("the end of both pictures", async () => !(await watch(H, 1500)).pictures && (!findSecond() || !(await watch(S, 1500)).pictures), 200000).then(() => Math.round((Date.now() - t) / 1000), () => null);
    check("access list `required`: a listed technician sees both monitors; removed, both pictures end", moves(a, 0, "1280x800") && moves(b, -1024, "1024x768") && gone !== null, `after ${gone} s; ${(await says(H)).replace(/\s+/g, " ").slice(0, 200)} | ${findSecond() ? (await says(S)).replace(/\s+/g, " ") : "second window closed"}`);
    await close(T);
  },
};

await test(async () => {
  await startRelay();
  await policy(1, {}, RULES);
  T = await app(TECH_EXE, "tech");
  await noListener();
  await prepareHost();
  V = await installHost();
  await only("LAN");
  try {
    await signIn();
    for (const part of parts) {
      console.log(`--- ${part}`);
      try {
        if (part !== "both" && !(H && !H.isClosed())) await start();
        await RUN[part]();
        await shots(part);
      } catch (e) {
        check(`${part}: got to its end`, false, String(e.stack ?? e));
        await shots(part);
        await scroll(false).catch(() => {});
        await close(T).catch(() => {});
        await arrange(LEFT).catch(() => {});
      }
    }
  } finally {
    await secondUser("stop");
    rdp?.stdin.end();
  }
});
