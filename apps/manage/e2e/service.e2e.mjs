// Tether Manage as a service, in a browser against e2e/service-mock.mjs: account set-up, sign-in,
// what each role sees, a session that ends under an unsent draft, two tabs, two people, downloads.
// Every page runs under the service's strict headers and may ask no other host.
//
//   npm run test:ui, or after a build: node e2e/service.e2e.mjs [chromium|firefox|webkit]
// Browsers from apps/desktop (npx playwright-core install); without CI one that is not installed is left out.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { addGroup, button, check, download, ended, enrol, failures, go, nav, playwright, seen, sheet, signIn as fill, until, watched } from "./browser.mjs";
import { CODE, HEADERS, mockInvoke, PASSWORD, startService } from "./service-mock.mjs";

const engines = process.argv[2] ? [process.argv[2]] : ["chromium", "firefox", "webkit"];
const SHOTS = process.env.SHOTS;

async function run(name) {
  const browser = await playwright[name].launch();
  const svc = await startService();
  const tag = (s) => `[${name}] ${s}`;
  const w = watched(browser, svc.url);
  const { problems, asked, context } = w;
  const signIn = (p, who, code = CODE, password = PASSWORD) => fill(p, who, password, code);
  const enter = async (ctx, who) => {
    const p = await ctx.newPage();
    await p.goto(svc.url);
    await signIn(p, who);
    await nav(p).waitFor();
    return p;
  };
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
  await enrol(p, "short", "short", CODE);
  check(tag("a short password is refused"), await seen(p.getByRole("alert").getByText("The password needs at least 14 characters.")));
  await enrol(p, PASSWORD, `${PASSWORD}x`, CODE);
  check(tag("a mistyped password is refused"), await seen(p.getByText("The passwords do not match.")));
  check(tag("nothing was sent for them"), !svc.log.some((r) => r.path === "/api/enrol/finish"));
  await enrol(p, PASSWORD, PASSWORD, "999999");
  check(tag("a wrong code can be corrected"), (await seen(p.getByText(/^The code is wrong/))) && (await p.getByRole("textbox", { name: /^Password/ }).inputValue()) === PASSWORD);
  await enrol(p, PASSWORD, PASSWORD, "123 456");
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

  // ---- The access list is shown here and changed on the key holder's PC only.
  svc.answer = async (cmd) => (cmd === "access_load" ? [200, { ...(await mockInvoke(cmd)), list: { serial: 7, issued_at: 0, org: "Example IT", rules: [{ profile: "technician", groups: ["*"], mode: "accept" }], staff: [{ k: "0a1b2c3d4e5f6071", key: (await mockInvoke("team_load")).doc.members[0].key, name: "Anna Berger", scope: ["front-desk"], terminal: true }] } }] : null);
  ctx = await context();
  p = await enter(ctx, "karl");
  await go(p, "Team");
  const rights = p.getByRole("row").filter({ hasText: "Anna Berger" }).filter({ hasText: "front-desk" });
  check(tag("access rights are shown"), (await seen(rights)) && (await p.getByText(/^Access list serial 7,/).isVisible()));
  check(tag("the terminal right too"), await rights.getByText("Terminal, where the policy allows it").isVisible());
  const who = p.getByRole("combobox", { name: /who gets in$/ });
  check(tag("and cannot be changed"), (await who.count()) === 2 && (await who.first().isDisabled()) && !(await p.getByRole("button", { name: /may connect to|Set up an access list/ }).count()));
  svc.answer = () => null;
  await ctx.close();

  // ---- The session ends under an unsent draft.
  ctx = await context();
  p = await enter(ctx, "erika");
  await go(p, "Team");
  await p.getByRole("textbox", { name: "Object id to deny" }).fill("11111111-2222-3333-4444-555555555555");
  await button(p, "Deny").click();
  await go(p, "Policy");
  await quiet();
  const removed = "You are signed out: this account is no longer accepted.";
  svc.endSessions(removed);
  let count = saved().length;
  await button(p, "New group").click();
  await p.getByRole("textbox", { name: /^Name / }).fill("Night shift");
  await button(p, "Create").click();
  check(tag("the end of the session shows on top, with its reason"), (await seen(ended(p).getByText(removed))) && !(await ended(p).getByText(/without use/).count()));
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
  const soon = q.getByText(/^You will be signed out in about two minutes/);
  check(tag("no notice while there is time"), !(await soon.count()));
  await q.clock.fastForward(12 * 60_000);
  check(tag("shortly before the end an unused page says so"), await seen(soon));
  let asks = svc.log.length;
  await q.mouse.move(310, 310);
  check(tag("and use keeps the session, at once"), (await until(() => svc.log.slice(asks).some((r) => r.path.startsWith("/api/cmd/") && r.active === "1"))) && (await until(async () => !(await soon.count()))));
  svc.endSessions("You were signed out after 15 minutes without use.");
  await minute();
  check(tag("and finds the session ended, and why"), await seen(ended(q).getByText("You were signed out after 15 minutes without use.")));
  await signIn(ended(q), "erika");
  await nav(q).waitFor();
  await q.close();

  // ---- Somebody else signs in instead.
  await go(p, "Policy");
  await quiet();
  svc.endSessions(removed);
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
  // "Checking what is live…" is wider than "Propose": a click while it changes misses Cancel.
  await until(() => button(sheet(q), "Propose").isEnabled());
  await button(sheet(q), "Cancel").click();
  check(tag("somebody else's proposal has no Remove"), !(await button(row, "Remove").count()));

  // ---- A relay that keeps a proposal somebody removes.
  const own = p.getByRole("listitem").filter({ hasText: note });
  svc.answer = (cmd) => (cmd === "proposal_delete" ? [200, [{ server: "https://r.example", ok: false, error: "Refused by the relay (HTTP 403: no)" }, { server: "https://gone.example", ok: false, error: "Not found (HTTP 404: no)" }]] : null);
  await button(own, "Remove").click();
  const kept = p.getByRole("alert").getByText("Not removed: r.example: Refused by the relay (HTTP 403: no)", { exact: true });
  check(tag("a refused removal says so, and the proposal stays"), (await seen(kept)) && (await own.isVisible()));
  svc.answer = () => null;
  await button(own, "Remove").click();
  check(tag("removed: it is gone, and so is the message"), await until(async () => !(await own.count()) && !(await kept.count())));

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
  check(tag("an unreadable proposal is a key holder's to remove"), (await seen(damaged)) && !(await damaged.getByRole("button").count()));
  const holder = await context();
  const k = await enter(holder, "karl");
  await go(k, "Team");
  check(tag("who can do only that with it"), (await seen(k.getByRole("listitem").filter({ hasText: "Unreadable proposal" }))) && (await k.getByRole("listitem").filter({ hasText: "Unreadable proposal" }).getByRole("button").allInnerTexts()).join() === "Remove");
  await holder.close();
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
  w.refuse = true;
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
  w.refuse = false;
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

  // ---- A proposed team change is not lost with a sign-out.
  ctx = await context();
  p = await enter(ctx, "erika");
  const proposeTeam = async () => {
    await go(p, "Team");
    await p.getByRole("textbox", { name: "Object id to deny" }).fill(denied);
    await button(p, "Deny").click();
    await button(p.locator("header"), "Propose…").click();
    await until(() => button(sheet(p), "Propose").isEnabled());
    await button(sheet(p), "Propose").click();
    await seen(sheet(p).getByText("proposal stored"));
    await button(sheet(p), "Done").click();
  };
  await proposeTeam();
  asked.length = 0;
  await button(p, "Sign out").click();
  check(tag("a proposed team change: a sign-out does not ask"), (await seen(p.getByRole("heading", { name: "Sign in to Tether Manage" }))) && !asked.length, asked.join());
  await signIn(p, "erika");
  await proposeTeam();
  const waiting = p.getByRole("listitem").filter({ hasText: "yours" });
  await until(async () => (await waiting.count()) === 2);
  for (let n = 2; n; n--) {
    await button(waiting.first(), "Remove").click();
    await until(async () => (await waiting.count()) < n);
  }
  await button(p, "Sign out").click();
  check(tag("its proposal removed again: a sign-out asks"), (await until(() => asked.length === 1)) && asked[0].includes("team document"), asked.join());
  await ctx.close();

  // ---- Files: downloads, and hashes made in the browser.
  ctx = await context();
  p = await enter(ctx, "otto");
  const saveAs = (b) => download(p, b, readFileSync);
  await go(p, "Team activity");
  check(tag("Team activity has this service"), await seen(p.getByRole("cell", { name: "This service" })));
  let [file, data] = await saveAs(button(p, "Export CSV…"));
  const aged = "This service: the lines last checked here are older than the log is kept (AUDIT_DAYS).";
  svc.answer = async (cmd, a) => (cmd === "team_activity" ? [200, { ...(await mockInvoke(cmd, a)), relays: [{ server: "This service", ok: true, chain: "first", warnings: [], note: aged }] }] : null);
  await button(p, "Read again").click();
  check(tag("lines removed for their age: said without an alarm"), (await seen(p.getByRole("status").getByText(aged))) && !(await p.getByRole("alert").count()));
  svc.answer = () => null;
  check(tag("Team activity as CSV"), file === "tether-team-activity.csv" && data.toString().includes("This service,Erika Editor"), file);
  await go(p, "Sessions");
  await until(() => button(p, "Export CSV").isEnabled());
  check(tag("a terminal with full rights is named in Sessions"), (await p.getByText("full rights", { exact: true }).count()) === 1 && (await p.getByTestId("session-row").filter({ hasText: /Session started\s*terminal\s*full rights/ }).count()) === 1);
  [file, data] = await saveAs(button(p, "Export CSV"));
  check(tag("Sessions as CSV"), /^tether-sessions-.*\.csv$/.test(file) && data.length > 100, file);
  check(tag("exports are recorded"), await until(() => svc.log.filter((r) => r.path === "/api/cmd/audit_export" && r.status === 200).length === 2));
  await go(p, "Diagnostics");
  await p.getByRole("button", { name: /^Open the upload/ }).first().click();
  await button(p, "Save zip…").waitFor();
  // Another tab of the same person opens another customer's upload.
  await p.evaluate(() => fetch("/api/cmd/diag_open", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ ticket: "OTHER234", relay: "https://r.example" }) }));
  [file, data] = await saveAs(button(p, "Save zip…"));
  check(tag("a support file as zip, the one on the page"), file === "tether-diagnostics-K7Q2M9XD.zip" && data.toString("latin1").startsWith("PK") && data.toString("latin1").includes("K7Q2M9XD"), `${file} ${data.toString("latin1")}`);
  await button(p, "Close").click().catch(() => p.keyboard.press("Escape"));
  asked.length = 0;
  await button(p, "Sign out").click();
  check(tag("with nothing unsent a sign-out does not ask"), (await seen(p.getByRole("heading", { name: "Sign in to Tether Manage" }))) && !asked.length, asked.join());
  await ctx.close();

  // ---- The monthly report, as Auditor: the numbers, one customer, the file, and what is missing.
  ctx = await context();
  p = await enter(ctx, "anna");
  await go(p, "Sessions");
  await p.getByRole("radio", { name: "Monthly report" }).click();
  const sum = p.getByTestId("report-summary");
  const rowsShown = p.getByTestId("report-row");
  check(tag("the monthly report: its sessions, time and missing notes"), await until(async () => (await sum.innerText()) === "4 sessions, at least 57 min 0 s in total, 1 without a note; 1 note without a session record in this month"), await sum.innerText());
  const [row1] = await rowsShown.allInnerTexts();
  const cells = await rowsShown.nth(1).getByRole("cell").allInnerTexts();
  check(tag("notes of two people: each ticket and outcome with its author"), cells[3].replace(/\s+/g, " ") === "INC-4720 Anna Berger" && cells[4].replace(/\s+/g, " ") === "Follow-up needed Anna Berger Still open Ben Kraus", cells.join(" | "));
  check(tag("a reconnect and a file transfer are one session"), /40 min 0 s/.test(row1) && /INC-4711/.test(row1) && /Solved/.test(row1) && /Test page is fine/.test(row1), row1);
  check(tag("nothing missing: no red line"), !(await p.getByRole("alert").count()));
  const choice = p.getByRole("combobox", { name: "Customer" });
  check(tag("sessions without a customer stand on top, with their number"), (await choice.locator("option").allInnerTexts()).join() === "All customers (5),No customer (1),4711 (2),4712 (1),4713 (1)", (await choice.locator("option").allInnerTexts()).join());
  await choice.selectOption("4711");
  check(tag("one customer"), (await until(async () => (await rowsShown.count()) === 2)) && (await sum.innerText()).startsWith("2 sessions, 45 min 0 s in total, 1 "), await sum.innerText());
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/report-${name}.png`, fullPage: true });
  [file, data] = await download(p, button(p, "Export CSV"), readFileSync);
  const csv = data.toString();
  check(tag("its CSV has what the page shows"), /^tether-report-\d{4}-\d\d-4711\.csv$/.test(file) && csv.startsWith("\uFEFFstart_local,") && csv.split("\r\n").length === 4 && csv.includes('"INC-4711","Solved","Printer driver installed.\nTest page is fine.","2400"'), `${file} ${csv}`);
  svc.answer = async (cmd, a) => {
    if (cmd !== "session_report") return null;
    const r = await mockInvoke(cmd, a);
    r.relays[1].gaps = ["runs a version before 1.0, which cannot be read month by month. Update it."];
    return [200, r];
  };
  await button(p, "Refresh").click();
  check(tag("a relay that is too old: a red line names it"), await seen(p.getByRole("alert").getByText(/^This report is incomplete: .+ runs a version before 1\.0/)));
  [file] = await download(p, button(p, "Export CSV"), readFileSync);
  check(tag("and the file name says incomplete"), /-4711-incomplete\.csv$/.test(file), file);
  svc.answer = () => null;
  check(tag("the report's exports are recorded"), await until(() => svc.log.filter((r) => r.path === "/api/cmd/audit_export" && r.who === "anna" && r.args.what === "sessions" && r.status === 200).length === 2));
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
