// Tether Manage as a service, installed: five people in a browser against the real program, its web
// server and two real relays. A part of scripts/test-manage-service.sh, which sets all of it up and
// says where it is. "The key holder" is Tether Manage's own code with a vault made for this run.
import { execFileSync, spawnSync } from "node:child_process";
import { createHash, createHmac, X509Certificate } from "node:crypto";
import { cpSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { addGroup, button, check, download, ended, enrol, failures, go, nav, playwright, seen, sheet, signIn, until, watched } from "./browser.mjs";
import { HEADERS } from "./service-mock.mjs";

const { ORIGIN, SERVICE, KEY_HOLDER_PROGRAM, HOLDER_TEST, SITE_CERT, SHOTS } = process.env;
const RELAYS = process.env.RELAYS.split(",");
const LOG = "/var/lib/tether-manage/audit";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const service = (...args) => execFileSync(SERVICE, args, { encoding: "utf8" });
/** What the service's own log holds. */
const logged = () => readdirSync(LOG).filter((f) => f.endsWith(".jsonl")).sort().flatMap((f) => readFileSync(join(LOG, f), "utf8").split("\n").filter(Boolean)).map((l) => JSON.parse(l));
function keyHolder(ask) {
  const r = spawnSync(KEY_HOLDER_PROGRAM, ["--exact", HOLDER_TEST, "--ignored", "--nocapture"], { env: { ...process.env, ASK: JSON.stringify(ask) }, encoding: "utf8" });
  const line = r.stdout.split("\n").find((l) => l.startsWith("{"));
  if (r.status || !line) throw new Error(`the key holder, ${ask.do}: ${r.stdout}${r.stderr}`);
  const v = JSON.parse(line);
  if (!v.relays.every((x) => x.ok)) throw new Error(`the key holder, ${ask.do}: ${line}`);
  return v;
}

/** An authenticator app: a code not used before, once the service takes it. */
async function code(who) {
  const step = () => Math.floor(Date.now() / 30_000);
  // The previous period's code saves waiting, but not within the last 10 s: it could be too old on arrival.
  who.step = Math.max(who.step + 1, Math.floor((Date.now() + 10_000) / 30_000) - 1);
  while (who.step > step() + 1) await sleep(200);
  const bits = [...who.secret].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
  const raw = Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)));
  const at = Buffer.alloc(8);
  at.writeBigUInt64BE(BigInt(who.step));
  const mac = createHmac("sha1", raw).update(at).digest();
  return String((mac.readUInt32BE(mac[19] & 15) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}

/** Resident memory of the service's processes, in MB: the front, the workers, and what is not shared of all. */
function memory() {
  const all = readdirSync("/proc").filter((d) => /^\d+$/.test(d)).flatMap((d) => {
    try {
      const s = readFileSync(`/proc/${d}/status`, "utf8");
      const kb = (k) => +new RegExp(`^${k}:\\s+(\\d+)`, "m").exec(s)[1];
      return /^Name:\s+(tether-manage-s|exe)/m.test(s) ? [{ rss: kb("VmRSS"), own: kb("RssAnon"), peak: kb("VmHWM") }] : [];
    } catch {
      return [];
    }
  });
  const mb = (n) => (n / 1024).toFixed(1);
  return `${all.length} processes; resident ${all.map((p) => mb(p.rss)).join(", ")} MB; of it their own ${mb(all.reduce((n, p) => n + p.own, 0))} MB together; peak of one ${mb(Math.max(...all.map((p) => p.peak)))} MB`;
}

const PEOPLE = {
  anna: { name: "Anna Berger", manage: ["policy-editor"] },
  ben: { name: "Ben Kurz", manage: ["operator", "auditor"] },
  cora: { name: "Cora Lang", manage: ["policy-editor"] },
  dan: { name: "Dan Moor", manage: ["publisher"] },
  eva: { name: "Eva Nord", manage: ["key-holder"] },
};
const approve = (...names) => keyHolder({ do: "team", members: names.map((n) => ({ name: PEOPLE[n].name, key: PEOPLE[n].key, manage: PEOPLE[n].manage })) });

// Chromium asks no list of its own for this one certificate; Node checks the chain (NODE_EXTRA_CA_CERTS).
const spki = createHash("sha256").update(new X509Certificate(readFileSync(SITE_CERT)).publicKey.export({ type: "spki", format: "der" })).digest("base64");
const browser = await playwright.chromium.launch({ args: ["--no-proxy-server", `--ignore-certificate-errors-spki-list=${spki}`] });
const w = watched(browser, ORIGIN);
const shot = (p, name) => SHOTS && p.screenshot({ path: `${SHOTS}/real-${name}.png` });

async function main() {
  // ---- The page as it is served.
  const front = await fetch(ORIGIN);
  check("the page with its headers, under a certificate that checks out", front.status === 200 && Object.entries(HEADERS).every(([k, v]) => front.headers.get(k) === v), JSON.stringify([...front.headers]));
  check("the licence page", /<pre wrap>[^]*argon2/.test(await (await fetch(`${ORIGIN}/third-party.html`)).text()));
  check("/healthz without details", (await (await fetch(`${ORIGIN}/healthz`)).text()) === "ok");
  check("a request from elsewhere is refused", (await fetch(`${ORIGIN}/api/signin`, { method: "POST", headers: { "Content-Type": "application/json", Origin: "https://other.test" }, body: "{}" })).status === 403);

  // ---- Accounts: a link each, set up in the browser; nothing works before the key holder's approval.
  keyHolder({ do: "policy" });
  for (const [who, p] of Object.entries(PEOPLE)) {
    p.ctx = await w.context();
    // What the browser itself complains about; a refused sign-in is no fault, and
    // neither is 503: the logs are read for one person at a time, and the page asks again.
    p.ctx.on("console", (m) => m.type() === "error" && !m.location().url.endsWith("/api/signin") && !/status of 503/.test(m.text()) && !m.text().startsWith("BLOCKED") && w.problems.push(`${who}: ${m.text()} ${m.location().url}`));
    p.password = `the long password of ${who}`;
    p.page = await p.ctx.newPage();
    await p.page.goto(/^https:\S+/.exec(service("user", "add", who))[0]);
    p.secret = (await p.page.locator("code").first().innerText()).replace(/\s/g, "");
    p.step = 0;
    if (who === "anna") await shot(p.page, "enrol");
    await enrol(p.page, p.password, p.password, await code(p));
    p.fingerprint = (await p.page.getByLabel("Fingerprint of your key").innerText()).trim();
    p.key = (await p.page.getByText(/^[A-Za-z0-9+/]{43}=$/).first().innerText()).trim();
    await button(p.page, "Go to the sign-in").click();
  }
  const { anna, ben, cora, dan, eva } = PEOPLE;
  check("accounts set up over their links", Object.values(PEOPLE).every((p) => /^[A-Z2-7a-f0-9-]{10,}$/i.test(p.fingerprint)) && service("user", "list").includes(anna.fingerprint), service("user", "list"));
  const enter = async (p, who) => {
    await signIn(p.page, who, p.password, await code(p));
    await nav(p.page).waitFor();
  };
  await signIn(anna.page, "anna", anna.password, await code(anna));
  check("not approved yet: the page says so, with the fingerprint", (await seen(anna.page.getByText("No key holder has approved this account yet."))) && (await anna.page.getByLabel("Fingerprint of your key").innerText()).trim() === anna.fingerprint);
  approve(...Object.keys(PEOPLE));
  await enter(anna, "anna");
  check("approved: signed in under the name of the team document", await seen(nav(anna.page).getByText("Anna Berger")));
  console.log(`memory, 1 person: ${memory()}`);
  for (const who of ["ben", "cora", "dan", "eva"]) await enter(PEOPLE[who], who);
  const me = await anna.page.evaluate(() => fetch("/api/me").then((r) => r.json()));
  check("the release build does not know the tests' short times", me.idle_s === 900 && me.ends_at > Date.now() / 1000 + 9 * 3600, JSON.stringify(me));
  check("the kernel keeps them apart, the log is written: no warning", me.warning === null, me.warning);

  // ---- Every page of every role, at the same time: a request that is refused there is a mistake.
  for (const [who, p] of Object.entries(PEOPLE)) {
    p.ctx.on("response", async (r) => r.status() >= 400 && r.status() !== 503 && w.problems.push(`${who}: ${new URL(r.url()).pathname} ${r.status()} ${r.request().postData()} ${await r.text().catch(() => "")}`));
    p.open = new Set();
    p.ctx.on("request", (r) => p.open.add(r));
    for (const e of ["requestfinished", "requestfailed"]) p.ctx.on(e, (r) => p.open.delete(r));
  }
  const pages = { anna: ["Team", "Policy"], ben: ["Diagnostics", "Policy"], cora: ["Team", "Policy"], dan: ["Releases"], eva: ["Team", "Policy", "Releases"] };
  await Promise.all(Object.entries(PEOPLE).map(async ([who, p]) => {
    for (const s of ["Devices", "Sessions", "Team activity", "Releases", "Status and relays", ...pages[who]]) {
      await go(p.page, s);
      await sleep(200);
      await until(() => !p.open.size);
    }
  }));
  console.log(`memory, 5 people who opened every page: ${memory()}`);
  check("every page of every role opens", !w.problems.length, w.problems.slice(0, 5).join(" | "));

  await go(ben.page, "Sessions");
  await ben.page.getByRole("radio", { name: "Monthly report" }).click();
  const report = ben.page.getByTestId("report-summary");
  check("the monthly report is read from both relays, and nothing is missing", (await until(async () => (await report.innerText()).startsWith("0 sessions"))) && !(await ben.page.getByRole("alert").count()), `${await report.innerText()} ${await ben.page.getByRole("alert").allInnerTexts()}`);

  // ---- Separate drafts, a proposal, a colleague who builds on it.
  await go(anna.page, "Policy");
  await addGroup(anna.page, "Night shift");
  await go(cora.page, "Policy");
  await addGroup(cora.page, "Reception");
  await sleep(500);
  for (const [p, has, not] of [[anna, "Night shift", "Reception"], [cora, "Reception", "Night shift"]]) {
    await p.page.reload();
    await go(p.page, "Policy");
    check(`${p.name} finds her own draft again, and only hers`, (await seen(p.page.getByText(has))) && !(await p.page.getByText(not).count()));
  }
  const propose = async (p, note) => {
    await button(p.page, "Propose…").click();
    await sheet(p.page).getByRole("textbox").fill(note);
    await until(() => button(sheet(p.page), "Propose").isEnabled());
    await button(sheet(p.page), "Propose").click();
    const stored = await until(async () => (await sheet(p.page).getByText("proposal stored").count()) === RELAYS.length);
    await button(sheet(p.page), "Done").click();
    return stored;
  };
  check("Anna's proposal is on every relay", await propose(anna, "Group for the night"));
  const again = async (p, page) => (await go(p.page, "Devices"), await go(p.page, page));
  const row = (p, note) => p.page.getByRole("listitem").filter({ hasText: note });
  await again(cora, "Policy");
  check("Cora sees it under Anna's name", await seen(row(cora, "Group for the night").getByText("Anna Berger")));
  await button(row(cora, "Group for the night"), "Start from this").click();
  check("Start from this: now it is Cora's draft", (await seen(cora.page.getByText("Night shift"))) && (await until(async () => !(await cora.page.getByText("Reception").count()))));
  await addGroup(cora.page, "Weekend");
  check("Cora proposes more on top of it", await propose(cora, "And for the weekend"));
  await shot(cora.page, "proposals");

  // ---- The key holder publishes Anna's on the PC: Cora's was not started from what is live now.
  const published = keyHolder({ do: "policy", note: "Group for the night" });
  check("the key holder publishes it, under Anna's name", published.from === "Anna Berger" && published.stale.length === 0, JSON.stringify(published));
  await again(cora, "Policy");
  check("Cora's proposal is stale, Anna's is gone", (await seen(row(cora, "And for the weekend").getByText(/^stale on/))) && !(await row(cora, "Group for the night").count()));

  // ---- Diagnostics: a ticket, what the customer's app sends, the file.
  await go(ben.page, "Diagnostics");
  await ben.page.getByRole("textbox", { name: "Note" }).fill("Black screen after login");
  await button(ben.page, "Create ticket").click();
  const made = ben.page.getByRole("dialog", { name: "Diagnostics code" });
  const big = made.getByText(/^[A-Z0-9]{4} [A-Z0-9]{4}$/);
  await big.waitFor();
  const ticket = (await big.innerText()).replace(" ", "").trim();
  const zip = join(mkdtempSync(join(tmpdir(), "tether-manage-e2e-")), "up.zip");
  execFileSync("python3", ["-c", "import sys, zipfile; zipfile.ZipFile(sys.argv[1], 'w').writestr('diagnostics.json', '{\"computer\": \"RECEPTION-1\"}')", zip]);
  const sent = await fetch(`${RELAYS[1]}/api/diag/${ticket}`, { method: "POST", headers: { "Content-Type": "application/zip" }, body: readFileSync(zip) });
  await button(made, "Done").click();
  await again(ben, "Diagnostics");
  await ben.page.getByRole("button", { name: `Open the upload of ${ticket}` }).click();
  check("the support file shows on the page", sent.ok && (await seen(ben.page.getByText("RECEPTION-1"))), String(sent.status));
  const [file, data] = await download(ben.page, button(ben.page, "Save zip…"), readFileSync);
  check("and is saved as it was sent", file === `tether-diagnostics-${ticket}.zip` && data.equals(readFileSync(zip)), file);
  await ben.page.keyboard.press("Escape");

  // ---- Sign-out: nothing is asked, and the session is gone.
  w.asked.length = 0;
  await button(anna.page, "Sign out").click();
  check("Anna signs out", await seen(anna.page.getByRole("heading", { name: "Sign in to Tether Manage" })));
  await anna.page.reload();
  check("and stays signed out", await seen(anna.page.getByRole("heading", { name: "Sign in to Tether Manage" })));
  check("no question on the way", !w.asked.length, w.asked.join(" | "));

  // ---- The service's own log.
  await again(ben, "Team activity");
  await button(ben.page, "Read again").click();
  check("Team activity shows this service", await seen(ben.page.getByRole("cell", { name: "This service" })));
  await shot(ben.page, "activity");
  check("with the account beside the name", await seen(ben.page.getByRole("cell", { name: "Anna Berger (anna)" })));
  const mine = logged().filter((r) => r.actor?.name === "Anna Berger");
  check("the log names who, from where, before and after", ["sign-in", "draft-saved", "proposal-put", "sign-out"].every((e) => mine.some((r) => r.event === e)) && mine.filter((r) => r.event === "proposal-put").map((r) => r.result ?? null).join() === ",200" && mine.every((r) => r.ip === "10.9.0.1"), JSON.stringify(mine));
  check("and the ticket of the file", logged().some((r) => r.event === "diag-download" && r.detail.ticket === ticket && r.result === 200 && r.actor.name === "Ben Kurz"));
  await sleep(2000); // the head of the sign-out reaches the relays
  await ben.page.getByRole("textbox", { name: "Event" }).fill("service-log");
  await ben.page.keyboard.press("Enter");
  check("only the heads", await until(async () => (await ben.page.getByRole("cell", { name: "service-log" }).count()) > 5 && !(await ben.page.getByRole("cell", { name: "sign-in" }).count())));
  const [csv, rows] = await download(ben.page, button(ben.page, "Export CSV…"), readFileSync);
  const copy = mkdtempSync(join(tmpdir(), "tether-manage-e2e-"));
  cpSync(LOG, join(copy, "audit"), { recursive: true });
  writeFileSync(join(copy, csv), rows);
  const audit = () => spawnSync(SERVICE, ["audit-check", join(copy, "audit"), "--key", service("log-key").trim(), "--heads", join(copy, csv)], { encoding: "utf8" });
  const good = audit();
  console.log(good.stdout.trim());
  check("audit-check finds the copied log intact", good.status === 0 && /no line was changed/.test(good.stdout), good.stderr);
  const day = join(copy, "audit", readdirSync(join(copy, "audit")).find((f) => f.endsWith(".jsonl")));
  writeFileSync(day, readFileSync(day, "utf8").replace("Anna Berger", "Hans Berger"));
  check("and a changed line in it", audit().status === 1);

  check("no other host, nothing blocked, no error of a page or in the browser's console", !w.problems.length, w.problems.slice(0, 5).join(" | "));

  // ---- Removed from the team document: out within a minute, without a click.
  approve("anna", "ben", "dan", "eva");
  const t = Date.now();
  const out = await until(async () => !(await cora.page.evaluate(() => fetch("/api/me").then((r) => r.json()))).signed_in, 70_000);
  check(`a removed person is out within a minute (${Math.round((Date.now() - t) / 1000)} s)`, out && Date.now() - t <= 60_000);
  await go(cora.page, "Devices");
  check("and the page says why", (await seen(ended(cora.page).getByText(/no longer accepted/))) && !(await ended(cora.page).getByText(/without use/).count()));
  await signIn(ended(cora.page), "cora", cora.password, await code(cora));
  check("no way back in", await seen(ended(cora.page).getByText(/No key holder has approved this account yet|do not accept this account/)));
  check("the others go on", (await ben.page.evaluate(() => fetch("/api/me").then((r) => r.json()))).signed_in === true);
}

await main().catch((e) => check("ran to the end", false, String(e.stack).slice(0, 1500)));
await browser.close();
console.log(failures ? `${failures} failed` : "the pages: all passed");
process.exit(failures ? 1 : 0);
