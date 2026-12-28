// Another monitor in a second window (src-tauri/src/second.rs) with the real programs, everything on this PC, see
// real-programs.mjs. This PC may have one monitor: TETHER_DEV_SECOND_MONITOR makes the technician's debug build list
// the last one once more. The computer refuses that number (its log says so, which shows what was asked for), so the second
// window stays without a picture; everything else is real. Pictures from two monitors: docs/performance.md. Takes 4 minutes.
//   node e2e/two-windows-e2e.mjs
// Env: as in real-programs.mjs; TECH_EXE has to write log files, which a debug build only does when it is made with
// `npx tauri build --debug … -- --config profile.dev.package.hbb_common.debug-assertions=false`.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { check, open, picture, put, putPolicy, relayGap, says, setUp, signed, sleep, T, test, typePassword, until } from "./real-programs.mjs";

process.env.TETHER_DEV_SECOND_MONITOR = "1";
const second = () => T.pages().find((p) => /\/session\/[0-9a-f]+\/2/.test(p.url()));
const first = () => T.pages().find((p) => /\/session\/[0-9a-f]+\?.*conn=default/.test(p.url()));
const terminal = () => T.pages().find((p) => p.url().includes("conn=terminal"));
const note = () => T.pages().filter((p) => p.url().includes("/note?")).length;
const focused = (p) => T.call(p, "plugin:window|is_focused");
const button = (p, name) => p.evaluate((n) => [...document.querySelectorAll("button")].find((b) => b.ariaLabel === n).click(), name);
const WAIT = "No picture at the moment", READY = "Waiting for the first image";
const live = () => until("the second window at work", async () => (await says(second())).includes(READY), 60000);
/** How often the computer was asked for a monitor it does not have: once with every list of two. */
const asked = (host) => {
  const read = (dir) => readdirSync(dir, { withFileTypes: true }).map((f) => (f.isDirectory() ? read(join(dir, f.name)) : f.name.endsWith(".log") ? readFileSync(join(dir, f.name), "utf8") : "")).join("\n");
  return read(join(host.config, "..", "log")).split("\n").filter((l) => l.includes("Ignore 1 invalid Monitor indices")).length;
};
const more = (host, than) => until("a list of two monitors at the computer", () => asked(host) > than, 20000).then(() => true, () => false);

await test(async () => {
  const { H } = await setUp();
  const { key } = await T.ipc("team_identity");
  await put("/api/admin/team", JSON.stringify({ team: signed({ serial: 1, members: [{ name: "Anna Berg", key, write: true, audit: true, sbom: true, agent: true, customers: ["*"] }] }) }));
  await putPolicy(2, { "session.note": { state: "locked", value: "Y" } });
  await until("the policy", async () => (await T.ipc("policy_refresh")).serial === 2 && (await H.ipc("policy_refresh")).serial === 2);

  const one = await open(H);
  await typePassword(one, H);
  await until("the picture", () => picture(one), 90000);
  const id = /session\/([0-9a-f]{32})/.exec(one.url())[1];
  const show = async () => {
    const n = asked(H);
    await button(one, "Show display 2 in a second window");
    await until("the second window", second);
    await live();
    return more(H, n);
  };
  const clients = async () => (await H.clients()).filter((c) => c.authorized && !c.disconnected).length;

  check("the button opens a second window, the computer is asked for both monitors in one message", await show());
  const two = second();
  check("it names the computer and the monitor", /· Display 2 — Tether$/.test(await T.call(two, "plugin:window|title")), await T.call(two, "plugin:window|title"));
  check("one session here, one connection there, the first picture is still shown", (await T.ipc("sessions_open")).length === 1 && (await clients()) === 1 && !!(await picture(one)));
  const place = async (p) => JSON.stringify(await T.call(p, "plugin:window|outer_position"));
  check("it does not cover the first one exactly", (await place(one)) !== (await place(two)), `${await place(one)} ${await place(two)}`);

  await T.call(one, "plugin:window|set_focus");
  await until("the focus of the first", () => focused(one), 10000);
  await button(one, "Display 2: bring the second window to the front");
  check("its number brings it to the front", await until("its focus", () => focused(two), 10000).then(() => true, () => false));
  await two.keyboard.press("Control+Alt+Home");
  check("Ctrl+Alt+Home there: the first window is in front, the keyboard at its toolbar", await until("the first in front", async () => (await focused(one)) && (await says(one)).includes("Keyboard: this window"), 10000).then(() => true, () => false));
  await one.keyboard.press("Escape");

  let n = asked(H);
  await two.reload();
  await live();
  check("the second window reloaded: it goes on", await more(H, n));
  n = asked(H);
  await relayGap(4000);
  check("connection lost: the second window says so", await until("its words", async () => (await says(two)).includes(WAIT), 60000).then(() => true, () => false));
  await live();
  check("connected again: both monitors are asked for, without a login", (await more(H, n)) && !!(await until("the picture", () => picture(one), 60000)));
  n = asked(H);
  await one.reload();
  await until("the picture", () => picture(first()), 90000);
  await live();
  check("the first window reloaded: both again", (await more(H, n)) && (await clients()) === 1);

  await T.call(first(), "session_switch_display", { key: id, display: 1 });
  check("the first window takes the second one's monitor: that window closes", await until("its end", () => !second(), 10000).then(() => true, () => false));
  await T.call(first(), "session_switch_display", { key: id, display: 0 });

  check("opened again", await show());
  await T.call(second(), "plugin:window|close").catch(() => {}); // the page ends with it
  await until("its end", () => !second(), 10000);
  await sleep(5000);
  check("the second window closed: the session goes on, no question for a note", !!first() && (await clients()) === 1 && (await T.ipc("sessions_open")).length === 1 && !note());
  await until("the button", () => first().evaluate(() => !!document.querySelector('[aria-label="Show display 2 in a second window"]')), 5000);
  check("a monitor that is not there is refused", (await T.call(first(), "session_second_open", { key: id, display: 2 }).catch((e) => e.message)).includes("no longer has this display"));

  check("and once more", await show());
  // A terminal beside both. This computer refuses it (terminal-e2e.mjs), its window stays all the same.
  await T.ipc("open_session", { peer: H.id, conn: "terminal", from: id });
  const term = await until("the terminal's window", terminal);
  await until("the refusal", async () => (await says(term)).includes("This computer does not allow a terminal."), 60000);
  check("a terminal opened from the session: a session of its own, both windows go on", (await T.ipc("sessions_open")).length === 2 && (await clients()) === 1 && !!(await picture(first())) && (await says(second())).includes(READY));
  await T.call(term, "plugin:window|set_focus");
  await until("its focus", () => focused(term), 10000);
  await button(first(), "Disconnect");
  check("the first window closed: the second is gone, the session has ended, the terminal's window stays", (await until("the end", async () => !second() && !first() && !(await clients()), 20000).then(() => true, () => false)) && !!terminal());
  const asks = await until("the note window", () => T.pages().find((p) => p.url().includes("/note?")), 20000);
  await sleep(4000);
  check("one question for a note, which leaves the keyboard to the terminal", note() === 1 && asks.url().includes("quiet=1") && (await focused(term)), `${note()} ${asks.url().includes("quiet=1")}`);
  await T.call(term, "plugin:window|close").catch(() => {});
  await until("the terminal's window to close", () => !terminal(), 20000);
  await sleep(4000);
  check("the terminal closed: no second question", note() === 1 && !(await T.ipc("sessions_open")).length, `${note()}`);
});
