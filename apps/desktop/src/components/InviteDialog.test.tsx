import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { InviteRow } from "./InviteDialog";
import { invoke } from "../lib/ipc";
import { loadEnabled, phase, pollEvery, refresh, setEnabled, useInvites, type Invite, type Note } from "../lib/invite";

vi.mock("../lib/ipc", async (real) => ({ ...(await real<typeof import("../lib/ipc")>()), invoke: vi.fn() }));
const ipc = vi.mocked(invoke);

const T = 1_800_000_000;
const claim = { at: T - 60, tether_id: "123456789", name: "PC-ANNA", os: "Windows 11", version: "0.7.1", fingerprint: "ab" };
const row = (p: Partial<Invite> = {}): Invite => ({ relay: "r1", id: "a1", created: T - 600, expires: T + 600, claim: null, opened_again: 0, refused: 0, link: "https://r1/q/i#K7Q2-M9XD-4HPB", code: "K7Q2-M9XD-4HPB", error: null, ...p });
const noop = () => {};
const html = (r: Invite, n?: Note) => renderToStaticMarkup(<InviteRow r={r} n={n} at={T} busy={false} onCopy={noop} onConnect={noop} onWithdraw={noop} onDone={noop} />);
const buttons = (s: string) => [...s.matchAll(/<button[^>]*>([^<]*)<\/button>/g)].map((m) => m[1]);

describe("invitation links", () => {
  beforeEach(() => {
    ipc.mockReset();
    useInvites.setState({ on: false, dialog: false, rows: [], missing: [], notes: {}, err: null });
  });

  it("asks only while something can still happen", () => {
    const done = { a1: { done: true, at: T } };
    expect(pollEvery([], {}, T)).toBe(0);
    expect(pollEvery([row()], {}, T)).toBe(10);
    expect(pollEvery([row({ expires: T })], {}, T)).toBe(0);
    expect(pollEvery([row({ claim })], {}, T)).toBe(60);
    expect(pollEvery([row({ claim })], done, T)).toBe(0);
    // A server that has not answered yet may have some; one that refused is not asked by itself.
    expect(pollEvery([], {}, T, [{ relay: "r1", error: "offline: x", again: true }])).toBe(60);
    expect(pollEvery([], {}, T, [{ relay: "r1", error: "x", again: false }])).toBe(0);
    // Used in time and looked at after its end: still ready.
    expect(phase(row({ claim, expires: T - 1 }), undefined, T)).toBe("ready");
  });

  it("off: no list is asked for; switched on: it is; switched off again: gone", async () => {
    ipc.mockResolvedValue(false as never);
    await loadEnabled();
    expect(ipc.mock.calls.map((c) => c[0])).toEqual(["invites_enabled"]);
    let on = false;
    ipc.mockImplementation(((cmd: string, a?: Record<string, unknown>) => {
      if (cmd === "invites_switch") on = a!.on as boolean;
      return Promise.resolve(cmd === "invites_enabled" ? on : cmd === "invites_list" ? { rows: [row({ claim })], missing: [] } : on ? { open: 0, relays: [] } : { open: 2, relays: ["r2"] });
    }) as never);
    expect(await setEnabled(true)).toBeNull();
    expect(useInvites.getState()).toMatchObject({ on: true, rows: [{ id: "a1" }] });
    expect(await setEnabled(false)).toBe("Switched off. 2 of your open invitations could not be withdrawn. r2 did not say whether you have open invitations there. A link that is still open ends by itself after 24 hours at the latest.");
    expect(useInvites.getState()).toMatchObject({ on: false, rows: [], dialog: false });
  });

  it("a server that fails keeps the rows and says why", async () => {
    useInvites.setState({ on: true, rows: [row()] });
    ipc.mockRejectedValue("offline: no route");
    await refresh(false);
    expect(useInvites.getState()).toMatchObject({ rows: [{ id: "a1" }], err: "Cannot reach the server: no route" });
  });

  it("the real reason is shown, also of a server without a row", async () => {
    expect(html(row({ error: "Your sign-in has ended. Sign in again." }))).toContain("Your sign-in has ended. Sign in again.");
    expect(html(row({ error: "offline: no route" }))).toContain("Cannot reach the server: no route");
    const missing = [{ relay: "r2", error: "offline: no route", again: true }];
    useInvites.setState({ on: true });
    ipc.mockResolvedValue({ rows: [], missing } as never);
    await refresh(true);
    expect(useInvites.getState()).toMatchObject({ rows: [], missing, err: null });
  });

  it("each state shows what can be done", () => {
    const open = html(row());
    expect(buttons(open)).toEqual(["Copy link", "Copy code", "Withdraw"]);
    expect(open).toContain("https://r1/q/i#K7Q2-M9XD-4HPB");
    // After a restart the link is gone, the invitation can still be withdrawn.
    expect(buttons(html(row({ link: null, code: null })))).toEqual(["Withdraw"]);
    const ready = html(row({ claim }));
    expect(buttons(ready)).toEqual(["The name matches, connect", "Not needed any more"]);
    for (const t of ["PC-ANNA", "123 456 789", "Windows 11", "0.7.1", "Connect only if it is the same"]) expect(ready).toContain(t);
    expect(ready).not.toContain("text-warn");
    expect(buttons(html(row({ claim }), { done: true, at: T }))).toEqual(["Connect again"]);
    expect(buttons(html(row({ expires: T })))).toEqual([]);
  });

  it("a second computer is a warning, a second opening is not", () => {
    expect(html(row({ claim, refused: 1 }))).toContain("text-warn");
    const again = html(row({ claim, opened_again: 1 }));
    expect(again).toContain("opened again");
    expect(again).not.toContain("text-warn");
  });

  it("the customer's names are plain text", () => {
    const s = html(row({ claim: { ...claim, name: "<b>x</b>", os: "<img src=x>" } }));
    expect(s).not.toMatch(/<b>|<img/);
  });
});
