import { test } from "node:test";
import assert from "node:assert/strict";
import { accessChanges, alike, alsoPublished, area, comparedWith, draftOf, keysForAll, matches, passwordsLeft, patternProblem, publishAll, reported, toPublish, type AccessLoaded, type AccessView } from "./access.ts";
import type { Device } from "./ipc";

const members = [{ name: "Anna Berg", key: "a" }, { name: "Ben Kraus", key: "b" }];
const list = (): AccessView => ({ serial: 3, issued_at: 1, org: "Example IT", rules: [{ profile: "technician", groups: ["*"], mode: "accept" }], staff: [{ k: "ka", key: "a", name: "Anna Berg", scope: ["acme*"], terminal: false }, { k: "kx", key: null, name: null, scope: ["*"], terminal: false }] });
const right = (...scope: string[]) => ({ scope, terminal: false });
const show = (from: AccessView | null, to = draftOf(from), who = members) => accessChanges(from, to, who, (k) => `FP-${k}`).map((c) => [c.text, c.risk, !!c.newKey]);

test("groups are matched as the computers do it", () => {
  assert.ok(matches("*", null) && matches("acme*", "acmex") && matches("acme", "acme") && matches("acme*", "acme"));
  assert.ok(!matches("acme", "acmex") && !matches("acme*", null) && !matches("acme*", "ACME"));
  const g = { profile: "technician", overrides: {} };
  const b = { groups: { acme: g, acmex: g, beta: g, empty: g }, assignments: { 1: "acme", 2: "acme", 3: "acmex", 4: "beta" } };
  assert.deepEqual(area(["acme*", "empty", "gone"], b), { groups: [{ name: "acme", computers: 2 }, { name: "acmex", computers: 1 }, { name: "empty", computers: 0 }], computers: 3, empty: ["empty", "gone"] });
  assert.match(patternProblem("a*", ["a*"])!, /Rename the group/);
  assert.equal(patternProblem("a*", ["ab"]), null);
  assert.ok(patternProblem("", []) && patternProblem("a\u200bb", []));
});

test("the review names added and gained areas as security-relevant, with the fingerprint of an added key", () => {
  assert.deepEqual(show(list()), [["Unknown key `kx` (Everything) is dropped: no key entry of the team has it", false, false]]);
  const from = { ...list(), staff: [list().staff[0]] };
  assert.deepEqual(show(from), []);
  const to = draftOf(from);
  to.staff = { a: right("acme*", "beta"), b: right("*") };
  assert.deepEqual(show(from, to), [
    ["Anna Berg may connect to: acme* → acme*, beta (gains beta)", true, false],
    ["Ben Kraus, key `FP-b`, may connect to: Everything", true, true],
  ]);
  to.staff = { a: right("*") };
  assert.match(String(show(from, to)[0][0]), /\(gains everything\)$/);
  assert.deepEqual(show({ ...from, staff: [{ ...from.staff[0], scope: ["*"] }] }, { ...to, staff: { a: right("beta") } }), [["Anna Berg may connect to: Everything → beta", false, false]], "less is no risk");
  // Taken off the team: off the list too, whatever the draft still says.
  assert.deepEqual(show(from, draftOf(from), []), [["Anna Berg, key `FP-a`, may no longer connect with this key", false, false]]);
  assert.deepEqual(toPublish(draftOf(from), []).staff, []);
});

test("the terminal right: nobody has it unasked, given or widened it is security-relevant, taken it is not, and it leaves with the entry", () => {
  const from = { ...list(), staff: [list().staff[0]] };
  assert.deepEqual(toPublish(draftOf(from), members).staff, [{ key: "a", name: "Anna Berg", scope: ["acme*"], terminal: false }]);
  const given = { ...draftOf(from), staff: { a: { scope: ["acme*"], terminal: true } } };
  assert.deepEqual(show(from, given), [["Anna Berg may open a command line on acme*", true, false]]);
  assert.equal(toPublish(given, members).staff[0].terminal, true);
  const has = { ...from, staff: [{ ...from.staff[0], terminal: true }] };
  assert.deepEqual(show(has), [], "read back as published: nothing left to publish");
  assert.deepEqual(show(has, { ...given, staff: { a: { scope: ["*"], terminal: true } } }).map((c) => c.slice(0, 2)), [
    ["Anna Berg may connect to: acme* → Everything (gains everything)", true],
    ["Anna Berg may open a command line on every computer", true],
  ]);
  assert.deepEqual(show(has, draftOf(from)), [["Anna Berg may no longer open a command line", false, false]]);
  assert.deepEqual(show(null, given).filter((c) => /command line/.test(String(c[0]))), [["Anna Berg may open a command line on acme*", true, false]], "a first list, or one signed with a previous key");
  // Removed: only that the key no longer connects, and nothing about the right stays behind.
  assert.deepEqual(show(has, draftOf(has), []), [["Anna Berg, key `FP-a`, may no longer connect with this key", false, false]]);
  assert.deepEqual(alsoPublished(has, members, ["a"], String), []);
  assert.deepEqual(toPublish(draftOf(has), []).staff, []);
});

test("an entry that only the draft's team brings back is new to review, with its area and terminal right", () => {
  const from: AccessView = { ...list(), staff: [list().staff[0], { k: "kx", key: "x", name: "Xaver", scope: ["*"], terminal: true }] };
  const team = [...members, { name: "Xaver", key: "x" }];
  const changes = accessChanges(from, draftOf(from), team, (k) => `FP-${k}`, ["a", "b"]);
  assert.deepEqual(changes.map((c) => [c.text, c.risk, !!c.newKey]), [["Xaver, key `FP-x`, may connect to: Everything", true, true], ["Xaver may open a command line on every computer", true, false]]);
  assert.deepEqual(accessChanges(from, draftOf(from), team, String, ["a", "b", "x"]), [], "in the live team document: nothing new");
});

test("what a review compares with: nothing when no relay has a list or a previous key signed it", () => {
  const l = (x: Partial<AccessLoaded>) => comparedWith({ list: list(), reviewed: [[3, "h"]], previous_key: false, rolled_back: null, ...x } as AccessLoaded);
  assert.deepEqual(l({}), list());
  assert.deepEqual(l({ rolled_back: "an older one" }), list());
  assert.equal(l({ rolled_back: "none", reviewed: [] }), null);
  assert.equal(l({ previous_key: true }), null);
});

test("another key under the same name, a new name for a key, the organisation and the rules are flagged", () => {
  const from = { ...list(), staff: [list().staff[0]] };
  const swapped = show(from, { ...draftOf(from), staff: { c: right("acme*") } }, [{ name: "Anna Berg", key: "c" }]);
  assert.deepEqual(swapped.map((c) => c[1]), [true, false]);
  assert.ok(String(swapped[0][0]).includes("FP-c") && swapped[0][2] && String(swapped[1][0]).includes("FP-a"));
  assert.deepEqual(show(from, draftOf(from), [{ name: "Anna B.", key: "a" }]), [["Anna Berg → Anna B.: the name on the Accept card, key `FP-a`", true, false]]);
  const to = { ...draftOf(from), org: " Other ", rules: [{ profile: "technician", groups: ["servers*"], mode: "required" as const }, ...from.rules] };
  assert.deepEqual(show(from, to), [
    ["Organisation on the Accept card: `Example IT` → `Other`", true, false],
    ["Who gets in: Tether computers, all others: listed staff; others after accept → Tether computers, group servers*: only listed staff; Tether computers, all others: listed staff; others after accept", true, false],
  ]);
  assert.equal(show(null, { org: "X", rules: [], staff: {} })[0][1], true);
});

test("what the computers report: old ones enforce nothing, a higher serial than the relays' shows", () => {
  const d = (version: string, serial?: number) => ({ version, ...(serial != null && { access: { serial, mode: "accept", last_seen: 1 } }) }) as Device;
  const r = reported([d("0.8.0"), d("1.0.0", 3), d("1.0.1", 4), d("1.0.0", 2), d("1.0.0")], 3);
  assert.deepEqual([r.of, r.done, r.old.length, r.behind, r.ahead.map((x) => x.version)], [5, 2, 1, 2, ["1.0.1"]]);
});

test("the list of passwords to change says when a relay is missing", () => {
  const d = (version: string, mode?: string) => ({ version, ...(mode && { access: { serial: 3, mode, last_seen: 1 } }) }) as Device;
  const strict = [d("1.0.0", "required"), d("1.0.0", "accept")];
  assert.match(passwordsLeft(strict, []).text, /No computer reports that the password alone is enough/);
  assert.doesNotMatch(passwordsLeft(strict, ["r1: down"]).text, /No computer reports/);
  assert.match(passwordsLeft(strict, ["r1: down"]).text, /incomplete/);
  const all = [...strict, d("1.0.0", "off"), d("1.0.0"), d("0.8.0", "required")];
  assert.deepEqual(passwordsLeft(all, []).open, all.slice(2));
  assert.match(passwordsLeft(all, []).text, /^on 3 of 5 computers/);
  assert.match(passwordsLeft(all, ["r1: down"]).text, /^on at least 3 of 5 computers/);
  assert.match(passwordsLeft(null, []).text, /could not be read/);
});

test("a removal names what else goes out with it: entries without a team key, other names", () => {
  const fp = (k: string) => `FP-${k}`;
  const from = list();
  from.staff.push({ k: "kb", key: "b", name: "Ben", scope: ["*"], terminal: false });
  assert.deepEqual(alsoPublished(from, members, ["b"], fp).map((c) => c.text), ["Unknown key `kx` (Everything) is dropped: no key entry of the team has it"]);
  assert.deepEqual(alsoPublished(from, members, ["a"], fp).map((c) => c.text), ["Ben → Ben Kraus: the name on the Accept card, key `FP-b`", "Unknown key `kx` (Everything) is dropped: no key entry of the team has it"]);
  assert.deepEqual(alsoPublished({ ...from, staff: [from.staff[0], from.staff[2]] }, members, ["b"], fp), []);
});

test("keys for everything count only where a computer accepts listed staff alone", () => {
  const strict = [{ profile: "technician", groups: ["servers*"], mode: "required" as const }];
  assert.equal(keysForAll({ rules: list().rules, staff: [] }), null);
  assert.equal(keysForAll({ rules: strict, staff: [] }), 0);
  assert.equal(keysForAll({ rules: strict, staff: [{ scope: ["acme"] }, { scope: ["*"] }] }), 1);
});

test("other entries of the same person", () => {
  const all = [{ name: "Anna Berg", key: "1" }, { name: "anna berg (laptop)", key: "2" }, { name: "Ben Berg", key: "3" }, { name: "Cem Ö", key: "4" }];
  assert.deepEqual(alike(all[0], all).map((m) => m.key), ["2", "3"]);
});

test("a removal publishes both documents, each relay's row names what it lacks", async () => {
  const row = (server: string, ok = true) => ({ server, ok, detail: null, ...(!ok && { error: "down" }) });
  const team = { name: "Team document", send: async () => ({ serial: 9, relays: [row("r1"), row("r2")] }) };
  const { rows, took } = await publishAll(["r1", "r2"], [{ name: "Access list", send: async () => ({ serial: 4, relays: [row("r1"), row("r2", false)] }) }, team]);
  assert.deepEqual(took, ["Access list", "Team document"]);
  assert.deepEqual(rows, [
    { server: "r1", ok: true, detail: { published: ["Access list: serial 4", "Team document: serial 9"] } },
    { server: "r2", ok: false, error: "Access list: down", detail: { published: ["Team document: serial 9"] } },
  ]);
  const fails = { name: "Access list", send: () => Promise.reject(new Error("changed meanwhile")) };
  const half = await publishAll(["r1"], [fails, team]);
  assert.deepEqual([half.took, half.rows[0].ok, half.rows[0].error], [["Team document"], false, "Access list: changed meanwhile"]);
  await assert.rejects(publishAll(["r1"], [fails, { ...fails, name: "Team document" }]), /Access list: changed meanwhile Team document: changed meanwhile/);
  await assert.rejects(publishAll(["r1"], [fails]), /^Error: changed meanwhile$/);
});
