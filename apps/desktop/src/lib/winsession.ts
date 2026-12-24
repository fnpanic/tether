/** A Windows session of the host (core `windows_sessions`), e.g. "Console: anna", "RDP: ben (running)". */
export interface WinSession {
  sid: number;
  name: string;
}

export interface WinQuestion {
  sessions: WinSession[];
  /** The session the host shows now. */
  current: number;
}

/** The session chosen in this window. `until`: up to when it is answered again without asking. */
export interface WinChoice extends WinSession {
  until: number;
  /** This connection shows the chosen session (not one that is being switched away from). */
  here: boolean;
}

/** The host starts again in the chosen session; if it still asks after this time, that failed. */
const SWITCH_MS = 15_000;
/** Minutes to keep reconnecting while the host switches (it ends the connection to do so). */
export const SWITCH_LIMIT_MIN = 2;

const plain = (name: string) => name.replace(/ \(running\)$/, "");

/** The earlier choice, if that session still exists. Same name too: Windows reuses session ids. */
export function remembered(c: WinChoice | null, q: WinQuestion, now: number): WinSession | undefined {
  return c && now < c.until ? q.sessions.find((s) => s.sid === c.sid && plain(s.name) === c.name) : undefined;
}

export function choose(s: WinSession, q: WinQuestion, now: number): WinChoice {
  return { sid: s.sid, name: plain(s.name), until: now + SWITCH_MS, here: s.sid === q.current };
}

/** A picture or a listing arrived: from now on the choice holds for every later connection. */
export function confirmed(c: WinChoice | null): WinChoice | null {
  return c?.here ? { ...c, until: Infinity } : c;
}

/** The chosen session has not shown anything yet: the host may still be switching to it. */
export const switching = (c: WinChoice | null) => !!c && c.until !== Infinity;

const TYPES: Record<string, string> = { Console: "Console", RDP: "Remote Desktop", ICA: "Citrix" };

export function describe(s: WinSession): { type: string; user: string } {
  const m = /^(Console|RDP|ICA)\b:?\s*(.*)$/.exec(plain(s.name));
  return m ? { type: TYPES[m[1]], user: m[2] } : { type: plain(s.name), user: "" };
}
