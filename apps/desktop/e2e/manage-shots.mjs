// Screenshots of Tether Manage's release sheets at small window heights, in browser mock mode.
//   (cd apps/manage && npx vite --port 5200 --strictPort) ; node e2e/manage-shots.mjs <out dir>
// Checks that every open dialog fits the viewport with its title and buttons visible.
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "playwright-core";

const OUT = process.argv[2] || "manage-shots";
const URL = process.env.URL || "http://localhost:5200/?many";
mkdirSync(OUT, { recursive: true });
const SIZES = [
  ["1280x720", 1280, 720 - 80, 1], // the window inside a 720 px screen (title bar, taskbar)
  ["1366x768@125", 1093, 614 - 64, 1.25],
  ["1366x768@150", 911, 512 - 53, 1.5],
  ["min-900x600", 900, 600, 1], // tauri.conf.json minWidth/minHeight
];
const results = [];
const check = (name, ok, detail = "") => {
  results.push(ok);
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
};

/** The open dialog fits; its first and last buttons and the heading are inside the viewport. */
async function fits(p, what, size) {
  const r = await p.evaluate(() => {
    const d = document.querySelector('[role="dialog"]');
    if (!d) return null;
    const box = d.getBoundingClientRect();
    const btns = [...d.querySelectorAll("button")].filter((b) => b.offsetParent);
    const last = btns[btns.length - 1]?.getBoundingClientRect();
    const h = d.querySelector("h2")?.getBoundingClientRect();
    return { top: box.top, bottom: box.bottom, vh: innerHeight, last: last && { top: last.top, bottom: last.bottom, text: btns[btns.length - 1].textContent }, h: h && { top: h.top, bottom: h.bottom } };
  });
  const ok = r && r.top >= 0 && r.bottom <= r.vh && r.last && r.last.top >= 0 && r.last.bottom <= r.vh && (!r.h || (r.h.top >= 0 && r.h.bottom <= r.vh));
  check(`${size}: ${what} fits, title and "${r?.last?.text}" visible`, ok, r && `dialog ${Math.round(r.top)}-${Math.round(r.bottom)} of ${r.vh}`);
}

const browser = await chromium.launch({ channel: "msedge" });
try {
  for (const [name, w, h, dpr] of SIZES) {
    const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: dpr });
    const p = await ctx.newPage();
    await p.goto(URL);
    await p.fill("input[type=password]", "x");
    await p.keyboard.press("Enter");
    await p.getByRole("button", { name: "Releases" }).click();
    await p.getByRole("button", { name: /^Publish \d+ new build/ }).click();
    const custom = p.getByRole("dialog").getByRole("radio", { name: "Custom", exact: true });
    if (await custom.count()) await custom.click(); // not in builds before the custom ramp
    await p.waitForTimeout(300);
    await fits(p, "Publish the latest builds (custom ramp)", name);
    await p.screenshot({ path: join(OUT, `${name}-publish-latest.png`) });
    await p.evaluate(() => document.querySelector('[role="dialog"] .overflow-auto')?.scrollTo(0, 1e6));
    await p.screenshot({ path: join(OUT, `${name}-publish-latest-scrolled.png`) });
    await p.getByRole("button", { name: "Cancel" }).click();
    await p.screenshot({ path: join(OUT, `${name}-releases.png`), fullPage: false });
    await p.getByRole("button", { name: "Clean up old releases…" }).click();
    await p.waitForTimeout(300);
    await fits(p, "Clean up old releases", name);
    await p.screenshot({ path: join(OUT, `${name}-cleanup.png`) });
    await p.keyboard.press("Escape");
    await p.getByRole("button", { name: "Custom apps" }).click();
    const add = p.getByRole("button", { name: /New custom app/ });
    if (await add.count()) {
      await add.first().click();
      await p.waitForTimeout(300);
      await fits(p, "New custom app", name);
      await p.screenshot({ path: join(OUT, `${name}-custom-app.png`) });
      await p.keyboard.press("Escape");
    }
    await ctx.close();
  }
  // A server key list signed with a previous admin key: said on the page, published again after a tick.
  const p = await browser.newPage();
  await p.goto(`${URL}&previouskey`);
  await p.fill("input[type=password]", "x");
  await p.keyboard.press("Enter");
  await p.getByRole("button", { name: "Keys", exact: true }).click();
  const marked = p.getByTestId("sk-relays").getByText("Signed with a previous admin key");
  await marked.first().waitFor();
  await p.getByRole("button", { name: "Publish this list again…" }).click();
  const go = p.getByRole("dialog").getByRole("button", { name: /^Publish/ });
  await p.waitForTimeout(500);
  check("key list again: waits for the tick", await go.isDisabled());
  await p.getByRole("dialog").getByRole("checkbox").check();
  await p.screenshot({ path: join(OUT, "key-list-again.png") });
  await go.click();
  await p.getByRole("button", { name: "Done" }).click();
  check("key list again: signed with the present key", (await marked.count()) === 0 && (await p.getByRole("button", { name: "Publish this list again…" }).count()) === 0);
  await p.close();

  // Proposals not started from what is live now, and a release proposal: published only after a tick.
  // The file and question dialogs answer by themselves; the rest stays the mock.
  const dialogs = () => (window.__TAURI_INTERNALS__ = { invoke: async (cmd) => (cmd === "plugin:dialog|open" ? "C:/build/TetherQS.exe" : "Yes") });
  const open = async (param) => {
    const p = await browser.newPage();
    await p.goto(`${URL}&${param}`);
    if (!param.includes("signin")) {
      await p.fill("input[type=password]", "x");
      await p.keyboard.press("Enter");
    }
    await p.evaluate(dialogs);
    return p;
  };
  const section = (p, name) => p.getByRole("navigation", { name: "Sections" }).getByRole("button", { name }).first().click();
  const ticks = async (p, what, action, tick) => {
    const go = p.getByRole("dialog").getByRole("button", { name: action });
    await p.waitForTimeout(700);
    for (const c of await p.getByRole("dialog").getByRole("checkbox").all()) if (!(await c.locator("..").innerText()).match(tick)) await c.check();
    check(`${what}: waits for the tick`, await go.isDisabled());
    await p.getByRole("dialog").getByRole("checkbox", { name: tick }).check();
    await p.screenshot({ path: join(OUT, `${what.replace(/ /g, "-")}.png`) });
    check(`${what}: the tick frees it`, await go.isEnabled());
    await go.click();
    await p.getByRole("button", { name: "Done" }).click();
  };
  const stale = /can undo a newer change/;
  const s = await open("stale");
  await section(s, /^Policy/);
  await s.getByRole("button", { name: "Review…" }).click();
  await s.getByRole("button", { name: "Stop reviewing" }).click(); // the draft stays the proposal's
  await s.getByRole("button", { name: "Publish…" }).click();
  await ticks(s, "stale policy proposal", /^Publish/, stale);
  await section(s, /^Team$/);
  await s.getByRole("button", { name: "Review…" }).click();
  await s.getByRole("button", { name: "Sign and publish…" }).click();
  await ticks(s, "stale team proposal", /^Sign and publish/, stale);
  await section(s, "Releases");
  await s.getByRole("button", { name: "Review…", exact: true }).click();
  await s.getByText("Not verified: the proposer says").waitFor();
  await s.getByRole("textbox", { name: "File", exact: true }).locator("..").getByRole("button").click();
  await s.getByRole("button", { name: "Review and publish…" }).click();
  await ticks(s, "release proposal", /^Sign and publish/, /SHA256SUMS/);
  await s.close();

  // Changes made after the draft equals the live policy start from it; those of an older draft do not.
  for (const [param, want] of [["signin=policy-editor", false], ["signin=policy-editor&stale", true]]) {
    const e = await open(param);
    await e.getByRole("button", { name: "Propose…" }).click();
    await e.waitForTimeout(500);
    check(`propose ${want ? "an older" : "a current"} draft: ${want ? "" : "not "}said to be stale`, ((await e.getByRole("dialog").getByText(stale).count()) > 0) === want);
    await e.getByRole("dialog").getByRole("button", { name: "Propose" }).click();
    await e.getByRole("button", { name: "Done" }).click();
    if (want) {
      await section(e, /^Policy/);
      await e.getByRole("radio", { name: "History" }).click();
      await e.getByRole("button", { name: "Load into draft" }).first().click();
      await e.getByLabel("Policy state").getByText("Draft matches the live policy").waitFor();
      await e.getByRole("radio", { name: /^Draft editor/ }).click();
      await e.getByRole("main").getByRole("radio", { name: "On", exact: true }).first().click();
      await e.getByRole("button", { name: "Propose…" }).click();
      await e.waitForTimeout(500);
      check("after loading the live version: not stale any more", (await e.getByRole("dialog").getByText(stale).count()) === 0);
    }
    await e.close();
  }

  // Somebody publishes after the draft was loaded: the propose sheet reads what is live again.
  const other = (p, cmd, args) => p.evaluate(async ([c, a]) => void (await (await import("/src/lib/mock.ts")).mockInvoke(c, a)), [cmd, args]);
  const late = async (p, what, undone) => {
    await p.getByRole("button", { name: "Propose…" }).last().click(); // the Team page has one below the bar's
    const d = p.getByRole("dialog");
    check(`${what}: waits for what is live`, await d.getByRole("button", { name: "Checking what is live…" }).isDisabled({ timeout: 2000 }).catch(() => false));
    const go = d.getByRole("button", { name: "Propose", exact: true });
    for (let i = 0; i < 40 && !(await go.isEnabled({ timeout: 100 }).catch(() => false)); i++) await p.waitForTimeout(50);
    check(`${what}: said to be stale before it is stored`, (await go.isEnabled()) && (await d.getByText(stale).count()) === 1);
    check(`${what}: lists what it undoes`, (await d.getByRole("listitem").filter({ hasText: undone }).count()) > 0, (await d.getByRole("listitem").allInnerTexts()).join(" | "));
  };
  const n = await open("signin=policy-editor");
  await n.getByLabel("Policy state").getByText(/Draft has/).waitFor();
  await other(n, "policy_publish", { bundle: { serial: 4, issued_at: 0, profiles: { technician: { "security.minimum-version": { state: "locked", value: "9.9.9" } } }, groups: {}, assignments: {} } });
  await late(n, "policy published meanwhile", /9\.9\.9|minimum/i);
  await n.close();
  const t = await open("signin=policy-editor");
  await section(t, /^Team$/);
  await t.getByRole("button", { name: "Add the standard roles" }).click();
  await other(t, "team_publish", { doc: { serial: 0, oidc: null, roles: {}, deny: ["blocked@example.com"], oidc_only: false, members: [] } });
  await late(t, "team document published meanwhile", /blocked@example\.com/);
  await t.close();
} finally {
  await browser.close();
}
const failed = results.filter((x) => !x).length;
console.log(`\n${results.length - failed}/${results.length} checks passed`);
process.exitCode = failed ? 1 : 0;
