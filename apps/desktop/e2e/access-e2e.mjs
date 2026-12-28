// Access list (docs/management.md, "Who may connect to which computer") with the real programs, everything on this
// PC: tether-api, hbbs and hbbr in WSL behind a small stand-in for Caddy, and debug builds: Tether as the technician,
// a second Tether and a TetherQS as computers. Signed with test keys. Nothing opens on the screen (hidden
// desktop, driven over DevTools); a test policy switches off clipboard, files, mouse, keyboard and direct
// connections. TetherQS runs once per Windows session: close your own first. Takes about 8 minutes, as the computers
// ask the relay once a minute.
//   node e2e/access-e2e.mjs
// Env: QS_EXE, TECH_EXE, KEYS, TEST_INDEX, BIN as for invite-real-e2e.mjs.
import { generateKeyPairSync } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { adminCall, check, closeSession, open, picture, pub, put, relay, run, says, session, setUp, sleep, T, test, typePassword, until, work } from "./real-programs.mjs";

const { KEYS, TEST_INDEX } = process.env;
let serial = 0;
/** What Tether Manage does: signs and publishes the next list. */
async function publish(mode, staff) {
  const rules = ["technician", "customer"].map((profile) => ({ profile, groups: ["*"], mode }));
  writeFileSync(join(work, "draft.json"), JSON.stringify({ serial: ++serial, issued_at: 1, org: "Example IT", staff, rules }));
  await put("/api/admin/access", (await run(TEST_INDEX, ["access", KEYS, join(work, "draft.json")])).stdout.trim());
}
/** What the hosting process of a computer reports about the list. */
const report = async (c) => (await (await adminCall("GET", "/api/admin/devices")).json()).find((d) => d.id === c.id)?.access;
/** Connects with the password; answers the picture and the computer's own entry for the caller. */
async function byPassword(host, what) {
  const s = await open(host);
  await typePassword(s, host);
  const pic = await until("the picture", () => picture(s), 60000).catch((e) => e.message);
  // Tether starts its connection window for the first session; the picture can be here before it.
  const c = await until("the computer's entry", async () => (await host.clients())[0], 15000).catch(() => undefined);
  check(`${host.kind}: ${what}`, /^\d+x\d+/.test(pic) && c?.authorized === true, pic);
  return c;
}
const REFUSED = "This computer accepts only listed staff of its organisation.", ENDED = "The session was ended because your access to this computer is not allowed any more.";

async function main() {
  const { H, Q } = await setUp();
  const { key, fingerprint, access } = await T.ipc("team_identity");
  const anna = { key, name: "Anna Berg", scope: ["*"] };
  const spare = { key: pub(generateKeyPairSync("ed25519").privateKey), name: "Spare PC", scope: ["*"] };
  const hosts = [Q, H];
  const reported = (h, mode) => until(`the report of ${h.kind}`, async () => { const a = await report(h); return a?.serial === serial && a.mode === mode; }, 200000, 2000).then(() => true, (e) => (console.log(e.message), false));

  // No list.
  for (const h of hosts) {
    const c = await byPassword(h, "without a list the password opens a session, nobody is called verified");
    check(`${h.kind}: no claim about the caller`, c && !c.verified);
    await closeSession();
  }
  check("without a list nothing is reported or shown", access === null && !(await report(Q)) && !(await report(H)));

  // Listed, only listed staff.
  await publish("required", [anna, spare]);
  await T.ipc("policy_refresh");
  check("the technician's app knows its area", JSON.stringify((await T.ipc("team_identity")).access) === '{"org":"Example IT","scope":["*"],"terminal":false}');
  for (const h of hosts) {
    check(`${h.kind} reports the list and "required"`, await reported(h, "required"));
    const c = await byPassword(h, "a listed technician gets in with the password");
    check(`${h.kind}: shown as verified`, c?.name === "Anna Berg" && c.verified?.name === "Anna Berg" && c.verified.org === "Example IT" && c.verified.in_area === true, JSON.stringify(c?.verified));
    // Removed while the session runs.
    const s = session(), t = Date.now();
    await publish("required", [spare]);
    const ended = await until("the end of the session", async () => (await says(s)).includes(ENDED), 100000).then(() => true, () => false);
    check(`${h.kind}: a removed technician loses the running session`, ended && !(await says(s)).includes("Try again"), `${Math.round((Date.now() - t) / 1000)} s after publishing`);
    await until("no connection", async () => !(await h.clients()).some((x) => x.authorized), 20000).catch(() => {});
    await closeSession();
    // And does not come back.
    await T.ipc("policy_refresh");
    const seen = [], s2 = await open(h), watch = setInterval(() => h.clients().then((cs) => seen.push(...cs.filter((x) => x.peer_id === T.id && !x.disconnected)), () => {}), 200);
    const said = await until("the refusal", async () => (await says(s2)).includes(REFUSED) && says(s2), 60000).catch(() => says(s2));
    await sleep(2000);
    clearInterval(watch);
    check(`${h.kind}: then refused before any password, with the fingerprint to pass on`, said.includes(REFUSED) && (await says(s2)).includes(fingerprint) && !(await s2.locator("#pw").count()), said.replace(/\s+/g, " ").slice(-260));
    check(`${h.kind}: nobody at the computer is asked`, seen.length === 0, JSON.stringify(seen[0] ?? ""));
    await closeSession();
    await publish("required", [anna, spare]);
    await T.ipc("policy_refresh");
  }

  // Others need a click; this computer is not in her area.
  await publish("accept", [{ ...anna, scope: ["other*"] }, spare]);
  check('TetherQS reports "accept"', await reported(Q, "accept"));
  let s = await open(Q);
  const card = await until("the card", () => Q.p.getByTestId("qs-request-text").innerText({ timeout: 1000 }), 60000).catch((e) => e.message);
  check("outside the area: the card names the person and says so", card.includes("Verified: Anna Berg, Example IT") && card.includes("This computer is not in this person's area."), card.replace(/\n/g, " "));
  await sleep(4000);
  check("outside the area: no picture before Accept", !(await picture(s)) && (await Q.clients())[0]?.authorized === false);
  await Q.p.getByRole("button", { name: "Accept", exact: true }).click();
  const pic = await until("the picture", () => picture(s), 60000).catch((e) => e.message);
  check("after Accept the picture arrives", /^\d+x\d+/.test(pic), pic);
  await closeSession();

  // The relay hides the next list from TetherQS; the technician brings it.
  relay.hides = (q) => q.url === "/api/access" && /TetherQS/.test(q.headers["user-agent"]);
  await publish("required", [anna]);
  await T.ipc("policy_refresh");
  await sleep(65000);
  const before = await report(Q);
  await byPassword(Q, "a list hidden by the relay comes with the technician");
  const stored = JSON.parse(Buffer.from(JSON.parse(readFileSync(join(Q.config, "access.json"), "utf8")).payload, "base64"));
  check("TetherQS keeps that list", before.serial === serial - 1 && stored.serial === serial && stored.rules[1].mode === "required", `${before.serial} -> ${stored.serial}`);
  await closeSession();
}

await test(main);
