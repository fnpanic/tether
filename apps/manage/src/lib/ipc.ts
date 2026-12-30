import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { mockInvoke } from "./mock";
import type { SignIn } from "./roles";

/** The build for the service on a server, used in a browser: without keys, so without everything that needs them. */
export const SERVICE = import.meta.env.MODE === "service";
/** What a key holder reads there in place of a button that signs. */
export const SIGN_ON_PC = "Open Tether Manage on your PC to sign this.";

/** The commands are real, not the preview's: Tauri's, or the service's (lib/web-shell.ts). */
export const inTauri = SERVICE || (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window);

export function invoke<T = void>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return (inTauri ? tauriInvoke<T>(cmd, args) : mockInvoke<T>(cmd, args)).catch((e) => {
    throw e instanceof Error ? e : new Error(typeof e === "string" ? e : e?.message ?? String(e));
  });
}

export type RuleState = "on" | "off" | "locked" | "hidden";
export interface Rule {
  state: RuleState;
  value?: string;
}
export type Layer = Record<string, Rule>;
export interface Group {
  profile: string;
  overrides: Layer;
}
export interface Bundle {
  serial: number;
  issued_at: number;
  profiles: Record<string, Layer>;
  groups: Record<string, Group>;
  assignments: Record<string, string>;
}
export interface Feature {
  id: string;
  area: string;
  en: string;
  de: string;
  kind: "bool" | "choice" | "text" | "number";
  default: string;
  choices: string[];
  off_value: string;
  option: string | null;
  profiles: string[];
}
export interface Effective {
  profile: string;
  serial: number;
  group: string | null;
  values: Record<string, string>;
  locked: string[];
  hidden: string[];
  sources: string[];
  /** Rules this build does not know or accept, left out of the result (`<layer>: <why>`). */
  rejected: string[];
}
export interface Device {
  uuid: string;
  id: string;
  /** Only when relays know different keys for this computer: every ID reported. All of its details may be made up. */
  ids?: string[];
  profile: string;
  version: string;
  os: string;
  serial: number;
  /** Server key list the device applied (absent: none, or a version before key rotation). */
  server_keys_serial?: number;
  ip: string;
  last_seen: number;
  /** docs/api.md "Heartbeat"; "" or absent: the app or its relay is older. */
  update_state?: string;
  /** The version `update_state` is about. */
  update_version?: string;
  /** From the process that lets sessions in: the access list it applies (0: no usable one) and how strict it is. */
  access?: { serial: number; mode: string; last_seen: number } | null;
}
/** What one relay says about devices that ask for a known ID with another key (host_keys_all). */
export interface HostKeyRelay {
  server: string;
  error: string | null;
  /** The relay does not have the route yet. */
  old: boolean;
  /** "count" or "enforce"; null: its hbbs did not answer, or is older. */
  mode: string | null;
  admin_key: boolean | null;
  changes: HostKeyChange[];
  /** The newest valid approval per ID. */
  resets: { id: string; device: string; at: number }[];
}
export interface HostKeyChange {
  id: string;
  /** Device codes (hex): the one that asks, and the one the relay knows. */
  device: string;
  held: string;
  result: "unproven" | "refused" | "other_machine" | "reset";
  client: string;
  same_uuid: boolean;
  online: boolean;
  ip: string;
  first: number;
  last: number;
  count: number;
}
export interface AppState {
  exists: boolean;
  unlocked: boolean;
  admin_pub: string | null;
  updater_pub: string | null;
  /** Public halves of the server keys generated here (key rotation), oldest first. */
  server_keys?: string[] | null;
  settings: Record<string, any> & { server: string };
  /** The relay list parsed from settings.server (first = reads). */
  servers: string[];
  data_dir: string;
  /** settings.json is there but cannot be read: nothing overwrites it. */
  settings_error?: string | null;
  /** Staff sign-in (no token): offered by the relays, the person and their Tether Manage roles. */
  signin: SignIn;
  /** Where the source code of this build is. */
  source: string;
}
/** Outcome of one operation on one relay. */
export interface RelayResult {
  server: string;
  ok: boolean;
  error?: string;
  detail: any;
}
export interface LiveRelay {
  server: string;
  reachable: boolean;
  error: string | null;
  serial: number | null;
  issued_at: number | null;
  /** Signed with this app's admin key. */
  verified: boolean;
  note: string | null;
}
export interface EffRow {
  id: string;
  value: string;
  locked: boolean;
  hidden: boolean;
  source: "default" | "profile";
}
/** What the relays serve now (policy_live). */
export interface Live {
  relays: LiveRelay[];
  serial: number | null;
  issued_at: number | null;
  effective: Record<string, EffRow[]>;
  /** Relay hosts the policy's servers.list names that are not in this app's relay list. */
  unconfigured: string[];
  bundle: Bundle | null;
  /** The hash of the signed document `bundle` is from: what a draft started from it is based on. */
  hash: string | null;
  /** Relays that serve another policy than `bundle` with the same serial: two key holders published at once. */
  split: { server: string; doc: Bundle }[];
  /** `bundle` was signed with a previous admin key: publish it again with the present one. */
  previous_key?: boolean;
}
export interface Change {
  scope: string;
  label: string | null;
  from: string | null;
  to: string | null;
  text: string;
  /** Security-relevant (live.rs `risky`): listed first, shown as a warning. */
  risk?: boolean;
  /** Where devices connect, or the minimum version: an explicit tick before publishing. */
  confirm?: boolean;
  /** Uuids of the devices, when the change is about several. */
  devices?: string[];
}

export const PROFILES = ["technician", "customer"] as const;

export const api = {
  state: () => invoke<AppState>("state"),
  admin: <T = any>(method: string, path: string, body?: unknown) => invoke<T>("admin", { method, path, body }),
  /** Devices of every relay, merged by uuid. */
  devices: () => invoke<{ devices: Device[]; failed: string[] }>("devices_all"),
  hostKeys: () => invoke<HostKeyRelay[]>("host_keys_all"),
  allowDevice: (id: string, device: string) => invoke<RelayResult[]>("host_key_reset", { id, device }),
  sendHostKeys: () => invoke<RelayResult[]>("host_keys_send"),
  saveSettings: (settings: Record<string, unknown>) => invoke("settings_set", { settings }),
  /** `reviewed`: the live policies the changes were compared with; refused when the relays serve another one. */
  publish: (bundle: Bundle, skip: string[], reviewed: Bundle[]) => invoke<{ serial: number; hash: string; relays: RelayResult[] }>("policy_publish", { bundle, skip, reviewed }),
  live: () => invoke<Live>("policy_live"),
  relays: () => invoke<RelayResult[]>("relays_check"),
};

export function emptyBundle(): Bundle {
  return { serial: 0, issued_at: 0, profiles: {}, groups: {}, assignments: {} };
}

export function ago(unix?: number | null): string {
  if (!unix) return "–";
  const s = Math.max(0, Date.now() / 1000 - unix);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

// Text from elsewhere without hidden characters: one helper (activity.ts, where Manage's node tests
// can load it without this file's imports), for every page.
export { visible } from "./activity";

/** Host of a relay address, for compact labels. */
export const host = (server: string) => server.replace(/^https?:\/\//, "").replace(/\/.*$/, "");
/** A publish target as shown: a relay's host, or "Cloudflare CDN" (target "CDN"). */
export const target = (server: string) => (server === "CDN" ? "Cloudflare CDN" : host(server));

/** Unix seconds of the last local midnight ("active today"). */
export function midnight(): number {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  return Math.floor(d.getTime() / 1000);
}

export function when(unix?: number | null): string {
  return unix ? new Date(unix * 1000).toLocaleString() : "–";
}

export function bytes(n?: number | null): string {
  if (n == null) return "–";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(i ? 1 : 0)} ${u[i]}`;
}
