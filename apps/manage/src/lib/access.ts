// The access list (tether_trust::access, docs/api.md) as the Team page edits it: which technician
// keys may connect to which groups of computers, and how strict each kind of computer is. What a
// publish changes, in words, and what the computers report. The computers enforce it; what must be
// true before a publish is checked in src-tauri/src/access.rs too. access.test.ts.
import type { Bundle, Device, RelayResult } from "./ipc";
import { compareVersion } from "./releases.ts";
import type { DocMember, TeamChange } from "./teamdoc.ts";

export type Mode = "off" | "accept" | "required";
export const MODES: Mode[] = ["off", "accept", "required"];
export const MODE_TEXT: Record<Mode, string> = {
  off: "Everybody, as before",
  accept: "Listed staff; others after Accept",
  required: "Only listed staff",
};
export const KIND_TEXT: Record<string, string> = { technician: "Tether", customer: "TetherQS" };

export interface AccessRule {
  profile: string;
  groups: string[];
  mode: Mode;
}
/** What an entry allows. */
export interface AccessRight {
  scope: string[];
  /** May open a terminal on the computers of `scope`, where the policy allows it. */
  terminal: boolean;
}
/** One entry as access_load answers it: `key` null when no member of the team document has it. */
export interface AccessStaff extends AccessRight {
  k: string;
  key: string | null;
  name: string | null;
}
export interface AccessView {
  serial: number;
  issued_at: number;
  org: string;
  rules: AccessRule[];
  staff: AccessStaff[];
}
/** access_load. */
export interface AccessLoaded {
  /** null: no relay has one. */
  list: AccessView | null;
  /** The hash of `list`: what a draft is started from. */
  base: string;
  /** What a publish hands back: the documents the review was compared with. */
  reviewed: [number, string][];
  /** Relays that serve another list, or none. */
  differ: string[];
  split: { server: string; list: AccessView }[];
  failed: string[];
  rolled_back: string | null;
  previous_key: boolean;
  newer: string | null;
}
/** What the page edits: rights by public key, so they follow the member. */
export interface AccessDraft {
  org: string;
  rules: AccessRule[];
  staff: Record<string, AccessRight>;
}

/** The first version whose computers check the list. */
export const ENFORCES = "1.0.0";
export const enforces = (d: Pick<Device, "version">) => compareVersion(d.version, ENFORCES) >= 0;

/** As tether_trust::team::pattern_matches; `group` null: a computer without a group. */
export const matches = (pattern: string, group: string | null) => pattern === "*" || (group !== null && (pattern.endsWith("*") ? group.startsWith(pattern.slice(0, -1)) : group === pattern));
const covers = (scope: string[], group: string | null) => scope.some((p) => matches(p, group));

export function draftOf(list: AccessView | null): AccessDraft {
  return { org: list?.org ?? "", rules: list?.rules ?? [], staff: Object.fromEntries((list?.staff ?? []).flatMap((s) => (s.key ? [[s.key, { scope: s.scope, terminal: s.terminal }]] : []))) };
}

/** What is signed: the entries of the members there are, under the names of the team document. */
export const toPublish = (d: AccessDraft, members: Pick<DocMember, "key" | "name">[]) => ({
  serial: 0,
  issued_at: 0,
  org: d.org.trim(),
  rules: d.rules,
  staff: members.filter((m) => d.staff[m.key]).map((m) => ({ key: m.key, name: m.name, ...d.staff[m.key] })),
});

export const areaText = (scope?: string[]) => (!scope?.length ? "No computer" : scope.includes("*") ? "Everything" : scope.join(", "));

/** The policy groups a scope covers, each with its number of computers, and those of its patterns that cover none. */
export function area(scope: string[], b: Pick<Bundle, "groups" | "assignments"> | null) {
  const count = new Map(Object.keys(b?.groups ?? {}).map((g) => [g, 0]));
  for (const g of Object.values(b?.assignments ?? {})) count.set(g, (count.get(g) ?? 0) + 1);
  const all = [...count].map(([name, computers]) => ({ name, computers }));
  const groups = all.filter((g) => covers(scope, g.name));
  return { groups, computers: groups.reduce((n, g) => n + g.computers, 0), empty: scope.filter((p) => p !== "*" && !all.some((g) => g.computers && matches(p, g.name))) };
}

/** Why `pattern` cannot be used in an area or a rule, or null. */
export function patternProblem(pattern: string, groups: string[]): string | null {
  const n = [...pattern].length;
  if (n < 1 || n > 65 || /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(pattern)) return "1–65 characters, no invisible ones.";
  if (pattern !== "*" && pattern.endsWith("*") && groups.includes(pattern)) return `A group is named “${pattern}”, with the star. Here it would mean every group that begins with “${pattern.slice(0, -1)}”. Rename the group first.`;
  return null;
}

export const ruleText = (r: AccessRule) => `${KIND_TEXT[r.profile] ?? r.profile} computers, ${r.groups.includes("*") ? "all others" : `group ${r.groups.join(", ")}`}: ${MODE_TEXT[r.mode].toLowerCase()}`;
const rulesText = (rs: AccessRule[]) => (rs.length ? rs.map(ruleText).join("; ") : "everybody, as before");

const v = (s: string) => `\`${s}\``;

/** What the review compares with; null: every entry is listed, as nothing vouches for them: signed with a previous
 *  admin key, or no relay has a list and this PC's copy goes back. */
export const comparedWith = (a: AccessLoaded) => (a.previous_key || !a.reviewed.length ? null : a.list);

/** What publishing changes against `from` (null: everything is new), security-relevant changes first. `fp`: a key as people
 *  compare it. `team`: the keys of the live team document: an entry of another key would be dropped without the draft, so it is new. */
export function accessChanges(from: AccessView | null, to: AccessDraft, members: Pick<DocMember, "key" | "name">[], fp: (key: string) => string, team = (from?.staff ?? []).map((s) => s.key)): TeamChange[] {
  const out: TeamChange[] = [];
  const add = (text: string, risk = false, newKey = false) => out.push({ text, risk, confirm: false, ...(newKey && { newKey }) });
  const next = toPublish(to, members);
  if (next.org !== (from?.org ?? "")) add(`Organisation on the Accept card: ${from ? `${v(from.org)} → ` : ""}${v(next.org)}`, true);
  if (JSON.stringify(next.rules) !== JSON.stringify(from?.rules ?? [])) add(`Who gets in: ${from ? `${rulesText(from.rules)} → ` : ""}${rulesText(next.rules)}`, true);
  const old = new Map((from?.staff ?? []).flatMap((s) => (s.key ? [[s.key, s]] : [])));
  for (const s of next.staff) {
    const was = team.includes(s.key) ? old.get(s.key) : undefined;
    old.delete(s.key);
    const more = s.scope.filter((p) => !was?.scope.includes(p) && !was?.scope.includes("*"));
    if (!was) add(`${s.name}, key ${v(fp(s.key))}, may connect to: ${areaText(s.scope)}`, true, true);
    else if (JSON.stringify(was.scope) !== JSON.stringify(s.scope)) add(`${s.name} may connect to: ${areaText(was.scope)} → ${areaText(s.scope)}${more.length ? ` (gains ${more.map((p) => (p === "*" ? "everything" : p)).join(", ")})` : ""}`, more.length > 0);
    // More computers are more command lines too.
    if (s.terminal && (!was?.terminal || more.length)) add(`${s.name} may open a command line on ${s.scope.includes("*") ? "every computer" : areaText(s.scope)}`, true);
    else if (was?.terminal && !s.terminal) add(`${s.name} may no longer open a command line`);
    if (was && was.name !== s.name) add(`${was.name ?? "Unreadable name"} → ${s.name}: the name on the Accept card, key ${v(fp(s.key))}`, true);
  }
  for (const s of old.values()) add(`${s.name ?? "Unreadable name"}, key ${v(fp(s.key!))}, may no longer connect with this key`);
  for (const s of from?.staff ?? []) if (!s.key) add(`Unknown key ${v(s.k)} (${areaText(s.scope)}) is dropped: no key entry of the team has it`);
  return [...out.filter((c) => c.risk), ...out.filter((c) => !c.risk)];
}

/** What removing `keys` publishes besides: the list goes out with the entries and names of the team document. */
export function alsoPublished(list: AccessView, members: Pick<DocMember, "key" | "name">[], keys: string[], fp: (key: string) => string): TeamChange[] {
  const rest = { ...list, staff: list.staff.filter((s) => !s.key || !keys.includes(s.key)) };
  return accessChanges(rest, draftOf(rest), members, fp);
}

/** Keys that may connect to everything; null: no computer accepts only listed staff, so it does not matter. */
export const keysForAll = (d: { rules: AccessRule[]; staff: { scope: string[] }[] }) => (d.rules.some((r) => r.mode === "required") ? d.staff.filter((s) => s.scope.includes("*")).length : null);

const strict = (d: Device) => enforces(d) && (d.access?.mode === "accept" || d.access?.mode === "required");

/** The computers a known password still opens, and that line of "Still to do by hand". `failed`: relays whose devices are missing. */
export function passwordsLeft(devices: Device[] | null, failed: string[]) {
  const open = devices?.filter((d) => !strict(d)) ?? [];
  if (!devices) return { open, text: "on every computer that lets in everybody who knows the password. The device list could not be read." };
  if (open.length)
    return { open, text: `on ${failed.length ? "at least " : ""}${open.length} of ${devices.length} computer${devices.length === 1 ? "" : "s"}: they run a version before ${ENFORCES}, let in everybody who knows the password, or did not report reliably.` };
  return { open, text: `where you can. ${failed.length ? "The device list is incomplete, so it is not known where the password alone is enough." : "No computer reports that the password alone is enough."}` };
}

/** What the computers report through the relays: the process that lets sessions in tells which list it applies. */
export function reported(devices: Device[], serial: number) {
  const old = devices.filter((d) => !enforces(d));
  const able = devices.filter(enforces);
  return {
    of: devices.length,
    done: able.filter((d) => (d.access?.serial ?? 0) >= serial).length,
    /** Too old to check anything. */
    old,
    /** Another list, or none yet. */
    behind: able.filter((d) => (d.access?.serial ?? 0) < serial).length,
    /** A newer list than the relays': those lost theirs, or the report is made up. */
    ahead: devices.filter((d) => (d.access?.serial ?? 0) > serial),
  };
}

/** Members whose name shares a word with this one: maybe the same person's other devices. */
export function alike<M extends { name: string; key: string }>(m: M, members: M[]): M[] {
  const words = (s: string) => new Set(s.toLowerCase().match(/[\p{L}\p{N}]{3,}/gu) ?? []);
  const own = words(m.name);
  return members.filter((x) => x.key !== m.key && [...words(x.name)].some((w) => own.has(w)));
}

export interface Part {
  name: string;
  send: () => Promise<{ serial: number; relays: RelayResult[] }>;
}
/** Publishes one document after the other, whatever became of the one before (a removal must get as
 *  far as it can), and puts what each relay took into one row. `took`: the documents at least one relay has now. */
export async function publishAll(servers: string[], parts: Part[]): Promise<{ rows: RelayResult[]; took: string[] }> {
  const done: { name: string; serial?: number; relays?: RelayResult[]; error?: string }[] = [];
  for (const p of parts) done.push({ name: p.name, ...(await p.send().catch((e) => ({ error: e.message as string }))) });
  const took = done.filter((d) => d.relays?.some((r) => r.ok)).map((d) => d.name);
  if (!took.length) throw new Error(done.map((d) => (parts.length > 1 ? `${d.name}: ${d.error}` : d.error)).join(" "));
  const rows = servers.map((server) => {
    const each = done.map((d) => ({ ...d, row: d.relays?.find((r) => r.server === server) }));
    const errors = each.filter((d) => !d.row?.ok).map((d) => `${d.name}: ${d.row?.error ?? d.error ?? "not published"}`);
    return { server, ok: !errors.length, ...(errors.length && { error: errors.join("\n") }), detail: { published: each.filter((d) => d.row?.ok).map((d) => `${d.name}: serial ${d.serial}`) } };
  });
  return { rows, took };
}
