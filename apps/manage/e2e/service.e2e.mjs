// Tether Manage as a service, in a browser against e2e/service-mock.mjs: account set-up, sign-in,
// what each role sees, a session that ends under an unsent draft, two tabs, two people, downloads.
// Every page runs under the service's strict headers and may ask no other host.
//
//   npm run test:ui, or after a build: node e2e/service.e2e.mjs [chromium|firefox|webkit]
// Browsers from apps/desktop (npx playwright-core install); without CI one that is not installed is left out.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { CODE, HEADERS, mockInvoke, PASSWORD, startService } from "./service-mock.mjs";

const playwright = createRequire(new URL("../../desktop/package.json", import.meta.url))("playwright-core");
const engines = process.argv[2] ? [process.argv[2]] : ["chromium", "firefox", "webkit"];
const SHOTS = process.env.SHOTS;
let failures = 0;
const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}${!ok && detail ? `  (${detail})` : ""}`);
  if (!ok) failures++;
};
const until = async (fn, timeout = 10_000) => {
  for (const end = Date.now() + timeout; Date.now() < end; await new Promise((r) => setTimeout(r, 50))) if (await Promise.resolve(fn()).catch(() => false)) return true;
  return false;
};
const seen = (l) => l.first().waitFor({ timeout: 10_000 }).then(() => true, () => false);

async function run(name) {
  const browser = await playwright[name].launch();
  const svc = await startService();
  const tag = (s) => `[${name}] ${s}`;
  const problems = [];
  /** The questions the pages asked, and whether the next ones are answered with Cancel. */
  const asked = [];
  let refuse = false;
  const context = async () => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 }, acceptDownloads: true });
    ctx.setDefaultTimeout(15_000);
    ctx.on("request", (r) => /^(blob:|data:)/.test(r.url()) || new URL(r.url()).origin === svc.url || problems.push(`request to ${r.url()}`));
    // WebKit reports every <select> as an inline style, also one on an empty page: its own inner element.
    await ctx.addInitScript(() => document.addEventListener("securitypolicyviolation", (e) => (e.target.tagName === "SELECT" && !e.target.hasAttribute("style")) || console.log(`BLOCKED ${e.violatedDirective} ${e.blockedURI} ${e.target.outerHTML?.slice(0, 100)}`)));
    ctx.on("page", (p) => {
      p.on("pageerror", (e) => problems.push(`script error: ${e}`));
      p.on("console", (m) => m.text().startsWith("BLOCKED") && problems.push(m.text()));
      p.on("dialog", (d) => (asked.push(d.message()), refuse ? d.dismiss() : d.accept()));
    });
    return ctx;
  };
  const button = (p, n) => p.getByRole("button", { name: n, exact: typeof n === "string" });
  const signIn = async (p, who, code = CODE, password = PASSWORD) => {
    await p.getByRole("textbox", { name: "Name", exact: true }).fill(who);
    await p.getByRole("textbox", { name: "Password", exact: true }).fill(password);
    await p.getByRole("textbox", { name: /^Code/ }).fill(code);
    await button(p, "Sign in").click();
  };
  const nav = (p) => p.getByRole("navigation", { name: "Sections" });
  const go = (p, page) => nav(p).getByRole("button", { name: new RegExp(`^${page}( ?\\d+)?$`) }).click();
  const enter = async (ctx, who) => {
    const p = await ctx.newPage();
    await p.goto(svc.url);
    await signIn(p, who);
    await nav(p).waitFor();
    return p;
  };
  const ended = (p) => p.getByRole("dialog", { name: "Your session has ended" });
  const saved = () => svc.log.filter((r) => r.path === "/api/cmd/policy_save_draft" && r.status === 200);

  /** Every request answered, and no new one for a moment. */
  const quiet = async () => {
    for (let n = -1; n !== svc.log.length || svc.log.some((r) => !r.status); await new Promise((r) => setTimeout(r, 400))) n = svc.log.length;
  };

  // ---- Setting up an account.
  let ctx = await context();
  let p = await ctx.newPage();
  const first = await p.goto(`${svc.url}/enrol#used-link`);
  check(tag("strict headers"), Object.entries(HEADERS).every(([k, v]) => first.headers()[k.toLowerCase()] === v));
  check(tag("a used link says so"), await seen(p.getByText("This link was already used.")));
  await p.goto("about:blank");
  await p.goto(`${svc.url}/enrol#good-link`);
  check(tag("the secret is shown, as QR code and as text"), (await seen(p.getByRole("img", { name: /^QR code/ }))) && (await p.getByText("JBSW Y3DP EHPK 3PXP JBSW Y3DP EHPK 3PXP").isVisible()));
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/enrol-${name}.png`, fullPage: true });
  const enrol = async (password, again, code) => {
    await p.getByRole("textbox", { name: /^Password/ }).fill(password);
    await p.getByRole("textbox", { name: "Repeat password" }).fill(again);
    await p.getByRole("textbox", { name: "Code" }).fill(code);
    await button(p, "Set up the account").click();
  };
  await enrol("short", "short", CODE);
  check(tag("a short password is refused"), await seen(p.getByRole("alert").getByText("The password needs at least 14 characters.")));
  await enrol(PASSWORD, `${PASSWORD}x`, CODE);
  check(tag("a mistyped password is refused"), await seen(p.getByText("The passwords do not match.")));
  check(tag("nothing was sent for them"), !svc.log.some((r) => r.path === "/api/enrol/finish"));
  await enrol(PASSWORD, PASSWORD, "999999");
  check(tag("a wrong code can be corrected"), (await seen(p.getByText(/^The code is wrong/))) && (await p.getByRole("textbox", { name: /^Password/ }).inputValue()) === PASSWORD);
  await enrol(PASSWORD, PASSWORD, "123 456");
  check(tag("the fingerprint to read to the key holder"), (await seen(p.getByText("0A11-0000-0000-0007"))) && (await p.getByText("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").isVisible()));
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/enrolled-${name}.png`, fullPage: true });
  check(tag("the used link is out of the address"), p.url() === `${svc.url}/`);
  await button(p, "Go to the sign-in").click();

  // ---- Sign-in.
  await signIn(p, "nina");
  check(tag("an account nobody approved: its fingerprint"), (await seen(p.getByText("No key holder has approved this account yet."))) && (await p.getByText("0A11-0000-0000-0007").isVisible()));
  await signIn(p, "erika", "000000");
  check(tag("a wrong code"), (await seen(p.getByText(/^Name, password or code is wrong/))) && !(await p.getByText("0A11-0000-0000-0007").isVisible()) && (await p.getByRole("textbox", { name: "Code" }).inputValue()) === "");
  check(tag("no field for a passphrase or a key file"), (await p.locator("input[type=file]").count()) === 0 && (await seen(p.getByText(/^This site never asks for the passphrase/))));
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/signin-${name}.png` });
  await ctx.close();

  // ---- What each role sees. A command that is refused there is a mistake of the page.
  const READ = ["Status and relays", "Policy", "Devices", "Sessions", "Team activity"];
  const ROLES = {
    anna: [...READ, "Releases"],
    otto: [...READ, "Releases", "Diagnostics"],
    erika: [...READ, "Team", "Releases"],
    rita: [...READ, "Releases"],
    karl: [...READ, "Team", "Releases"],
  };
  for (const [who, pages] of Object.entries(ROLES)) {
    ctx = await context();
    const from = svc.log.length;
    p = await enter(ctx, who);
    const shown = (await nav(p).getByRole("button").allInnerTexts()).map((t) => t.replace(/\s*\d+$/, "").trim()).filter((t) => t !== "Sign out");
    check(tag(`${who}: only the pages of the role`), shown.join() === pages.join(), shown.join());
    const forbidden = [];
    let hint = 0;
    for (const page of pages) {
      await go(p, page);
      await quiet();
      forbidden.push(...(await p.getByRole("button", { name: /publish|^sign (?!out)|halt|unlock|allow this|add relay|save relay|passphrase|everyone now/i }).allInnerTexts()));
      hint += await p.getByText("Open Tether Manage on your PC to sign this.").count();
    }
    check(tag(`${who}: no button that needs the keys`), !forbidden.length && (await p.locator("input[type=password]").count()) === 0, forbidden.join());
    check(tag(`${who}: ${who === "karl" ? "reads where to sign" : "no hint about signing"}`), who === "karl" ? hint > 1 : hint === 0, String(hint));
    const refused = svc.log.slice(from).filter((r) => r.status >= 400).map((r) => `${r.path} ${r.status}`);
    check(tag(`${who}: no refused request`), !refused.length, refused.join());
    await ctx.close();
  }

  // ---- The session ends under an unsent draft.
  ctx = await context();
  p = await enter(ctx, "erika");
  await go(p, "Team");
  await p.getByRole("textbox", { name: "Object id to deny" }).fill("11111111-2222-3333-4444-555555555555");
  await button(p, "Deny").click();
  await go(p, "Policy");
  await quiet();
  svc.endSessions();
  let count = saved().length;
  await button(p, "New group").click();
  await p.getByRole("textbox", { name: /^Name / }).fill("Night shift");
  await button(p, "Create").click();
  check(tag("the end of the session shows on top"), await seen(ended(p)));
  await p.keyboard.press("Escape");
  await p.keyboard.press("Escape");
  check(tag("and cannot be closed; the change is still there"), (await seen(ended(p))) && (await p.getByText("Night shift").first().isVisible()) && saved().length === count);
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/ended-${name}.png` });
  await signIn(ended(p), "erika");
  check(tag("after the sign-in the change is saved by itself"), (await until(async () => saved().length > count && !(await ended(p).isVisible()))) && "Night shift" in saved().at(-1).args.bundle.groups && saved().at(-1).who === "erika");
  await go(p, "Team");
  check(tag("the team draft is still there"), await seen(p.getByText("11111111-2222-3333-4444-555555555555")));

  // ---- Once a minute: use without a request keeps the session, the end of it shows without a click.
  await quiet();
  const minute = async () => {
    const n = svc.log.length;
    await q.clock.fastForward(61_000);
    await until(() => svc.log.slice(n).some((r) => r.path === "/api/me" && r.status));
    return svc.log.slice(n);
  };
  let q = await ctx.newPage();
  await q.clock.install();
  await q.goto(svc.url);
  await nav(q).waitFor();
  await quiet();
  await q.mouse.move(300, 300);
  await q.mouse.move(320, 320);
  check(tag("a used page says so once a minute"), (await minute()).some((r) => r.path.startsWith("/api/cmd/") && r.active === "1"));
  await quiet();
  check(tag("an unused one only asks"), (await minute()).every((r) => r.path === "/api/me"));
  svc.endSessions();
  await minute();
  check(tag("and finds the session ended"), await seen(ended(q)));
  await signIn(ended(q), "erika");
  await nav(q).waitFor();
  await q.close();

  // ---- Somebody else signs in instead.
  await go(p, "Policy");
  await quiet();
  svc.endSessions();
  count = saved().length;
  await button(p, "New group").click();
  await p.getByRole("textbox", { name: /^Name / }).fill("Only Erika");
  await button(p, "Create").click();
  await signIn(ended(p), "paul");
  await until(async () => (await nav(p).getByText("Paul Planner").count()) > 0);
  await go(p, "Team");
  await seen(p.getByRole("heading", { name: "Deny list" }));
  check(tag("somebody else starts without it"), !(await p.getByText("11111111-2222-3333-4444-555555555555").isVisible()) && !(await p.getByText(/Only Erika|Night shift/).count()) && saved().length === count, String(saved().length - count));

  // ---- Another tab: signed out there is signed out here.
  q = await ctx.newPage();
  await q.goto(svc.url);
  await nav(q).waitFor();
  await button(q, "Sign out").click();
  check(tag("signed out: the sign-in page"), await seen(q.getByRole("heading", { name: "Sign in to Tether Manage" })));
  check(tag("and in the other tab"), await seen(ended(p)));
  await signIn(q, "paul");
  check(tag("signed in there: the other tab goes on"), await until(async () => !(await ended(p).isVisible())));

  // ---- Two tabs of one person: only the one that loaded the draft last saves it.
  await go(p, "Policy");
  const addGroup = async (t, g) => {
    await button(t, "New group").click();
    await t.getByRole("textbox", { name: /^Name / }).fill(g);
    await button(t, "Create").click();
  };
  await go(q, "Policy");
  await addGroup(q, "From the new tab");
  await until(() => "From the new tab" in (saved().at(-1)?.args.bundle.groups ?? {}));
  count = saved().length;
  await addGroup(p, "From the old tab");
  check(tag("the older tab is told, and keeps its text"), (await seen(p.getByRole("alert").getByText(/^Changed in another tab/))) && (await p.getByText("From the old tab").first().isVisible()) && saved().length === count);
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/tabs-${name}.png` });
  await button(p, "Load it again").click();
  check(tag("loaded again: the other tab's draft"), (await seen(p.getByText("From the new tab"))) && (await until(async () => !(await p.getByText("From the old tab").count()) && !(await p.getByRole("alert").count()))));
  await addGroup(p, "Again from here");
  check(tag("and then it saves"), await until(() => "Again from here" in saved().at(-1).args.bundle.groups));
  await q.close();

  // ---- Two people: a proposal, and a colleague who builds on it.
  await button(p, "Propose…").click();
  const sheet = (t) => t.getByRole("dialog", { name: /^Propose/ });
  const note = `Two groups (${name})`; // the browsers share one service
  await sheet(p).getByRole("textbox").fill(note);
  await until(() => button(sheet(p), "Propose").isEnabled());
  await button(sheet(p), "Propose").click();
  await seen(sheet(p).getByText("proposal stored"));
  await button(sheet(p), "Done").click();
  const other = await context();
  q = await enter(other, "erika");
  await go(q, "Policy");
  const row = q.getByRole("listitem").filter({ hasText: note });
  check(tag("a colleague sees it under the right name"), (await seen(row.getByText("Paul Planner"))) && !(await row.getByText("yours").count()));
  await go(p, "Devices");
  await go(p, "Policy");
  check(tag("its author sees it as their own"), await seen(p.getByRole("listitem").filter({ hasText: note }).getByText("yours")));
  await button(row, "Start from this").click();
  check(tag("Start from this makes it the own draft"), await until(() => saved().at(-1).who === "erika" && "Again from here" in saved().at(-1).args.bundle.groups));
  const base = svc.log.findLast((r) => r.path === "/api/cmd/proposal_put").args.base;
  check(tag("with what it was started from"), !!base && saved().at(-1).args.base === base, saved().at(-1).args.base);
  await button(q, "Propose…").click();
  check(tag("proposing says that another one waits"), await seen(sheet(q).getByText(/already waiting, from .*Paul Planner/)));
  if (SHOTS) await q.screenshot({ path: `${SHOTS}/propose-${name}.png` });
  await button(sheet(q), "Cancel").click();

  // ---- "Start from this" and a sign-out ask before they drop an unsent team draft.
  const denied = "22222222-2222-3333-4444-555555555555";
  const document = await mockInvoke("team_load");
  const proposed = { author: { name: "Paul Planner", key_fingerprint: "0a11000000000004" }, created: 1, note: "A team proposal", base: document.base, doc: document.doc, ids: { r: "a".repeat(16) }, relays: ["https://r.example"], stale: [] };
  svc.answer = async (cmd, a) => {
    if (cmd === "proposals_list" && a.kind === "team") return [200, { proposals: [{ id: "b".repeat(16), unreadable: true, ids: { "https://r.example": "b".repeat(16) }, relays: ["https://r.example"], stale: ["https://r.example"], created: null }, proposed], failed: [] }];
    if (cmd === "proposals_list") return [200, { proposals: [{ id: "c".repeat(16), unreadable: true, ids: { "https://r.example": "c".repeat(16) }, relays: ["https://r.example"], stale: [], created: null }], failed: [] }];
    return null;
  };
  await go(q, "Team");
  await q.getByRole("textbox", { name: "Object id to deny" }).fill(denied);
  await button(q, "Deny").click();
  const damaged = q.getByRole("listitem").filter({ hasText: "Unreadable proposal" });
  check(tag("an unreadable proposal can only be removed"), (await seen(damaged)) && (await damaged.getByRole("button").allInnerTexts()).join() === "Remove");
  await go(q, "Devices");
  await button(q, "Propose…").click();
  await until(() => button(sheet(q), "Propose").isEnabled());
  check(tag("and is not one that waits"), (await button(sheet(q), "Propose").isEnabled()) && !(await sheet(q).getByText(/already waiting/).count()));
  await button(sheet(q), "Cancel").click();
  // The relays' document has not arrived yet.
  const answer = svc.answer;
  let arrive;
  const held = new Promise((ok) => (arrive = ok));
  svc.answer = async (cmd, a) => (cmd === "team_load" ? (await held, null) : answer(cmd, a));
  await go(q, "Team");
  refuse = true;
  asked.length = 0;
  await button(q, "Start from this").click();
  check(tag("Start from this asks while the page still loads"), await until(() => asked.some((m) => m.startsWith("Start from this"))));
  arrive();
  await quiet();
  check(tag("refused: the team draft stays"), await seen(q.getByText(denied)));
  asked.length = 0;
  await button(q, "Sign out").click();
  check(tag("a sign-out asks about the team draft"), await until(() => asked.some((m) => m.includes("team document"))));
  await quiet();
  check(tag("refused: still signed in"), (await nav(q).isVisible()) && (await q.getByText(denied).isVisible()));
  refuse = false;
  await go(q, "Policy");

  // ---- The service's warning, on every page.
  svc.warning = "The audit log of this server cannot be written: sign-ins and changes are refused.";
  svc.answer = (cmd) => (cmd === "policy_save_draft" ? [503, { error: "Not done: the audit log cannot be written.", code: "audit" }] : null);
  await addGroup(q, "Refused");
  check(tag("a change refused for the audit log: the warning shows"), (await seen(q.getByText(svc.warning))) && (await seen(q.getByText(/^Could not save the draft: Not done/))));
  await go(q, "Devices");
  check(tag("on every page"), await q.getByText(svc.warning).isVisible());
  asked.length = 0;
  await button(q, "Sign out").click();
  check(tag("signing out with a change that was not saved asks twice: team and policy"), (await seen(q.getByRole("heading", { name: "Sign in to Tether Manage" }))) && asked.length === 2 && asked[1].includes("policy draft"), asked.join(" | "));
  svc.answer = () => null;
  await other.close();
  await ctx.close();
  svc.warning = null;

  // ---- Files: downloads, and hashes made in the browser.
  ctx = await context();
  p = await enter(ctx, "otto");
  const download = async (b) => {
    const [d] = await Promise.all([p.waitForEvent("download"), b.click()]);
    return [d.suggestedFilename(), readFileSync(await d.path())];
  };
  await go(p, "Team activity");
  check(tag("Team activity has this service"), await seen(p.getByRole("cell", { name: "This service" })));
  let [file, data] = await download(button(p, "Export CSV…"));
  check(tag("Team activity as CSV"), file === "tether-team-activity.csv" && data.toString().includes("This service,Erika Editor"), file);
  await go(p, "Sessions");
  await until(() => button(p, "Export CSV").isEnabled());
  [file, data] = await download(button(p, "Export CSV"));
  check(tag("Sessions as CSV"), /^tether-sessions-.*\.csv$/.test(file) && data.length > 100, file);
  check(tag("exports are recorded"), await until(() => svc.log.filter((r) => r.path === "/api/cmd/audit_export" && r.status === 200).length === 2));
  await go(p, "Diagnostics");
  await p.getByRole("button", { name: /^Open the upload/ }).first().click();
  await button(p, "Save zip…").waitFor();
  // Another tab of the same person opens another customer's upload.
  await p.evaluate(() => fetch("/api/cmd/diag_open", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ ticket: "OTHER234", relay: "https://r.example" }) }));
  [file, data] = await download(button(p, "Save zip…"));
  check(tag("a support file as zip, the one on the page"), file === "tether-diagnostics-K7Q2M9XD.zip" && data.toString("latin1").startsWith("PK") && data.toString("latin1").includes("K7Q2M9XD"), `${file} ${data.toString("latin1")}`);
  await button(p, "Close").click().catch(() => p.keyboard.press("Escape"));
  asked.length = 0;
  await button(p, "Sign out").click();
  check(tag("with nothing unsent a sign-out does not ask"), (await seen(p.getByRole("heading", { name: "Sign in to Tether Manage" }))) && !asked.length, asked.join());
  await ctx.close();

  ctx = await context();
  p = await enter(ctx, "rita");
  await go(p, "Releases");
  const build = Buffer.from("not really a setup".repeat(5000));
  const [chooser] = await Promise.all([p.waitForEvent("filechooser"), button(p, "Add files…").click()]);
  const before = svc.log.length;
  await chooser.setFiles({ name: "Tether_0.8.0_x64-setup.exe", mimeType: "application/octet-stream", buffer: build });
  check(tag("a build file is hashed as the exe does"), await seen(p.getByText(createHash("sha256").update(build).digest("hex"))));
  check(tag("without being sent"), !svc.log.slice(before).some((r) => r.method === "POST" && JSON.stringify(r.args ?? null).includes("setup.exe")));
  await ctx.close();

  check(tag("no other host, nothing the policy blocks, no script error"), !problems.length, problems.slice(0, 5).join(" | "));
  await browser.close();
  svc.stop();
}

for (const e of engines) {
  await run(e).catch((x) => {
    if (!process.env.CI && /Executable doesn't exist/.test(x.message)) console.log(`SKIP [${e}] not installed`);
    else check(`[${e}] ran to the end`, false, String(x.stack).slice(0, 900));
  });
}
console.log(failures ? `${failures} failed` : "all passed");
process.exit(failures ? 1 : 0);
