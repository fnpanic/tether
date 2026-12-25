import assert from "node:assert/strict";
import { test } from "node:test";
import { allowedText, keyless, keyRows, lacking, resultText, shortCode } from "./hostkeys.ts";
import type { HostKeyChange, HostKeyRelay } from "./ipc.ts";

const change = (o: Partial<HostKeyChange>): HostKeyChange => ({ id: "123456789", device: "aa", held: "bb", result: "refused", client: "tether", same_uuid: false, online: false, ip: "198.51.100.7", first: 10, last: 20, count: 1, ...o });
const relay = (server: string, o: Partial<HostKeyRelay> = {}): HostKeyRelay => ({ server, error: null, old: false, mode: "count", admin_key: true, changes: [], resets: [], ...o });

test("one row per ID and device over the relays, the newest report first", () => {
  const rows = keyRows([
    relay("a", { changes: [change({ last: 20, online: true }), change({ device: "cc", last: 50 })] }),
    relay("b", { changes: [change({ first: 5, last: 30, result: "unproven" })] }),
  ]);
  assert.equal(rows.length, 2);
  assert.equal(rows[0].device, "cc");
  assert.deepEqual([rows[1].first, rows[1].last, rows[1].online, rows[1].result, rows[1].relays.join()], [5, 30, true, "unproven", "a,b"]);
});

test("only the newest approval of an ID counts", () => {
  const resets = [{ id: "123456789", device: "aa", at: 5 }];
  const changes = [change({}), change({ device: "cc" })];
  const newer = [{ id: "123456789", device: "cc", at: 6 }];
  assert.deepEqual(keyRows([relay("a", { changes, resets })]).map((r) => r.allowed), [true, false]);
  assert.deepEqual(keyRows([relay("a", { changes, resets }), relay("b", { resets: newer })]).map((r) => r.allowed), [false, true]);
  assert.deepEqual(lacking([relay("a", { resets }), relay("b", { resets: newer }), relay("c"), relay("d", { error: "HTTP 404", old: true })]), ["a", "c"]);
  assert.deepEqual(lacking([relay("a", { resets }), relay("b", { resets })]), []);
});

test("words, code and a relay without an admin key", () => {
  assert.equal(shortCode("3fa901c277de40b1ffff"), "3FA9 01C2 77DE 40B1");
  const [row] = keyRows([relay("a", { changes: [change({ result: "other_machine" })] })]);
  assert.equal(resultText(row), "same key on another machine");
  // Also a relay that only counts refuses devices, and cannot take an approval then.
  assert.deepEqual(keyless([relay("a", { admin_key: false }), relay("b", { mode: "enforce", admin_key: false }), relay("c", { mode: "enforce" }), relay("d", { mode: null, admin_key: null })]), ["a", "b"]);
});

test("an approval says whether the device comes back by itself", () => {
  const texts = (o: Partial<HostKeyChange>) => {
    const [r] = keyRows([relay("a", { changes: [change(o)] })]);
    return [resultText({ ...r, allowed: true }), allowedText(r)];
  };
  assert.deepEqual(texts({}), ["allowed, waiting for the device", "allowed; the device is back within about a minute"]);
  assert.deepEqual(texts({ result: "unproven", client: "old" }), ["allowed", "allowed; the relay already accepts this device"]);
  const moved = ["allowed, but the app took a new ID", "allowed; the device still has to take this ID again"];
  for (const o of [{ client: "old" }, { client: "quick" }, { online: true }, { result: "other_machine" as const }]) assert.deepEqual(texts(o), moved);
  assert.equal(texts({ result: "reset", client: "old" })[0], "allowed");
});
