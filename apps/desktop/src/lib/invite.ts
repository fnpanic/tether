// Invitation links (docs/invitations.md): optional, off by default. The backend
// (src-tauri/src/invites.rs) decides whether they are on and refuses every request while they are
// off; the page then shows nothing of them and asks for nothing.
import { useEffect } from "react";
import { create } from "zustand";
import { invoke } from "./ipc";
import { errorText, usePolicy } from "./policy";

export interface Claim {
  at: number;
  tether_id: string;
  name: string;
  os: string;
  version: string;
  fingerprint: string;
}

export interface Invite {
  relay: string;
  id: string;
  created: number;
  expires: number;
  claim: Claim | null;
  /** The page was opened again after its use. */
  opened_again: number;
  /** Other computers that tried to use it later. */
  refused: number;
  link: string | null;
  code: string | null;
  /** Its server did not answer the last time. */
  error: string | null;
}

/** A server that did not list its invitations; `again`: it is asked again. */
export interface Missing {
  relay: string;
  error: string;
  again: boolean;
}

/** What switching off could not withdraw: open invitations, and servers that did not say. */
export interface Left {
  open: number;
  relays: string[];
}

/** What only this computer knows about an invitation; never sent anywhere. */
export interface Note {
  label?: string;
  done?: boolean;
  told?: boolean;
  /** Invitation created (unix seconds). */
  at: number;
}

export type Phase = "ready" | "open" | "done" | "ended";
export const phase = (r: Invite, n: Note | undefined, now: number): Phase => (r.claim ? (n?.done ? "done" : "ready") : r.expires > now ? "open" : "ended");

/** Seconds to the next look at the relays; 0: nothing to wait for, nothing is asked. */
export function pollEvery(rows: Invite[], notes: Record<string, Note>, now: number, missing: Missing[] = []): number {
  const p = rows.map((r) => phase(r, notes[r.id], now));
  return p.includes("open") ? 10 : p.includes("ready") || missing.some((m) => m.again) ? 60 : 0;
}

const KEY = "tether.invites";
/** The longest life (24 h) and the 12 h a used one stays listed, with a margin. */
const KEEP = 48 * 3600;
export const now = () => Math.floor(Date.now() / 1000);

function loadNotes(): Record<string, Note> {
  try {
    const n = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, Note>;
    return Object.fromEntries(Object.entries(n).filter(([, v]) => v.at > now() - KEEP));
  } catch {
    return {};
  }
}

interface Store {
  on: boolean;
  dialog: boolean;
  rows: Invite[];
  missing: Missing[];
  notes: Record<string, Note>;
  err: string | null;
}
export const useInvites = create<Store>(() => ({ on: false, dialog: false, rows: [], missing: [], notes: loadNotes(), err: null }));

export function note(r: Invite, change: Partial<Note>) {
  const notes = { ...useInvites.getState().notes };
  notes[r.id] = { ...notes[r.id], at: r.created, ...change };
  useInvites.setState({ notes });
  try {
    localStorage.setItem(KEY, JSON.stringify(notes));
  } catch {
    /* storage unavailable: until this window is closed */
  }
}

/** Ask the relays; `all`: each of them, not only those known to have invitations. */
export async function refresh(all: boolean) {
  try {
    const { rows, missing } = await invoke<{ rows: Invite[]; missing: Missing[] }>("invites_list", { all });
    if (useInvites.getState().on) useInvites.setState({ rows, missing, err: null });
  } catch (e) {
    useInvites.setState({ err: errorText(e) });
  }
}

export const createInvite = async (minutes: number, label: string) => {
  const r = await invoke<Invite>("invites_create", { minutes });
  if (label) note(r, { label });
  useInvites.setState((s) => ({ rows: [r, ...s.rows.filter((x) => x.id !== r.id)], err: null }));
  return r;
};

export async function withdraw(r: Invite) {
  await invoke("invites_withdraw", { relay: r.relay, id: r.id });
  useInvites.setState((s) => ({ rows: s.rows.filter((x) => x.id !== r.id) }));
}

/** Is it on? Asked at the start, when the policy changes and after the switch in Settings. */
export async function loadEnabled() {
  const on = await invoke<boolean>("invites_enabled").catch(() => false);
  if (on === useInvites.getState().on) return;
  useInvites.setState(on ? { on } : { on, dialog: false, rows: [], missing: [], err: null });
  if (on) await refresh(true);
}

/** The switch in Settings; answers what to tell about links that stay valid, if any. */
export async function setEnabled(on: boolean): Promise<string | null> {
  try {
    const { open, relays } = await invoke<Left>("invites_switch", { on });
    if (!open && !relays.length) return null;
    return [
      "Switched off.",
      open > 0 && `${open} of your open invitations could not be withdrawn.`,
      relays.length > 0 && `${relays.join(", ")} did not say whether you have open invitations there.`,
      "A link that is still open ends by itself after 24 hours at the latest.",
    ]
      .filter(Boolean)
      .join(" ");
  } finally {
    await loadEnabled();
  }
}

/** In the main window: follows the switch and the open invitations, tells when a customer is ready. */
export function useInviteWatch(say: (text: string) => void) {
  const eff = usePolicy();
  const { on, rows, missing, notes, err } = useInvites();
  useEffect(() => {
    loadEnabled();
  }, [eff]);
  useEffect(() => {
    if (!on) return;
    const s = pollEvery(rows, notes, now(), missing);
    const t = s ? window.setTimeout(() => refresh(false), s * 1000) : 0;
    return () => clearTimeout(t);
    // `rows` is a new list after every answer; after a failure `err` alone would not change.
  }, [on, rows, missing, notes, err]);
  useEffect(() => {
    for (const r of rows) {
      const n = useInvites.getState().notes[r.id];
      if (!r.claim || n?.told || n?.done) continue;
      note(r, { told: true });
      const text = `${n?.label || r.claim.name} is ready. Open “Invite customer” to connect.`;
      say(text);
      invoke("health_notify", { title: "Tether", body: text }).catch(() => {});
    }
  }, [rows]);
}
