// Access list (docs/management.md, "Who may connect to which computer") on an installed Windows service in the test VM,
// before "Only listed staff" is recommended to anybody. Computers: the service, group "servers", and a second Tether on
// this PC's hidden desktop, group "office". Proven at the service: nothing changes without a list; "accept"; "required",
// each over LAN, WebRTC and the relay; the area, also with the right password; at the logon screen with nobody signed in;
// a removed technician loses session and files and gets back in by no way; an older program without a proof; a damaged
// access.json stays strict. access-e2e.mjs has the rest (TetherQS, a list the relay hides).
//   node e2e/vm-access-e2e.mjs
// Env: NEW_SETUP (Tether_x.y.z_x64-setup.exe) and TECH_EXE (its tether.exe), debug builds, KEYS, TEST_INDEX, BIN as for
// invite-real-e2e.mjs; OLD_TECH: a tether.exe before 1.0 made with the same keys; START_STATE as for vm-service-e2e.mjs.
// VM and relay: see vm-programs.mjs. Takes about 30 minutes: computers ask the relay once a minute.
import { generateKeyPairSync, randomUUID } from "node:crypto";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { adminCall, app, call, check, close, getsIn, installHost, inVm, ip, keyOf, nobodySignedIn, noListener, only, open, pagesOf, picture, policy, prepareHost, pub, put, PW, relay, restartService, run, says, sleep, startRelay, test, toLogonScreen, until, viaOk, WAYS, work } from "./vm-programs.mjs";

const { NEW_SETUP, TECH_EXE, OLD_TECH, KEYS, TEST_INDEX } = process.env;
if (![NEW_SETUP, TECH_EXE, OLD_TECH, TEST_INDEX].every(Boolean)) throw new Error("NEW_SETUP, TECH_EXE, OLD_TECH and TEST_INDEX are needed");
let serial = 0;
/** What Tether Manage does: signs and publishes the next list; the technician's app has it at once. */
async function publish(mode, staff) {
  writeFileSync(join(work, "draft.json"), JSON.stringify({ serial: ++serial, issued_at: 1, org: "Example IT", staff, rules: [{ profile: "technician", groups: ["*"], mode }] }));
  await put("/api/admin/access", (await run(TEST_INDEX, ["access", KEYS, join(work, "draft.json")])).stdout.trim());
}
/** What the hosting process of a computer reports about the list. */
const report = async (c) => (await (await adminCall("GET", "/api/admin/devices")).json()).find((d) => d.id === c.id)?.access;
const reported = (h, mode, n = serial) => until(`the report of ${h.kind}`, async () => { const a = await report(h); return a?.serial === n && a.mode === mode; }, 200000, 2000);
const REFUSED = "This computer accepts only listed staff of its organisation.", ENDED = "The session was ended because your access to this computer is not allowed any more.";
const around = (x) => x.slice(Math.max(0, x.indexOf(REFUSED))).slice(0, 240);
/** Refused with the organisation's words although the saved password is right; nobody at the computer is asked. */
async function isRefused(t, host, what, { way, conn } = {}) {
  if (host.closeWindows) await host.closeWindows();
  const n = t.ways().length, s = await open(t, host, conn);
  const said = await until("the refusal", async () => { const x = await says(s); return x.includes(REFUSED) && x; }, 60000).catch(() => says(s));
  await sleep(2000);
  const via = t.ways().slice(n).at(-1), asked = await host.cards(), now = await says(s);
  check(what, said.includes(REFUSED) && !(await picture(s)) && !(await s.locator("#pw, input[type=password]").count()) && !asked && viaOk(via, way) && (!t.print || now.includes(t.print)), `by ${via}; cards ${asked}; ${around(now)}`);
  await close(t);
}
/** A card at the computer, no picture before Accept, one after it. */
async function needsAccept(t, host, what, words) {
  if (host.closeWindows) await host.closeWindows();
  const s = await open(t, host), card = await until("the card", () => host.card(), 60000, 500);
  const text = await says(card);
  await sleep(4000);
  const before = await picture(s);
  await card.getByRole("button", { name: "Accept", exact: true }).click();
  const got = await until("the picture", () => picture(s), 60000).catch((e) => e.message);
  check(what, words(text) && !before && /^\d+x\d+/.test(got), `${text.slice(0, 260)} -> ${got}`);
  await close(t);
}
async function main() {
  await startRelay();
  const office = randomUUID();
  await policy(1, { [office]: "office" });
  const H = await app(TECH_EXE, "office", { TETHER_DEV_PASSWORD: PW }, office);
  const T = await app(TECH_EXE, "tech"), O = await app(OLD_TECH, "old");
  await noListener();
  await prepareHost();
  const V = { kind: "the service", ...(await installHost()) };
  V.closeWindows = () => inVm("Close-Windows");
  V.cards = async () => Number(await inVm("@(Get-Tether '--cm').Count"));
  let vb;
  V.card = async () => {
    await vb?.close().catch(() => {});
    vb = await chromium.connectOverCDP(`http://${ip}:9237`, { timeout: 5000 });
    const p = pagesOf(vb).find((x) => x.url().includes("/cm"));
    return p && (await p.getByRole("button", { name: "Accept", exact: true }).isVisible()) && p;
  };
  const cm = () => pagesOf(H.b).find((p) => p.url().includes("/cm"));
  H.kind = "the office PC";
  H.cards = async () => (cm() ? (await call(cm(), "cm_clients")).filter((c) => !c.disconnected).length : 0);
  H.card = async () => cm() && (await cm().getByRole("button", { name: "Accept", exact: true }).isVisible()) && cm();
  await policy(2, { [V.uuid]: "servers", [H.uuid]: "office" });
  const { key, fingerprint } = await T.ipc("team_identity");
  T.print = fingerprint;
  const anna = (...scope) => ({ key, name: "Anna Berg", scope });
  const spare = { key: pub(generateKeyPairSync("ed25519").privateKey), name: "Spare PC", scope: ["*"] };
  const list = async (mode, ...staff) => {
    await publish(mode, [...staff, spare]);
    await T.ipc("policy_refresh");
    await Promise.all([reported(V, mode), reported(H, mode)]);
  };

  console.log("--- no list");
  await only("LAN");
  await getsIn(T, V, "no list: the password opens a session with the service", { first: true, way: "LAN" });
  await getsIn(T, H, "no list: and with the office PC", { first: true });
  await getsIn(O, V, "no list: also from the older program", { first: true });
  await getsIn(O, H, "no list: and from there with the office PC", { first: true });
  check("no list: neither reports one", !(await report(V)) && !(await report(H)));

  console.log("--- off");
  await list("off", anna("servers"));
  await getsIn(O, V, "off: the older program works as before");
  await getsIn(T, H, "off: so does a technician outside the area");

  console.log("--- accept");
  await list("accept", anna("servers"));
  for (const way of Object.keys(WAYS)) {
    await only(way);
    await getsIn(T, V, `accept, ${way}: listed for its group, the password alone is enough`, { way });
  }
  await only("LAN");
  await needsAccept(T, H, "accept: outside the area the right password is not enough, the card names the person and says so", (x) => x.includes("Verified: Anna Berg, Example IT") && x.includes("This computer is not in this person's area."));
  await needsAccept(O, V, "accept: nor is it from the older program, whose card says nothing of verified", (x) => !x.includes("Verified"));

  console.log("--- required");
  await list("required", anna("serv*"));
  for (const way of Object.keys(WAYS)) {
    await only(way);
    await getsIn(T, V, `required, ${way}: listed for its group gets in`, { way });
    await isRefused(O, V, `required, ${way}: the older program does not, with the right password`, { way });
  }
  await isRefused(T, H, "required: listed for another group does not get into the office PC");
  await isRefused(O, H, "required: nor does the older program");
  await list("required", anna("office"));
  await getsIn(T, H, "required, the other way round: now the office PC lets in");
  for (const way of Object.keys(WAYS)) {
    await only(way);
    await isRefused(T, V, `required, ${way}: and the service refuses`, { way });
  }
  await only("LAN");

  console.log("--- removed");
  for (const way of Object.keys(WAYS)) {
    await list("required", anna("*"));
    await only(way);
    const s = await getsIn(T, V, `(a session by ${way})`, { way, keep: true });
    const f = await open(T, V, "file-transfer", keyOf(s));
    const folder = await until("the files of the service", async () => (await says(f)).match(/C:\\Users\\customer/)?.[0], 60000).catch(() => says(f));
    check("(and a file transfer from it)", folder === "C:\\Users\\customer", folder);
    await publish("required", [spare]); // not refreshed here: her app does not know yet
    const t = Date.now();
    const over = (p) => until("the end", async () => (await says(p)).includes(ENDED), 100000).then(() => Math.round((Date.now() - t) / 1000), () => null);
    const [a, b] = await Promise.all([over(s), over(f)]);
    check(`removed, ${way}: session and file transfer end within the next minute's check`, a !== null && b !== null && a <= 75 && b <= 75 && !(await says(s)).includes("Try again"), `${a} s and ${b} s after publishing; ${await says(f)}`);
    await call(s, "session_reconnect", { key: keyOf(s), forceRelay: false });
    const again = await until("the refusal", async () => { const x = await says(s); return x.includes(REFUSED) && x; }, 60000).catch(() => says(s));
    check(`removed, ${way}: reconnecting is refused`, again.includes(REFUSED), around(again));
    await call(f, "session_reconnect", { key: keyOf(f), forceRelay: false });
    const files = await until("the refusal", async () => { const x = await says(f); return x.includes(REFUSED) && x; }, 60000).catch(() => says(f));
    check(`removed, ${way}: also the file transfer's`, files.includes(REFUSED), around(files));
    await close(T);
    await isRefused(T, V, `removed, ${way}: a new session with the saved password`, { way });
    await isRefused(T, V, `removed, ${way}: new file transfer with it`, { way, conn: "file-transfer" });
  }
  await only("LAN");
  await reported(H, "required");

  console.log("--- logon screen");
  await toLogonScreen(T, V);
  await reported(V, "required");
  await isRefused(T, V, "logon screen: not listed, refused with the right password");
  await isRefused(O, V, "logon screen: the older program too");
  await list("required", anna("servers"));
  await getsIn(T, V, "logon screen: listed gets in");
  await list("required", anna("office"));
  await isRefused(T, V, "logon screen: outside the area is refused");
  check("logon screen: still nobody signed in at the end", await nobodySignedIn());

  console.log("--- damaged access.json");
  await list("required", anna("servers"));
  relay.hidden = true;
  await restartService("Set-Content \"$config\\access.json\" 'damaged'");
  const kept = await until("the report", async () => { const a = await report(V); return a?.serial === 0 && a; }, 200000, 2000).catch(() => report(V));
  check('damaged list, hidden by the relay, after a restart: "required" stays, with nobody listed', kept?.serial === 0 && kept.mode === "required", JSON.stringify(kept));
  await isRefused(O, V, "damaged list: the right password alone is refused");
  await getsIn(T, V, "damaged list: a listed technician brings the list along and gets in");
  const stored = async () => { const s = await inVm('Get-Content "$config\\access.json" -Raw'); return JSON.parse(Buffer.from(JSON.parse(s).payload, "base64")).serial; };
  check("damaged list: it is stored again", (await stored()) === serial);
  await restartService("Set-Content \"$config\\access.json\" 'damaged'");
  relay.hidden = false;
  await reported(V, "required");
  check("damaged list: the relay's is stored too", (await stored()) === serial);
}

await test(main);
