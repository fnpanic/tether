// Session window in mock mode (no Tauri, no network): the toolbar reveal, mouse drags and the file transfer, in
// Chromium and WebKit (the engine of the macOS app). Starts its own Vite dev server.
//
//   node e2e/viewer-mock.e2e.mjs                 both engines
//   node e2e/viewer-mock.e2e.mjs webkit          one engine
//
// Browsers: `npx playwright-core install chromium-headless-shell webkit` (PLAYWRIGHT_BROWSERS_PATH
// may point to a cache dir). Mouse input is synthesized inside the headless browser only.
import { spawn } from "node:child_process";
import { resolve } from "node:path";
import { chromium, webkit } from "playwright-core";

const ROOT = resolve(import.meta.dirname, "..");
const PORT = 14620 + Math.floor(Math.random() * 200);
const engines = process.argv[2] ? [process.argv[2]] : ["chromium", "webkit"];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const DISPLAY = { width: 2560, height: 1440 }; // the mock's first display
let failures = 0;
const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}${detail ? `  (${detail})` : ""}`);
  if (!ok) failures++;
};
async function until(fn, timeout = 10000, every = 50) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    if (await fn().catch(() => false)) return true;
    await sleep(every);
  }
  return false;
}

/** The mock's answers to a start (the last after 900 ms) came: by the page's own clock, a busy page is late. */
const mocked = (p) => p.evaluate(() => new Promise((r) => setTimeout(r, 1000)));

/** The picture follows the monitor of each connection's peer_info; after a reconnect, the one watched before. */
async function monitors(browser, name) {
  const p = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  await p.addInitScript(() => (window.__mockCalls = []));
  await p.goto(`http://localhost:${PORT}/?main=1#/session/mock?peer=184392571`, { timeout: 120000 });
  const calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
  const emit = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
  const connect = (current_display, count = 2) =>
    emit("peer_info", { hostname: "Design-Studio", platform: "Windows", displays: [{ x: 0, y: 0, width: 2560, height: 1440 }, { x: 2560, y: 0, width: 1920, height: 1080 }].slice(0, count), current_display });
  /** Whether a picture the host sends for `display` is drawn. */
  const draws = async (display) => {
    const before = (await calls("session_frame_drawn")).length;
    await p.evaluate((display) => {
      const buf = new ArrayBuffer(16 + 32 * 18 * 4);
      const v = new DataView(buf);
      v.setUint8(0, 1); // PKT_RGBA
      v.setUint8(3, display);
      v.setUint32(4, 32, true);
      v.setUint32(8, 18, true);
      window.__mockCalls.find((c) => c.cmd === "session_start").args.video.onmessage(buf);
    }, display);
    return until(async () => (await calls("session_frame_drawn")).length > before, 1000);
  };
  await until(async () => (await calls("session_start")).length > 0);
  await mocked(p); // the mock's peer_info (600 ms) and picture (700 ms, for display 0) went by
  check(`[${name}] first login on display 1: its picture is drawn`, await draws(1));
  check(`[${name}] first login: no monitor switch asked for`, (await calls("session_switch_display")).length === 0);
  await connect(0);
  let sw = await calls("session_switch_display");
  check(`[${name}] reconnect: back to the monitor watched before`, sw.length === 1 && sw[0].display === 1 && (await draws(1)), JSON.stringify(sw));
  await connect(0, 1);
  sw = await calls("session_switch_display");
  check(`[${name}] reconnect with that monitor gone: the main one is shown`, sw.length === 1 && (await draws(0)), JSON.stringify(sw));
  await p.close();
}

/** Another monitor in a second window: what the first window asks for and tells, and the second window by itself. */
async function twoWindows(browser, name) {
  const tag = (s) => `[${name}] two monitors: ${s}`;
  const start = async (address) => {
    const p = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    await p.addInitScript(() => (window.__mockCalls = []));
    await p.goto(`http://localhost:${PORT}/${address}`, { timeout: 120000 });
    const calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
    const clear = () => p.evaluate(() => window.__mockCalls.splice(0, window.__mockCalls.length, ...window.__mockCalls.filter((c) => /session(_second)?_start/.test(c.cmd))));
    const emit = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
    return { p, calls, clear, emit };
  };
  const MONITORS = [{ x: 0, y: 0, width: 2560, height: 1440 }, { x: 2560, y: 0, width: 1920, height: 1080 }];
  const asked = async (calls) => (await calls("session_switch_display")).map((c) => c.display).join();

  // ---- the first window
  let { p, calls, clear, emit } = await start("#/session/mock?peer=184392571");
  const login = (count = 2) => emit("peer_info", { hostname: "Design-Studio", platform: "Windows", displays: MONITORS.slice(0, count), current_display: 0 });
  const told = async (what) => (await calls("tell_second")).filter((c) => c.name === what).map((c) => c.payload);
  const show = p.getByRole("button", { name: "Show display 2 in a second window" });
  const close = p.getByRole("button", { name: "Close the second window" });
  await until(async () => (await calls("session_frame_drawn")).length > 0);
  await p.getByRole("button", { name: "Pin toolbar" }).click();
  await login(1);
  await sleep(200);
  check(tag("no button with one monitor"), !(await show.count()));
  await login();
  check(tag("a button with two"), await until(() => show.isVisible(), 2000));
  for (const id of ["1", "2"]) await emit("cursor_data", { id, hotx: 0, hoty: 0, width: 1, height: 1, png: "" });
  await emit("cursor_id", { id: "1" });
  await clear();
  await show.click();
  await until(() => close.isVisible(), 2000);
  await sleep(200);
  check(tag("opened: the host is asked once, with the monitor of the first window"), (await calls("session_second_open"))[0]?.display === 1 && (await asked(calls)) === "0", await asked(calls));
  const m = (await told("main")).at(-1);
  check(tag("the second window hears what it needs"), m?.live === true && m.name === "Design-Studio" && m.displays.length === 2 && m.display === 0 && m.viewOnly === false, JSON.stringify(m));
  check(tag("and the pointer's shapes, the present one last"), (await told("cursor_data")).map((c) => c.id).join() === "2,1", JSON.stringify(await told("cursor_data")));
  await clear();
  await p.getByRole("button", { name: "Display 2: bring the second window to the front" }).click();
  await sleep(200);
  check(tag("its number brings it to the front and switches nothing"), (await calls("session_second_open"))[0]?.display === 1 && (await p.getByRole("button", { name: "Display 1", exact: true }).getAttribute("aria-pressed")) === "true");

  await clear();
  await emit("record_status", { start: true });
  await sleep(100);
  check(tag("a recording asks for a key frame of both"), (await calls("session_refresh")).map((c) => c.display).join() === "0,1", JSON.stringify(await calls("session_refresh")));
  await emit("record_status", { start: false });

  await clear();
  await emit("msgbox", { type: "error", title: "Connection Error", text: "Timeout", retry: false });
  check(tag("connection lost: the second window hears it"), await until(async () => (await told("main")).at(-1)?.live === false, 1000));
  check(tag("nothing is asked for meanwhile"), (await asked(calls)) === "");
  await login();
  await sleep(300);
  check(tag("reconnected: both are asked for again, once"), (await asked(calls)) === "0" && (await told("main")).at(-1)?.live === true, await asked(calls));

  // Another resolution of the second monitor goes to its window only (second.rs, tested there). One monitor less:
  await clear();
  await emit("displays", { displays: MONITORS.slice(0, 1) });
  check(tag("its monitor is gone: the second window closes, the first goes on"), (await until(async () => (await asked(calls)) === "0", 1000)) && (await calls("session_second_close")).length === 1 && !(await show.count()), await asked(calls));
  await emit("displays", { displays: MONITORS });
  await show.click();
  await until(() => close.isVisible(), 2000);
  await clear();
  await close.click();
  check(tag("closed with the button: the host is asked for one monitor"), (await until(() => show.isVisible(), 1000)) && (await until(async () => (await asked(calls)) === "0", 1000)), await asked(calls));
  await p.close();

  // ---- not before the Windows session is settled
  ({ p, calls, clear, emit } = await start("?wts=1#/session/mock?peer=184392571"));
  const other = p.getByRole("dialog").getByRole("button", { name: /anna/ });
  await until(() => other.isVisible());
  await emit("second", { display: 1 });
  await sleep(300);
  check(tag("not before the choice of a Windows session"), (await asked(calls)) === "");
  await other.click();
  await until(async () => (await asked(calls)) !== "", 2000);
  await sleep(200);
  const order = await p.evaluate(() => window.__mockCalls.map((c) => c.cmd).filter((c) => /select_windows|switch_display/.test(c)).join());
  check(tag("but after it"), order === "session_select_windows_session,session_switch_display", order);
  await p.close();

  // ---- the first window's own monitor is unplugged
  ({ p, calls, clear, emit } = await start("#/session/mock?peer=184392571"));
  await until(async () => (await calls("session_frame_drawn")).length > 0);
  await emit("peer_info", { hostname: "Design-Studio", platform: "Windows", displays: MONITORS, current_display: 0 });
  await p.getByRole("button", { name: "Pin toolbar" }).click();
  await p.getByRole("button", { name: "Display 2", exact: true }).click();
  await until(async () => (await asked(calls)) === "1", 2000);
  await clear();
  await emit("displays", { displays: MONITORS });
  await emit("displays", { displays: MONITORS.slice(0, 1) });
  await sleep(300);
  check(tag("the first window's monitor is gone: it shows the one that is left"), (await asked(calls)) === "0", await asked(calls));
  await p.close();

  // ---- the toolbar still fits narrow windows, in the longer language
  // Also at the widths where it gives something up. A view-only session has a label more.
  const LAYOUTS = [["", 2], ["&view_only=1", 2], ["&view_only=1", 3], ["&view_only=1", 4]];
  for (const [view, monitors] of LAYOUTS) {
    ({ p, calls, emit } = await start(`#/session/mock?peer=184392571&lang=de${view}`));
    await until(async () => (await calls("session_frame_drawn")).length > 0);
    await p.setViewportSize({ width: 640, height: 400 });
    await emit("peer_info", { hostname: "Design-Studio", platform: "Windows", displays: Array.from({ length: monitors }, () => MONITORS[1]), current_display: 0, can_block_input: true, can_terminal: true });
    await p.getByRole("button", { name: "Bildschirm 2 in einem zweiten Fenster zeigen" }).waitFor();
    for (const width of [640, 700, 800, 900, 980, 1060, 1140]) {
      await p.setViewportSize({ width, height: 400 });
      // The box stops at the window's edge, so what is in it is measured: no button outside, no label squeezed into two lines.
      const bar = await p.getByTestId("toolbar").evaluate((el) => {
        const all = [...el.querySelectorAll("button, span")].map((x) => x.getBoundingClientRect()).filter((r) => r.width);
        return { left: Math.min(...all.map((r) => r.left)), right: Math.max(...all.map((r) => r.right)), lines: [...el.querySelectorAll("span")].filter((x) => x.children.length === 0 && x.textContent && x.getClientRects().length && x.offsetHeight > 24).map((x) => x.textContent) };
      });
      check(tag(`${monitors} monitors${view ? ", view only" : ""}: the toolbar fits a window of ${width}`), bar.left >= 0 && bar.right <= width && !bar.lines.length, JSON.stringify(bar));
    }
    // One monitor and no terminal: nothing new in the toolbar, so nothing gives way for it.
    await emit("peer_info", { hostname: "Design-Studio", platform: "Windows", displays: MONITORS.slice(0, 1), current_display: 0 });
    await p.setViewportSize({ width: 900, height: 400 });
    check(tag("one monitor: a window of 900 shows the computer's name"), await until(() => p.getByTestId("toolbar").getByText("Design-Studio").isVisible(), 2000));
    await p.close();
  }

  // ---- the second window
  ({ p, calls, clear, emit } = await start("?monitors=3#/session/mock/2"));
  const canvas = p.locator("canvas");
  const visible = () => canvas.evaluate((c) => getComputedStyle(c).opacity === "1");
  const wait = p.getByText("No picture at the moment. The first window of this session says why.");
  const frame = (display) =>
    p.evaluate((display) => {
      const buf = new ArrayBuffer(16 + 32 * 18 * 4);
      const v = new DataView(buf);
      v.setUint8(0, 1); // PKT_RGBA
      v.setUint8(3, display);
      v.setUint32(4, 32, true);
      v.setUint32(8, 18, true);
      window.__mockCalls.find((c) => c.cmd === "session_second_start").args.video.onmessage(buf);
    }, display);
  /** A click in the middle of the picture: where it goes on the remote desktop. */
  const click = async () => {
    await clear();
    const b = await canvas.boundingBox();
    await p.mouse.click(b.x + b.width / 2, b.y + b.height / 2);
    await sleep(100);
    const [down] = (await calls("session_mouse")).filter((c) => (c.mask & 7) === 1);
    return down ? `${down.x},${down.y}` : "";
  };
  check(tag("the second window shows its picture"), (await until(visible)) && (await calls("session_start")).length === 0);
  check(tag("drawn is said for its monitor"), (await calls("session_frame_drawn")).every((c) => c.display === 1));
  check(tag("its title names the computer and the monitor"), await until(() => p.getByText("Design-Studio · Display 2").isVisible(), 1000));
  let at = await click();
  check(tag("a click lands on the second monitor"), at === "3520,540", at);
  await p.keyboard.press("a");
  check(tag("keys go to the session"), (await calls("session_key")).filter((c) => c.code === "KeyA").length === 2);
  await emit("switch_display", { display: 1, x: 2560, y: 0, width: 1280, height: 720 });
  await emit("main", { ...m, displays: [...MONITORS, { x: -1280, y: 0, width: 1280, height: 720 }], display: 0, pointer: true });
  const fits = await until(async () => (at = await click()) === "3200,360", 3000);
  check(tag("another resolution of that monitor: clicks still fit"), fits, at);
  await p.keyboard.press("Control+Alt+Home");
  check(tag("Ctrl+Alt+Home asks for the first window's toolbar"), (await calls("session_local_escape")).length === 1 && !(await calls("session_key")).some((c) => c.code === "Home"));
  await clear();
  await p.evaluate(() => window.dispatchEvent(new Event("focus")));
  check(tag("in front, it says that the keys are the host's"), (await calls("session_keyboard")).at(-1)?.pause === false);

  await emit("main", { ...m, live: false });
  check(tag("while the first window has no connection it is dark and says so"), (await until(() => wait.isVisible(), 1000)) && (await until(async () => !(await visible()), 1000)));
  await clear();
  await p.mouse.click(640, 400);
  await p.keyboard.press("b");
  await p.evaluate(() => window.dispatchEvent(new Event("focus")));
  check(tag("and takes no input"), !(await calls("session_mouse")).length && !(await calls("session_key")).length && (await calls("session_keyboard")).at(-1)?.pause === true);
  await emit("main", m);
  await sleep(200);
  check(tag("connected again: not the old picture"), !(await visible()) && !(await wait.isVisible()));
  await frame(0);
  await sleep(100);
  check(tag("nor one of another monitor"), !(await visible()));
  await frame(1);
  check(tag("but the next one"), await until(visible, 1000));

  await emit("main", { ...m, displays: [...MONITORS, { x: -1280, y: 0, width: 1280, height: 720 }] });
  await clear();
  await p.getByRole("button", { name: "Display 1: shown in the first window" }).click();
  await p.getByRole("button", { name: "Display 3", exact: true }).click();
  check(tag("three monitors: the first window's number brings that to the front, a free one is shown here"), (await calls("session_focus_window")).length === 1 && (await calls("session_second_open"))[0]?.display === 2);
  await frame(2);
  const left = await until(async () => (at = await click()) === "-640,360", 3000);
  check(tag("a monitor left of the main one: negative coordinates"), left, at);

  await emit("main", { ...m, viewOnly: true });
  await sleep(100);
  check(tag("view only: no click"), (await click()) === "");
  await p.setViewportSize({ width: 640, height: 400 });
  await emit("main", { ...m, name: "A computer with quite a long name of its own", displays: [...MONITORS, ...MONITORS] });
  await sleep(100);
  const full = await p.getByRole("button", { name: "Full screen" }).boundingBox();
  check(tag("its title bar fits a window of 640"), full.x + full.width <= 640 && (await p.evaluate(() => document.documentElement.scrollWidth)) <= 640, JSON.stringify(full));
  await p.close();
}

/** A host with two-factor authentication asks for the code after the password. */
async function twoFactor(browser, name) {
  for (const conn of ["default", "file-transfer"]) {
    const p = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    await p.addInitScript(() => (window.__mockCalls = []));
    await p.goto(`http://localhost:${PORT}/#/session/mock?peer=184392571&conn=${conn}`, { timeout: 120000 });
    const calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
    const ask = (title) => p.evaluate(async (title) => (await import("/src/lib/mock.ts")).emit("session", "msgbox", { type: "input-2fa", title, text: "", retry: false }), title);
    await until(async () => (await calls("session_start")).length > 0);
    await mocked(p); // the mock's own login
    await ask("2FA Required");
    const field = p.getByLabel("Enter the 6-digit code for this device from the authenticator app");
    await until(() => field.isVisible(), 3000);
    await field.fill("12 34x56");
    // The session may be gone from the core by then.
    await p.evaluate(async () => {
      const { mock } = await import("/src/lib/mock.ts");
      const real = mock.invoke;
      mock.invoke = async (cmd, args) => {
        if (cmd !== "session_2fa") return real(cmd, args);
        mock.invoke = real;
        throw "Not connected to the remote device.";
      };
    });
    await p.getByRole("button", { name: "Connect" }).click();
    check(`[${name}] two-factor authentication, ${conn}: a failure is shown and the code stays`, (await until(() => p.getByText("Not connected to the remote device.").isVisible(), 1000)) && (await field.inputValue()) === "123456");
    await p.getByRole("button", { name: "Connect" }).click();
    const [sent] = await calls("session_2fa");
    check(`[${name}] two-factor authentication, ${conn}: the code is asked for and sent`, sent?.code === "123456" && (await until(async () => !(await field.isVisible()), 1000)), JSON.stringify(sent));
    await ask("Wrong 2FA Code");
    const again = p.getByLabel("Wrong 6-digit code, try again");
    check(`[${name}] two-factor authentication, ${conn}: a wrong code is asked for again`, await until(() => again.isVisible(), 1000));
    // On a fast network the answer is here before the command that sent the code returns.
    await p.evaluate(async () => {
      const { mock, emit } = await import("/src/lib/mock.ts");
      const real = mock.invoke;
      mock.invoke = async (cmd, args) => {
        if (cmd === "session_2fa") emit("session", "msgbox", { type: "input-2fa", title: "Wrong 2FA Code", text: "", retry: false });
        return real(cmd, args);
      };
    });
    await again.fill("654321");
    await p.getByRole("button", { name: "Connect" }).click();
    await until(async () => (await again.inputValue().catch(() => "")) === "", 1000);
    await sleep(300);
    check(`[${name}] two-factor authentication, ${conn}: an answer before the command returns is not lost`, (await again.isVisible()) && (await again.inputValue()) === "");
    await p.close();
  }
}

/** Another key answered under the ID of a known computer: only the line it shows itself goes on. */
async function changedKey(browser, name) {
  for (const conn of ["default", "file-transfer"]) {
    const tag = (s) => `[${name}] changed key, ${conn}: ${s}`;
    const p = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    await p.addInitScript(() => (window.__mockCalls = []));
    await p.goto(`http://localhost:${PORT}/#/session/mock?peer=184392571&conn=${conn}`, { timeout: 120000 });
    const calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
    const box = (o) => p.evaluate(async (o) => (await import("/src/lib/mock.ts")).emit("session", "msgbox", { type: "error", retry: false, ...o }), o);
    const stop = () => p.evaluate(async () => (await import("/src/lib/mock.ts")).emit("session", "key_changed", null));
    await until(async () => (await calls("session_start")).length > 0);
    await mocked(p); // the mock's own login
    // Any computer that answers can send these words, also after it was given a password: no form for them.
    const { title, text } = await p.evaluate(async () => {
      const { TEXTS } = await import("/src/lib/lang.ts");
      return { title: TEXTS["key.title"].en, text: TEXTS["key.changed"].en };
    });
    await box({ title, text });
    await sleep(300);
    check(tag("a message with the same words from the computer does not open the form"), !(await p.getByLabel("First line of the fingerprint (16 characters)").count()));
    // The connection drops, the next attempt meets the other key: the series ends.
    for (let i = 0; i < 3; i++) await box({ title: "Connection Error", text: "Timeout", retry: true });
    await stop();
    const field = p.getByLabel("First line of the fingerprint (16 characters)");
    const go = p.getByRole("button", { name: "Check and connect" });
    const before = (await calls("session_reconnect")).length;
    check(tag("the window asks for the fingerprint"), await until(() => field.isVisible(), 3000));
    await sleep(1200);
    check(tag("a running reconnect series ends"), (await calls("session_reconnect")).length === before && (await field.isVisible()));
    check(tag('no "Try again", no received fingerprint'), !(await p.getByRole("button", { name: /Try again|Reconnect/ }).count()) && !/([0-9a-f]{4} ){3}/.test(await p.evaluate(() => document.body.innerText)));
    await field.fill("0f1e 2d3c 4b5a");
    check(tag("less than a line cannot be sent"), await go.isDisabled());
    await field.fill("0000 0000 0000 0000");
    await field.press("Enter");
    check(tag("a wrong line is refused"), (await until(() => p.getByText("This does not match the computer that answered.").isVisible(), 2000)) && (await calls("session_reconnect")).length === before);
    await field.fill("0f1e 2d3c 4b5a 6978");
    await field.press("Enter");
    check(tag("the right line connects again"), (await until(async () => (await calls("session_reconnect")).length === before + 1, 2000)) && !(await field.isVisible()));
    await p.close();
  }
}

/** A host with two Windows sessions (mock `?wts=1`): the viewer asks, for a session and for a file transfer. */
async function windowsSessions(browser, name) {
  for (const conn of ["default", "file-transfer"]) {
    const tag = (s) => `[${name}] Windows sessions, ${conn}: ${s}`;
    const p = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    await p.addInitScript(() => (window.__mockCalls = []));
    const open = async (query = "wts=1") => {
      // A new window: only a reload keeps the choice.
      if (p.url().startsWith("http")) await p.evaluate(() => sessionStorage.clear());
      await p.goto("about:blank");
      await p.goto(`http://localhost:${PORT}/?${query}#/session/mock?peer=184392571&conn=${conn}`, { timeout: 120000 });
    };
    const dialog = p.getByRole("dialog", { name: "Choose a Windows session" });
    const chosen = () => p.evaluate(() => window.__mockCalls.filter((c) => c.cmd === "session_select_windows_session").map((c) => c.args.sid));
    const shows = (sid) =>
      conn === "default"
        ? until(() => p.evaluate(() => getComputedStyle(document.querySelector("canvas")).opacity === "1"), 5000)
        : until(() => p.getByText(`sid${sid}`).first().isVisible(), 5000);
    const emit = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
    const calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
    const SCREENS = [{ x: 0, y: 0, width: 2560, height: 1440 }, { x: 2560, y: 0, width: 1920, height: 1080 }];
    /** A login at the mock host, whose process runs in session `current`. */
    const login = async (username, current, sessions = []) => {
      await p.evaluate(async (sid) => ((await import("/src/lib/mock.ts")).wts.sid = sid), current);
      await emit("peer_info", { hostname: "TERMINAL-01", username, platform: "Windows", displays: SCREENS, current_display: 0, windows: { sessions, current } });
    };
    const ANNA = { sid: 1, name: "Console: anna (running)" };
    const current = dialog.getByRole("button", { name: /^Console\s*anna\s*Current$/ });
    const other = dialog.getByRole("button", { name: /^Remote Desktop\s*ben$/ });

    await open();
    check(tag("the dialog names both and marks the current one"), await until(async () => (await current.isVisible()) && (await other.isVisible()), 5000));
    check(tag("the current one has the focus"), await until(() => current.evaluate((b) => b === document.activeElement), 1000));
    await p.keyboard.press("Enter");
    check(tag("Enter shows the current session"), (await shows(1)) && !(await dialog.isVisible()) && String(await chosen()) === "1", String(await chosen()));

    await open();
    await until(() => current.evaluate((b) => b === document.activeElement), 5000); // Tab starts from there
    await p.keyboard.press("Tab");
    await p.keyboard.press("Enter");
    check(tag("Tab, Enter: the host restarts in the other session, which then shows, asked once"), (await shows(3)) && !(await dialog.isVisible()) && String(await chosen()) === "3,3", String(await chosen()));

    const held = async () => (await calls("session_windows_held")).map((a) => a.held);
    if (conn === "default") check(tag("clipboard and sound wait for the choice"), String(await held()) === "true,true,false", String(await held()));

    // F5: the mock host starts in the console session again.
    await p.reload();
    check(tag("a reload keeps the choice"), (await until(async () => String(await chosen()) === "3,3", 5000)) && (await shows(3)) && !(await dialog.isVisible()), String(await chosen()));
    if (conn === "default") check(tag("and the core knows it from the start"), (await calls("session_start")).at(-1).windowsSid === 3);

    // A host that shows another session than the chosen one without asking.
    await login("anna", 1);
    check(tag("another session without a question: said, not shown"), (await until(() => dialog.getByRole("alert").isVisible(), 2000)) && /not Remote Desktop \(ben\)/.test(await dialog.getByRole("alert").innerText()));
    if (conn === "default") check(tag("clipboard and sound wait while it is said"), (await held()).at(-1) === true);
    await dialog.getByRole("button", { name: /^Windows session\s*anna\s*Current$/ }).click();
    if (conn === "default") check(tag("and flow once accepted"), await until(async () => (await held()).at(-1) === false, 1000));
    check(tag("accepted: shown, the host is not asked to switch"), (await until(async () => !(await dialog.isVisible()), 2000)) && String(await chosen()) === "3,3", String(await chosen()));

    await open("wts=stays");
    await until(() => other.isVisible(), 5000);
    await other.click();
    check(tag("a host that shows its current session instead: asks again and says so"), await until(async () => /did not switch to Remote Desktop \(ben\)/.test(await dialog.getByRole("alert").innerText()), 2000));
    check(tag("that session is not shown"), conn === "default" ? await p.evaluate(() => getComputedStyle(document.querySelector("canvas")).opacity === "0") : !(await p.getByText("sid1").first().isVisible()));

    if (conn === "default") {
      await open("wts=1&rec=always");
      await until(() => other.isVisible(), 5000);
      await sleep(200);
      check(tag("policy recording always: not before the choice"), (await calls("session_record")).length === 0);
      await other.click();
      check(tag("policy recording always: after it"), (await shows(3)) && (await calls("session_record")).length === 1, JSON.stringify(await calls("session_record")));

      // Later the host's process runs in the console session again (service restarted): chosen again without a question.
      await login("anna", 1, [ANNA, { sid: 3, name: "RDP: ben" }]);
      // Told to switch, the mock host ends the connection and asks once more from there.
      check(tag("a later reconnect uses the earlier choice"), (await until(async () => String(await chosen()) === "3,3,3,3", 2000)) && !(await dialog.isVisible()), String(await chosen()));
      // Watching the second monitor when the connection drops.
      await login("ben", 3);
      await emit("switch_display", { display: 1, x: 2560, y: 0, width: 1920, height: 1080 });
      await login("anna", 1, [ANNA, { sid: 4, name: "RDP: carl" }]);
      check(tag("that session is gone: asks again"), await until(() => dialog.isVisible(), 2000));
      await emit("close_success", {});
      await sleep(200);
      check(tag("no monitor switch before the choice, a first picture does not answer it"), (await calls("session_switch_display")).length === 0 && (await dialog.isVisible()));
      await current.click();
      await until(async () => (await calls("session_switch_display")).length > 0, 2000);
      await sleep(100);
      // The host ignores everything else before the choice, and calls can overtake each other.
      const order = await p.evaluate(() => window.__mockCalls.map((c) => c.cmd).filter((c) => /select_windows|windows_session_sent|switch_display/.test(c)).slice(-3).join());
      check(tag("the monitor switch waits until the choice was sent"), order === "session_select_windows_session,windows_session_sent,session_switch_display", order);

      // Local keyboard mode stays through a reconnect.
      await p.locator("canvas").focus();
      await p.keyboard.press("Control+Alt+Home");
      const paused = async () => (await calls("session_keyboard")).filter((a) => a.pause !== undefined).at(-1)?.pause;
      check(tag("Ctrl+Alt+Home pauses the system keys"), await until(async () => (await paused()) === true, 1000));
      await emit("msgbox", { type: "error", title: "Connection Error", text: "Timeout", retry: false });
      await sleep(100);
      await login("anna", 1);
      await sleep(200);
      check(tag("a reconnect does not resume them in local keyboard mode"), (await paused()) === true);

      // "Control is off" is lifted by the core's reconnect, not by the login that follows the host's word.
      const off = p.getByText("has turned off control of mouse and keyboard");
      await emit("permission", { name: "keyboard", value: false });
      await login("anna", 1);
      await sleep(200);
      check(tag("control stays reported off on a resume"), await off.isVisible());
      await emit("permission", { name: "keyboard", value: true });
      check(tag("and on when the core says so"), await until(async () => !(await off.isVisible()), 1000));
    }

    await open();
    await until(() => dialog.isVisible(), 5000);
    await p.mouse.click(5, 300);
    await sleep(300);
    check(tag("a click beside the dialog does not end the session"), await dialog.isVisible());
    await p.keyboard.press("Escape");
    // Outside Tauri closeWindow goes back to the home view.
    check(tag("Escape cancels: the window closes, nothing chosen"), await until(async () => !p.url().includes("/session/"), 5000));
    await p.close();
  }
}

/** What the session says about its recording, and typing the clipboard. */
async function recordingAndTyping(browser, name) {
  const tag = (s) => `[${name}] ${s}`;
  const p = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  await p.addInitScript(() => (window.__mockCalls = []));
  await p.goto(`http://localhost:${PORT}/?rec=always#/session/mock?peer=184392571`, { timeout: 120000 });
  const calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
  const emit = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
  const not = p.getByTestId("not-recorded");
  const rec = p.getByText("REC", { exact: true });
  check(tag("policy recording always, nobody answered: the session says it is not recorded"), await until(() => not.isVisible(), 5000));
  await emit("record_status", { start: true });
  check(tag("recording: REC instead"), await until(async () => (await rec.isVisible()) && !(await not.isVisible()), 2000));
  await emit("record_error", { text: "the file could not be written (disk full or folder not available)" });
  await emit("record_status", { start: false });
  check(tag("a recording that cannot be written ends and says why"), await until(async () => (await p.getByText(/^Recording stopped: the file could not be written/).isVisible()) && (await not.isVisible()) && !(await rec.isVisible()), 2000));

  const large = { type: "info", title: "tether-clipboard-large", text: "What was copied is too large.", retry: false };
  await emit("msgbox", large);
  check(tag("a copy too large to send is reported, the session goes on"), await until(async () => (await p.getByText(large.text).isVisible()) && (await p.locator("canvas").isVisible()), 2000));

  const menu = p.getByRole("button", { name: "Keyboard", exact: true });
  const open = async () => {
    if (!(await menu.isVisible())) await p.getByRole("button", { name: "Show toolbar" }).click();
    await menu.click();
  };
  const type = p.getByRole("menuitem", { name: /^Type clipboard text/ });
  await until(() => p.evaluate(() => getComputedStyle(document.querySelector("canvas")).opacity === "1"), 5000);
  await open();
  check(tag("Type clipboard text names its limit"), /For console windows .* needs version 0\.7\.1/.test(await type.innerText()));
  await type.click();
  check(tag("Type clipboard text asks the backend for it"), await until(async () => (await calls("session_type_clipboard")).length === 1, 2000));
  await emit("permission", { name: "keyboard", value: false });
  await sleep(200);
  await open();
  check(tag("not offered while the host takes no input"), (await p.getByRole("menuitemcheckbox").first().isVisible()) && !(await type.isVisible()));
  await p.close();
}

/** The "Session options" menu shows what the core and the host say, and the remote pointer stands where the host has it. */
async function sessionOptions(browser, name) {
  const tag = (s) => `[${name}] session options: ${s}`;
  const p = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  await p.addInitScript(() => (window.__mockCalls = []));
  await p.goto(`http://localhost:${PORT}/#/session/mock?peer=184392571`, { timeout: 120000 });
  const toggled = () => p.evaluate(() => window.__mockCalls.filter((c) => c.cmd === "session_toggle").map((c) => c.args.name).join());
  const emit = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
  const login = (more = {}) => emit("peer_info", { hostname: "Design-Studio", platform: "Windows", displays: [{ x: 0, y: 0, width: 2560, height: 1440 }], current_display: 0, can_block_input: true, ...more });
  await until(() => p.evaluate(() => getComputedStyle(document.querySelector("canvas")).opacity === "1"), 5000);
  await p.getByRole("button", { name: "Pin toolbar" }).click();
  await p.getByRole("button", { name: "Session options" }).click();
  const item = (label) => p.getByRole("menuitemcheckbox", { name: label });
  const is = (label, on) => until(async () => (await item(label).getAttribute("aria-checked")) === String(on), 2000);
  const SOUND = /^Sound/, CLIP = /^Clipboard/, FILES = /^Copy and paste files/, POINTER = /^Show remote pointer/, BLOCK = /^Block remote/;
  check(tag("sound, clipboard and files are on, pointer and block are off"), (await is(SOUND, true)) && (await is(CLIP, true)) && (await is(FILES, true)) && (await is(POINTER, false)) && (await is(BLOCK, false)));
  await item(SOUND).click();
  await item(CLIP).click();
  check(tag("sound and clipboard switch off"), (await is(SOUND, false)) && (await is(CLIP, false)) && (await toggled()) === "disable-audio,disable-clipboard", await toggled());
  const noFiles = () => until(async () => (await item(FILES).isDisabled()) && (await item(FILES).getAttribute("aria-checked")) === "false" && /Only while the clipboard is on/.test(await item(FILES).innerText()), 2000);
  check(tag("no files without the clipboard, as on the host"), await noFiles());
  await item(CLIP).click();
  check(tag("with the clipboard the files are back"), (await is(FILES, true)) && (await item(FILES).isEnabled()));
  await emit("permission", { name: "clipboard", value: false });
  check(tag("nor when the host turned the clipboard off"), await noFiles());
  await emit("permission", { name: "clipboard", value: true });
  await emit("permission", { name: "audio", value: false });
  check(tag("what the host turned off is off and says so"), await until(async () => (await item(SOUND).isDisabled()) && /Turned off on the remote computer/.test(await item(SOUND).innerText()), 2000));

  const note = p.getByText("are blocked for the person there");
  await item(BLOCK).click();
  await sleep(200);
  check(tag("a block is asked for, but shown only when the host says so"), /,block-input$/.test(await toggled()) && (await is(BLOCK, false)) && !(await note.isVisible()), await toggled());
  await emit("msgbox", { type: "custom-error", title: "Block user input", text: "Failed", retry: false });
  check(tag("a refused block is a notice, the session goes on"), (await until(() => p.getByText(/could not block its mouse and keyboard/).isVisible(), 2000)) && (await item(BLOCK).isVisible()));
  await emit("block_input", { on: true });
  check(tag("blocked once the host says so"), (await is(BLOCK, true)) && (await note.isVisible()));
  await item(BLOCK).click();
  check(tag("and unblock is asked for next"), /,unblock-input$/.test(await toggled()), await toggled());
  await login();
  check(tag("a reconnect ends the block, sound stays off"), (await is(BLOCK, false)) && !(await note.isVisible()) && (await is(SOUND, false)));

  const pointer = p.getByTestId("remote-pointer");
  await emit("cursor_data", { id: "7", hotx: 4, hoty: 2, width: 32, height: 32, png: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==" });
  await emit("cursor_position", { x: 1280, y: 720 });
  await sleep(200);
  check(tag("no remote pointer while it is off"), !(await pointer.isVisible()));
  await item(POINTER).click();
  await pointer.waitFor();
  const [c, i] = [await p.locator("canvas").boundingBox(), await pointer.boundingBox()];
  const k = c.width / 2560;
  check(tag("the remote pointer's tip is where the host has it"), Math.abs(i.x + 4 * k - c.x - c.width / 2) < 1 && Math.abs(i.y + 2 * k - c.y - c.height / 2) < 1 && Math.abs(i.width - 32 * k) < 1, JSON.stringify([c, i]));
  await p.mouse.move(300, 500);
  await p.mouse.move(310, 510);
  check(tag("it goes while this side's mouse moves"), await until(async () => !(await pointer.isVisible()), 1000));
  await emit("cursor_position", { x: 3000, y: 100 });
  await sleep(200);
  check(tag("and is not drawn for another monitor"), !(await pointer.isVisible()));
  await login({ can_block_input: false });
  await p.getByRole("button", { name: "Session options" }).click();
  await item(SOUND).waitFor();
  check(tag("no block line for a host that cannot"), (await item(BLOCK).count()) === 0);
  await p.close();
}

/** Who gets the keys (chat, a question, the remote computer), touch drags, the saved quality, failures. */
async function inputAndErrors(browser, name) {
  const tag = (s) => `[${name}] ${s}`;
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 720 }, hasTouch: true });
  const p = await ctx.newPage();
  await p.addInitScript(() => (window.__mockCalls = []));
  await p.goto(`http://localhost:${PORT}/#/session/mock?peer=184392571`, { timeout: 120000 });
  const calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
  const clear = () => p.evaluate(() => (window.__mockCalls.length = 0));
  const emit = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
  const shown = () => until(() => p.evaluate(() => getComputedStyle(document.querySelector("canvas")).opacity === "1"));
  const tool = async (label) => {
    const b = p.getByRole("button", { name: label });
    // The toolbar may open by itself between the look and the click; its handle is gone then.
    if (!(await b.isVisible())) await p.getByRole("button", { name: "Show toolbar" }).click({ timeout: 2000 }).catch(() => {});
    await b.click();
  };
  const paused = async () => (await calls("session_keyboard")).map((c) => c.pause).filter((v) => v !== undefined).at(-1);
  const focused = () => p.evaluate(() => document.activeElement.getAttribute("aria-label") ?? document.activeElement.tagName);
  await shown();

  await p.mouse.click(640, 400);
  await tool("Pin toolbar");
  await tool(/^Chat/);
  await clear();
  await p.keyboard.type("my pw");
  const field = p.getByRole("textbox", { name: "Message" });
  check(tag("chat: opening it takes the keys, none goes to the host"), (await field.inputValue()) === "my pw" && (await calls("session_key")).length === 0, JSON.stringify(await calls("session_key")));
  await p.getByRole("button", { name: "Send", exact: true }).click();
  check(tag("chat: Send clears the field and the focus is back in it"), await until(async () => (await field.inputValue()) === "" && (await focused()) === "Message", 1000), await focused());
  await p.getByRole("button", { name: "Close chat" }).click();
  await p.keyboard.press("a");
  check(tag("chat closed: the keys are the host's again"), (await calls("session_key")).filter((c) => c.code === "KeyA").length === 2 && (await paused()) === false);

  const dialog = p.getByRole("dialog", { name: "Restart the remote device?" });
  const restart = async () => {
    await tool("Remote actions");
    await p.getByRole("button", { name: /^Restart…/ }).click();
    await dialog.waitFor();
    await clear();
  };
  await restart();
  await p.keyboard.type("x");
  await p.keyboard.press("Tab");
  await p.keyboard.press("Escape");
  check(tag("question open: no key goes to the host, Escape cancels"), (await calls("session_key")).length === 0 && !(await dialog.isVisible()), JSON.stringify(await calls("session_key")));
  await p.keyboard.press("b");
  check(tag("question answered: the picture has the keys again"), (await focused()) === "CANVAS" && (await paused()) === false && (await calls("session_key")).length === 2, await focused());
  await restart();
  await p.mouse.click(300, 600);
  check(tag("question open: a click into the picture does not resume the system keys"), !(await calls("session_keyboard")).some((c) => c.pause === false), JSON.stringify(await calls("session_keyboard")));
  await p.keyboard.type("y");
  check(tag("and no key goes to the host after it"), (await calls("session_key")).length === 0 && (await dialog.isVisible()));
  await dialog.getByRole("button", { name: "Cancel" }).focus();
  await p.keyboard.press("Enter");
  check(tag("Enter on Cancel answers it, nothing is restarted"), !(await dialog.isVisible()) && (await calls("session_key")).length === 0 && (await calls("session_restart_remote")).length === 0);

  if (name === "chromium") {
    // Playwright has no touch drags: the browser's own input protocol, as a finger on the glass.
    const cdp = await ctx.newCDPSession(p);
    const touch = (type, at) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: at ? [{ x: at[0], y: at[1] }] : [] });
    for (const end of ["touchEnd", "touchCancel"]) {
      await clear();
      await touch("touchStart", [400, 300]);
      for (let i = 1; i <= 10; i++) await touch("touchMove", [400 + i * 10, 300 + i * 5]), await sleep(20);
      await touch(end);
      await sleep(200);
      const m = (await calls("session_mouse")).map((c) => c.mask);
      const got = await calls("session_mouse");
      check(tag(`touch drag (${end}): one press, moves, one release at the last place`), m.filter((x) => x === 9).length === 1 && m.filter((x) => x === 10).length === 1 && m.lastIndexOf(10) > m.lastIndexOf(9) && m.filter((x) => x === 0).length >= 3 && got.find((c) => c.mask === 10).x === got.filter((c) => c.mask === 0).at(-1).x, JSON.stringify(m));
    }
  }

  // The app's own long notice: 82 characters are 7.4 s.
  const notice = "The Tether window on the remote computer can only be used by the person at that computer.";
  await emit("msgbox", { type: "info", title: "tether-own-window", text: notice, retry: false });
  await sleep(5000);
  check(tag("a long notice is still there after 5 s"), await p.getByText(notice).isVisible());

  await tool("Statistics");
  const theirs = await p.getByTestId("fingerprint").textContent();
  /** In the page: on how many lines the text of `el` stands. */
  const lines = (el) => { const r = document.createRange(); r.selectNodeContents(el); return new Set([...r.getClientRects()].map((x) => Math.round(x.top))).size; };
  const theirLines = await p.getByTestId("fingerprint").evaluate(lines);
  await p.locator('button[title="Image quality"]').click();
  await p.getByRole("button", { name: /^Speed/ }).click();
  await p.reload();
  await shown();
  check(tag("the quality saved for the computer is shown in the next session"), await until(async () => /Speed/.test(await p.locator('button[title="Image quality"]').innerText()), 3000), await p.locator('button[title="Image quality"]').innerText());

  await emit("msgbox", { type: "error", title: "Connection Error", text: "Reset by the peer", retry: true });
  check(tag("reconnecting: says interrupted, not that the other side left"), await until(() => p.getByText("The connection was interrupted.").isVisible(), 1000));
  // ---- The Health panel and its text field.
  await p.goto("about:blank");
  await p.goto(`http://localhost:${PORT}/#/session/mock4?peer=327660915`);
  await shown();
  await p.mouse.click(300, 600);
  await tool(/^Health: /);
  await p.getByText("Loading report…").waitFor({ state: "hidden" });
  check(tag("health panel: only shows, no action that would ask a question over the picture"), (await p.getByRole("dialog", { name: "Health" }).getByRole("button", { name: /^(Link to this host|Unlink|Remove)/ }).count()) === 0);
  await p.getByRole("button", { name: "History (90 days)" }).click();
  await p.getByRole("textbox", { name: "Filter history by check" }).click();
  await clear();
  await p.keyboard.type("disk");
  check(tag("health filter: the field gets the text, the host nothing"), (await p.getByRole("textbox", { name: "Filter history by check" }).inputValue()) === "disk" && (await calls("session_key")).length === 0, JSON.stringify(await calls("session_key")));

  await p.goto("about:blank");
  await p.goto(`http://localhost:${PORT}/?nohost=1#/session/mock2?peer=902114538`);
  await until(async () => (await calls("session_start")).length > 0);
  for (const [text, retry] of [["Remote desktop is offline", true], ["Failed to connect via rendezvous server", true], ["Connection not allowed", false]]) {
    await emit("msgbox", { type: "error", title: "Connection Error", text, retry: false });
    const again = p.getByRole("button", { name: "Try again" });
    check(tag(`first connect, "${text}": Try again ${retry ? "offered" : "not offered"}`), (await until(() => p.getByRole("alert").isVisible(), 1000)) && (await sleep(100), await again.isVisible()) === retry);
  }
  await p.goto("about:blank");
  await p.goto(`http://localhost:${PORT}/?nohost=1#/session/mock3?peer=902114538&conn=file-transfer`);
  await until(async () => (await calls("session_start")).length > 0);
  await emit("msgbox", { type: "error", title: "Connection Error", text: "Failed to connect via rendezvous server", retry: false });
  check(tag("file window, first connect: says what to do, Try again"), await until(async () => (await p.getByText(/The remote device did not answer/).isVisible()) && (await p.getByRole("button", { name: "Try again" }).isVisible()), 1000));

  // ---- The main window: own fingerprint, a clipboard that refuses, offline.
  await p.goto("about:blank");
  await p.goto(`http://localhost:${PORT}/?status=-2#/`);
  await p.evaluate(() => Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async () => Promise.reject(new Error("refused")) } }));
  check(tag("offline: said, with what to do"), await until(async () => (await p.getByTestId("status").innerText()) === "Offline" && (await p.getByText(/^No connection to your server/).isVisible()), 10000));
  await p.getByRole("button", { name: "Copy ID" }).click();
  check(tag("a failed copy is not called copied"), (await until(() => p.getByText(/^Could not copy/).isVisible(), 1000)) && !(await p.getByText("ID copied").isVisible()));
  await sleep(2400);
  check(tag("its message is still there after 2.5 s"), await p.getByText(/^Could not copy/).isVisible());
  await p.getByRole("button", { name: "Settings" }).click();
  const own = p.getByTestId("fingerprint");
  check(tag("own fingerprint: the characters a technician's window shows for this host, complete"), (await until(() => own.isVisible(), 2000)) && (await own.textContent()) === theirs && /^([0-9a-f]{4} ){15}[0-9a-f]{4}$/.test(theirs), theirs);
  check(tag("on the same four lines in both windows (and in TetherQS, tools/ui-audit.mjs)"), theirLines === 4 && (await own.evaluate(lines)) === 4, `${theirLines}`);
  await p.goto("about:blank");
  await p.goto(`http://localhost:${PORT}/?status=-1#/`);
  check(tag("hosting process gone: said, the network is not blamed"), await until(async () => (await p.getByText(/^Tether's background process does not answer/).isVisible()) && !(await p.getByText(/^No connection to your server/).isVisible()), 10000));
  // The proxy keeps this device offline: said at once, and not once the direct way works.
  for (const [status, shown] of [["0", true], ["-2", true], ["1", false]]) {
    await p.goto("about:blank");
    await p.goto(`http://localhost:${PORT}/?status=${status}&proxy=sign-in#/`);
    await until(() => p.getByLabel("Your ID").isVisible(), 10000);
    check(tag(`proxy wants a sign-in, status ${status}: ${shown ? "said" : "no fault"}`), await until(async () => (await p.getByText(/^The proxy of this network asks for a sign-in/).isVisible()) === shown, 3000));
  }
  // ---- Settings of the installed service, with a standard user: Windows asks for an administrator.
  for (const [admin, says, after] of [["1", null, "true"], ["no", /^This change needs an administrator/, "false"]]) {
    await p.goto("about:blank");
    await p.goto(`http://localhost:${PORT}/?admin=${admin}#/`);
    await p.getByRole("button", { name: "Settings" }).click();
    const click = p.getByRole("radio", { name: "Accept only" });
    await click.click();
    check(tag(`administrator prompt (${admin}): the control waits for it`), await click.isDisabled());
    check(tag(`administrator prompt (${admin}): the hint is there`), await p.getByTestId("admin-hint").isVisible());
    check(
      tag(`administrator prompt (${admin}): the value in force is shown${says ? ", with the reason" : ""}`),
      await until(async () => (await click.isEnabled()) && (await click.getAttribute("aria-checked")) === after && (!says || (await p.getByText(says).isVisible())), 3000),
    );
  }
  await p.goto("about:blank");
  await p.goto(`http://localhost:${PORT}/#/`);
  await p.getByRole("button", { name: "Settings" }).click();
  await p.getByRole("radio", { name: "Accept only" }).waitFor();
  check(tag("no administrator hint without the service"), (await p.getByTestId("admin-hint").count()) === 0);
  // An ID that a server knows as another device: the code for the administrator, or a new ID.
  const idNotice = p.getByTestId("id-notice");
  for (const [q, first] of [["held", /^Your server knows ID 731 204 986/], ["held-partly", /^One of your servers knows ID 731 204 986/]]) {
    await p.goto("about:blank");
    await p.goto(`http://localhost:${PORT}/?idnotice=${q}%203FA9%2001C2%2077DE%2040B1#/`);
    check(tag(`${q}: the pill and the message with the code`), await until(async () => (await p.getByTestId("status").innerText()) === "ID refused" && (await idNotice.getByText(first).isVisible()) && (await idNotice.getByText("3FA9 01C2 77DE 40B1").isVisible()), 10000));
  }
  await idNotice.getByRole("button", { name: "Use a new ID" }).click();
  check(tag("a new ID is asked once more"), !(await calls("take_new_id")).length && (await idNotice.getByText(/^Replace ID 731 204 986\?/).isVisible()));
  await idNotice.getByRole("button", { name: "Replace ID" }).click();
  check(tag("then taken, and said"), await until(async () => (await idNotice.getByText(/^This device has a new ID/).isVisible()) && (await p.getByTestId("status").innerText()) === "Ready"));
  await idNotice.getByRole("button", { name: "Close" }).click();
  check(tag("that line can be closed"), await until(async () => !(await idNotice.isVisible())));
  await ctx.close();
}

/** On a German system: the smallest window, the shortcut to the toolbar, a refusal in the core's words. */
async function german(browser, name) {
  const tag = (s) => `[${name}] German window: ${s}`;
  const p = await browser.newPage({ viewport: { width: 640, height: 400 } });
  await p.goto(`http://localhost:${PORT}/#/session/mock?peer=184392571&lang=de`, { timeout: 120000 });
  await until(() => p.evaluate(() => getComputedStyle(document.querySelector("canvas")).opacity === "1"));
  await p.mouse.click(320, 300);
  await p.keyboard.press("Control+Alt+Home");
  check(tag("Ctrl+Alt+Home gives the keyboard to the toolbar"), await until(() => p.getByText("Tastatur: dieses Fenster").isVisible(), 2000));
  const out = await p.evaluate(() => [...document.querySelectorAll("button")].map((b) => [b.getAttribute("aria-label") ?? b.textContent, b.getBoundingClientRect()]).filter(([, r]) => r.width && (r.left < 0 || r.right > innerWidth)).map(([n]) => n));
  check(tag("every button of the toolbar is inside"), out.length === 0 && (await p.evaluate(() => document.documentElement.lang)) === "de", out.join(", "));
  await p.goto("about:blank");
  await p.goto(`http://localhost:${PORT}/?nohost=1#/session/mock2?peer=902114538&lang=de`);
  for (const [text, shown] of [["Connection not allowed", "Verbindung nicht erlaubt"], ["Maintenance until noon", "Maintenance until noon"]]) {
    await until(() => p.evaluate(async (text) => ((await import("/src/lib/mock.ts")).emit("session", "msgbox", { type: "error", title: "Connection Error", text, retry: false }), !!document.querySelector("[role=alert]")), text));
    check(tag(`"${text}" is shown as "${shown}"`), await until(async () => (await p.getByRole("alert").innerText()).includes(shown), 2000), await p.getByRole("alert").innerText());
  }
  await p.close();
}

/** The file transfer window: how jobs end, a lost connection, overwrite answers, deletes, big folders. */
async function fileTransfers(browser, name) {
  const tag = (s) => `[${name}] file transfer: ${s}`;
  const p = await browser.newPage({ viewport: { width: 1100, height: 700 } });
  await p.addInitScript(() => (window.__mockCalls = []));
  await p.goto(`http://localhost:${PORT}/#/session/mock?peer=184392571&conn=file-transfer`, { timeout: 120000 });
  const emit = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
  const calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
  const count = async (cmd, n, timeout = 3000) => until(async () => (await calls(cmd)).length === n, timeout);
  const clear = () => p.evaluate(() => (window.__mockCalls.length = 0));
  const entries = (n) => Array.from({ length: n }, (_, i) => ({ name: `file-${i}.txt`, type: 4, size: 10, modified: 0 }));
  const listing = (path, es) => emit("folder_files", { id: 0, path, is_local: false, only_count: false, entries: es });
  const login = () => emit("peer_info", { hostname: "FILES-01", username: "anna", platform: "Windows", displays: [], current_display: 0 });
  const job = (n) => p.getByTestId("ft-job").filter({ hasText: n });
  const right = p.getByRole("listbox").nth(1);
  const row = (n) => right.getByRole("option", { name: n });
  const download = async (n) => {
    await row(n).dblclick();
    return until(() => job(n).isVisible(), 2000);
  };

  await count("session_start", 1, 10000);
  await sleep(700); // the mock's own login
  await listing("C:\\work", entries(8));

  // ---- An error stays an error.
  await download("file-1.txt");
  await count("fs_transfer", 1);
  const [t1] = await calls("fs_transfer");
  check(tag("hidden files are taken along, a new job does not resume"), t1?.hidden === true && t1.resume === false && t1.isRemote === true, JSON.stringify(t1));
  await emit("job_error", { id: t1.id, file_num: 0, err: "file-1.txt: The disk is full" });
  await emit("job_done", { id: t1.id, file_num: 0 });
  await sleep(100);
  const failed = await job("file-1.txt").innerText();
  check(tag("a late done does not hide the error, which is shown in full"), /Failed/.test(failed) && /The disk is full/.test(failed), failed);

  // ---- An answer for one file holds; files the user kept are named.
  await download("file-2.txt");
  await count("fs_transfer", 2);
  const t2 = (await calls("fs_transfer"))[1];
  const ask = (id, file_num, to, is_identical = false) => emit("override_file", { id, file_num, to, is_upload: false, is_identical });
  await ask(t2.id, 0, "C:\\Users\\demo\\kept.txt");
  await p.getByRole("button", { name: "Skip" }).click();

  // ---- The connection is lost: said, tried again, the job goes on.
  await clear();
  await emit("msgbox", { type: "error", title: "Connection Error", text: "Reset by the peer", retry: true });
  await sleep(50);
  check(tag("a lost connection is said and shown at the job"), (await p.getByText("The connection to the remote device was lost. Reconnecting").isVisible()) && /Connection lost/.test(await job("file-2.txt").innerText()));
  check(tag("it reconnects by itself, no job starts meanwhile"), (await count("session_reconnect", 1)) && (await calls("fs_transfer")).length === 0);
  await login();
  await count("fs_transfer", 1);
  const [again] = await calls("fs_transfer");
  check(tag("the job is queued again and resumes"), again?.id === t2.id && again.resume === true, JSON.stringify(again));
  await clear();
  await listing("C:\\Users\\anna", []);
  check(tag("the folder shown before is opened again"), (await count("fs_remote_dir", 1)) && (await calls("fs_remote_dir"))[0].path === "C:\\work" && (await row("file-3.txt").isVisible()));
  await listing("C:\\work", entries(8));
  await ask(t2.id, 0, "C:\\Users\\demo\\kept.txt");
  await ask(t2.id, 1, "C:\\Users\\demo\\arrived.txt", true);
  await count("fs_override", 2);
  check(tag("files answered or arrived before are not asked again"), (await calls("fs_override")).every((c) => c.needOverride === false) && !(await p.getByRole("dialog").isVisible()));
  await emit("job_done", { id: t2.id, file_num: 1 });
  await until(async () => /skipped/.test(await job("file-2.txt").innerText()), 1000);
  const kept = await job("file-2.txt").innerText();
  check(tag("done names the file the user kept, not the one that had arrived"), /Done, 1 skipped/.test(kept) && /kept\.txt/.test(kept) && !/arrived/.test(kept), kept);

  // ---- The other session is not back yet: wait for it instead of asking for a password.
  await p.evaluate(async () => ((await import("/src/lib/mock.ts")).ft.parent = "waiting"));
  await clear();
  await emit("msgbox", { type: "error", title: "Connection Error", text: "Reset by the peer", retry: true });
  await sleep(1500);
  check(tag("waits for the session it was opened from"), (await calls("session_parent")).length >= 2 && (await calls("session_reconnect")).length === 0);
  await p.evaluate(async () => ((await import("/src/lib/mock.ts")).ft.parent = "ready"));
  check(tag("and joins it once it is back"), await count("session_reconnect", 1));
  await emit("msgbox", { type: "input-password", title: "", text: "", retry: false });
  check(tag("not let in at once: tries once more"), await count("session_reconnect", 2, 5000));
  await emit("msgbox", { type: "input-password", title: "", text: "", retry: false });
  check(tag("then asks for the password"), await until(() => p.getByLabel("Password", { exact: true }).isVisible(), 5000));
  await emit("msgbox", { type: "error", title: "Connection Error", text: "Timeout", retry: true });
  check(tag("nobody answers: a Reconnect button, no more attempts"), (await until(() => p.getByRole("button", { name: "Reconnect" }).isVisible(), 1000)) && (await calls("session_reconnect")).length === 2);
  await p.getByRole("button", { name: "Reconnect" }).click();
  check(tag("the button connects"), await count("session_reconnect", 3));
  await login();
  await listing("C:\\work", entries(8));

  // ---- Delete: Enter must not delete; a refusal is shown; the folder is read once.
  await row("file-0.txt").click();
  await clear();
  await p.keyboard.press("Delete");
  const dialog = p.getByRole("dialog");
  await dialog.waitFor({ timeout: 2000 });
  check(tag("delete: names the path and the computer"), /C:\\work\\file-0\.txt[\s\S]*FILES-01/.test(await dialog.innerText()));
  await p.keyboard.press("Enter");
  await sleep(200);
  check(tag("delete: Enter cancels"), !(await dialog.isVisible()) && (await calls("fs_remove")).length === 0);
  await right.focus();
  await p.keyboard.press("Control+a");
  await p.keyboard.press("Delete");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await count("fs_remove", 8);
  const removes = await calls("fs_remove");
  for (const [i, r] of removes.entries()) await emit(i === 3 ? "job_error" : "job_done", { id: r.id, file_num: r.fileNum, err: i === 3 ? "Access is denied" : undefined });
  await sleep(800);
  check(tag("delete: one reload for all files"), (await calls("fs_remote_dir")).length === 1, `${(await calls("fs_remote_dir")).length}`);
  check(tag("delete: the file that is left is named"), await p.getByText("Not deleted: file-3.txt (Access is denied)").isVisible());
  // A folder: its files, then the folders, answered one by one.
  await listing("C:\\work", [{ name: "old", type: 0, size: 0, modified: 0 }]);
  await row("old").click();
  await clear();
  await p.keyboard.press("Delete");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await count("fs_remove", 1);
  const [{ id }] = await calls("fs_remove");
  await emit("folder_files", { id, path: "C:\\work\\old", is_local: false, only_count: false, entries: entries(100) });
  await count("fs_remove_empty_dirs", 1);
  const sent = (await calls("fs_remove")).slice(1);
  for (const r of sent) await emit("job_done", { id, file_num: r.fileNum });
  await emit("job_done", { id, file_num: 0 });
  await sleep(800);
  check(tag("delete: one reload for a folder of 100 files"), sent.length === 100 && (await calls("fs_remote_dir")).length === 1, `${sent.length}, ${(await calls("fs_remote_dir")).length}`);

  // A link to a folder is one entry; a listing that arrives meanwhile does not move the delete.
  await listing("C:\\work", [{ name: "current", type: 2, size: 0, modified: 0 }]);
  await row("current").click();
  await clear();
  await p.keyboard.press("Delete");
  await dialog.waitFor({ timeout: 2000 });
  await listing("C:\\work\\later", entries(8));
  await until(() => row("file-0.txt").isVisible(), 1000);
  const linkText = await dialog.innerText();
  check(tag("delete: a link is called a link, in the folder it was chosen in"), /C:\\work\\current/.test(linkText) && /only the link is deleted/.test(linkText) && !/everything in them/.test(linkText), linkText);
  await dialog.getByRole("button", { name: "Delete" }).click();
  await count("fs_remove", 1);
  const [link] = await calls("fs_remove");
  check(tag("delete: a link is removed as one entry"), link.isDir === false && link.path === "C:\\work\\current", JSON.stringify(link));
  await emit("folder_files", { id: link.id, path: link.path, is_local: false, only_count: false, entries: entries(3) });
  await sleep(100);
  check(tag("delete: nothing behind a link is deleted"), (await calls("fs_remove")).length === 1 && (await calls("fs_remove_empty_dirs")).length === 0);
  await emit("job_done", { id: link.id, file_num: 0 });

  // ---- The connection is lost while a dialog is open: nothing can be asked for that nobody answers.
  const lose = () => emit("msgbox", { type: "error", title: "Connection Error", text: "Reset by the peer", retry: true });
  for (const [what, open] of [
    ["the delete dialog", async () => (await row("old").click(), p.keyboard.press("Delete"))],
    ["the New folder dialog", () => p.getByRole("button", { name: "New folder" }).first().click()],
  ]) {
    await listing("C:\\work", [{ name: "old", type: 0, size: 0, modified: 0 }]);
    await open();
    await dialog.waitFor({ timeout: 2000 });
    await lose();
    check(tag(`a lost connection closes ${what}`), await until(async () => !(await dialog.isVisible()), 1000));
    check(tag(`no New folder button while reconnecting (${what})`), (await p.getByRole("button", { name: "New folder" }).count()) === 0);
    await login();
    await sleep(100);
    check(tag(`${what} does not come back by itself`), !(await dialog.isVisible()));
  }
  await listing("C:\\work", entries(8));
  await clear();
  await download("file-5.txt");
  await count("fs_transfer", 1);
  await lose();
  await job("file-5.txt").getByRole("button", { name: "Cancel file-5.txt" }).click();
  const part = await job("file-5.txt").innerText();
  check(tag("cancelled while the connection is lost: says that a part may be left"), /Cancelled/.test(part) && /\.download/.test(part), part);
  await login();
  await listing("C:\\work", entries(8));

  // ---- Big folder: only the rows in view are in the page; the keyboard reaches all.
  await listing("C:\\big", entries(10000));
  await until(async () => (await row("file-0.txt").getAttribute("aria-setsize")) === "10000"); // the folder before has this name too
  const shown = await right.getByRole("option").count();
  check(tag("10,000 files: rows are drawn on demand"), shown > 5 && shown < 60, `${shown}`);
  await right.focus();
  await p.keyboard.press("ArrowUp"); // from no cursor: the last row
  check(tag("the last row by keyboard"), (await until(() => row("file-9999.txt").isVisible(), 1000)) && (await row("file-9999.txt").getAttribute("aria-posinset")) === "10000");
  await p.keyboard.press("Control+a");
  check(tag("all are selected, also those not drawn"), await p.getByRole("button", { name: "Delete 10000 items" }).isVisible());
  await p.close();
}

const vite = spawn(process.execPath, [resolve(ROOT, "node_modules/vite/bin/vite.js"), "--port", String(PORT), "--strictPort"], { cwd: ROOT, stdio: ["ignore", "pipe", "pipe"] });
const ready = new Promise((ok) => vite.stdout.on("data", (d) => String(d).includes("Local") && ok()));

async function run(name) {
  const browser = await { chromium, webkit }[name].launch();
  await monitors(browser, name);
  await twoWindows(browser, name);
  await windowsSessions(browser, name);
  await twoFactor(browser, name);
  await changedKey(browser, name);
  await recordingAndTyping(browser, name);
  await sessionOptions(browser, name);
  await inputAndErrors(browser, name);
  await german(browser, name);
  await fileTransfers(browser, name);
  const p = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  await p.addInitScript(() => (window.__mockCalls = []));
  await p.goto(`http://localhost:${PORT}/#/session/mock?peer=184392571`, { timeout: 120000 }); // first Vite transform is slow on a busy PC
  const tag = (s) => `[${name}] ${s}`;
  const bar = p.getByRole("button", { name: "Disconnect" });
  const mouse = async () => p.evaluate(() => window.__mockCalls.filter((c) => c.cmd === "session_mouse").map((c) => c.args));
  const clear = () => p.evaluate(() => (window.__mockCalls.length = 0));
  /** Where a page point lands on the remote display (same formula as components/picture.tsx toRemote). */
  const remote = (x, y) =>
    p.evaluate(([x, y, d]) => {
      const r = document.querySelector("canvas").getBoundingClientRect();
      return { x: Math.round(((x - r.left) / r.width) * d.width), y: Math.round(((y - r.top) / r.height) * d.height) };
    }, [x, y, DISPLAY]);

  check(tag("picture shown"), await until(() => p.evaluate(() => getComputedStyle(document.querySelector("canvas")).opacity === "1")));
  const canvas = await p.locator("canvas").boundingBox();
  // Where the bar sits while it is shown (it starts shown): the top-edge click goes under it.
  await bar.waitFor({ timeout: 3000 }).catch(() => {});
  const barBox = await p.locator("[data-testid=toolbar], .glass").first().boundingBox();
  // Start state: the toolbar shows, then hides by itself once the pointer is elsewhere.
  await p.mouse.move(640, 400);
  check(tag("toolbar hides by itself"), await until(async () => !(await bar.isVisible()), 6000));

  // ---- Bug: the toolbar popped up whenever the pointer reached the top edge.
  // Under where the bar would be (its left part), well beside the handle at the centre.
  const top = { x: Math.round(barBox.x + 30), y: Math.ceil(canvas.y) + Math.round(barBox.y + barBox.height / 2) };
  await p.mouse.move(top.x, top.y + 30, { steps: 3 });
  await p.mouse.move(top.x, top.y, { steps: 3 });
  await sleep(900);
  check(tag("top edge outside the handle: toolbar stays hidden"), !(await bar.isVisible()));
  await clear();
  await p.mouse.down();
  await p.mouse.up();
  const want = await remote(top.x, top.y);
  const got = await mouse();
  const down = got.find((m) => m.mask === 9);
  check(tag("click at the top edge reaches the remote side"), !!down && down.x === want.x && down.y === want.y && got.some((m) => m.mask === 10), JSON.stringify({ want, got: got.map((m) => [m.mask, m.x, m.y]) }));

  // ---- Handle: hover (short delay) reveals; leaving the toolbar hides it again.
  const handle = p.getByRole("button", { name: "Show toolbar" });
  check(tag("handle shown while the toolbar is hidden"), await handle.isVisible().catch(() => false));
  if (await handle.isVisible().catch(() => false)) {
    const hb = await handle.boundingBox();
    check(tag("handle is small (<= 120 x 24 px)"), hb.width <= 120 && hb.height <= 24, `${hb.width}x${hb.height}`);
    await p.mouse.move(hb.x + hb.width / 2, hb.y + hb.height / 2, { steps: 2 });
    await sleep(100);
    check(tag("no reveal before the hover delay"), !(await bar.isVisible()));
    check(tag("hovering the handle reveals the toolbar"), await until(() => bar.isVisible(), 1500));
    const bb = await p.locator("[data-testid=toolbar]").boundingBox();
    await p.mouse.move(bb.x + 40, bb.y + bb.height / 2, { steps: 4 }); // onto the bar
    await sleep(1500);
    check(tag("stays while the pointer is on the toolbar"), await bar.isVisible());
    await p.mouse.move(640, 450, { steps: 4 });
    check(tag("hides after the pointer left the toolbar"), await until(async () => !(await bar.isVisible()), 2500));

    // Click on the handle reveals right away.
    await handle.click();
    check(tag("click on the handle reveals the toolbar"), await until(() => bar.isVisible(), 300));
    await p.mouse.move(640, 450, { steps: 4 });
    await until(async () => !(await bar.isVisible()), 2500);

    // A drag that ends on the handle (button held) must not reveal it.
    await p.mouse.move(640, 300);
    await p.mouse.down();
    await p.mouse.move(hb.x + hb.width / 2, hb.y + hb.height / 2, { steps: 8 });
    await sleep(800);
    check(tag("drag over the handle (button held): toolbar stays hidden"), !(await bar.isVisible()));
    await p.mouse.up();
    await sleep(700);
    check(tag("button released on the handle: still hidden (needs a fresh hover)"), !(await bar.isVisible()));
    await p.mouse.move(640, 450, { steps: 2 });

    // Pinned: stays up with the pointer anywhere.
    await handle.click();
    await until(() => bar.isVisible(), 1000);
    await p.getByRole("button", { name: "Pin toolbar" }).click();
    await p.mouse.move(640, 450, { steps: 4 });
    await sleep(2800);
    check(tag("pinned toolbar stays visible"), await bar.isVisible());
    await p.getByRole("button", { name: "Unpin toolbar" }).click();
    await p.mouse.move(640, 450, { steps: 4 });
    check(tag("unpinned toolbar hides again"), await until(async () => !(await bar.isVisible()), 3500));
  }

  // ---- Drags on the picture (remote selection rectangles: move, resize), also up to the top edge.
  const drag = async (from, to, pause = 20) => {
    await p.mouse.move(from.x, from.y);
    await clear();
    await p.mouse.down();
    // A hand-speed drag: moves are coalesced to one per frame.
    for (let i = 1; i <= 12; i++) {
      await p.mouse.move(from.x + ((to.x - from.x) * i) / 12, from.y + ((to.y - from.y) * i) / 12);
      if (pause) await sleep(pause);
    }
    await p.mouse.up();
    await sleep(150);
    const ev = await mouse();
    const iDown = ev.findIndex((m) => m.mask === 9);
    const iUp = ev.findIndex((m) => m.mask === 10);
    const moves = ev.slice(iDown + 1, iUp).filter((m) => m.mask === 0);
    const w0 = await remote(from.x, from.y);
    const w1 = await remote(to.x, to.y);
    const last = moves.at(-1);
    const afterUp = ev.slice(iUp + 1).filter((m) => m.mask === 0).length;
    return {
      ok: afterUp === 0 && iDown >= 0 && iUp > iDown && moves.length >= (pause ? 3 : 1) && ev[iDown].x === w0.x && ev[iDown].y === w0.y && last && last.x === w1.x && last.y === w1.y && ev[iUp].x === w1.x && ev[iUp].y === w1.y,
      detail: JSON.stringify({ w0, w1, down: [ev[iDown]?.x, ev[iDown]?.y], up: [ev[iUp]?.x, ev[iUp]?.y], moves: moves.length, last: [last?.x, last?.y], movesAfterUp: afterUp }),
    };
  };
  let r = await drag({ x: 400, y: 300 }, { x: 700, y: 500 });
  check(tag("drag (create selection): down, moves, up at the right remote points"), r.ok, r.detail);
  r = await drag({ x: 550, y: 400 }, { x: 600, y: 250 });
  check(tag("drag (move selection)"), r.ok, r.detail);
  r = await drag({ x: 700, y: 500 }, { x: 900, y: 600 });
  check(tag("drag (resize handle)"), r.ok, r.detail);
  r = await drag({ x: 500, y: 500 }, { x: 560, y: 380 }, 0);
  check(tag("fast flick (release within the same frame): last position goes out before the release"), r.ok, r.detail);
  r = await drag({ x: 640, y: 300 }, { x: 640, y: Math.ceil(canvas.y) + 2 });
  check(tag("drag up to the top edge: moves and release reach the remote side"), r.ok, r.detail);
  check(tag("toolbar did not cover the drag"), !(await bar.isVisible()));
  // The selection now sits at the top: grab it there again and move it on (this second press
  // landed on the popped-up toolbar before).
  await sleep(600);
  r = await drag({ x: 600, y: Math.ceil(canvas.y) + 20 }, { x: 800, y: 300 });
  check(tag("second drag starting at the top edge reaches the remote side"), r.ok, r.detail);

  // ---- The agent menu item: only in a build that manages the agent (`agentbuild`); there it follows
  // the team's agent permission (the host cannot check it).
  for (const [perm, allowed] of [["sbom,agent", null], ["sbom", false], ["sbom,agent", true]]) {
    await p.goto(`http://localhost:${PORT}/?perm=${perm}${allowed === null ? "" : "&agentbuild=1"}#/session/mock?peer=184392571`);
    await until(() => p.evaluate(() => getComputedStyle(document.querySelector("canvas")).opacity === "1"));
    await p.getByRole("button", { name: "Remote actions" }).click({ timeout: 5000 }).catch(async () => {
      await p.getByRole("button", { name: "Show toolbar" }).hover();
      await p.getByRole("button", { name: "Remote actions" }).click();
    });
    const item = p.getByRole("menu").getByRole("button", { name: /^Health monitoring agent/ });
    if (allowed === null) {
      await sleep(500);
      check(tag("no agent menu item in a build that does not manage the agent"), (await p.getByRole("menu").getByRole("button", { name: /^Lock screen/ }).isVisible()) && (await item.count()) === 0);
      continue;
    }
    await until(async () => (await item.isDisabled()) === !allowed, 3000);
    const hint = await item.innerText();
    check(tag(`agent menu item with permissions ${perm}: ${allowed ? "enabled" : "disabled with the reason"}`), (await item.isDisabled()) === !allowed && hint.includes("does not allow installing or removing") === !allowed, hint);
  }
  await browser.close();
}

try {
  await Promise.race([ready, sleep(30000).then(() => Promise.reject(new Error("vite did not start")))]);
  for (const e of engines) await run(e);
} finally {
  vite.kill();
}
console.log(failures ? `\n${failures} FAILED` : "\nall passed");
process.exit(failures ? 1 : 0);
