// Invitation links in mock mode (docs/invitations.md), in Chromium and WebKit: nothing of them by
// default, the switch in Settings, a policy that locks them on or off, and one invitation from its
// creation to the connection in both views.
//
//   node e2e/invites-mock.e2e.mjs [chromium|webkit]
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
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
async function until(fn, timeout = 10000, every = 50) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    if (await fn().catch(() => false)) return true;
    await sleep(every);
  }
  return false;
}

const vite = spawn(process.execPath, [resolve(ROOT, "node_modules/vite/bin/vite.js"), "--port", String(PORT), "--strictPort"], { cwd: ROOT, stdio: ["ignore", "pipe", "pipe"] });
const ready = new Promise((ok) => vite.stdout.on("data", (d) => String(d).includes("Local") && ok()));

async function run(name) {
  const browser = await { chromium, webkit }[name].launch();
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
  await ctx.addInitScript(() => {
    window.__mockCalls = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (t) => void (window.__clip = t) } });
  });
  const p = await ctx.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  const tag = (s) => `[${name}] ${s}`;
  const calls = () => p.evaluate(() => window.__mockCalls.filter((x) => x.cmd.startsWith("invites_")).map((x) => x.cmd));
  const open = async (query = "") => {
    await p.goto(`http://localhost:${PORT}/?${query}#/`, { timeout: 120000 });
    await until(() => p.getByRole("combobox", { name: "Remote device ID" }).isVisible(), 30000);
    await sleep(300);
  };
  const invite = p.getByRole("button", { name: /^Invite customer/ });
  const toggle = p.getByRole("switch", { name: "Invitation links" });
  const settings = () => p.getByRole("button", { name: "Settings", exact: true }).click();

  // ---- Off by default: the window is as it was, and nothing is asked.
  await open();
  const box = () => p.getByLabel("Your ID", { exact: true }).boundingBox();
  const before = await box();
  check(tag("off by default: no Invite customer"), !(await invite.isVisible()));
  check(tag("off: no invitation request"), String(await calls()).replace(/invites_enabled,?/g, "") === "", String(await calls()));
  await settings();
  check(tag("Settings has the switch, off"), (await toggle.getAttribute("aria-checked")) === "false" && (await toggle.isEnabled()));
  await toggle.click();
  check(tag("switched on in Settings"), await until(async () => (await toggle.getAttribute("aria-checked")) === "true"));
  await p.getByRole("button", { name: "Close settings" }).click();
  check(tag("on: Invite customer is there"), await until(() => invite.isVisible()));
  check(tag("ID and password stay where they were"), JSON.stringify(await box()) === JSON.stringify(before) && (await p.getByLabel("One-time password", { exact: true }).isVisible()));

  // ---- One invitation: created, used by the customer, connected.
  await invite.click();
  const dlg = p.getByRole("dialog", { name: "Invite customer" });
  await dlg.getByRole("textbox").fill("Anna");
  await dlg.getByRole("radio", { name: "4 hours", exact: true }).click();
  check(tag("choosing how long it is valid creates nothing yet"), !(await calls()).includes("invites_create"));
  await dlg.getByRole("button", { name: "Create link" }).click();
  check(tag("the link is shown and copied"), (await until(() => dlg.getByText("https://relay.example.com/q/i#K7Q2-M9XD-4HPB").isVisible())) && (await p.evaluate(() => window.__clip)).endsWith("/q/i#K7Q2-M9XD-4HPB"));
  if (process.env.SHOTS) await p.screenshot({ path: `${process.env.SHOTS}/invite-open-${name}.png` });
  await p.evaluate(async () => {
    const { invites } = await import("/src/lib/mock.ts");
    invites.rows[0].claim = { at: Math.floor(Date.now() / 1000), tether_id: "123456789", name: "PC-ANNA", os: "Windows 11", version: "0.7.1", fingerprint: "ab" };
  });
  const connect = dlg.getByRole("button", { name: "The name matches, connect" });
  check(tag("the customer is ready without a click"), await until(() => connect.isVisible(), 15000));
  check(tag("the computer name and ID are shown"), (await dlg.getByText("PC-ANNA").isVisible()) && (await dlg.getByText(/123 456 789/).isVisible()));
  check(tag("and it is told"), (await p.evaluate(() => window.__mockCalls.filter((x) => x.cmd === "health_notify").map((x) => x.args.body))).join() === "Anna is ready. Open “Invite customer” to connect.");
  if (process.env.SHOTS) await p.screenshot({ path: `${process.env.SHOTS}/invite-ready-${name}.png` });
  await connect.click();
  check(tag("connected through the invitation, then done"), (await until(() => dlg.getByRole("button", { name: "Connect again" }).isVisible())) && (await calls()).includes("invites_connect"));
  await p.keyboard.press("Escape");
  await p.getByRole("button", { name: "Hosts", exact: true }).click();
  await until(() => p.getByRole("combobox", { name: "Search hosts" }).isVisible(), 30000);
  check(tag("also in the Hosts view"), await invite.isVisible());
  await p.getByRole("button", { name: "Simple view" }).click();

  // ---- Off again.
  await settings();
  await toggle.click();
  check(tag("switched off: Invite customer is gone"), await until(async () => !(await invite.isVisible())));

  // ---- An older server says so.
  await open("invite=old");
  await settings();
  await toggle.click();
  await until(async () => (await toggle.getAttribute("aria-checked")) === "true");
  await p.keyboard.press("Escape");
  await invite.click();
  await dlg.getByRole("button", { name: "Create link" }).click();
  check(tag("older server: the reason is shown"), await until(() => dlg.getByRole("alert").getByText(/too old for invitations/).isVisible()));

  // ---- A server that does not answer is named.
  await open("invite=silent");
  await settings();
  await toggle.click();
  await until(async () => (await toggle.getAttribute("aria-checked")) === "true");
  await p.keyboard.press("Escape");
  await invite.click();
  check(tag("silent server: named, with the reason"), await until(() => dlg.getByText(/relay2\.example\.com cannot be shown\. Cannot reach the server/).isVisible()));

  // ---- Another computer than the invited one, while the session reconnects (sink.rs sends it twice).
  const other = /OTHER_COMPUTER: &str = "([^"]*)"/.exec(readFileSync(resolve(ROOT, "src-tauri/src/invites.rs"), "utf8"))[1];
  const emit = (event, payload) => p.evaluate(async ([event, payload]) => (await import("/src/lib/mock.ts")).emit("session", event, payload), [event, payload]);
  await p.goto("about:blank");
  await p.goto(`http://localhost:${PORT}/#/session/mock?peer=123456789`);
  check(tag("session: connected"), await until(() => p.evaluate(() => window.__mockCalls.some((c) => c.cmd === "session_frame_drawn")), 30000));
  await emit("msgbox", { type: "error", title: "Connection Error", text: "Reset by the peer", retry: true });
  await until(() => p.getByText("The connection was interrupted.").isVisible());
  for (let i = 0; i < 2; i++) await emit("msgbox", { type: "error", title: "Connection closed", text: other, retry: false });
  check(tag("another computer: the warning as it is, no Try again"), (await until(() => p.getByText(other).isVisible(), 2000)) && (await sleep(100), !(await p.getByRole("button", { name: "Try again" }).isVisible())));

  // ---- Policy.
  await open("invites=locked");
  check(tag("policy on: there without a choice"), await until(() => invite.isVisible()));
  await settings();
  check(tag("policy on: the switch is on and locked"), (await toggle.getAttribute("aria-checked")) === "true" && (await toggle.isDisabled()) && (await p.getByText("Managed by your organisation").first().isVisible()));
  await open("invites=off");
  check(tag("policy off: not there"), !(await invite.isVisible()));
  await settings();
  check(tag("policy off: the switch is off and locked"), (await toggle.getAttribute("aria-checked")) === "false" && (await toggle.isDisabled()));
  check(tag("policy off: no invitation request"), String(await calls()).replace(/invites_enabled,?/g, "") === "", String(await calls()));

  check(tag("no page errors"), errors.length === 0, errors.join(" | "));
  await browser.close();
}

try {
  await ready;
  for (const e of engines) await run(e);
} catch (e) {
  console.error(e);
  failures++;
} finally {
  vite.kill();
}
console.log(failures ? `${failures} FAILED` : "all passed");
process.exit(failures ? 1 : 0);
