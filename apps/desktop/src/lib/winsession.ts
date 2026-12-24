/** A Windows session of the host, e.g. "Console: anna", "RDP: ben (running)". */
export interface WinSession {
  sid: number;
  name: string;
}

export interface WinQuestion {
  sessions: WinSession[];
  /** The session the host runs in now. */
  current: number;
  /** Why it is asked again. */
  note?: string;
  /** The host does not ask, it already shows this session: the answer stays in this window. */
  shown?: boolean;
}

/** What `peer_info` says: `sessions` is empty when the host does not ask, `current` 0 when it does not tell (0.6.3). */
export interface WinPeer {
  username?: string;
  windows?: { sessions: WinSession[]; current: number };
}

/** The host starts again in the chosen session; if it still asks after this time, that failed. */
const SWITCH_MS = 15_000;
/** Minutes to keep reconnecting while the host switches (it ends the connection to do so). */
export const SWITCH_LIMIT_MIN = 2;

const plain = (name: string) => name.replace(/ \(running\)$/, "");

const TYPES: Record<string, string> = { Console: "Console", RDP: "Remote Desktop", ICA: "Citrix", Session: "Windows session" };

export function describe(s: WinSession): { type: string; user: string } {
  const m = /^(Console|RDP|ICA|Session)\b:?\s*(.*)$/.exec(plain(s.name));
  return m ? { type: TYPES[m[1]], user: m[2] } : { type: plain(s.name), user: "" };
}

type Choice = WinSession & { until: number };

const label = (s: WinSession) => {
  const { type, user } = describe(s);
  return user ? `${type} (${user})` : type;
};

/** The user of a session, as `peer_info` names it: without the host's mark for equal names; nobody at the logon screen. */
const userOf = (name: string) => name.replace(/ ?\(sid = \d+\)$/, "").replace(/^SYSTEM$/, "");
const sameUser = (a: WinSession, user: string) => userOf(describe(a).user) === user;

/**
 * The Windows session the technician chose in this window, over all its connections. While `held`,
 * nothing the host sends is shown and nothing is sent to it: "asking" (the dialog is open) or
 * "switching" (the host has to start again in the chosen session).
 */
export class WinGate {
  held: null | "asking" | "switching" = null;
  /** `until`: up to when the choice is answered again without asking; no limit once it was shown. */
  constructor(private choice: Choice | null = null, private save: (c: Choice) => void = () => {}) {}
  private q: WinQuestion = { sessions: [], current: 0 };

  /** The chosen session, if any. */
  get sid(): number | undefined {
    return this.choice?.sid;
  }

  /** A connection is up. Returns the question for the technician, or the session to tell the host. */
  login(p: WinPeer, now: number): { ask?: WinQuestion; select?: number } {
    const { sessions, current } = p.windows ?? { sessions: [], current: 0 };
    const c = this.choice;
    if (sessions.length) {
      // Same user too: Windows reuses session ids. The rest of the name changes (console or RDP, "(sid = 3)").
      const s = c && sessions.find((s) => s.sid === c.sid && sameUser(c, userOf(describe(s).user)));
      if (s && (s.sid === current || now < c.until)) return this.answer(s, { sessions, current }, Math.min(c.until, now + SWITCH_MS));
      return this.ask({ sessions, current }, c && (s ? `The remote computer did not switch to ${label(c)}.` : `${label(c)} is no longer available there.`));
    }
    const user = userOf(p.username ?? "");
    if (!c || ((!current || !c.sid || current === c.sid) && sameUser(c, user))) {
      this.held = null;
      return {};
    }
    return this.ask({ sessions: [{ sid: current, name: `Session: ${user}` }], current, shown: true }, `The remote computer now shows this Windows session, not ${label(c)}.`);
  }

  /** The technician chose. */
  pick(s: WinSession, now: number): { select?: number } {
    return this.answer(s, this.q, this.q.shown ? Infinity : now + SWITCH_MS);
  }

  /** A picture or a listing arrived. A host up to 0.6.3 shows its current session when it cannot switch: ask again. */
  data(): WinQuestion | undefined {
    if (this.held === "switching") return this.ask(this.q, `The remote computer did not switch to ${label(this.choice!)}.`).ask;
    if (!this.held && this.choice && this.choice.until !== Infinity) this.choose({ ...this.choice, until: Infinity });
  }

  private ask(q: WinQuestion, note: string | null) {
    this.held = "asking";
    // Kept, but no longer answered by itself: an unanswered question must not turn into a yes.
    if (this.choice) this.choose({ ...this.choice, until: 0 });
    this.q = { ...q, note: note ?? undefined };
    return { ask: this.q };
  }

  private answer(s: WinSession, q: WinQuestion, until: number) {
    this.choose({ sid: s.sid, name: plain(s.name), until });
    this.q = q;
    this.held = s.sid === q.current ? null : "switching";
    return q.shown ? {} : { select: s.sid };
  }

  private choose(c: Choice) {
    this.choice = c;
    this.save(c);
  }
}

/** The gate of a window. Its choice survives a reload (F5), which continues the same session. */
export function windowGate(key: string): WinGate {
  const k = `windows-${key}`;
  let c: Choice | null = null;
  try {
    c = JSON.parse(sessionStorage.getItem(k) ?? "null");
  } catch {}
  // JSON has no Infinity: null.
  return new WinGate(c && { ...c, until: c.until ?? Infinity }, (c) => {
    try {
      sessionStorage.setItem(k, JSON.stringify(c));
    } catch {}
  });
}
