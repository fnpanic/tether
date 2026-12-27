// Admin policy as applied by the backend (src-tauri/src/policy.rs). The backend enforces it; the
// UI only greys out locked controls and leaves out hidden ones.
import { useEffect } from "react";
import { create } from "zustand";
import { inTauri, invoke } from "./ipc";
import { fromCore, t } from "./lang";

export interface Effective {
  profile: string;
  serial: number;
  group: string | null;
  values: Record<string, string>;
  locked: string[];
  hidden: string[];
  sources: string[];
  /** Policy entries the backend refused to apply. */
  rejected?: string[];
}

export const usePolicyStore = create<{ eff: Effective | null; set: (e: Effective | null) => void }>((set) => ({
  eff: null,
  set: (eff) => set({ eff }),
}));

export const isLocked = (eff: Effective | null, id: string) => !!eff?.locked.includes(id);
export const isHidden = (eff: Effective | null, id: string) => !!eff?.hidden.includes(id);
/** Bool feature; true until the policy is known, matching the backend defaults for most features. */
export const isOn = (eff: Effective | null, id: string, def = true) => (eff ? eff.values[id] === "Y" : def);

export const locked = (id: string) => isLocked(usePolicyStore.getState().eff, id);
export const hidden = (id: string) => isHidden(usePolicyStore.getState().eff, id);

let started = false;
/** Load the policy once and follow `policy` events. */
export function startPolicy() {
  if (started) return;
  started = true;
  const set = usePolicyStore.getState().set;
  invoke<Effective | undefined>("policy_state")
    .then((e) => e && set(e))
    .catch(() => {});
  if (inTauri) {
    import("@tauri-apps/api/event").then(({ listen }) => listen<Effective>("policy", (e) => set(e.payload)));
  }
}

export function usePolicy() {
  useEffect(startPolicy, []);
  return usePolicyStore((s) => s.eff);
}

/** Backend errors look like `locked:<feature>: <text>`, `locked: <text>` or `<state>: <text>`; show only the text.
 *  `none:` and `too-large:` stay: Software.tsx has its own words for them. */
export function errorText(e: unknown): string {
  const s = String(e);
  if (s.startsWith("offline: ")) return t("offline", { error: s.slice(9) });
  return fromCore(/^(?:locked:(?:[^ :][^:]*:)?|(?:busy|expired|not-member|unsupported|off):) (.*)$/s.exec(s)?.[1] ?? s);
}
