import { describe, expect, it } from "vitest";
import invites from "../../src-tauri/src/invites.rs?raw";
import unattended from "../../src-tauri/src/unattended.rs?raw";
import { TEXTS } from "./lang";
import { canRetry, classify, delayMs, failureText, onFailure, reconnectMinutes, type Series } from "./reconnect";

const err = (text: string, retry = true) => ({ type: "error", title: "Connection Error", text, retry });

describe("reconnect", () => {
  it("retries at once, then 0.25, 0.5, 1, 2, 4, 8 s, then every 10 s, relay after two failures", () => {
    let s: Series | null = null;
    const delays: number[] = [];
    const relay: boolean[] = [];
    for (let i = 0; i < 10; i++) {
      const step = onFailure(s, "retryable", 1000 + i, 10);
      if (step.kind !== "retry") throw new Error("gave up");
      s = step.series;
      delays.push(step.delayMs);
      relay.push(step.forceRelay);
    }
    expect(delays).toEqual([0, 250, 500, 1000, 2000, 4000, 8000, 10000, 10000, 10000]);
    expect(relay).toEqual([false, false, true, true, true, true, true, true, true, true]);
    // Everything a ~1 s relay restart needs fits into the first four attempts.
    expect(delays.slice(0, 4).reduce((a, b) => a + b)).toBeLessThanOrEqual(2000);
    expect(delayMs(100)).toBe(10000);
  });

  it("gives up after the policy limit", () => {
    const first = onFailure(null, "retryable", 0, 10);
    if (first.kind !== "retry") throw new Error();
    expect(onFailure(first.series, "retryable", 9 * 60_000, 10).kind).toBe("retry");
    expect(onFailure(first.series, "retryable", 10 * 60_000, 10).kind).toBe("give-up");
    expect(onFailure(null, "retryable", 0, 0).kind).toBe("give-up");
  });

  it("never retries decisions by the other side or by policy", () => {
    for (const m of [
      { type: "re-input-password", title: "", text: "Wrong Password", retry: false },
      err("Closed manually by the peer"),
      err("Connection rejected"),
      err("Connection not allowed"),
      err("Blocked by policy"),
      err("Update required"),
      err("Some unknown failure", false),
    ]) {
      expect(classify(m), m.text).toBe("fatal");
      expect(onFailure(null, classify(m), 0, 10).kind).toBe("give-up");
    }
  });

  it("reconnects after Restart remote computer", () => {
    for (const type of ["restarting", "restarting-show"]) {
      const k = classify({ type, title: "Restarting remote device", text: "Connection in progress. Please wait." });
      expect(k).toBe("retryable");
      expect(onFailure(null, k, 0, 10).kind).toBe("retry");
    }
  });

  it("retries transport failures", () => {
    expect(classify(err("Reset by the peer"))).toBe("retryable");
    expect(classify(err("Timeout"))).toBe("retryable");
  });

  it("a relay that is still restarting does not end a running series", () => {
    // The core flags "Failed …" texts as not retryable; they are transport failures all the same.
    const k = classify(err("Failed to connect via relay server: HTTP error: 502 Bad Gateway: Please try later", false));
    expect(k).toBe("transient");
    expect(onFailure({ attempt: 1, startedAt: 0 }, k, 300, 10).kind).toBe("retry");
    // A working session that fails like this still shows the error (no series yet).
    expect(onFailure(null, k, 0, 10).kind).toBe("give-up");
  });

  it("offline ends a working session but not a running reconnect series", () => {
    const offline = classify(err("Remote desktop is offline", false));
    expect(offline).toBe("transient");
    expect(onFailure(null, offline, 0, 10).kind).toBe("give-up");
    expect(onFailure({ attempt: 3, startedAt: 0 }, offline, 1000, 10).kind).toBe("retry");
    const blocked = classify({ type: "error", title: "Connection blocked", text: "This connection could not be end-to-end encrypted, so it was refused.", retry: false });
    expect(onFailure({ attempt: 3, startedAt: 0 }, blocked, 1000, 10).kind).toBe("retry");
  });

  it("a host that installs a release does not end a running series", () => {
    const text = /then_some\("(This device is installing[^"]*)"\)/.exec(unattended)![1];
    for (const retry of [true, false]) {
      const k = classify({ type: "error", title: "Login Error", text, retry });
      expect(k).toBe("transient");
      expect(onFailure({ attempt: 3, startedAt: 0 }, k, 1000, 10).kind).toBe("retry");
    }
    // 0.6.x knows no special case: it goes on for "connect" and stops at words such as "update".
    expect(text).toMatch(/connect/i);
    expect(text).not.toMatch(/password|reject|denied|declin|manually|not allowed|restricted|policy|locked|update|upgrade|version|incoming only|mismatch|2fa/i);
  });

  it("says whose side a failure is on, and offers Try again unless somebody decided", () => {
    const server = /^Cannot reach your server\./;
    const answer = /^The remote device did not answer\./;
    const cases: [string, RegExp, boolean][] = [
      ["Remote desktop is offline", /^The remote device is offline\./, true],
      ["ID does not exist", /^No device with this ID\./, true],
      ["Failed to connect via rendezvous server", answer, true],
      ["Failed to make direct connection to remote desktop", answer, true],
      ["Failed to connect via relay server: Timeout", answer, true],
      ["deadline has elapsed", server, true],
      ["Failed to connect via relay server: HTTP error: 502 Bad Gateway", server, true],
      ["WebSocket error: IO error: Connection reset by peer (os error 10054)", server, true],
      ["failed to lookup address information: could not resolve host", server, true],
      ["No such host is known. (os error 11001)", server, true],
      ["Timeout", /timed out/, true],
      ["Reset by the peer", /^The connection was interrupted\.$/, true],
      ["Connection closed", /^The connection was interrupted\.$/, true],
      ["Closed manually by the peer", /^The remote side ended the session\.$/, false],
      ["Connection rejected", /declined/, false],
      ["Connection not allowed", /^Connection not allowed$/, false],
      ["Update required", /^Update required$/, false],
    ];
    for (const [text, shown, retry] of cases) {
      expect(failureText(text), text).toMatch(shown);
      expect(canRetry(err(text, false)), text).toBe(retry);
    }
  });

  it("another computer than the invited one: said as it is, never retried", () => {
    const text = /OTHER_COMPUTER: &str = "([^"]*)"/.exec(invites)![1];
    const m = { type: "error", title: "Connection closed", text, retry: false };
    expect(failureText(text)).toBe(text);
    expect(canRetry(m)).toBe(false);
    expect(onFailure({ attempt: 1, startedAt: 0 }, classify(m), 1000, 10).kind).toBe("give-up");
  });

  it("refused by the access list: said as it is, never retried", () => {
    // access.rs checks that these are the core's words.
    for (const [key, title] of [["core.access.refused", "Login Error"], ["core.access.ended", "Connection Error"]] as const) {
      const text = TEXTS[key].en;
      const m = { type: "error", title, text, retry: false };
      expect(failureText(text)).toBe(text);
      expect(canRetry(m)).toBe(false);
      expect(onFailure({ attempt: 1, startedAt: 0 }, classify(m), 1000, 10).kind).toBe("give-up");
    }
  });

  it("parses the policy value", () => {
    expect(reconnectMinutes("")).toBe(10);
    expect(reconnectMinutes("abc")).toBe(10);
    expect(reconnectMinutes("0")).toBe(0);
    expect(reconnectMinutes("3")).toBe(3);
  });
});
