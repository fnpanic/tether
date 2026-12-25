// Devices that ask for a known ID with another key, merged over the relays (host_keys_all).
import type { HostKeyChange, HostKeyRelay } from "./ipc";

/** One device that asked for one ID: the newest report, the relays that saw it. */
export interface KeyRow extends HostKeyChange {
  relays: string[];
  /** An administrator allowed this device, on at least one relay. */
  allowed: boolean;
}

/** A device code as the device shows it: "3FA9 01C2 77DE 40B1". */
export const shortCode = (hex: string) => (hex.slice(0, 16).toUpperCase().match(/.{1,4}/g) ?? []).join(" ");

/** The newest approval per ID over all relays. */
function newest(relays: HostKeyRelay[]) {
  const by = new Map<string, HostKeyRelay["resets"][number]>();
  for (const r of relays.flatMap((x) => x.resets)) if ((by.get(r.id)?.at ?? 0) < r.at) by.set(r.id, r);
  return by;
}

export function keyRows(relays: HostKeyRelay[]): KeyRow[] {
  const allowed = newest(relays);
  const by = new Map<string, KeyRow>();
  for (const r of relays)
    for (const c of r.changes) {
      const key = `${c.id} ${c.device}`;
      const o = by.get(key);
      const last = o && o.last >= c.last ? o : c;
      by.set(key, {
        ...last,
        first: Math.min(o?.first ?? c.first, c.first),
        online: !!o?.online || c.online,
        relays: [...(o?.relays ?? []), r.server],
        allowed: allowed.get(c.id)?.device === c.device,
      });
    }
  return [...by.values()].sort((a, b) => b.last - a.last);
}

/** Relays that lack the newest approval of an ID: away when it was given, or set up again. */
export function lacking(relays: HostKeyRelay[]): string[] {
  const all = [...newest(relays).values()];
  return relays.filter((r) => !r.error && all.some((n) => (r.resets.find((x) => x.id === n.id)?.at ?? 0) < n.at)).map((r) => r.server);
}

/** Relays without an admin key to check an approval with: they ignore every one, whatever their mode. */
export const keyless = (relays: HostKeyRelay[]) => relays.filter((r) => r.admin_key === false).map((r) => r.server);

/** The refused device took a new ID by itself, so an approval alone does not bring it back: every app
 *  but Tether from 0.7.2, and that one if it is a copy or the ID's device was online. */
export const tookNewId = (r: KeyRow) => (r.result === "refused" && (r.client !== "tether" || r.online)) || r.result === "other_machine";

/** What an approval did, for the relays that can use it. */
export function allowedText(r: KeyRow): string {
  if (r.result === "unproven") return "allowed; the relay already accepts this device";
  return tookNewId(r) ? "allowed; the device still has to take this ID again" : "allowed; the device is back within about a minute";
}

/** What the relays did with the request, in words. */
export function resultText(r: KeyRow): string {
  if (r.allowed) return r.result === "reset" || r.result === "unproven" ? "allowed" : tookNewId(r) ? "allowed, but the app took a new ID" : "allowed, waiting for the device";
  switch (r.result) {
    case "unproven":
      return "accepted now, would be refused";
    case "other_machine":
      return "same key on another machine";
    default:
      return "refused";
  }
}

/** A refused device asks every 30 seconds. */
export const stillAsking = (r: KeyRow, now: number) => r.result !== "reset" && now - r.last < 120;
