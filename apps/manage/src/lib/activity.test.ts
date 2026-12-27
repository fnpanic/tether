import { test } from "node:test";
import assert from "node:assert/strict";
import { activityCsv, detailText, refused, targetText, who, type ActivityRecord } from "./activity.ts";

const rec = (over: Partial<ActivityRecord>): ActivityRecord => ({ ts: 1_795_000_000, event: "report", relay: "https://r1", ...over });

test("people, targets and refusals as the page shows them", () => {
  const r = rec({ actor: { key_fingerprint: "ab", name: "Anna", oid: "o1", upn: "anna@example.com" }, target: { uuid: "dev-1", tether_id: "123456789", customer: "4711" }, result: 200 });
  assert.equal(who(r), "Anna (anna@example.com)");
  assert.equal(who(rec({})), "–");
  assert.equal(who(rec({ event: "policy-publish", actor: { key_fingerprint: "ab", name: "admin" } })), "admin (signer not named)");
  for (const event of ["report", "search", "export", "device-list", "session-start"]) assert.equal(who(rec({ event, actor: { key_fingerprint: "cd", name: "admin" } })), "admin", `${event}: may be a technician with this name`);
  assert.equal(targetText(r), "123456789 · dev-1 · customer 4711");
  assert.ok(!refused(r) && refused(rec({ result: 403 })) && refused(rec({ event: "sign-in-refused", result: 401 })));
});

test("the CSV quotes what a spreadsheet would run or split", () => {
  const csv = activityCsv([rec({ actor: { key_fingerprint: "ab", name: "=cmd|x" }, detail: { q: "a,b" }, self_reported: true, result: 204 })]);
  const [head, line] = csv.trimEnd().split("\r\n");
  assert.equal(head, "time (UTC),relay,person,oid,event,target,detail,result,self-reported,ip,key id");
  assert.equal(line, `2026-11-18T11:06:40.000Z,https://r1,"'=cmd|x",,report,,"{""q"":""a,b""}",204,yes,,ab`);
  assert.ok(activityCsv([rec({ detail: "x;=1+1" })]).includes(`,"x;'=1+1",`));
});

test("hidden characters (bidi, zero-width) are not shown", () => {
  const r = rec({ actor: { key_fingerprint: "ab", name: "Anna\u202e\u200b", upn: "anna@example.com\u2066" }, target: { tether_id: "123\u200d456789" }, detail: "x\u202ey" });
  assert.equal(who(r), "Anna (anna@example.com)");
  assert.equal(targetText(r), "123456789");
  assert.equal(detailText(r), "xy");
});
