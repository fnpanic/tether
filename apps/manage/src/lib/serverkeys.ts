// Server key rotation (docs/key-rotation.md): which step comes next, the lists to publish and the
// relay commands. Pure, so it is unit-tested (serverkeys.test.ts).
import type { Device } from "./ipc";

export interface KeyEntry {
  key: string;
  not_before?: number;
  expires?: number;
}
/** One relay's `GET /api/server-keys` (serverkeys_live). */
export interface LiveKeys {
  server: string;
  reachable: boolean;
  verified?: boolean;
  serial?: number | null;
  keys?: KeyEntry[];
  note?: string;
  /** The list was signed with a previous admin key: publish it again with the present one. */
  previous_key?: boolean;
  /** Public key the relay's hbbs signs with (`/rendezvous/pubkey`); absent when it cannot tell. */
  signing?: string;
  signing_note?: string;
}
/** Kept on this PC (server-keys/rotation.json). */
export interface Rotation {
  /** Key installed clients have now (TETHER_PUB_KEY). */
  from?: string;
  /** Key generated for the rotation. */
  to?: string;
  switched?: boolean;
  retired?: boolean;
  /** Folder "Save key files…" wrote id_ed25519 into, until "Delete key files". */
  files?: string;
}

export type Step = "generate" | "announce" | "switch" | "retire" | "relays" | "done";

/** Newest list signed by this app's admin key that any relay serves. */
export function newest(relays: LiveKeys[]): { serial: number; keys: string[] } | null {
  let best: { serial: number; keys: string[] } | null = null;
  for (const r of relays) {
    if (r.verified && r.serial != null && (!best || r.serial > best.serial)) best = { serial: r.serial, keys: (r.keys ?? []).map((k) => k.key) };
  }
  return best;
}

export function step(r: Rotation, live: { keys: string[] } | null): Step {
  if (!r.from || !r.to) return "generate";
  const k = live?.keys ?? [];
  if (k.length === 1 && k[0] === r.to) return r.retired ? "done" : "relays";
  if (k[0] === r.from && k.includes(r.to)) return r.switched ? "retire" : "switch";
  return "announce";
}

/** Relays whose hbbs does not sign with `key` yet, or does not tell: phase 2 is done only when
 * this is empty. */
export const notSwitched = (relays: LiveKeys[], key?: string): LiveKeys[] => relays.filter((r) => !key || r.signing !== key);

/** The keys the relays' hbbs sign with now (those that tell), each once. */
export const signingKeys = (relays: LiveKeys[]): string[] => [...new Set(relays.flatMap((r) => (r.signing ? [r.signing] : [])))];

/** The "current key" a new rotation starts from: the one the relays sign with when they tell and
 *  agree; else the key the live list presents. After a rotation was cancelled past the switch the
 *  relays already sign with its new key, and the list's first key is no longer the one in use. */
export function currentKey(relays: LiveKeys[], live: { keys: string[] } | null): string {
  const signing = signingKeys(relays);
  return signing.length === 1 ? signing[0] : signing.length ? "" : (live?.keys[0] ?? "");
}

/** Why a rotation cannot start from `from`, or null: the list current + new would leave out a key
 *  a relay signs with, and devices would stop trusting that relay. */
export function fromProblem(from: string, relays: LiveKeys[]): string | null {
  const other = relays.filter((r) => r.signing && r.signing !== from);
  if (!other.length) return null;
  const names = other.map((r) => `${r.server.replace(/^https?:\/\//, "")} (${r.signing!.slice(0, 8)}…)`).join(", ");
  return signingKeys(relays).length > 1
    ? `The relays sign with different keys: ${names}. Bring every relay to one key before a new rotation.`
    : `Not the key the relays sign with: ${names}. Start from that key.`;
}

/** Phase 1: devices keep presenting the current key and also trust the new one. */
export function announceList(r: Rotation, expires?: number): KeyEntry[] {
  return [{ key: r.from!, ...(expires ? { expires } : {}) }, { key: r.to! }];
}

/** Phase 3: only the new key. */
export const retireList = (r: Rotation): KeyEntry[] => [{ key: r.to! }];

/** The list the relays serve, to be signed again: null unless the newest one is signed with a
 *  previous admin key. Without keys whose time is over: devices do not trust them any more. */
export function againList(relays: LiveKeys[], now = Date.now() / 1000): KeyEntry[] | null {
  const r = relays.find((r) => r.verified && r.serial === newest(relays)?.serial);
  return r?.previous_key ? (r.keys ?? []).filter((k) => !k.expires || k.expires > now + 3600) : null;
}

/** Devices active in the last 24 h, and how many of them applied list `serial` or newer. */
export function confirmed(devices: Device[], serial: number, now = Date.now() / 1000): { done: number; of: number } {
  const recent = devices.filter((d) => d.last_seen >= now - 86400);
  return { done: recent.filter((d) => (d.server_keys_serial ?? 0) >= serial).length, of: recent.length };
}

const host = (server: string) => server.replace(/^https?:\/\//, "").replace(/[/:].*$/, "");

/** Phase 2 on VM relays, one relay at a time (server/rotate-key.sh), as in docs/key-rotation.md:
 *  a folder only the login user can enter (not /tmp: the script runs as root again days later),
 *  and the private key removed whether the switch worked or not. */
export function switchCommands(servers: string[]): string {
  return servers
    .map(host)
    .map(
      (h) =>
        `ssh USER@${h} 'install -d -m 0700 ~/tether-key'\n` +
        `scp id_ed25519 id_ed25519.pub rotate-key.sh USER@${h}:tether-key/\n` +
        `ssh USER@${h} 'sudo bash ~/tether-key/rotate-key.sh switch ~/tether-key/id_ed25519; rc=$?; rm -f ~/tether-key/id_ed25519 ~/tether-key/id_ed25519.pub; exit $rc'`,
    )
    .join("\n");
}

/** Phase 3b on VM relays: stop accepting the old key. */
export function retireCommands(servers: string[]): string {
  return servers.map(host).map((h) => `ssh USER@${h} 'sudo bash ~/tether-key/rotate-key.sh retire'`).join("\n");
}

export function helmSwitch(oldKey: string): string {
  return `helm upgrade tether deploy/helm/tether-relay --reuse-values --set key.privateKey="$(cat id_ed25519)" --set key.accept="${oldKey}"`;
}

export const HELM_RETIRE = `helm upgrade tether deploy/helm/tether-relay --reuse-values --set key.accept=""`;

/** A base64 Ed25519 public key (32 bytes). */
export const isKey = (k: string) => /^[A-Za-z0-9+/]{43}=$/.test(k.trim());
