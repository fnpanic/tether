// The note after a session in mock mode (docs/management.md, "Monthly report"), in Chromium and WebKit: the form with
// the keyboard only, a failed save, a wrong customer number, both languages, and "Note…" in the organisation log.
//
//   node e2e/note-mock.e2e.mjs [chromium|webkit]
import { spawn } from "node:child_process";
import { resolve } from "node:path";
import { chromium, webkit } from "playwright-core";

const ROOT = resolve(import.meta.dirname, "..");
const PORT = 14970 + Math.floor(Math.random() * 20);
const engines = process.argv[2] ? [process.argv[2]] : ["chromium", "webkit"];
let failures = 0;
const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}${detail ? `  (${detail})` : ""}`);
  if (!ok) failures++;
};
const vite = spawn(process.execPath, [resolve(ROOT, "node_modules/vite/bin/vite.js"), "--port", String(PORT), "--strictPort"], { cwd: ROOT, stdio: ["ignore", "pipe", "pipe"] });
const ready = new Promise((ok) => vite.stdout.on("data", (d) => String(d).includes("Local") && ok()));
const S = "17212879163948211"; // above 2^53: a number would lose its end

async function run(name) {
  const browser = await { chromium, webkit }[name].launch();
  const ctx = await browser.newContext({ viewport: { width: 480, height: 600 } });
  await ctx.addInitScript(() => {
    window.__mockCalls = [];
    window.close = () => (window.__closed = true); // the page goes home after this; what it asked for stays readable
    if (location.origin === "null") return;
    sessionStorage.calls ??= "[]";
    const push = Array.prototype.push;
    window.__mockCalls.push = function (c) { if (/note/.test(c.cmd)) sessionStorage.calls = JSON.stringify([...JSON.parse(sessionStorage.calls), c]); return push.call(this, c); };
  });
  const p = await ctx.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  const tag = (s) => `[${name}] ${s}`;
  const calls = () => p.evaluate(() => JSON.parse(sessionStorage.calls));
  const open = async (hash, query = "") => {
    await p.goto("about:blank");
    await p.goto(`http://localhost:${PORT}/?${query}#/note?id=184392571&session=${S}&${hash}`, { timeout: 120000 });
    await p.locator("form").waitFor({ timeout: 60000 });
  };
  /** The window closes: here its page then loads the home page, and a step in the middle of that fails. */
  const closes = (act) => Promise.all([p.waitForEvent("load"), act()]);
  const save = p.getByRole("button", { name: "Save", exact: true });
  const customer = p.getByLabel("Customer", { exact: true });

  await open("name=Design-Studio&customer=");
  check(tag("names the computer and its ID"), /Session with Design-Studio has ended\s*184 392 571/.test(await p.locator("form").innerText()));
  check(tag("a screen reader is told which computer the form is about"), await p.getByRole("form", { name: "Session with Design-Studio has ended 184 392 571" }).count() === 1);
  check(tag("an empty form cannot be saved"), await save.isDisabled());
  // Keyboard only; Tab reaches buttons in WebKit with Alt, as in Safari.
  const tab = name === "webkit" && process.platform === "darwin" ? "Alt+Tab" : "Tab";
  await p.keyboard.type("INC-4711");
  await p.keyboard.press(tab), await p.keyboard.press(tab);
  await p.keyboard.press("Space");
  check(tag("the outcome with the keyboard"), (await p.getByRole("radio", { name: "Still open" }).getAttribute("aria-checked")) === "true");
  await p.keyboard.press(tab), await p.keyboard.press(tab);
  await p.keyboard.type("one");
  await p.keyboard.press("Enter");
  await p.keyboard.type("two");
  await p.keyboard.press(tab);
  await p.keyboard.type("47 12");
  check(tag("a wrong customer number cannot be saved"), (await save.isDisabled()) && (await customer.getAttribute("aria-invalid")) === "true");
  await customer.fill("4712");
  await customer.press("Enter");
  await p.getByLabel("Ticket number").press("Enter");
  await p.waitForTimeout(300);
  check(tag("Enter in a field sends nothing"), (await calls()).length === 0 && (await save.isEnabled()));
  await closes(() => save.press("Enter"));
  check(tag("what was sent"), JSON.stringify((await calls()).at(-1)?.args.note) === JSON.stringify({ tether_id: "184392571", session: S, reference: "INC-4711", outcome: "open", text: "one\ntwo", customer: "4712" }), JSON.stringify(await calls()));

  await open("name=184392571&customer=");
  check(tag("without a name: the ID; the customer typed last is there"), (await p.locator("h1").innerText()) === "Session with 184 392 571 has ended" && (await customer.inputValue()) === "4712");
  check(tag("a customer alone is no note"), await save.isDisabled());
  // Pasted: a zero-width space, as from a web page.
  await customer.fill("\u200b4711");
  await p.getByLabel("Ticket number").fill("\u200b");
  check(tag("invisible characters alone are no ticket number"), (await save.isDisabled()) && (await customer.getAttribute("aria-invalid")) === "false");
  await p.getByLabel("Ticket number").fill("INC-1");
  await closes(() => save.click());
  check(tag("invisible characters in the customer number do not count"), (await calls()).at(-1)?.args.note.customer === "4711", JSON.stringify((await calls()).at(-1)));
  await open("name=X&customer=4711&again=1");
  const again = await p.locator("form").innerText();
  check(tag("a customer the relay knows is not asked for; a later note says what it does"), /Customer 4711/.test(again) && !(await customer.count()) && /Replaces your earlier note/.test(again));

  // No relay stored it.
  const sent = (await calls()).length;
  await open("name=X&customer=", "notefail=" + encodeURIComponent("The server could not store it."));
  await p.getByLabel("Note", { exact: true }).fill("Long text");
  await save.click();
  check(tag("a failed save keeps the text and says why"), (await p.getByRole("alert").innerText()) === "The note was not saved: The server could not store it. Try again, or copy the text." && (await p.getByLabel("Note", { exact: true }).inputValue()) === "Long text" && (await save.isEnabled()) && !(await p.evaluate(() => window.__closed)) && (await calls()).length === sent + 1);

  // A relay takes its time.
  await open("name=X&customer=", "noteslow=1500");
  await p.getByLabel("Note", { exact: true }).fill("Long text");
  await save.click();
  const off = await p.locator("form").locator("input, textarea, button").evaluateAll((all) => all.map((x) => x.matches(":disabled")));
  check(tag("nothing can be typed or closed while it is being saved"), off.length === 8 && off.every(Boolean), JSON.stringify(off));

  await open("name=X&customer=&lang=de", "notefail=" + encodeURIComponent("This server is too old for session notes."));
  await p.getByRole("radio", { name: "Folgetermin nötig" }).click();
  await p.getByRole("button", { name: "Speichern" }).click();
  const de = await p.locator("form").innerText();
  check(tag("German"), ["Sitzung mit X beendet", "Ticketnummer", "Ergebnis", "Keine Passwörter", "Ohne Notiz schließen", "Die Notiz wurde nicht gespeichert: Dieser Server ist zu alt für Sitzungsnotizen. Versuchen Sie es erneut"].every((x) => de.includes(x)), de.replace(/\s+/g, " "));
  check(tag("nothing is cut off at the window's size"), await p.locator("form").evaluate((f) => f.scrollWidth <= f.clientWidth && document.documentElement.scrollHeight <= innerHeight));

  // The organisation log of a computer: only at one's own login, with the policy and a relay that takes notes.
  await p.setViewportSize({ width: 1280, height: 860 });
  const orgLog = async (query) => {
    await p.goto("about:blank");
    await p.goto(`http://localhost:${PORT}/?hosts=5000&${query}#/hosts`);
    await p.getByRole("row").nth(3).click({ timeout: 60000 });
    await p.getByRole("button", { name: "Load organisation log" }).click();
    const l = p.getByRole("list", { name: "Organisation log" });
    await l.waitFor();
    return l.getByRole("button", { name: "Note…" });
  };
  let note = await orgLog("note=1");
  await note.first().waitFor({ timeout: 5000 }).catch(() => {});
  const row = await p.getByRole("listitem").filter({ has: p.getByRole("button", { name: "Note…" }) }).allInnerTexts();
  check(tag("Note… only at the own login"), row.length === 1 && row[0].startsWith("anna"), JSON.stringify(row));
  check(tag("its name says which session"), /^Note… \S/.test((await note.getAttribute("aria-label")) ?? ""), await note.getAttribute("aria-label"));
  await note.click();
  const o = (await calls()).at(-1);
  check(tag("Note… opens the window for that session"), o?.cmd === "note_open" && o.args.session === S && !!o.args.peer && !!o.args.name, JSON.stringify(o));
  for (const [query, why] of [["note=none", "a relay before 1.0"], ["x=1", "the policy is off"]]) {
    note = await orgLog(query);
    await p.waitForTimeout(500);
    check(tag(`${why}: no Note…`), (await note.count()) === 0);
  }
  check(tag("no page errors"), errors.length === 0, errors.join(" | "));
  await browser.close();
}

try {
  await ready;
  for (const e of engines) await run(e);
} catch (e) {
  check("no unexpected error", false, String(e.stack ?? e));
}
vite.kill();
console.log(failures ? `${failures} FAILED` : "all passed");
process.exit(failures ? 1 : 0);
