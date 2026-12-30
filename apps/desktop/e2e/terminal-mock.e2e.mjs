// The terminal window in mock mode (no Tauri, no network), in Chromium and WebKit: typing, paste, size, end, lost
// connection, changed key, full rights, and what the other computer's output must not be able to do. Also its buttons
// and its line in the connection window. Starts its own Vite dev server.
//
//   node e2e/terminal-mock.e2e.mjs [chromium|webkit]      browsers: see viewer-mock.e2e.mjs
import { spawn } from "node:child_process";
import { resolve } from "node:path";
import { chromium, webkit } from "playwright-core";

const ROOT = resolve(import.meta.dirname, "..");
const PORT = 14820 + Math.floor(Math.random() * 150);
const engines = process.argv[2] ? [process.argv[2]] : ["chromium", "webkit"];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0;
const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}${detail ? `  (${detail})` : ""}`);
  if (!ok) failures++;
};
async function until(fn, timeout = 10000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    if (await fn().catch(() => false)) return true;
    await sleep(50);
  }
  return false;
}

async function page(browser, hash, query = "") {
  const p = await browser.newPage({ viewport: { width: 1000, height: 640 } });
  p.failed = [];
  p.on("pageerror", (e) => p.failed.push(String(e)));
  await p.addInitScript(() => {
    window.__mockCalls = [];
    window.__opened = [];
    window.open = (...a) => (window.__opened.push(a), null);
    window.confirm = (...a) => (window.__opened.push(a), true);
  });
  await p.goto(`http://localhost:${PORT}/?${query}#${hash}`, { timeout: 120000 });
  p.calls = (cmd) => p.evaluate((cmd) => window.__mockCalls.filter((c) => c.cmd === cmd).map((c) => c.args), cmd);
  p.fire = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
  p.out = (text) => p.fire("terminal", { type: "data", data: Buffer.from(text).toString("base64") });
  p.sees = (text, timeout = 5000) => until(() => p.getByText(text).first().isVisible(), timeout);
  // The rows as xterm.js draws them.
  p.screen = () => p.evaluate(() => [...document.querySelectorAll(".xterm-rows > div")].map((r) => r.textContent.replace(/\u00a0/g, " ").trimEnd()).join("\n"));
  p.shows = (text, timeout = 5000) => until(async () => (await p.screen()).includes(text), timeout);
  /** A paste of this text, without the clipboard of the computer. */
  p.paste = (text) =>
    p.evaluate((text) => {
      const data = new DataTransfer();
      data.setData("text/plain", text);
      const e = new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data });
      if (!e.clipboardData?.getData("text/plain")) Object.defineProperty(e, "clipboardData", { value: { getData: () => text } });
      document.querySelector(".xterm-helper-textarea").dispatchEvent(e);
    }, text);
  return p;
}
const inputs = async (p) => (await p.calls("session_terminal_input")).map((a) => a.data);

async function shell(browser, name) {
  const p = await page(browser, "/session/mock?peer=184392571&conn=terminal");
  check(`[${name}] the shell's prompt is shown`, await p.shows("PS C:\\Users\\maria>", 15000));
  const [start] = await p.calls("session_start");
  check(`[${name}] a terminal as the signed-in user`, start.conn === "terminal" && !start.fullRights && (await p.getByTestId("term-account").textContent()) === "Signed-in user");
  const [open] = await p.calls("session_terminal_open");
  check(`[${name}] it opens in the window's size`, open.cols > 60 && open.rows > 15, JSON.stringify(open));

  await p.keyboard.type("whoami");
  await p.keyboard.press("Enter");
  check(`[${name}] what is typed goes to the shell`, await until(async () => (await inputs(p)).join("") === "whoami\r"), JSON.stringify(await inputs(p)));

  // The emoji panel and dictation send text without a key.
  const keys = (await inputs(p)).length;
  await p.keyboard.type("aB");
  await p.keyboard.insertText("\u00e9");
  await p.keyboard.insertText("\u{1f600}");
  await p.keyboard.type("c");
  check(`[${name}] text without a key goes there too, and nothing twice`, await until(async () => (await inputs(p)).slice(keys).join("") === "aB\u00e9\u{1f600}c") && (await sleep(200), (await inputs(p)).slice(keys).join("")) === "aB\u00e9\u{1f600}c", JSON.stringify((await inputs(p)).slice(keys)));

  await p.setViewportSize({ width: 760, height: 480 });
  check(`[${name}] a new size reaches it`, await until(async () => ((await p.calls("session_terminal_resize")).at(-1)?.cols ?? 999) < open.cols));

  const before = (await inputs(p)).length;
  await p.paste("dir\r\ndel *\r\n");
  check(`[${name}] several lines are not pasted before a question`, (await p.sees("Paste 3 lines? Each line may run at once.")) && (await inputs(p)).length === before);
  await p.getByRole("button", { name: "Cancel" }).click();
  await sleep(200);
  check(`[${name}] nor after Cancel`, (await inputs(p)).length === before);
  await p.paste("dir\r\ndel *\r\n");
  await p.getByRole("button", { name: "Paste", exact: true }).click();
  check(`[${name}] after the click in one piece`, await until(async () => (await inputs(p)).slice(before).join("|") === "dir\rdel *\r"), JSON.stringify((await inputs(p)).slice(before)));
  await p.out("\x1b[?2004h");
  await sleep(100);
  await p.paste("a\nb\x1b[201~\nc");
  check(`[${name}] a shell with paste mode gets it at once, and nothing in it ends that mode`, await until(async () => (await inputs(p)).at(-1) === "\x1b[200~a\rb[201~\rc\x1b[201~"), JSON.stringify((await inputs(p)).at(-1)));

  // What a hostile computer could send.
  const url = p.url(), title = await p.title();
  await p.evaluate(() => (window.__clip = [], (navigator.clipboard ?? {}).writeText && (navigator.clipboard.writeText = async (t) => void window.__clip.push(t))));
  await p.out("\x1b]52;c;aGVsbG8=\x07\x1b]0;evil\x07\x1b]2;evil\x07\x1b]8;;https://example.com\x07click me\x1b]8;;\x07 https://example.org \x1b[?1$p\x1b[8;5;5t");
  check(`[${name}] its text is shown`, await p.shows("click me https://example.org"));
  const at = await p.evaluate(() => {
    const row = [...document.querySelectorAll(".xterm-rows > div")].find((r) => r.textContent.includes("click"));
    const r = row.getBoundingClientRect();
    const col = row.textContent.indexOf("click");
    const w = document.querySelector(".xterm-screen").getBoundingClientRect().width / Math.round(document.querySelector(".xterm-screen").getBoundingClientRect().width / 8.43);
    return { x: r.left + (col + 2) * w, y: r.top + r.height / 2 };
  });
  await p.mouse.move(at.x, at.y);
  await sleep(200);
  await p.mouse.click(at.x, at.y);
  await sleep(200);
  check(`[${name}] no clipboard, title, link or window size through codes`, (await p.evaluate(() => window.__clip.length + window.__opened.length)) === 0 && p.url() === url && (await p.title()) === title);

  // A screen reader gets the lines, and the keyboard gets out.
  await p.out("\r\nERROR-DISK-FULL\r\n");
  check(`[${name}] a screen reader finds the output and the name of the input`, await until(async () => (await p.locator(".xterm-accessibility").innerText()).includes("ERROR-DISK-FULL")) && await p.getByRole("textbox", { name: "Terminal input. Ctrl+Alt+Home leaves it." }).count() === 1 && (await p.locator(".xterm-accessibility [aria-live]").count()) === 1);
  const sent = (await inputs(p)).length;
  await p.locator(".xterm-helper-textarea").focus();
  await p.keyboard.press("Control+Alt+Home");
  check(`[${name}] Ctrl+Alt+Home goes to the title bar`, (await p.evaluate(() => document.activeElement.textContent)) === "Open with full rights" && (await inputs(p)).length === sent);
  // Nobody asked for full rights.
  await p.fire("msgbox", { type: "terminal-admin-login", title: "", text: "" });
  await sleep(300);
  check(`[${name}] the other computer cannot ask for a Windows password by itself`, (await p.getByLabel("Windows password").count()) === 0 && (await p.getByTestId("term-account").isVisible()));

  // Much output: the core hears what was written, and what it left out is said.
  const piece = Buffer.alloc(8192, "x").toString("base64");
  for (let i = 0; i < 40; i++) await p.fire("terminal", { type: "data", data: piece, lost: i === 39 });
  check(`[${name}] written output is told, missing output is said`, await until(async () => (await p.calls("session_terminal_written")).some((c) => c.bytes >= 1 << 18)) && await p.sees("Some output is missing"));

  await p.fire("terminal", { type: "error", message: "The program on the remote computer is not taking any input." });
  check(`[${name}] refused input is said, and the shell stays`, (await p.sees("The program on the remote computer is not taking any input.")) && (await p.getByTestId("term-account").isVisible()));

  await p.fire("terminal", { type: "closed", exit_code: 0 });
  check(`[${name}] the end is said`, await p.sees("The command line was closed."));
  const n = (await inputs(p)).length;
  await p.locator(".xterm-helper-textarea").focus();
  await p.keyboard.type("x");
  await p.getByRole("button", { name: "Open a new one" }).click();
  check(`[${name}] nothing typed then is sent; a new one opens on the same connection`, (await until(async () => (await p.calls("session_terminal_open")).length === 2)) && (await inputs(p)).length === n && (await p.calls("session_start")).length === (await p.calls("session_start")).filter((s) => !s.fullRights).length);

  const starts = (await p.calls("session_start")).length;
  await p.shows("PS C:\\Users\\maria>");
  await p.fire("msgbox", { type: "error", title: "Connection Error", text: "Reset by the peer", retry: true });
  check(`[${name}] a lost connection says what became of the programs`, await p.sees("The connection was lost and the command line was closed."));
  await sleep(1500);
  check(`[${name}] and does not come back by itself`, (await p.calls("session_start")).length === starts);
  await p.getByRole("button", { name: "Open a new one" }).click();
  check(`[${name}] but with a click`, await until(async () => (await p.calls("session_start")).length === starts + 1));
  await p.shows("PS C:\\Users\\maria>");
  await p.fire("key_changed", null);
  check(`[${name}] another key: the same form as in a session`, await until(() => p.locator("#key-line").isVisible()));
  check(`[${name}] no error in the page`, p.failed.length === 0, p.failed.join("; "));
  await p.close();
}

async function resizedAtTheStart(browser, name) {
  const p = await page(browser, "/session/mock?peer=184392571&conn=terminal", "nohost=1");
  await until(async () => (await p.calls("session_start")).length > 0);
  // A shell that takes its time.
  await p.evaluate(async () => {
    const { mock } = await import("/src/lib/mock.ts");
    const real = mock.invoke;
    mock.invoke = (cmd, args) => (cmd === "session_terminal_open" ? (window.__mockCalls.push({ cmd, args }), Promise.resolve()) : real(cmd, args));
  });
  await p.fire("peer_info", { hostname: "Design-Studio", platform: "Windows", displays: [] });
  await until(async () => (await p.calls("session_terminal_open")).length > 0);
  await p.setViewportSize({ width: 700, height: 480 });
  await sleep(300);
  await p.fire("terminal", { type: "opened", success: true, message: "" });
  const [open] = await p.calls("session_terminal_open");
  check(`[${name}] a window that changed while the shell started: the shell gets that size`, await until(async () => ((await p.calls("session_terminal_resize")).at(-1)?.cols ?? 999) < open.cols, 2000), JSON.stringify([open, await p.calls("session_terminal_resize")]));
  await p.close();
}

async function fullRights(browser, name) {
  const p = await page(browser, "/session/mock?peer=184392571&conn=terminal");
  await p.shows("PS C:\\Users\\maria>", 15000);
  await p.getByRole("button", { name: "Open with full rights" }).click();
  check(`[${name}] the open shell is not closed before a question`, (await p.sees("The command line that is open now is closed first.")) && (await p.calls("session_start")).every((s) => !s.fullRights));
  await p.getByRole("dialog").getByRole("button", { name: "Open with full rights" }).click();
  check(`[${name}] full rights ask for a Windows administrator`, (await p.sees("Name and password of a Windows administrator of this computer.")) && (await p.calls("session_start")).at(-1).fullRights === true);
  await p.getByLabel("Windows user name").fill("admin");
  await p.getByLabel("Windows password").fill("hunter2-secret");
  await p.getByRole("button", { name: "Connect" }).click();
  check(`[${name}] and the window says which account it is`, await until(async () => (await p.getByTestId("term-account").textContent()) === "Full rights (SYSTEM)"));
  // No button there, and none of the window's own on a Mac.
  await p.locator(".xterm-helper-textarea").focus();
  await p.keyboard.press("Control+Alt+Home");
  check(`[${name}] Ctrl+Alt+Home leaves the shell also without a button`, (await p.evaluate(() => document.activeElement.dataset.testid)) === "term-bar");
  const [login] = await p.calls("session_admin_login");
  check(`[${name}] name and password go into the login`, login.user === "admin" && login.userPassword === "hunter2-secret" && login.password === "", JSON.stringify(login).replace("hunter2-secret", "***"));
  const kept = await p.evaluate(() => JSON.stringify([{ ...localStorage }, { ...sessionStorage }, location.href]) + document.documentElement.outerHTML + [...document.querySelectorAll("input")].map((i) => i.value));
  check(`[${name}] the password is kept nowhere in the page`, !kept.includes("hunter2-secret"));
  // Nobody to ask, and no password known: both in one form.
  await p.fire("msgbox", { type: "wait-remote-accept-nook", title: "Prompt", text: "" });
  await p.fire("msgbox", { type: "terminal-admin-login-password", title: "", text: "" });
  check(`[${name}] without a known password the form asks for that too`, await until(() => p.locator("#term-tether").isVisible()));
  await p.fire("msgbox", { type: "error", title: "Login Error", text: "Incorrect username or password." });
  check(`[${name}] a refused Windows login`, await p.sees("Windows did not accept this name and password, or the account is not an administrator."));
  await p.close();
}

async function refused(browser, name) {
  const p = await page(browser, "/session/mock?peer=184392571&conn=terminal", "nohost=1");
  await until(async () => (await p.calls("session_start")).length > 0);
  const say = async (text) => p.fire("msgbox", { type: "error", title: "Login Error", text });
  await say("No permission of terminal");
  check(`[${name}] refused by the computer`, await p.sees("This computer does not allow a terminal."));
  await say("You may not open a terminal on this computer. Ask your administrator.");
  check(`[${name}] refused to the person`, await p.sees("You may not open a terminal on this computer. Ask your administrator."));
  await say("No active console user logged on, please connect and logon first.");
  check(`[${name}] nobody signed in: full rights are the way in`, (await p.sees("Nobody is signed in on this computer.")) && (await p.getByRole("button", { name: "Open with full rights" }).isVisible()));
  await say("Who is signed in there has full administrator rights. For a terminal, sign in with a Windows administrator of that computer.");
  check(`[${name}] a user with full rights: the same`, (await p.sees("Who is signed in there has full administrator rights.")) && (await p.getByRole("button", { name: "Open with full rights" }).isVisible()));
  await p.fire("msgbox", { type: "wait-remote-accept-nook", title: "Prompt", text: "The user switched off your keyboard control. They have to accept the terminal." });
  check(`[${name}] the keyboard is off: the user has to accept`, await p.sees("They have to accept the terminal."));
  await p.fire("msgbox", { type: "input-password", title: "", text: "" });
  await p.getByLabel("Password", { exact: true }).fill("abc");
  await p.getByRole("button", { name: "Connect" }).click();
  check(`[${name}] a password`, await until(async () => (await p.calls("session_login"))[0]?.password === "abc"));
  await p.close();
}

async function buttons(browser, name) {
  for (const [query, may] of [["area=*", true], ["area=*&noterm=1", false], ["area=unlisted", false], ["", false]]) {
    const p = await page(browser, "/", `hosts=5&${query}`);
    await p.getByRole("button", { name: "Hosts", exact: true }).click();
    await p.locator("[role=row][data-id]").first().click({ timeout: 30000 });
    await sleep(500);
    const b = p.getByRole("button", { name: "Terminal", exact: true });
    check(`[${name}] hosts, ${query || "no list"}: ${may ? "a" : "no"} button`, (await b.isVisible()) === may);
    if (may) {
      await b.click();
      check(`[${name}] it opens a terminal`, await until(async () => (await p.calls("open_session"))[0]?.conn === "terminal"));
    }
    await p.close();
  }
  for (const [query, may] of [["", true], ["noterm=1", false]]) {
    const p = await page(browser, "/session/mock?peer=184392571", query);
    await until(async () => (await p.getByRole("button", { name: "Display 2", includeHidden: true }).count()) > 0, 45000); // after its details came
    await sleep(500);
    check(`[${name}] session, ${may ? "announced" : "not announced"}: ${may ? "a" : "no"} button`, ((await p.getByRole("button", { name: "Terminal", includeHidden: true }).count()) > 0) === may && (await p.getByRole("button", { name: "Transfer files", includeHidden: true }).count()) > 0);
    await p.close();
  }
}

async function card(browser, name) {
  for (const [cm, asks, open] of [
    ["terminal", "open a terminal (command line) on this computer", "A command line is open under your account."],
    ["terminal-full", "open a terminal with full administrator rights on this computer", "A command line is open with full administrator rights."],
  ]) {
    const p = await page(browser, "/cm", `cm=${cm}`);
    check(`[${name}] ${cm}: the card says it before Accept`, await p.sees(asks, 15000));
    check(`[${name}] ${cm}: without switches`, (await p.getByRole("switch").count()) === 0 && (await p.getByTestId("cm-terminal").count()) === 0);
    await p.getByRole("button", { name: "Ben Kurz" }).click();
    check(`[${name}] ${cm}: and while it is open, with End session`, (await p.getByTestId("cm-terminal").textContent()) === open && (await p.getByRole("switch").count()) === 0 && (await p.getByRole("button", { name: "End session" }).isVisible()));
    await p.close();
  }
}

const vite = spawn(process.execPath, [resolve(ROOT, "node_modules/vite/bin/vite.js"), "--port", String(PORT), "--strictPort"], { cwd: ROOT, stdio: "ignore" });
try {
  await until(async () => (await fetch(`http://localhost:${PORT}/`)).ok, 60000);
  for (const name of engines) {
    const browser = await { chromium, webkit }[name].launch({ headless: true });
    for (const f of [shell, resizedAtTheStart, fullRights, refused, buttons, card]) await f(browser, name).catch((e) => check(`[${name}] ${f.name}`, false, e.message.split("\n").slice(0, 12).join(" / ")));
    await browser.close();
  }
} finally {
  vite.kill();
}
console.log(failures ? `${failures} failed` : "all passed");
process.exit(failures ? 1 : 0);
