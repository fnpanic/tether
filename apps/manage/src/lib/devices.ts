// The merged device list (devices_all): groups for many devices at once, and how a release arrives.
import type { Device } from "./ipc";
import { compareVersion } from "./releases.ts";

/** "windows 10.0.26300" → "windows"; "macos 15.1" / "darwin 24.1" → "macos". */
export const family = (os: string) => {
  const f = os.trim().split(/\s+/)[0]?.toLowerCase() ?? "";
  return f === "darwin" || f === "mac" ? "macos" : f || "unknown";
};

type Assignments = Record<string, string>;

/** `assignments` with every device of `rows` in `group`, or in none (`group` null). A group is for one
 *  profile: devices of another one stay as they are and are counted in `skipped`. */
export function assignAll(assignments: Assignments, rows: Pick<Device, "uuid" | "profile">[], group: { name: string; profile: string } | null) {
  const out = { ...assignments };
  let changed = 0;
  let skipped = 0;
  for (const d of rows) {
    if (group && d.profile !== group.profile) skipped++;
    else if ((out[d.uuid] ?? null) !== (group?.name ?? null)) {
      changed++;
      if (group) out[d.uuid] = group.name;
      else delete out[d.uuid];
    }
  }
  return { assignments: out, changed, skipped };
}

/** Assigned devices that no relay lists. Only for a list every relay answered. `doubtful`: more than half
 *  of all, as after a relay moved or lost its list, so they are more likely alive than gone. */
export function gone(assignments: Assignments, devices: Pick<Device, "uuid">[]) {
  const known = new Set(devices.map((d) => d.uuid));
  const assigned = Object.keys(assignments);
  const uuids = assigned.filter((u) => !known.has(u));
  return { uuids, doubtful: uuids.length * 2 > assigned.length };
}

/** How far `version` of a release (`customer/windows-x86_64`) got on the devices active in the last 24 h. */
export function adoption(devices: Device[], key: string, version: string, now: number) {
  const [profile, platform] = key.split("/");
  const active = devices.filter((d) => d.profile === profile && family(d.os) === (platform.startsWith("windows") ? "windows" : "macos") && d.last_seen >= now - 86400);
  const older = active.filter((d) => compareVersion(d.version, version) < 0);
  const at = (...states: string[]) => older.filter((d) => d.update_version === version && states.includes(d.update_state ?? "")).length;
  return {
    of: active.length,
    on: active.length - older.length,
    staged: at("staged", "waiting-idle"),
    failed: at("failed"),
    /** Older apps report no update state: neither fine nor failed. */
    silent: older.filter((d) => !d.update_state).length,
  };
}
