import { describe as group, expect, it, vi } from "vitest";
import { describe, windowGate, WinGate } from "./winsession";

const T = 1_000_000;
const both = (current: number, others = [{ sid: 1, name: "Console: anna" }, { sid: 3, name: "RDP: ben" }]) => ({
  username: "",
  windows: { sessions: others.map((s) => (s.sid === current ? { ...s, name: `${s.name} (running)` } : s)), current },
});
const alone = (current: number, username: string) => ({ username, windows: { sessions: [], current } });

/** The technician chose ben (sid 3) and has seen his session. */
function onBen() {
  const g = new WinGate();
  g.login(both(1), T);
  g.pick(both(1).windows.sessions[1], T);
  g.login(both(3), T);
  g.data();
  return g;
}

group("Windows sessions of the host", () => {
  it("names the type and the user as the host sends them", () => {
    expect(describe({ sid: 1, name: "Console: anna (running)" })).toEqual({ type: "Console", user: "anna" });
    expect(describe({ sid: 3, name: "RDP: ben (sid = 3)" })).toEqual({ type: "Remote Desktop", user: "ben (sid = 3)" });
    expect(describe({ sid: 1, name: "Console" })).toEqual({ type: "Console", user: "" });
    expect(describe({ sid: 5, name: "Other" })).toEqual({ type: "Other", user: "" });
  });

  it("asks once, then uses the choice again however much later", () => {
    const g = new WinGate();
    expect(g.login(both(1), T).ask?.sessions).toHaveLength(2);
    expect(g.held).toBe("asking");
    expect(g.pick(both(1).windows.sessions[1], T)).toEqual({ select: 3 });
    expect(g.held).toBe("switching");
    // Slow, but it did switch.
    expect(g.login(both(3), T + 60_000)).toEqual({ select: 3 });
    expect(g.held).toBeNull();
    expect(g.data()).toBeUndefined();
    expect(g.login(both(1), T + 1e9)).toEqual({ select: 3 });
    expect(g.held).toBe("switching");
  });

  it("asks again when the host keeps asking without switching", () => {
    for (const g of [onBen(), new WinGate()]) {
      if (!g.held) g.login(both(1), T);
      if (g.held === "asking") g.pick(both(1).windows.sessions[1], T);
      let answers = 0;
      let ask;
      for (let t = T; t < T + 3_600_000 && !ask; t += 2_000) {
        const r = g.login(both(1), t);
        ask = r.ask;
        if (!ask) answers++;
      }
      expect(answers).toBeLessThan(10);
      expect(ask?.note).toBe("The remote computer did not switch to Remote Desktop (ben).");
    }
  });

  it("asks again when the session is gone or its id belongs to someone else", () => {
    const anna = { sid: 1, name: "Console: anna" };
    expect(onBen().login(both(1, [anna, { sid: 4, name: "RDP: carl" }]), T).ask?.note).toContain("no longer available");
    // Also when the host already runs there.
    expect(onBen().login(both(3, [anna, { sid: 3, name: "RDP: carl" }]), T).ask).toBeDefined();
  });

  it("keeps the choice when only the label of the session changes", () => {
    const anna = { sid: 1, name: "Console: anna" };
    for (const [chosen, now] of [["RDP: ben (sid = 3)", "RDP: ben"], ["Console: ben", "RDP: ben"], ["RDP: ben", "Console: ben"], ["Console", "Console: SYSTEM"]]) {
      const g = new WinGate();
      g.login(both(1, [anna, { sid: 3, name: chosen }]), T);
      g.pick({ sid: 3, name: chosen }, T);
      expect(g.login(both(3, [anna, { sid: 3, name: now }]), T), `${chosen} -> ${now}`).toEqual({ select: 3 });
      expect(g.held).toBeNull();
    }
  });

  it("keeps the choice over a reload of the window", () => {
    const kept: Record<string, string> = {};
    vi.stubGlobal("sessionStorage", { getItem: (k: string) => kept[k] ?? null, setItem: (k: string, v: string) => (kept[k] = v) });
    const g = windowGate("a");
    expect(g.sid).toBeUndefined();
    g.login(both(1), T);
    g.pick(both(1).windows.sessions[1], T);
    g.login(both(3), T);
    g.data();
    expect(windowGate("b").login(alone(1, "anna"), T)).toEqual({});
    // Much later: switched to without a question; another session without the host's question: said.
    expect(windowGate("a").sid).toBe(3);
    expect(windowGate("a").login(both(1), T + 1e9)).toEqual({ select: 3 });
    expect(windowGate("a").login(alone(1, "anna"), T).ask?.note).toContain("not Remote Desktop (ben)");
    // The question was open when the window reloaded: that is not a yes.
    expect(windowGate("a").login(both(1), T).ask).toBeDefined();
    vi.unstubAllGlobals();
  });

  it("says so when the host shows another session without asking", () => {
    for (const p of [alone(1, "anna"), alone(1, "ben"), alone(3, "carl"), alone(3, ""), alone(0, "anna"), { username: "anna" }]) {
      const g = onBen();
      const { ask } = g.login(p, T);
      expect(ask?.shown, JSON.stringify(p)).toBe(true);
      expect(ask?.note).toContain("not Remote Desktop (ben)");
      // A picture does not confirm it, nor does a dropped connection.
      g.data();
      expect(g.held).toBe("asking");
      expect(g.login(p, T).ask).toBeDefined();
      // Accepted by the technician: nothing to tell the host, and it holds from now on.
      expect(g.pick(ask!.sessions[0], T)).toEqual({});
      expect(g.held).toBeNull();
      expect(g.login(p, T + 1e9)).toEqual({});
    }
    for (const p of [alone(3, "ben"), alone(0, "ben"), { username: "ben" }]) {
      const g = onBen();
      expect(g.login(p, T)).toEqual({});
      expect(g.held).toBeNull();
    }
  });

  it("nobody signed in is a session of its own", () => {
    const g = new WinGate();
    const list = [{ sid: 1, name: "Console: SYSTEM" }, { sid: 3, name: "RDP: ben" }];
    g.login(both(1, list), T);
    g.pick(both(1, list).windows.sessions[0], T);
    expect(g.login(alone(1, ""), T)).toEqual({});
    expect(g.login(alone(1, "anna"), T).ask).toBeDefined();
  });

  it("a host up to 0.6.3 that shows its current session instead: asks again", () => {
    const g = new WinGate();
    g.login(both(1), T);
    g.pick(both(1).windows.sessions[1], T);
    expect(g.data()?.note).toContain("did not switch");
    expect(g.held).toBe("asking");
    expect(g.pick(both(1).windows.sessions[0], T)).toEqual({ select: 1 });
    expect(g.held).toBeNull();
  });
});
