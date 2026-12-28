// node --test src/lib/report.test.ts
import { test } from "node:test";
import assert from "node:assert/strict";
import type { ActivityRecord, RelayState } from "./activity.ts";
import { fileName, gaps, lasted, months, notes, period, records, reportCsv, reportRows, summary, type SessionRecord } from "./report.ts";

const NOV = period("2026-11");
const T = new Date(2026, 10, 2).getTime() / 1000;
let n = 0;
const ev = (ts: number, action: "login" | "disconnect", extra: Partial<SessionRecord> = {}): SessionRecord => ({
  ts, action, id: "111222333", uuid: "QUJD", conn_id: 7, session_id: "5", nonce: `n${n++}`, relay: "https://r1", ...(action === "login" && { peer_id: "987", peer_name: "Anna" }), ...extra,
});
const note = (ts: number, detail: Record<string, unknown>, o: { oid?: string; key?: string; name?: string; customer?: string; id?: string } = {}): ActivityRecord => ({
  ts, event: "session-note", actor: { key_fingerprint: o.key ?? "k1", name: o.name ?? "Anna Berger", oid: o.oid }, target: { tether_id: o.id ?? "111222333", customer: o.customer }, detail: { session: "5", ...detail }, result: 204, self_reported: true, relay: "https://r1",
});
const rows = (r: SessionRecord[], notes: ActivityRecord[] = [], customers = {}) => reportRows(r, notes, customers, NOV);
const times = (r: SessionRecord[]) => rows(r).map((x) => [x.start - T, lasted(x)]);

test("a break between two connections does not count, a file transfer beside the picture not twice", () => {
  assert.deepEqual(times([ev(T, "login"), ev(T + 100, "disconnect"), ev(T + 160, "login", { conn_id: 8 }), ev(T + 260, "disconnect", { conn_id: 8 })]), [[0, "3 min 20 s"]]);
  assert.deepEqual(times([ev(T, "login"), ev(T + 50, "login", { conn_id: 8 }), ev(T + 80, "disconnect", { conn_id: 8 }), ev(T + 100, "disconnect")]), [[0, "1 min 40 s"]]);
  assert.deepEqual(times([ev(T, "login"), ev(T + 90, "login", { conn_id: 8 }), ev(T + 100, "disconnect"), ev(T + 120, "disconnect", { conn_id: 8 })]), [[0, "2 min 0 s"]]);
});

test("a connection without an end adds nothing and is said", () => {
  assert.deepEqual(times([ev(T, "login"), ev(T + 120, "disconnect"), ev(T + 200, "login", { conn_id: 8 })]), [[0, "at least 2 min 0 s"]]);
  assert.deepEqual(times([ev(T, "login")]), [[0, "no end reported"]]);
});

test("a refused login is no session", () => {
  assert.deepEqual(times([ev(T, "disconnect")]), []);
});

test("a connection number used again after a restart does not end the old session", () => {
  assert.deepEqual(times([ev(T, "login"), ev(T + 500, "login", { session_id: "6" }), ev(T + 600, "disconnect", { session_id: "6" })]), [[0, "no end reported"], [500, "1 min 40 s"]]);
  // A refused attempt on it neither.
  assert.deepEqual(times([ev(T, "login"), ev(T + 500, "disconnect", { session_id: "6" })]), [[0, "no end reported"]]);
  // The same session comes back with the same number.
  assert.deepEqual(times([ev(T, "login"), ev(T + 500, "login"), ev(T + 600, "disconnect")]), [[0, "at least 1 min 40 s"]]);
});

test("a session belongs to the month of its first login, with its whole duration", () => {
  const over = [ev(NOV.to - 60, "login"), ev(NOV.to + 60, "disconnect")];
  assert.deepEqual(rows(over).map(lasted), ["2 min 0 s"]);
  assert.deepEqual(reportRows(over, [note(NOV.to + 90, { text: "x" })], {}, period("2026-12")), [], "neither it nor its note in the next one");
  assert.equal(rows([ev(NOV.from, "login")]).length, 1);
  assert.equal(rows([ev(NOV.from - 1, "login"), ev(NOV.from + 9, "login", { conn_id: 8 })]).length, 0);
  assert.deepEqual([NOV.since, NOV.until], [NOV.from - 7 * 86_400, NOV.to + 7 * 86_400]);
  assert.deepEqual(period("2026-12").to, new Date(2027, 0, 1).getTime() / 1000);
  assert.deepEqual(months(new Date(2027, 0, 31)).slice(0, 3), ["2027-01", "2026-12", "2026-11"]);
});

test("a session far over the end of a month is in one report, with its whole duration", () => {
  const at = (month: number, day: number, hour: number) => new Date(2026, month - 1, day, hour).getTime() / 1000;
  // What each month's report reads.
  const both = (all: SessionRecord[]) =>
    ["2026-10", "2026-11", "2026-12"].map(period).map((p) => reportRows(all.filter((r) => r.ts >= p.since && r.ts <= p.until), [], {}, p).map(lasted));
  assert.deepEqual(both([ev(at(11, 30, 10), "login"), ev(at(12, 2, 9), "disconnect")]), [[], ["47 h 0 min"], []]);
  const again = [ev(at(10, 29, 9), "login"), ev(at(10, 31, 11), "disconnect"), ev(at(11, 2, 9), "login", { conn_id: 8 }), ev(at(11, 2, 11), "disconnect", { conn_id: 8 })];
  const hours = (again[1].ts - again[0].ts) / 3600 + 2;
  assert.deepEqual(both(again), [[`${hours} h 0 min`], [], []]);
});

test("the clocks change within a session and at the month's edge", () => {
  // The night of the change in Europe; elsewhere an ordinary one.
  const p = period("2026-10");
  const night = new Date(2026, 9, 25, 1, 30).getTime() / 1000;
  assert.deepEqual(reportRows([ev(night, "login"), ev(night + 3 * 3600, "disconnect")], [], {}, p).map(lasted), ["3 h 0 min"]);
  assert.equal(p.to, period("2026-11").from);
});

test("two programs on one computer with the same connection number do not disturb each other", () => {
  assert.deepEqual(times([ev(T, "login"), ev(T + 600, "login", { session_id: "6" }), ev(T + 1200, "disconnect", { session_id: "6" }), ev(T + 3600, "disconnect")]), [[0, "1 h 0 min"], [600, "10 min 0 s"]]);
});

test("the newest note of each person counts, whenever it was written", () => {
  const s = [ev(T, "login"), ev(T + 60, "disconnect")];
  // As Team activity answers: newest first, oldest first within a second.
  const own = [note(NOV.to + 9 * 86_400, { reference: "INC-2" }), note(T + 70, { text: "first" }), note(T + 70, { text: "second" })];
  assert.deepEqual(rows(s, own)[0].notes.map((x) => [x.reference, x.text]), [["INC-2", ""]]);
  assert.deepEqual(rows(s, own.slice(1))[0].notes.map((x) => x.text), ["second"]);
  // Signed in on two computers it is the same person; two people stand beside each other.
  const two = [note(T + 70, { text: "a" }, { oid: "o1", key: "k1" }), note(T + 80, { text: "b" }, { oid: "o1", key: "k2" }), note(T + 90, { outcome: "follow-up" }, { key: "k3", name: "Ben" })];
  const [r] = rows(s, two);
  assert.deepEqual(r.notes, [{ author: "Anna Berger", reference: "", outcome: "", text: "b" }, { author: "Ben", reference: "", outcome: "Follow-up needed", text: "" }]);
  assert.equal(rows(s, two).length, 1);
});

test("a note without a session record is shown with its own time", () => {
  const [r] = rows([], [note(T + 5, { text: "x" }), note(T + 50, { text: "y" })]);
  assert.deepEqual([r.start, r.id, lasted(r), r.notes[0].text], [T + 5, "111222333", "no session record in this month", "y"]);
  // The same number on another computer is another session.
  assert.equal(rows([ev(T, "login")], [note(T, { text: "x" }, { id: "999" })]).length, 2);
});

test("session numbers above 2^53 are kept apart", () => {
  const report = { relays: [{ server: "https://r1", gaps: [], records: [ev(T, "login", { session_id: "18446744073709551614" }), ev(T + 5, "login", { session_id: "18446744073709551615", conn_id: 8 })].map((r) => JSON.stringify(r)).join("\n") + "\n" }], customers: {} };
  const got = reportRows(records(report), [note(T, { session: "18446744073709551615", text: "x" })], {}, NOV);
  assert.deepEqual(got.map((r) => r.notes.length), [0, 1]);
});

test("a record two relays have counts once", () => {
  const r = JSON.stringify(ev(T, "login"));
  assert.equal(records({ relays: [{ server: "a", gaps: [], records: `${r}\n` }, { server: "b", gaps: [], records: `${r}\n` }, { server: "c", gaps: [], records: "" }], customers: {} }).length, 1);
});

test("a session opened by address: the note finds it by its number alone, another ID's note does not", () => {
  const s = [ev(T, "login"), ev(T + 60, "disconnect")];
  for (const address of ["192.168.1.20", "pc-7.example.com:21118", "[fe80::1]:21118"]) {
    const got = rows(s, [note(T + 70, { reference: "INC-1" }, { id: address }), note(T + 90, { reference: "INC-2" })]);
    assert.deepEqual(got.map((r) => [r.id, r.seconds, r.notes.map((x) => x.reference)]), [["111222333", 60, ["INC-2"]]], address);
  }
  assert.equal(rows(s, [note(T + 70, { text: "x" }, { id: "999888777" })]).length, 2);
  assert.equal(rows([...s, ev(T, "login", { id: "444" })], [note(T + 70, { text: "x" }, { id: "192.168.1.20" })]).length, 3, "two computers report the number: no guess");
});

test("the customer: the relay's in the newest note, what was typed there, what the relay knows now, none", () => {
  const s = [ev(T, "login")];
  const known = { "111222333": "now" };
  const of = (notes: ActivityRecord[], c = {}) => rows(s, notes, c).map((r) => [r.customer, r.typed])[0];
  assert.deepEqual(of([note(T, { text: "x", customer: "typed" }, { customer: "relay" })], known), ["relay", "typed"]);
  assert.deepEqual(of([note(T, { text: "x", customer: "typed" })], known), ["typed", "typed"]);
  assert.deepEqual(of([note(T, { text: "x", customer: "4711" }), note(T + 9, { text: "x" })], known), ["now", ""]);
  assert.deepEqual(of([note(T, { text: "x", customer: "4711" }), note(T + 9, { text: "x" }, { key: "k2" })], known), ["4711", "4711"], "another person's note takes nothing away");
  assert.deepEqual(of([]), ["", ""]);
});

test("a note corrected in a later month adds no session there", () => {
  const late = rows([], [note(T + 5, { text: "x", reference: "INC-2" })]);
  assert.equal(summary(late), "0 sessions, 0 s in total, 0 without a note; 1 note without a session record in this month");
  assert.equal(summary([...late, ...rows([ev(T, "login"), ev(T + 60, "disconnect")]), ...late]), "1 session, 1 min 0 s in total, 1 without a note; 2 notes without a session record in this month");
  assert.ok(reportCsv(late).trimEnd().endsWith('"none in this month"'));
});

test("the summary", () => {
  const all = [ev(T, "login"), ev(T + 3600, "disconnect"), ev(T + 4000, "login", { session_id: "6" }), ev(T + 4060, "disconnect", { session_id: "6" })];
  assert.equal(summary(rows(all, [note(T, { text: "x" })])), "2 sessions, 1 h 1 min in total, 1 without a note");
  assert.equal(summary(rows(all.slice(0, 1))), "1 session, at least 0 s in total, 1 without a note");
});

test("every reason makes the report incomplete", () => {
  const ok: RelayState = { server: "https://r1", ok: true, warnings: [], more: false, cut: false };
  const r = (g: string[] = []) => ({ relays: [{ server: "https://r1", records: "", gaps: g }], customers: {} });
  assert.deepEqual(gaps(r(), [ok]), []);
  assert.deepEqual(gaps(r(["is old."]), [ok]), ["r1 is old."]);
  for (const bad of [{ ok: false, error: "HTTP 500" }, { cut: true }, { more: true }, { missing: ["https://r1: 2 records of this period are not shown"] }]) {
    const g = gaps(r(), [{ ...ok, ...bad }]);
    assert.ok(g.length === 1 && g[0].startsWith("r1"), JSON.stringify(g));
  }
  assert.deepEqual(gaps(r(), [{ ...ok, warnings: ["https://r1: records were dropped"], missing: [] }]), [], "nobody was told that one is stored");
  assert.equal(fileName("2026-11", null, true), "tether-report-2026-11-incomplete.csv");
  assert.equal(fileName("2026-11", "4711", false), "tether-report-2026-11-4711.csv");
  assert.equal(fileName("2026-11", "", false), "tether-report-2026-11-no-customer.csv");
});

test("CSV: a byte order mark, formulas defused, hidden characters out, one line per session", () => {
  const notes = [note(T, { reference: "=1+1", outcome: "solved", text: "Drucker\u202e geht\nwieder", customer: "4711" }), note(T, { text: "b" }, { key: "k2", name: "Ben" })];
  const csv = reportCsv(rows([ev(T, "login", { peer_name: "@Anna" }), ev(T + 60, "disconnect")], notes));
  assert.ok(csv.startsWith("\uFEFFstart_local,computer,"));
  const local = "2026-11-02 00:00:00";
  assert.equal(csv.split("\r\n")[1], `"${local}","111222333","'@Anna","987","'=1+1 | ","Solved | ","Drucker geht\nwieder | b","60","","4711","Anna Berger | Ben","4711","https://r1","yes"`);
  assert.equal(csv.split("\r\n").length, 3);
});

test("notes come as lines, oldest first, with their relay", () => {
  const log = (server: string, ...ns: ActivityRecord[]): RelayState => ({ server, ok: true, warnings: [], records: ns.map((x) => JSON.stringify(x) + "\n").join("") });
  const got = notes([log("a", note(T, { text: "1" }), note(T, { text: "2" })), { server: "b", ok: false, warnings: [] }, log("c", note(T, { text: "3" }))]);
  assert.deepEqual(got.map((x) => [x.relay, (x.detail as any).text]), [["a", "1"], ["a", "2"], ["c", "3"]]);
  assert.equal(rows([ev(T, "login")], got.slice(0, 2))[0].notes[0].text, "2", "the later of one second");
});
