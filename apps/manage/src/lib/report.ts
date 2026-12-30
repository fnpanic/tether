// The monthly report (docs/management.md, "Monthly report"): the logins and disconnects the relays
// recorded (report.rs) and the notes of their team audit logs, as one row per session. report.test.ts.
import { visible, type ActivityRecord, type RelayState } from "./activity.ts";
import { cell, dedupe, duration, order, type AuditEvent } from "./sessions.ts";

export type SessionRecord = Pick<AuditEvent, "ts" | "action" | "id" | "uuid" | "conn_id" | "session_id" | "peer_id" | "peer_name" | "nonce" | "relay">;
/** `session_report`: per relay its records, one JSON text per line, and what is missing. */
export interface SessionReport {
  relays: { server: string; records: string; gaps: string[] }[];
  /** Tether ID to customer reference, as the relays know it now. */
  customers: Record<string, string>;
}
export interface Note {
  author: string;
  reference: string;
  outcome: string;
  text: string;
}
export interface ReportRow {
  key: string;
  /** Of the first login; without a session record: of the first note. */
  start: number;
  id: string;
  peer_id: string;
  peer_name: string;
  /** Covered by at least one connection; `null`: there is only the note, no session. */
  seconds: number | null;
  /** A connection has no end record: it lasted at least `seconds`. */
  open: boolean;
  /** The newest note of each person. */
  notes: Note[];
  /** "": none. */
  customer: string;
  /** What a technician typed as the customer. */
  typed: string;
  relay: string;
}

/** A connection may last over the month's end, and a session's first login may be from before its start. */
const WEEK = 7 * 86_400;
const pad = (n: number) => String(n).padStart(2, "0");

/** This month and the twelve before it, as `2026-11`. */
export const months = (now = new Date()) =>
  Array.from({ length: 13 }, (_, i) => new Date(now.getFullYear(), now.getMonth() - i, 1)).map((d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}`);
/** The month in local time, without `to`; what is read reaches a week further on both sides. */
export function period(month: string) {
  const [y, m] = month.split("-").map(Number);
  const [from, to] = [new Date(y, m - 1, 1), new Date(y, m, 1)].map((d) => d.getTime() / 1000);
  return { from, to, since: from - WEEK, until: to + WEEK };
}

export const records = (r: SessionReport): SessionRecord[] =>
  dedupe(r.relays.flatMap((x) => x.records.split("\n").filter(Boolean).map((l) => ({ ...JSON.parse(l), relay: x.server }) as SessionRecord)));

/** The notes `team_activity` answers with `lines`: per relay one JSON text per line, oldest first. */
export const notes = (logs: RelayState[]): ActivityRecord[] =>
  logs.flatMap((x) => (x.records ?? "").split("\n").filter(Boolean).map((l) => ({ ...JSON.parse(l), relay: x.server }) as ActivityRecord));

/** Why the report may lack something. */
export function gaps(r: SessionReport, logs: RelayState[]): string[] {
  const notes = logs.flatMap((x) => [
    ...(x.ok ? [] : [`${x.server} did not send its notes: ${x.error}`]),
    ...(x.cut ? [`${x.server} no longer keeps notes from the beginning of this period.`] : []),
    ...(x.more ? [`${x.server} has more notes than one report can hold: the oldest are missing.`] : []),
    ...(x.missing ?? []),
  ]);
  return [...r.relays.flatMap((x) => x.gaps.map((g) => `${x.server} ${g}`)), ...notes].map((g) => visible(g.replace(/^https?:\/\//, "")));
}

const text = (v: unknown) => (typeof v === "string" ? v.split(/\r?\n/).map(visible).join("\n") : "");
const id = (s?: string) => (s ?? "").replace(/\s+/g, "");
const push = <T>(m: Map<string, T[]>, k: string, v: T) => void (m.get(k)?.push(v) ?? m.set(k, [v]));

/** Seconds covered by at least one of the spans. */
function covered(spans: [number, number][]) {
  let [sum, end] = [0, 0];
  for (const [a, b] of spans.sort((x, y) => x[0] - y[0])) {
    sum += Math.max(0, b - Math.max(a, end));
    end = Math.max(end, b);
  }
  return sum;
}

/** The sessions whose first login is in the month, and the notes in it that no session record belongs to; oldest first. */
export function reportRows(all: SessionRecord[], team: ActivityRecord[], customers: Record<string, string>, { from, to }: { from: number; to: number }): ReportRow[] {
  const sessions = new Map<string, { login: SessionRecord; spans: [number, number][]; open: number }>();
  // When a session last logged in on a connection. The number alone is not enough: it is used again
  // after a restart, and two programs on one computer count each for itself.
  const live = new Map<string, number>();
  for (const r of [...all].sort((a, b) => a.ts - b.ts || order(a) - order(b))) {
    const key = `${r.session_id}|${id(r.id)}`;
    const conn = `${r.uuid}|${r.conn_id}|${key}`;
    if (r.action === "login") {
      if (!sessions.has(key)) sessions.set(key, { login: r, spans: [], open: 0 });
      sessions.get(key)!.open++;
      live.set(conn, r.ts);
    } else if (live.has(conn)) {
      const s = sessions.get(key)!;
      s.spans.push([live.get(conn)!, r.ts]);
      s.open--;
      live.delete(conn);
    }
  }
  // A session opened by address instead of ID: its note names the address, only the (random) number says which it is.
  const byNumber = new Map<string, string[]>();
  for (const key of sessions.keys()) push(byNumber, key.split("|")[0], key);
  const written = new Map<string, ActivityRecord[]>();
  for (const n of [...team].sort((a, b) => a.ts - b.ts)) {
    const [number, device] = [String((n.detail as any)?.session), id(n.target?.tether_id)];
    const same = /[.:]/.test(device) ? (byNumber.get(number) ?? []) : [];
    push(written, same.length === 1 ? same[0] : `${number}|${device}`, n);
  }

  const rows = [...new Set([...sessions.keys(), ...written.keys()])].map((key): ReportRow => {
    const [s, own] = [sessions.get(key), written.get(key) ?? []];
    const newest = new Map(own.map((n) => [n.actor?.oid ?? n.actor?.key_fingerprint, n]));
    const counted = [...newest.values()].sort((a, b) => a.ts - b.ts);
    // Somebody who adds a note without a customer does not take away the one another person named.
    const last = (f: (n: ActivityRecord) => unknown) => counted.map((n) => text(f(n))).filter(Boolean).at(-1) ?? "";
    const device = id(s?.login.id ?? own[0].target?.tether_id);
    const typed = last((n) => (n.detail as any)?.customer);
    return {
      key,
      start: s?.login.ts ?? own[0].ts,
      id: visible(device),
      peer_id: text(s?.login.peer_id),
      peer_name: text(s?.login.peer_name),
      seconds: s ? covered(s.spans) : null,
      open: !!s?.open,
      notes: counted.map((n) => {
        const d = (n.detail ?? {}) as Record<string, unknown>;
        return { author: visible(n.actor?.name ?? "–"), reference: text(d.reference), outcome: text(OUTCOME[d.outcome as string]) || text(d.outcome), text: text(d.text) };
      }),
      customer: last((n) => n.target?.customer) || typed || text(customers[device]),
      typed,
      relay: s?.login.relay ?? own[0].relay,
    };
  });
  return rows.filter((r) => r.start >= from && r.start < to).sort((a, b) => a.start - b.start);
}

const OUTCOME: Record<string, string> = { solved: "Solved", open: "Still open", "follow-up": "Follow-up needed" };

export const lasted = (r: Pick<ReportRow, "seconds" | "open">) =>
  r.seconds === null ? "no session record in this month" : !r.open ? duration(r.seconds) : r.seconds ? `at least ${duration(r.seconds)}` : "no end reported";

/** A note alone is no session: the one it is about may be in the report of an earlier month. */
export function summary(rows: ReportRow[]): string {
  const of = rows.filter((r) => r.seconds !== null);
  const alone = rows.length - of.length;
  const total = duration(of.reduce((n, r) => n + r.seconds!, 0));
  return `${of.length} session${of.length === 1 ? "" : "s"}, ${of.some((r) => r.open) ? "at least " : ""}${total} in total, ${of.filter((r) => !r.notes.length).length} without a note${alone ? `; ${alone} note${alone === 1 ? "" : "s"} without a session record in this month` : ""}`;
}

/** `null`: every customer, "": none. */
export const fileName = (month: string, customer: string | null, incomplete: boolean) =>
  `tether-report-${month}${customer === null ? "" : `-${(customer || "no-customer").replace(/[^\w.-]/g, "_")}`}${incomplete ? "-incomplete" : ""}.csv`;

/** One line per session, or per note without one, local times. The byte order mark tells Excel that it is UTF-8. */
export function reportCsv(rows: ReportRow[]): string {
  const head = ["start_local", "computer", "technician", "technician_id", "ticket", "outcome", "note", "duration_s", "duration_is_minimum", "customer", "note_author", "customer_typed", "relay", "session_record"];
  const time = (t: number) => {
    const d = new Date(t * 1000);
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  };
  const lines = rows.map((r) => {
    const each = (k: keyof Note) => (r.notes.some((n) => n[k]) ? r.notes.map((n) => n[k]).join(" | ") : "");
    return [time(r.start), r.id, r.peer_name, r.peer_id, each("reference"), each("outcome"), each("text"), r.seconds, r.open ? "yes" : "", r.customer, each("author"), r.typed, r.relay, r.seconds === null ? "none in this month" : "yes"].map(cell).join(",");
  });
  return "\uFEFF" + [head.join(","), ...lines].join("\r\n") + "\r\n";
}
