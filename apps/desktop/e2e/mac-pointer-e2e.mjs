// Is the Mac's pointer drawn into the picture? (CGDisplayStream does that on newer macOS, see
// TetherScStart in macos.mm.) Moves the remote pointer between two points, without a click, and
// compares the picture around the first one with and without the pointer there.
//   TETHER_E2E_PW=<password> node e2e/mac-pointer-e2e.mjs <tether.exe> <Mac's Tether ID> [folder for crops]
// Nobody should use the Mac's mouse meanwhile. Exit code 1: pointer in the picture.
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const [exe, id, out] = process.argv.slice(2);
if (!exe || !id || !process.env.TETHER_E2E_PW) throw new Error("usage: see the top of this file");
const PORT = 9252;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const env = { ...process.env, TETHER_PROFILE: "macptr-tech", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${PORT}` };
const run = join(dirname(fileURLToPath(import.meta.url)), "hidden-run.ps1");
const pid = execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", run, "-Exe", exe, "-Args", `--connect ${id} --password-env TETHER_E2E_PW`], { env, encoding: "utf8" }).trim();
let code = 2;
try {
  let b, v;
  for (let i = 0; i < 60 && !b; i++) b = await chromium.connectOverCDP(`http://127.0.0.1:${PORT}`, { timeout: 5000 }).catch(() => sleep(500));
  for (let i = 0; i < 80 && !v; i++) v = b.contexts().flatMap((c) => c.pages()).find((p) => p.url().includes("/session/")) ?? (await sleep(300));
  await v.waitForFunction(() => {
    const c = document.querySelector("canvas");
    return c && c.width !== 300 && getComputedStyle(c).opacity === "1";
  }, null, { timeout: 40000 });
  const box = await v.locator("canvas").boundingBox();
  const at = (fx, fy) => ({ x: Math.round(box.x + box.width * fx), y: Math.round(box.y + box.height * fy) });
  const crop = (p, name) => v.screenshot({ clip: { x: p.x - 40, y: p.y - 40, width: 80, height: 80 }, ...(out ? { path: join(out, name) } : {}) });
  // Pixels that differ clearly between two crops (compared in the page: no image library needed).
  const diff = (p, q) => v.evaluate(async ([p, q]) => {
    const px = async (s) => {
      const i = await createImageBitmap(new Blob([Uint8Array.from(atob(s), (c) => c.charCodeAt(0))]));
      const c = new OffscreenCanvas(i.width, i.height).getContext("2d");
      c.drawImage(i, 0, 0);
      return c.getImageData(0, 0, i.width, i.height).data;
    };
    const [x, y] = [await px(p), await px(q)];
    let n = 0;
    for (let i = 0; i < x.length; i += 4) if (Math.abs(x[i] - y[i]) + Math.abs(x[i + 1] - y[i + 1]) + Math.abs(x[i + 2] - y[i + 2]) > 90) n++;
    return n;
  }, [p.toString("base64"), q.toString("base64")]);
  const away = at(0.8, 0.8);
  const go = async (p) => (await v.mouse.move(p.x, p.y, { steps: 5 }), await sleep(1500));
  const seen = [];
  for (const [n, p] of [at(0.35, 0.4), at(0.5, 0.55), at(0.65, 0.35)].entries()) {
    await go(away);
    const before = await crop(p, `${n}-without.png`);
    await go(p);
    const on = await crop(p, `${n}-with.png`);
    await go(away);
    const after = await crop(p, `${n}-after.png`);
    // `still`: what changes there by itself; a hover effect under the pointer can count as pointer.
    seen.push({ pointer: await diff(before, on), still: await diff(before, after) });
  }
  console.log(JSON.stringify(seen));
  if (seen.every((s) => s.still > 20)) throw new Error("the picture changes by itself: try again on a still screen");
  code = seen.filter((s) => s.still <= 20 && s.pointer > 40).length >= 2 ? 1 : 0;
  console.log(code ? "FAIL the Mac's pointer is in the picture" : "PASS no pointer in the picture");
} catch (e) {
  console.log("ERROR", e.message);
} finally {
  execFileSync("powershell", ["-NoProfile", "-Command", `Stop-Process -Id ${pid} -Force`]);
}
process.exit(code);
