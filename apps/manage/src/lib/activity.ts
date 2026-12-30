// Team activity (design 12.5): records of the relays' team audit logs as the page shows and
// exports them. activity.test.ts.
import { defuse } from "./sessions.ts";

// Control, format (bidi overrides, zero-width) and line/paragraph separator characters, as the
// desktop's HIDDEN (apps/desktop/src/lib/hosts/sbom.ts): text from a relay or another person could
// use them to look like something else.
const HIDDEN = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu;
/** Text from elsewhere (relay records, other people's names and notes) for display. */
export const visible = (s: string) => s.replace(HIDDEN, "");

export interface ActivityRecord {
  ts: number;
  event: string;
  actor?: { key_fingerprint: string; name: string; oid?: string; upn?: string };
  ip?: string;
  target?: { uuid?: string; tether_id?: string; customer?: string };
  detail?: unknown;
  result?: number;
  self_reported?: boolean;
  relay: string;
}
export interface RelayState {
  server: string;
  ok: boolean;
  error?: string;
  head?: string;
  more?: boolean;
  /** The log begins after the first day asked for: older days were removed. */
  cut?: boolean;
  broken?: boolean;
  /** The chain check since this PC's stored head (activity.rs): first, ok, partly, undecided, broken. */
  chain?: string;
  warnings: string[];
  /** The warnings that can mean records missing from the period asked for. */
  missing?: string[];
  /** With `lines`: its records, one JSON text per line, oldest first. */
  records?: string | null;
  /** Said without an alarm. */
  note?: string | null;
}

// Events of admin routes only (docs/api.md): a technician entry may be called "admin" too, so the name says nothing on the others.
const ADMIN_EVENT = /-publish$|^(diag|release|custom-app|proposal)-|^(host-key-reset|revoke|team-audit-read|status-device-list|service-log)$/;
/** `admin` on an admin route: signed with the admin key alone, which names no person. */
export const who = (r: ActivityRecord) => visible(r.actor ? (r.actor.upn ? `${r.actor.name} (${r.actor.upn})` : r.actor.name === "admin" && !r.actor.oid && ADMIN_EVENT.test(r.event) ? "admin (signer not named)" : r.actor.name) : "–");
export const targetText = (r: ActivityRecord) => visible([r.target?.tether_id, r.target?.uuid, r.target?.customer && `customer ${r.target.customer}`].filter(Boolean).join(" · "));
export const detailText = (r: ActivityRecord) => visible(r.detail == null ? "" : typeof r.detail === "string" ? r.detail : JSON.stringify(r.detail));

/** A refused request (403 and the like) or a sign-in refused. */
export const refused = (r: ActivityRecord) => (r.result != null && r.result >= 400) || r.event === "sign-in-refused" || r.event === "admin-refused";

const cell = (s: string) => (/[",;\n\r]/.test(s) || defuse(s) !== s ? `"${defuse(s).replace(/"/g, '""')}"` : s);

/** CSV of the records (one line each, header first); cells that a spreadsheet would run are quoted. */
export function activityCsv(rs: ActivityRecord[]): string {
  const head = ["time (UTC)", "relay", "person", "oid", "event", "target", "detail", "result", "self-reported", "ip", "key id"];
  const rows = rs.map((r) => [new Date(r.ts * 1000).toISOString(), r.relay, who(r), r.actor?.oid ?? "", r.event, targetText(r), detailText(r), r.result?.toString() ?? "", r.self_reported ? "yes" : "", r.ip ?? "", r.actor?.key_fingerprint ?? ""]);
  return [head, ...rows].map((row) => row.map(cell).join(",")).join("\r\n") + "\r\n";
}
