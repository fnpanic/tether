import { describe as group, expect, it } from "vitest";
import { choose, confirmed, describe, remembered, switching } from "./winsession";

const anna = { sid: 1, name: "Console: anna" };
const ben = { sid: 3, name: "RDP: ben" };
const q = { sessions: [{ ...anna, name: "Console: anna (running)" }, ben], current: 1 };
const T = 1_000_000;

group("Windows sessions of the host", () => {
  it("names the type and the user as the host sends them", () => {
    expect(describe(q.sessions[0])).toEqual({ type: "Console", user: "anna" });
    expect(describe({ sid: 3, name: "RDP: ben (sid = 3)" })).toEqual({ type: "Remote Desktop", user: "ben (sid = 3)" });
    expect(describe({ sid: 1, name: "Console" })).toEqual({ type: "Console", user: "" });
    expect(describe({ sid: 5, name: "Other" })).toEqual({ type: "Other", user: "" });
  });

  it("uses a choice that worked again, however much later", () => {
    expect(remembered(null, q, T)).toBeUndefined();
    const switched = { ...choose(ben, q, T), here: true }; // reconnected: the host runs there now
    const c = confirmed(switched);
    expect(switching(c)).toBe(false);
    expect(remembered(c, q, T + 1e9)).toEqual(ben);
    // The chosen one was the running one: the host's "(running)" is not part of its name.
    expect(remembered(confirmed(choose(q.sessions[0], q, T)), { sessions: [anna, ben], current: 3 }, T + 1e9)).toEqual(anna);
  });

  it("asks again when the session is gone or its id belongs to someone else", () => {
    const c = confirmed({ ...choose(ben, q, T), here: true });
    expect(remembered(c, { ...q, sessions: [anna] }, T)).toBeUndefined();
    expect(remembered(c, { ...q, sessions: [anna, { sid: 3, name: "RDP: carl" }] }, T)).toBeUndefined();
  });

  it("asks again when the host did not switch", () => {
    const c = choose(ben, q, T);
    expect(switching(c)).toBe(true);
    // A picture of the session being left does not count.
    expect(confirmed(c)).toBe(c);
    expect(remembered(c, q, T + 1_000)).toEqual(ben); // the old process answered once more
    expect(remembered(c, q, T + 60_000)).toBeUndefined();
  });
});
