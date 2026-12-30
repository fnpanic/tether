// Session log, note after a session and monthly report (docs/management.md) with the real programs, everything on this
// PC, see real-programs.mjs: Tether as the technician, two computers (Tether for customer 4711, whom the relay
// knows from an enrolment; TetherQS for 4712, whom the technician types) and Tether Manage with a new vault. Three sessions:
// one with a file transfer and two broken connections, one beside it, one from `--connect` without a note. The
// report for each customer shows them with their times and the CSV says the same as the screen. Each session ends at
// once when its window closes, whatever the note window or the relay does. Then: the note window leaves the focus to a
// session in use, the policy off, Quit from the tray. Takes about 8 minutes.
//   node e2e/audit-e2e.mjs
// Env: as in real-programs.mjs, and MANAGE_EXE (a debug build).
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { duration } from "../../manage/src/lib/sessions.ts";
import { BASE, check, hidden, linux, open, picture, pub, put, putPolicy, relay, relayGap, run, says, setUp, signed, sleep, T, test, typePassword, until, work, wsl } from "./real-programs.mjs";

const { MANAGE_EXE } = process.env;
if (!MANAGE_EXE) throw new Error("MANAGE_EXE is needed");
const now = () => Math.floor(Date.now() / 1000);
const windowOf = (host, conn = "default") => T.pages().find((p) => p.url().includes("/session/") && p.url().includes(`peer=${host.id}&conn=${conn}`));
const keyOf = (p) => /session\/([0-9a-f]{32})/.exec(p.url())[1];
const noteOf = (host) => T.pages().find((p) => p.url().includes("/note?") && p.url().includes(`id=${host.id}&`));
/** What the computer reported to the relay, or what the relay wrote about its staff. */
const log = async (dir) => (await run("wsl", wsl(`cat ${linux}/www/${dir}/*.jsonl 2>/dev/null; true`))).stdout.split("\n").filter(Boolean).map((l) => JSON.parse(l));
const records = async (host) => (await log("audit")).filter((r) => r.id === host.id);
const notes = async () => (await log("team-audit")).filter((r) => r.event === "session-note");
const seesPicture = async (s, what) => {
  const pic = await until("the picture", () => picture(s), 90000).catch((e) => e.message);
  check(what, /^\d+x\d+/.test(pic), pic);
};
const authorized = async (host) => (await host.clients()).some((c) => c.authorized && !c.disconnected);
/** Clicks, and how long the computer still shows the session: ms. */
async function ends(host, click) {
  const t = Date.now();
  await click().catch((e) => { if (!/has been closed/.test(e.message)) throw e; }); // the page can go before it answers
  await until(`the end of the session on ${host.kind}`, async () => !(await authorized(host)), 30000, 50);
  return Date.now() - t;
}
const button = (p, ...names) => p.evaluate((n) => [...document.querySelectorAll("button")].filter((b) => n.includes(b.ariaLabel) || n.includes(b.innerText)).at(-1).click(), names);
/** The way out of a session window: the toolbar's red button, or the X while there is no picture. */
const leave = (p) => button(p, "Disconnect", "Close");
const focused = (p) => T.call(p, "plugin:window|is_focused");
const quiet = (p) => p.evaluate(() => location.hash.includes("&quiet=1"));
const gone = (find) => until("the window to close", () => !find(), 15000).then(() => true, () => false);

/** The computer's monitoring agent: enrolled with a token that names the customer, one report. */
async function enrol(host, customer) {
  const { privateKey } = generateKeyPairSync("ed25519"), uuid = `e2e-${randomBytes(8).toString("hex")}`;
  const post = async (path, doc) => {
    const body = JSON.stringify(doc), ts = now(), nonce = randomBytes(16).toString("hex");
    const msg = `tether-device-v1\n127.0.0.1\nPOST\n${path}\n${ts}\n${nonce}\n${createHash("sha256").update(body).digest("hex")}`;
    const r = await fetch(BASE + path, { method: "POST", body, headers: { "Tether-Sig": `device-v1 uuid=${uuid} host=127.0.0.1 ts=${ts} nonce=${nonce} sig=${sign(null, Buffer.from(msg), privateKey).toString("base64")}` } });
    if (r.status !== 200) throw new Error(`${path}: ${r.status} ${await r.text()}`);
  };
  const token = signed({ purpose: "status-enroll", exp: now() + 3600, label: "e2e", id: randomBytes(16).toString("hex"), tether_id: host.id, customer });
  await post("/api/status/enroll", { uuid, pubkey: pub(privateKey), token: Buffer.from(JSON.stringify(token)).toString("base64url") });
  await post("/api/status", { v: 1, uuid, host: "PC-1", seq: 1, time: new Date().toISOString().slice(0, 19) + "Z", next: 300, agent: "0.1.0", packs: {}, overall: "ok", counts: { ok: 1, warn: 0, crit: 0, unknown: 0, setup: 0 }, faults: [], products: [], changes: [], body: {} });
}

/** Tether Manage with keys of its own, which the relay is told to accept. */
async function startManage() {
  const dir = join(work, "manage"), exe = join(work, "manage.exe");
  mkdirSync(dir);
  writeFileSync(join(dir, "settings.json"), JSON.stringify({ server: BASE })); // the app itself takes only https
  copyFileSync(MANAGE_EXE, exe);
  const b = await hidden(exe, "Tether Manage", { TETHER_MANAGE_DIR: dir, WEBVIEW2_USER_DATA_FOLDER: join(work, "wv-manage") });
  const p = await until("its page", () => b.contexts().flatMap((c) => c.pages()).find((x) => !x.url().startsWith("devtools")));
  await until("its backend", () => p.evaluate(() => !!window.__TAURI_INTERNALS__));
  const ipc = (c, args = {}) => p.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [c, args]);
  await ipc("keys_create", { passphrase: randomBytes(12).toString("hex") });
  relay.admins.push((await ipc("state")).admin_pub);
  return { p, ipc };
}
/** The report of this month for a customer: what the screen and the CSV say. */
async function report(m, customer) {
  await m.p.getByLabel("Month").selectOption({ index: 0 });
  await m.p.getByRole("button", { name: "Refresh" }).click();
  await until("the report", async () => /in total/.test(await m.p.getByTestId("report-summary").innerText()), 60000);
  await m.p.getByLabel("Customer").selectOption(customer);
  const file = join(work, `report-${Date.now()}.csv`);
  await m.p.evaluate((f) => (window.__file = f), file);
  await m.p.getByRole("button", { name: "Export CSV" }).click();
  await until("the CSV", () => existsSync(file));
  // Read after it: until the relays have answered there are no rows, and the button waits.
  const rows = await m.p.getByTestId("report-row").evaluateAll((trs) => trs.map((tr) => [...tr.children].map((td) => td.innerText)));
  const [head, ...lines] = readFileSync(file, "utf8").replace(/^\uFEFF/, "").trim().split("\r\n").map((l) => [...l.matchAll(/(?:^|,)(?:"((?:[^"]|"")*)"|([^,]*))/g)].map((x) => x[1]?.replaceAll('""', '"') ?? x[2]));
  return { rows, csv: lines.map((l) => Object.fromEntries(head.map((h, i) => [h, l[i]]))), summary: await m.p.getByTestId("report-summary").innerText(), alarm: await m.p.getByRole("alert").allInnerTexts() };
}
/** The same sessions with the same words on the screen and in the CSV. */
const same = ({ rows, csv }) => rows.length === csv.length && rows.every((r, i) => {
  const c = csv[i], length = duration(+c.duration_s), note = c.note.replace(/^'(?==)/gm, ""); // the CSV defuses formulas
  return r[1].includes(c.computer) && r[1].includes(c.customer) && r[2].includes(c.technician_id) && r[3] === c.ticket && r[4] === c.outcome && (c.note_author ? r[5].includes(note) && r[5].includes(c.note_author) : r[5] === "none") && r[6] === (c.duration_is_minimum ? `at least ${length}` : length);
});

async function main() {
  const m = await startManage();
  const { H, Q } = await setUp();
  await m.p.reload();
  const { key } = await T.ipc("team_identity");
  await put("/api/admin/team", JSON.stringify({ team: signed({ serial: 1, members: [{ name: "Anna Berg", key, write: true, audit: true, sbom: true, agent: true, customers: ["*"] }] }) }));
  await putPolicy(2, { "permission.file-transfer": { state: "on" }, "session.note": { state: "locked", value: "Y" } });
  await until("the policy", async () => (await T.ipc("policy_refresh")).serial === 2 && (await H.ipc("policy_refresh")).serial === 2);
  await enrol(H, "4711");
  await T.ipc("team_status");

  // ---- 1: Tether, customer known to the relay. A file transfer from it, then its connection breaks twice.
  const one = await open(H);
  await typePassword(one, H);
  await seesPicture(one, "session 1 (Tether) shows a picture");
  const dir = join(work, "files"), up = randomBytes(64 * 1024 + 5), down = randomBytes(20 * 1024 + 3);
  for (const d of ["view", "host"]) mkdirSync(join(dir, d), { recursive: true });
  writeFileSync(join(dir, "view", "upload.bin"), up);
  writeFileSync(join(dir, "host", "download.bin"), down);
  await T.ipc("open_session", { peer: H.id, conn: "file-transfer", from: keyOf(one) });
  const ft = await until("the file window", () => windowOf(H, "file-transfer"));
  await until("its lists", async () => (await ft.getByRole("listbox").count()) === 2 && (await ft.getByRole("listbox").nth(1).getByRole("option").count()) > 0, 60000);
  const transfer = (id, path, to, isRemote) => T.call(ft, "fs_transfer", { key: keyOf(ft), id, path, to, hidden: false, isRemote, resume: false });
  const arrived = (d, name, data) => until(name, () => existsSync(join(dir, d, name)) && readFileSync(join(dir, d, name)).equals(data), 30000);
  await transfer(9001, join(dir, "view", "upload.bin"), join(dir, "host", "upload.bin"), false);
  await arrived("host", "upload.bin", up);
  await transfer(9002, join(dir, "host", "download.bin"), join(dir, "view", "download.bin"), true);
  await arrived("view", "download.bin", down);
  check("file transfer: upload and download arrived byte for byte", true);
  await sleep(2000);
  await button(ft, "Close");
  await gone(() => windowOf(H, "file-transfer"));
  await sleep(4000);
  check("a file transfer whose session still runs is not asked about", !noteOf(H));
  const logins = async (n) => until(`login ${n} at the relay`, async () => { const l = (await records(H)).filter((r) => r.action === "login" && r.conn_type === "remote"); return l.length >= n && l; }, 90000, 1000);
  await T.call(one, "session_reconnect", { key: keyOf(one), forceRelay: true });
  await logins(2);
  await seesPicture(one, "session 1: the picture is back after a new connection through the relay");
  await relayGap(3000);
  const three = await logins(3).catch((e) => (check("session 1: comes back by itself after the relay was gone", false, e.message), []));
  if (three.length) await seesPicture(one, "session 1: comes back by itself after the relay was gone");
  const number = three[0]?.session_id;
  check("one session number over every connection of a session", three.length >= 3 && number !== "0" && (await records(H)).filter((r) => r.action === "login").every((r) => r.session_id === number), number);

  // ---- 2: TetherQS beside it, a customer nobody knows yet. Both windows are closed at the same moment.
  await T.ipc("open_session", { peer: Q.id });
  const two = await until("the second window", () => windowOf(Q));
  await typePassword(two, Q);
  await seesPicture(two, "session 2 (TetherQS) shows a picture beside it");
  await sleep(5000);
  const ms = await Promise.all([ends(H, () => button(one, "Disconnect")), ends(Q, () => T.call(two, "plugin:window|close"))]);
  check("Disconnect and Alt+F4: both computers show the end at once", ms.every((x) => x < 3000), `${ms.join(" and ")} ms`);
  const n1 = await until("note window 1", () => noteOf(H), 20000), n2 = await until("note window 2", () => noteOf(Q), 20000);
  const text1 = await until("its form", async () => { const s = await says(n1); return s.includes("has ended") && s; });
  check("two sessions closed at once: a note window for each, and nothing is saved yet", !!n1 && !!n2 && !(await notes()).length);
  check("the session windows are gone, Tether still runs", !windowOf(H) && !windowOf(Q) && (await T.ipc("sessions_open")).length === 0);
  check("known customer: shown, not asked", text1.includes("Customer 4711") && !(await n1.getByLabel("Customer", { exact: true }).count()), text1.replace(/\s+/g, " "));
  check("a forced update waits for a note window", (await T.ipc("update_status")).busy === true);
  await n1.setViewportSize({ width: 480, height: 600 }).catch(() => {});
  if (process.env.SHOTS) for (const [n, p] of [[1, n1], [2, n2]]) await p.screenshot({ path: join(process.env.SHOTS, `note-${n}.png`) });
  // Keyboard only: the first field has the focus.
  await n1.keyboard.type("INC-4711");
  await n1.keyboard.press("Tab");
  await n1.keyboard.press("Space");
  await n1.keyboard.press("Tab"), await n1.keyboard.press("Tab"), await n1.keyboard.press("Tab");
  await n1.keyboard.type("Drucker geht wieder");
  await n1.keyboard.press("Enter");
  await n1.keyboard.type("=1+1; alles \"gut\"");
  await n1.getByRole("button", { name: "Save", exact: true }).press("Enter");
  check("note 1 is saved, its window closes", await gone(() => noteOf(H)));
  // The relay cannot store the second one at first.
  relay.before = async (q, r) => { if (q.url === "/api/team/session-note") r.writeHead(503).end("audit log full"); };
  await n2.getByLabel("Ticket number").fill("INC-4712");
  await n2.getByRole("radio", { name: "Follow-up needed" }).click();
  await n2.getByLabel("Customer", { exact: true }).fill("4712");
  await n2.getByRole("button", { name: "Save", exact: true }).click();
  const why = await n2.getByRole("alert").innerText({ timeout: 20000 }).catch((e) => e.message);
  check("a relay that cannot store it: the window stays with the text and the reason", why === "The note was not saved: The server could not store it. Try again, or copy the text." && (await n2.getByLabel("Ticket number").inputValue()) === "INC-4712", why);
  relay.before = async () => {};
  await n2.getByRole("button", { name: "Save", exact: true }).click();
  check("saved at the second try", await gone(() => noteOf(Q)));
  const kept = await notes();
  check("both notes are at the relay, signed by the person", kept.length === 2 && kept.every((n) => n.actor.name === "Anna Berg") && kept[0].detail.session === number && kept[0].target.customer === "4711" && kept[1].detail.customer === "4712" && !kept[1].target.customer, JSON.stringify(kept.map((n) => [n.target, n.detail])));

  // A window without a login.
  const none = await open(Q);
  await none.locator("#pw").fill("not-the-password", { timeout: 60000 });
  await none.locator("#pw").press("Enter");
  await until("the refusal", async () => (await says(none)).includes("Wrong password, try again"), 60000);
  await leave(none);
  await gone(() => windowOf(Q));
  await sleep(4000);
  check("a wrong password, no login: no question", !noteOf(Q));

  // ---- 3: started with --connect, so the session window is the program's last one. The relay is slow with the
  // question whether it takes notes: the session does not wait for that.
  await T.stop();
  let asked = 0;
  relay.before = async (q) => { if (q.url === "/api/team/me") asked++, await sleep(8000); };
  await T.start(`--connect ${H.id} --password-env E2E_PW`, { E2E_PW: await H.password() });
  await seesPicture(T.p, "session 3 (--connect) shows a picture");
  await sleep(5000);
  const last = await ends(H, () => leave(T.p));
  check("the last window, a slow relay: the computer shows the end at once, no note window yet", last < 3000 && !noteOf(H), `${last} ms`);
  const t3 = Date.now(), n3 = await until("note window 3", async () => (await T.attach(), noteOf(H)), 25000);
  check("the program stayed for the note", true, `asked ${asked} times, ${Date.now() - t3} ms`);
  relay.before = async () => {};
  await until("its form", async () => (await says(n3)).includes("has ended"));
  check("nothing else is in use: the note window has the focus", await until("the focus", () => focused(n3), 5000).catch(() => false) && !await quiet(n3));
  await button(n3, "Close without a note");
  check("closed without a note: the program ends by itself", await until("the end", async () => !(await T.runs()), 20000).then(() => true, () => false));

  // ---- Tether Manage: the log, then the report.
  await m.p.evaluate(() => {
    const real = window.fetch; // `invoke` itself is read-only; no dialog on the hidden desktop
    window.fetch = (u, o) => (/dialog(%7C|\|)save/i.test(String(u)) ? Promise.resolve(new Response(JSON.stringify(window.__file), { headers: { "content-type": "application/json", "tauri-response": "ok" } })) : real(u, o));
  });
  await m.p.getByRole("button", { name: "Sessions" }).click();
  const all = await until("the records", async () => {
    const r = (await m.ipc("audit_all", { since: now() - 3600, limit: 5000 })).events.filter((e) => e.id === H.id || e.id === Q.id);
    return r.filter((e) => e.action === "disconnect" && e.session_id !== "0").length >= 6 && r;
  }, 60000, 1000).catch((e) => (check("the log is complete", false, e.message), []));
  check("the log names the technician and both kinds of connection", all.filter((e) => e.action === "login").every((e) => e.peer_id === T.id) && ["remote", "file_transfer"].every((k) => all.some((e) => e.conn_type === k)));
  check("the log names the files", all.some((e) => e.action === "receive" && e.path === join(dir, "host", "upload.bin")) && all.some((e) => e.action === "send" && e.path === join(dir, "host", "download.bin")));
  check("each record once", new Set(all.map((e) => e.nonce)).size === all.length, `${all.length}`);
  await m.p.getByRole("button", { name: "Refresh" }).first().click().catch(() => {});
  await until("its rows", async () => (await m.p.getByTestId("session-row").count()) >= 8, 30000).catch(() => {});
  check("Sessions lists them", (await m.p.getByTestId("session-row").allInnerTexts()).some((t) => t.includes(H.id) && t.includes("upload.bin")));

  await m.p.getByRole("radio", { name: "Monthly report" }).click();
  let r = await report(m, "4711");
  const [a, b] = r.csv;
  if (process.env.SHOTS) await m.p.screenshot({ path: join(process.env.SHOTS, "report-4711.png") });
  check("4711: its two sessions, the one with the note and the one without", r.csv.length === 2 && a.computer === H.id && a.ticket === "INC-4711" && a.outcome === "Solved" && a.note_author === "Anna Berg" && a.note.startsWith("Drucker geht wieder") && b.computer === H.id && !b.ticket && !b.note, JSON.stringify(r.csv));
  const first = all.filter((e) => e.session_id === number), t = first.map((e) => e.ts);
  const whole = Math.max(...t) - Math.min(...first.filter((e) => e.action === "login").map((e) => e.ts));
  check("4711: the breaks do not count, the file transfer beside it neither twice", +a.duration_s >= whole / 2 && +a.duration_s <= whole - 2 && !a.duration_is_minimum, `${a.duration_s} of ${whole} s`);
  const alone = all.filter((e) => e.id === H.id && e.session_id !== number && e.session_id !== "0"), of = (x) => alone.find((e) => e.action === x)?.ts;
  check("4711: the time of the third session", +b.duration_s === of("disconnect") - of("login"), `${b.duration_s} s`);
  check("4711: the CSV says the same as the screen, nothing is missing", same(r) && !r.alarm.length && r.summary.startsWith("2 sessions, ") && r.summary.includes("1 without a note"), `${r.summary} ${r.alarm} ${JSON.stringify(r.rows)}`);
  r = await report(m, "4712");
  check("4712: the one session, its customer as typed", r.csv.length === 1 && r.csv[0].computer === Q.id && r.csv[0].ticket === "INC-4712" && r.csv[0].outcome === "Follow-up needed" && r.csv[0].customer_typed === "4712" && +r.csv[0].duration_s > 0, JSON.stringify(r.csv));
  check("4712: the CSV says the same as the screen, nothing is missing", same(r) && !r.alarm.length && r.summary.includes("0 without a note"), `${r.summary} ${r.alarm} ${JSON.stringify(r.rows)}`);
  const everything = await report(m, "*");
  check("all customers: three sessions", everything.csv.length === 3 && same(everything), `${everything.summary} ${JSON.stringify(everything.rows)}`);

  // ---- Later: the forgotten note, from the organisation log; one of the same person replaces an earlier one.
  await T.start();
  await until("Tether online", async () => (await T.ipc("status")).status === 1, 90000, 500);
  const mine = (await T.ipc("team_audit", { device: H.id, since: now() - 3600 })).rows.find((x) => x.action === "login");
  check("the organisation log has the session number and the own ID", mine.session_id === alone[0].session_id && mine.peer_id === T.id);
  for (const ticket of ["INC-1", "INC-2"]) {
    await T.ipc("note_open", { peer: H.id, session: mine.session_id, name: "PC-1" });
    const n = await until("the note window", () => noteOf(H));
    await n.getByLabel("Ticket number").fill(ticket);
    check(`${ticket}: says that it replaces an earlier one`, (await says(n)).includes("Replaces your earlier note for this session."));
    await n.getByRole("button", { name: "Save", exact: true }).click();
    await gone(() => noteOf(H));
  }
  r = await report(m, "4711");
  check("the report has the newest one", r.csv.length === 2 && r.csv[1].ticket === "INC-2" && r.summary.includes("0 without a note") && same(r), JSON.stringify([r.csv[1], r.rows]));

  // ---- A note window comes while the technician works in another session.
  const four = await open(H);
  await typePassword(four, H);
  await seesPicture(four, "session 4 shows a picture");
  await T.ipc("open_session", { peer: Q.id });
  const five = await until("the second window", () => windowOf(Q));
  await typePassword(five, Q);
  await seesPicture(five, "session 5 shows a picture");
  await T.call(five, "plugin:window|set_focus");
  await until("its focus", () => focused(five), 10000);
  await ends(H, () => leave(four));
  const n4 = await until("the note window", () => noteOf(H), 20000);
  await until("its form", async () => (await says(n4)).includes("has ended"));
  await sleep(2000);
  // On the hidden desktop no new window takes the focus from another, so the program's own decision is checked too.
  const has = [await T.call(n4, "plugin:window|is_visible"), await focused(n4), await focused(five), await quiet(n4)];
  check("the note window is there and leaves the focus to the session in use", has.join() === "true,false,true,true", has.join());
  await button(n4, "Close without a note");
  await gone(() => noteOf(H));

  // ---- The policy is switched off while a session runs.
  const policy = async (serial, value) => {
    await putPolicy(serial, { "permission.file-transfer": { state: "on" }, "session.note": { state: "locked", value } });
    await until("the policy", async () => (await T.ipc("policy_refresh")).serial === serial);
  };
  await policy(3, "N");
  await ends(Q, () => leave(five));
  await sleep(4000);
  check("the policy is off: no question", !noteOf(Q));
  await policy(4, "Y");

  // ---- Quit from the tray with a session and a note window open.
  await open(Q);
  await typePassword(windowOf(Q), Q);
  await seesPicture(windowOf(Q), "session 6 shows a picture");
  await T.ipc("note_open", { peer: H.id, session: mine.session_id, name: "PC-1" });
  await (await until("the note window", () => noteOf(H))).getByLabel("Ticket number").fill("INC-9");
  const quit = await ends(Q, () => T.quit());
  check("Quit from the tray: the computer shows the end, the program is gone, nothing was saved", (await until("the end", async () => !(await T.runs()), 20000).then(() => true, () => false)) && !(await notes()).some((n) => n.detail.reference === "INC-9"), `${quit} ms with the time the test needs`);
  await T.stop(); // its browser
  await T.start();
  await until("Tether online", async () => (await T.ipc("status")).status === 1, 90000, 500);

  // ---- The connection is away when the window closes.
  await open(H);
  await typePassword(windowOf(H), H);
  await seesPicture(windowOf(H), "session 7 shows a picture");
  await H.stop();
  await until("the reconnecting", async () => /[Rr]econnect/.test(await says(windowOf(H))), 90000);
  const t4 = Date.now();
  await leave(windowOf(H));
  check("closed while reconnecting: the window goes at once", (await gone(() => windowOf(H))) && Date.now() - t4 < 3000, `${Date.now() - t4} ms`);
  check("and asks for a note", !!(await until("the note window", () => noteOf(H), 20000).catch(() => null)));
  await button(noteOf(H), "Close without a note");
  await gone(() => noteOf(H));

  // ---- A relay that takes no notes: a program without another window ends.
  await T.stop();
  relay.before = async (q, r) => { if (q.url === "/api/team/me") await sleep(3000), r.writeHead(200).end('{"name":"Anna Berg","write":true,"audit":true}'); };
  await T.start(`--connect ${Q.id} --password-env E2E_PW`, { E2E_PW: await Q.password() });
  await seesPicture(T.p, "session 8 (--connect, a relay before 1.0) shows a picture");
  await leave(T.p);
  let window5 = false;
  const ended = await until("the end", async () => (await T.attach().catch(() => {}), (window5 ||= !!noteOf(Q)), !(await T.runs())), 20000, 100).then(() => true, () => false);
  check("a relay without notes: no window, and the program ends", ended && !window5);
}

await test(main);
