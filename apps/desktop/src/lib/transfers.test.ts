import { describe, expect, it } from "vitest";
import { CANCELLED_PART, cancelled, Deletes, fail, finish, lose, Overwrites, requeue, some, type Existing, type Job } from "./transfers";

const job = (o: Partial<Job> = {}): Job => ({ id: 1, name: "a", upload: true, from: "/a", to: "/b/a", total: 10, done: 4, speed: 5, state: "running", ...o });
const x = (o: Partial<Existing> = {}): Existing => ({ id: 1, file_num: 0, to: "/b/a", is_upload: true, is_identical: false, ...o });

describe("transfer jobs", () => {
  it("an error stays an error when a late done arrives", () => {
    const js = finish(fail([job()], 1, "a: disk full"), 1, []);
    expect(js[0]).toMatchObject({ state: "error", err: "a: disk full", done: 4 });
  });
  it("only running jobs are lost, and only lost ones are queued again to resume", () => {
    const js = requeue(lose([job(), job({ id: 2, state: "queued" }), job({ id: 3, state: "done" }), job({ id: 4, state: "error" })]));
    expect(js.map((j) => [j.state, !!j.resume])).toEqual([["queued", true], ["queued", false], ["done", false], ["error", false]]);
  });
  it("cancelled after the connection was lost, it says that a part may be left", () => {
    expect(cancelled(job()).err).toBe("Cancelled");
    const [lost] = lose([job()]);
    expect(cancelled(lost)).toMatchObject({ state: "error", err: CANCELLED_PART });
    expect(cancelled(requeue([lost])[0]).err).toBe(CANCELLED_PART);
  });
  it("a single file kept by the user is not done; one that had arrived before is", () => {
    expect(fail([job()], 1, "skipped", ["/b/a"])[0]).toMatchObject({ state: "error", err: "Skipped" });
    expect(fail([job({ resume: true })], 1, "skipped")[0].state).toBe("done");
  });
});

describe("overwrite answers", () => {
  it("hold for the file and the rest of its job, also after a reconnect", () => {
    const o = new Overwrites();
    expect(o.known(x(), false)).toBeUndefined();
    o.answer(x(), true, false);
    expect(o.known(x(), true)).toBe(true);
    expect(o.known(x({ to: "/b/c" }), false)).toBeUndefined();
    o.answer(x({ to: "/b/c" }), false, true);
    expect(o.known(x({ to: "/b/d" }), true)).toBe(false);
    expect(o.known(x(), false)).toBe(true);
    expect(o.known(x({ id: 2 }), false)).toBeUndefined();
    expect(o.skipped(1)).toEqual(["/b/c", "/b/d"]);
  });
  it("a file that arrived before the connection was lost is not asked about nor named", () => {
    const o = new Overwrites();
    expect(o.known(x({ is_identical: true }), true)).toBe(false);
    expect(o.known(x({ is_identical: true }), false)).toBeUndefined();
    expect(o.skipped(1)).toEqual([]);
  });
});

describe("remote deletes", () => {
  it("end once, after the last answer, and name what is left", () => {
    const d = new Deletes();
    d.add(1, "a.txt");
    d.add(2, "docs", ["C:\\x\\docs", "\\"]);
    expect(d.answer(1, 0)).toBe(true);
    expect(d.result()).toBeNull();
    expect(d.listing(2, ["one", "sub\\two"])).toEqual({ dir: "C:\\x\\docs", paths: ["C:\\x\\docs\\one", "C:\\x\\docs\\sub\\two"] });
    expect(d.listing(2, [])).toBeUndefined();
    d.answer(2, 1);
    d.answer(2, 2, "in use");
    expect(d.result()).toBeNull();
    d.answer(2, 0, "not empty");
    expect(d.result()).toBe("Not deleted: docs/sub\\two (in use)");
    expect(d.answer(2, 0)).toBe(false);
  });
  it("a folder that cannot be listed ends with its error", () => {
    const d = new Deletes();
    d.add(1, "docs", ["/x/docs", "/"]);
    d.answer(1, 0, "Permission denied");
    expect(d.result()).toBe("Not deleted: docs (Permission denied)");
    expect(d.result()).toBe("");
  });
  it("a lost connection ends them", () => {
    const d = new Deletes();
    expect(d.lose()).toBe(false);
    d.add(1, "a");
    expect(d.lose()).toBe(true);
    expect(d.result()).toBe("");
  });
});

it("long lists are cut", () => expect(some(["1", "2", "3", "4", "5", "6", "7"])).toBe("1, 2, 3, 4, 5 and 2 more"));
