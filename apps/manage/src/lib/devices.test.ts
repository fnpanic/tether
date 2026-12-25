import { test } from "node:test";
import assert from "node:assert/strict";
import { adoption, assignAll, family, gone } from "./devices.ts";

const now = 1_800_000_000;
const device = (uuid: string, o: object = {}) => ({ uuid, id: "", profile: "technician", version: "0.8.0", os: "windows 10.0.26300", serial: 1, ip: "", last_seen: now - 60, ...o });

test("500 devices go into a group in one step, those of another profile stay", () => {
  const rows = [...Array.from({ length: 500 }, (_, i) => device(`t${i}`)), device("c1", { profile: "customer" })];
  const before = { t0: "desk", t1: "old", c1: "till", away: "old" };
  const r = assignAll(before, rows, { name: "desk", profile: "technician" });
  assert.deepEqual([r.changed, r.skipped, Object.keys(r.assignments).length], [499, 1, 502]);
  assert.deepEqual([r.assignments.t1, r.assignments.t499, r.assignments.c1, r.assignments.away], ["desk", "desk", "till", "old"]);
  assert.equal(before.t1, "old", "the draft itself is not changed");
  // Out of every group, whatever the profile.
  const none = assignAll(r.assignments, rows, null);
  assert.deepEqual([none.changed, none.skipped, none.assignments], [501, 0, { away: "old" }]);
  assert.deepEqual(gone(before, rows), { uuids: ["away"], doubtful: false });
});

test("a relay without its device list does not make the assignments look gone", () => {
  const assigned = { a: "desk", b: "desk", c: "desk", d: "desk" };
  assert.deepEqual(gone(assigned, []), { uuids: ["a", "b", "c", "d"], doubtful: true });
  assert.equal(gone(assigned, [device("a")]).doubtful, true);
  assert.equal(gone(assigned, [device("a"), device("b")]).doubtful, false);
  assert.deepEqual(gone({}, []), { uuids: [], doubtful: false });
});

test("a release: on it, staged, failed, silent, by the devices it is for", () => {
  const old = { version: "0.7.2", update_version: "0.8.0" };
  const list = [
    device("a"),
    device("b", { version: "0.8.1" }),
    device("c", { ...old, update_state: "failed" }),
    device("d", { ...old, update_state: "waiting-idle" }),
    device("e", { ...old, update_state: "failed", update_version: "0.7.9" }),
    device("f", { version: "0.5.0" }),
    device("g", { ...old, update_state: "failed", last_seen: now - 90_000 }),
    device("h", { ...old, update_state: "failed", profile: "customer" }),
    device("i", { ...old, update_state: "failed", os: "macos 15.1" }),
  ];
  assert.deepEqual(adoption(list, "technician/windows-x86_64", "0.8.0", now), { of: 6, on: 2, staged: 1, failed: 1, silent: 1 });
  assert.equal(adoption(list, "technician/darwin-universal", "0.8.0", now).failed, 1);
  assert.equal(family("darwin 24.1"), "macos");
});
