// Changed key of a known computer (docs/encryption.md, section 7) with the real programs: Tether and TetherQS as
// computers, over the relay only. A computer that only starts again never stops the technician; one that lost its
// configuration does, in a new session, a file transfer and a session that was open, until the first line of its
// own fingerprint is typed. Everything on this PC, see real-programs.mjs. Takes about 5 minutes.
//   node e2e/key-change-e2e.mjs
// Env: as there; OLD_TECH (optional): a tether.exe before 1.0 made with the same keys, which the computer has first and
// is then updated from.
import { copyFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { check, closeSession, linux, open, picture, run, says, session, setUp, sleep, T, test, typePassword, until, work, wsl } from "./real-programs.mjs";

const { OLD_TECH, TECH_EXE } = process.env;
const STOPPED = "The key of this computer has changed";
const field = (s) => s.getByLabel("First line of the fingerprint (16 characters)");
const plain = (fp) => fp.replaceAll(" ", "");
/** What the technician's app keeps about a computer. */
const kept = (h) => {
  const f = join(T.config, "peers", `${h.id}.toml`);
  return existsSync(f) ? readFileSync(f, "utf8") : "";
};
const knownKey = (h) => /^host_key = ['"]([0-9a-f]*)/m.exec(kept(h))?.[1] ?? "";
/** What the computer reported to the relay about connections: connect, login, disconnect. */
const records = async (h) =>
  (await run("wsl", wsl(`cat ${linux}/www/audit/*.jsonl`))).stdout.split("\n").filter(Boolean).map((l) => JSON.parse(l)).filter((r) => r.id === h.id).map((r) => r.action);
const fingerprint = (h) => until(`${h.kind} to be ready`, async () => (await h.ipc(h.kind === "Tether" ? "status" : "state")).status === 1 && h.ownFingerprint(), 90000, 500);
const seesPicture = (s) => until("the picture", () => picture(s), 60000).catch((e) => e.message);
/** Connections the computer showed as open since `stops` began or its key changed. */
const seen = [];
const isPicture = (v) => /^\d+x\d+/.test(v);

/** Its configuration was deleted: the same ID (as derived from the network card), a new key. */
async function newKey(h) {
  const before = await fingerprint(h);
  await h.stop();
  seen.length = 0; // the session of the old key was open until here
  writeFileSync(h.file, `id = '${h.id}'\n`);
  await h.start();
  const now = await fingerprint(h);
  check(`${h.kind}: the same ID with another key`, now !== before);
  return { before, now };
}
/** `connect` ends at the form, and the computer saw no login. */
async function stops(h, what, connect) {
  const file = kept(h), old = await records(h);
  seen.length = 0;
  const watch = setInterval(() => h.clients().then((c) => seen.push(...c.filter((x) => !x.disconnected)), () => {}), 200);
  const s = await connect();
  const shown = await until("the form", () => field(s).isVisible(), 120000).then(() => true, () => false);
  await sleep(4000);
  clearInterval(watch);
  const text = await says(s);
  check(`${h.kind}: ${what}: stopped, no "Try again"`, shown && text.includes(STOPPED) && !/Try again|Reconnect/.test(text), shown ? "" : text.replace(/\s+/g, " ").slice(-200));
  check(`${h.kind}: ${what}: the received fingerprint is not shown`, !plain(text).includes(plain(await h.ownFingerprint()).slice(0, 16)));
  const news = await until("its records", async () => { const n = (await records(h)).slice(old.length); return n.includes("disconnect") && n; }, 30000, 1000).catch(() => []);
  check(`${h.kind}: ${what}: nobody is asked, no login`, !seen.length && news.includes("connect") && !news.includes("login"), [...news, ...seen.map((c) => JSON.stringify(c))].join(" ").slice(0, 400));
  check(`${h.kind}: ${what}: the known key and the saved password stay`, kept(h) === file);
  return s;
}
async function typeLine(s, line) {
  await field(s).fill(line);
  await field(s).press("Enter");
}

async function main() {
  const { H, Q } = await setUp(OLD_TECH);
  H.ownFingerprint = () => H.ipc("device_fingerprint");
  Q.ownFingerprint = async () => {
    if (!(await Q.p.getByTestId("fingerprint").count())) await Q.p.getByRole("button", { name: "Help", exact: true }).click();
    const v = await Q.p.getByTestId("fingerprint").textContent({ timeout: 2000 });
    await Q.p.getByRole("button", { name: "Back", exact: true }).click();
    return v;
  };

  // A computer with a saved password.
  let s = await open(H);
  await s.locator("#pw").waitFor({ timeout: 60000 });
  check("Tether: the key is remembered before a password is sent", knownKey(H) === plain(await fingerprint(H)));
  await s.getByRole("checkbox").check();
  await typePassword(s, H);
  let pic = await seesPicture(s);
  check("Tether: the first login keeps the key", isPicture(pic) && knownKey(H) === plain(await fingerprint(H)), pic);
  await closeSession();
  s = await open(H);
  pic = await seesPicture(s);
  check("Tether: the saved password logs in", isPicture(pic) && !(await s.locator("#pw").count()), pic);
  // Only started again: no stop.
  const version = async () => (await H.ipc("status")).version;
  const was = [await fingerprint(H), await version()];
  await H.stop();
  if (OLD_TECH) copyFileSync(TECH_EXE, join(work, "host.exe"));
  await H.start();
  check(`Tether: ${OLD_TECH ? "updated" : "started again"}, the same key`, (await fingerprint(H)) === was[0], `${was[1]} -> ${await version()}`);
  const back = await until("the session to come back", async () => (await H.clients()).some((c) => c.authorized), 90000).then(() => true, () => false);
  check("Tether: the open session comes back without a stop", back && !(await field(s).count()), back ? "" : (await says(s)).replace(/\s+/g, " ").slice(-200));

  // Another key while the session is open, then in new windows.
  let key;
  await stops(H, "a session open during the change", async () => ((key = await newKey(H)), s));
  await closeSession();
  await stops(H, "a file transfer", async () => (await T.ipc("open_session", { peer: H.id, conn: "file-transfer" }), until("the file window", session)));
  await closeSession();
  s = await stops(H, "a new session", () => open(H));
  await typeLine(s, key.before.slice(0, 19));
  check("Tether: the line of the old key is refused", await until("the refusal", async () => (await says(s)).includes("This does not match the computer that answered.")).then(() => true, () => false));
  await typeLine(s, key.now.slice(0, 19).toUpperCase());
  await typePassword(s, H); // its configuration is new, so the saved password does not fit any more
  pic = await seesPicture(s);
  check("Tether: the line it shows lets it in", isPicture(pic) && knownKey(H) === plain(key.now), pic);
  await closeSession();
  s = await open(H);
  await s.locator("#pw").waitFor({ timeout: 60000 }).catch(() => {});
  check("Tether: the next connection asks for no line", (await s.locator("#pw").count()) + ((await picture(s)) ? 1 : 0) > 0 && !(await field(s).count()));
  await closeSession();

  // TetherQS: the line is read out from Help.
  s = await open(Q);
  await typePassword(s, Q);
  pic = await seesPicture(s);
  check("TetherQS: the first login remembers the key", isPicture(pic) && knownKey(Q) === plain(await fingerprint(Q)), pic);
  await closeSession();
  await Q.stop();
  await Q.start();
  await fingerprint(Q);
  s = await open(Q);
  await typePassword(s, Q);
  pic = await seesPicture(s);
  check("TetherQS: started again with its key, no stop", isPicture(pic), pic);
  await closeSession();
  key = await newKey(Q);
  s = await stops(Q, "a new session", () => open(Q));
  await typeLine(s, key.now.slice(0, 19));
  await typePassword(s, Q);
  pic = await seesPicture(s);
  check("TetherQS: the line from Help lets it in", isPicture(pic) && knownKey(Q) === plain(key.now), pic);
  await closeSession();
}

await test(main);
