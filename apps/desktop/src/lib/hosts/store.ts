// Advanced mode state: the persisted host store plus runtime sources (peers, org devices, online).
// Saves are debounced and asynchronous (the backend writes on a worker thread), so typing a note
// or tagging 5,000 hosts never waits for the disk.
import { useEffect, useState } from "react";
import { create } from "zustand";
import { invoke } from "../ipc";
import { t as text } from "../lang";
import { errorText } from "../policy";
import { mergeStatus, statusNote } from "./health";
import { cleanTags, emptyStore, MAX_NAME, MAX_NOTES, storeId, shared, applyShared, STORE_VERSION, type HostEntry, type OrgDevice, type Peer, type SharedDoc, type StatusSummary, type Store } from "./model";
import { merge3, readShared } from "./sync";
import { refresh as refreshInvites, useInvites } from "../invite";
import { loadPerms, type SignIn } from "../signin";

export type OnlineState = "idle" | "loading" | "ok" | "unsupported" | "error";

/** This app's key; `access`: where the organisation's access list lets it connect to (`scope` null:
 *  not listed) and whether it may open terminals there, null without such a list. */
export interface Identity {
  key: string;
  fingerprint: string;
  access: { org: string; scope: string[] | null; terminal?: boolean } | null;
}

/** Whether the access list gives this app the right to open terminals; asked again with every `now`, as a new list
 *  comes without a word. The other computer decides, this only shows the buttons. */
export function useMayTerminal(now: unknown): boolean {
  const [may, setMay] = useState(false);
  useEffect(() => {
    invoke<Identity>("team_identity").then((v) => setMay(!!v?.access?.scope?.length && v.access.terminal === true), () => setMay(false));
  }, [now]);
  return may;
}

export interface TeamInfo {
  identity?: Identity;
  /** `GET /api/team/me`: the signed-in person's or the roster entry's permissions (`sbom`, `agent`
   *  and `customers` only from relays with a signed team document; `notes`: it takes session notes). */
  me?: { name: string; write: boolean; audit: boolean; sbom?: boolean; agent?: boolean; customers?: string[]; notes?: boolean } | null;
  signin?: SignIn;
  error?: string;
  syncing?: boolean;
}

interface S {
  loaded: boolean;
  store: Store;
  peers: Peer[];
  org: OrgDevice[];
  online: Map<string, boolean> | null;
  onlineState: OnlineState;
  team: TeamInfo;
  saveError?: string;
  /** Health summaries of all relays, merged (one per uuid). */
  status: StatusSummary[];
  /** The relays the summary was asked from (the software search asks the same). */
  statusRelays: string[];
  /** Why no health data could be read (e.g. reporting switched off on the server). */
  statusError?: string;
}

export const useHosts = create<S>(() => ({
  loaded: false,
  store: emptyStore(),
  peers: [],
  org: [],
  status: [],
  statusRelays: [],
  online: null,
  onlineState: "idle",
  team: {},
}));

const get = () => useHosts.getState();
const set = (p: Partial<S>) => useHosts.setState(p);

// The backend does not tell its path; docs/advanced.md names the file the same way.
const FILE = text("store.file");

/** The store in a file's text (null: no file). `block`: why this run must not write over that file
 *  (only a missing file is a fresh store; an empty, damaged or newer one would be lost at the first save). */
export function readStore(raw: string | null): { store: Store; block?: string } {
  if (raw === null) return { store: emptyStore() };
  let d: Partial<Store> | null = null;
  try {
    d = JSON.parse(raw);
  } catch {
    /* handled below */
  }
  if (!d || typeof d !== "object" || Array.isArray(d)) return { store: emptyStore(), block: text("store.damaged", { file: FILE }) };
  // Agent-only rows (`m:<uuid>`) are never stored; an entry for one (an earlier version) is dropped.
  const hosts = Object.fromEntries(Object.entries(d.hosts ?? {}).filter(([id]) => !id.startsWith("m:")));
  const store = { ...emptyStore(), ...d, v: STORE_VERSION, hosts, tags: d.tags ?? {}, rules: d.rules ?? [], searches: d.searches ?? [] };
  return typeof d.v === "number" && d.v > STORE_VERSION ? { store, block: text("store.newer", { file: FILE }) } : { store };
}

/** Team members without write permission cannot change what the team shares: the next sync would drop it. */
export const readOnly = (s: Pick<S, "store" | "team"> = get()) => !!s.store.team?.enabled && s.team.me?.write === false;
export const useReadOnly = () => useHosts(readOnly);

/** What "Remove hosts" takes away, for its dialog. Permissions not known yet count as writing:
 *  the removal is kept and sent with the next sync. */
export function removeText(teamOn: boolean, ro: boolean): string {
  const org = text("remove.org");
  if (ro) return `${text("remove.ro")} ${org}`;
  if (teamOn) return `${text("remove.team")} ${org}`;
  return `${text("remove.all")} ${org}`;
}

// Set by load: the file on disk could not be read as this version's store, so it is never written.
let blocked = false;
let saveTimer = 0;
let teamTimer = 0;
let saving: Promise<void> = Promise.resolve();

export function flush(): Promise<void> {
  if (saveTimer) {
    clearTimeout(saveTimer);
    saveTimer = 0;
    if (blocked) return saving;
    const doc = JSON.stringify(get().store);
    saving = saving.then(() =>
      invoke("hosts_store_save", { doc }).then(
        () => set({ saveError: undefined }),
        (e) => set({ saveError: errorText(e) }),
      ),
    );
  }
  return saving;
}

/** Replace the store; `sharedChange` schedules a team sync. */
export function commit(next: Store, sharedChange = true) {
  set({ store: next });
  clearTimeout(saveTimer);
  saveTimer = window.setTimeout(flush, 400);
  if (sharedChange && next.team?.enabled) {
    clearTimeout(teamTimer);
    teamTimer = window.setTimeout(() => void teamSync(), 2500);
  }
}

function edit(ids: string[], f: (e: HostEntry, id: string) => HostEntry, sharedChange = true) {
  const s = get().store;
  const hosts = { ...s.hosts };
  const ro = sharedChange && readOnly();
  for (const id of ids) {
    if (!storeId(id)) continue; // never `hosts["__proto__"] = …`, nor an agent-only row
    const old = (Object.hasOwn(hosts, id) && hosts[id]) || {};
    const e = f({ ...old }, id);
    if (ro) Object.assign(e, { name: old.name, tags: old.tags });
    // Drop keys that became empty so the file stays small.
    for (const k of Object.keys(e) as (keyof HostEntry)[]) {
      const v = e[k];
      if (v === undefined || v === "" || v === false || (Array.isArray(v) && !v.length)) delete e[k];
    }
    if (Object.keys(e).length) hosts[id] = e;
    else delete hosts[id];
  }
  commit({ ...s, hosts }, sharedChange && !ro);
}

/** Sign-in, sign-out and cancel (the backend runs the browser flow); then the team view again. */
async function signInCall(cmd: "team_sign_in" | "team_sign_out" | "team_signin_cancel") {
  const t = get().team;
  set({ team: { ...t, signin: t.signin && { ...t.signin, busy: cmd === "team_sign_in" } } });
  let signin: SignIn | undefined;
  try {
    signin = await invoke<SignIn>(cmd);
  } catch {
    // The reason is in the state's note.
    signin = await invoke<SignIn>("team_signin_status", { check: false }).catch(() => undefined);
  }
  set({ team: { ...get().team, signin: signin ?? get().team.signin } });
  // A relay that refused this app is not asked for its invitations by itself.
  if (cmd === "team_sign_in" && useInvites.getState().on) void refreshInvites(true);
  if (get().store.team?.enabled) await actions.teamRefresh();
  else void loadPerms();
}

export const actions = {
  async load() {
    const [file, peers] = await Promise.all([
      invoke<string | null>("hosts_store_load").then(
        (raw) => readStore(raw ?? null),
        (e) => ({ store: emptyStore(), block: text("store.unread", { file: FILE, error: errorText(e) }) }),
      ),
      invoke<Peer[]>("hosts_peers").catch(() => []),
    ]);
    blocked = !!file.block;
    set({ store: file.store, peers: peers ?? [], loaded: true, saveError: file.block });
    if (get().store.team?.enabled) {
      void actions.teamRefresh();
    }
  },
  async reloadPeers() {
    set({ peers: (await invoke<Peer[]>("hosts_peers").catch(() => null)) ?? get().peers });
  },
  async refreshOnline() {
    const ids = [...new Set([...get().peers.map((p) => p.id), ...Object.keys(get().store.hosts), ...get().org.map((d) => d.id)])];
    if (!ids.length) return;
    set({ onlineState: get().online ? get().onlineState : "loading" });
    try {
      const on = await invoke<string[]>("hosts_online", { ids });
      const m = new Map<string, boolean>(ids.map((id) => [id, false]));
      for (const id of on ?? []) m.set(id, true);
      set({ online: m, onlineState: "ok" });
    } catch (e) {
      set({ onlineState: String(e).startsWith("unsupported") ? "unsupported" : "error" });
    }
  },
  addTags(ids: string[], tags: string[]) {
    const t = cleanTags(tags);
    if (t.length) edit(ids, (e) => ({ ...e, tags: cleanTags([...(e.tags ?? []), ...t]) }));
  },
  removeTags(ids: string[], tags: string[]) {
    edit(ids, (e) => ({ ...e, tags: (e.tags ?? []).filter((x) => !tags.includes(x)) }));
  },
  setName(id: string, name: string) {
    edit([id], (e) => ({ ...e, name: name.trim().slice(0, MAX_NAME) }));
  },
  setNotes(id: string, notes: string) {
    edit([id], (e) => ({ ...e, notes: notes.slice(0, MAX_NOTES) }), false);
  },
  setPinned(ids: string[], pinned: boolean) {
    edit(ids, (e) => ({ ...e, pinned }), false);
  },
  addHost(id: string, name: string, tags: string[]) {
    edit([id], (e) => ({ ...e, added: e.added ?? Math.floor(Date.now() / 1000), name: name.trim().slice(0, MAX_NAME) || e.name, tags: cleanTags([...(e.tags ?? []), ...tags]) }));
  },
  /** Forget a host: its store entry and the core's recent entry. Team-shared tags go on the next sync. */
  async remove(ids: string[]) {
    edit(ids, () => ({}));
    const recent = new Set(get().peers.map((p) => p.id));
    for (const id of ids) if (recent.has(id)) await invoke("remove_peer", { id }).catch(() => {});
    await actions.reloadPeers();
  },
  logSession(id: string, conn: string) {
    edit([id], (e) => ({ ...e, history: [{ t: Math.floor(Date.now() / 1000), conn }, ...(e.history ?? [])].slice(0, 50) }), false);
  },
  setStore(f: (s: Store) => Store, sharedChange = true) {
    const s = get().store;
    const ro = sharedChange && readOnly();
    commit(ro ? applyShared(f(s), shared(s)) : f(s), sharedChange && !ro);
  },
  setTeam(p: Partial<NonNullable<Store["team"]>>) {
    const s = get().store;
    commit({ ...s, team: { enabled: false, ...s.team, ...p } }, false);
  },
  signIn: () => signInCall("team_sign_in"),
  signOut: () => signInCall("team_sign_out"),
  signInCancel: () => signInCall("team_signin_cancel"),
  /** Identity, membership and org devices; then a tag sync. */
  async teamRefresh() {
    // Only what is asked here goes back into `team`: a sync can start or end meanwhile (`syncing`).
    const team: Partial<TeamInfo> = { error: undefined };
    const keep = () => ({ ...get().team, ...team });
    try {
      team.identity = get().team.identity ?? (await invoke<Identity>("team_identity"));
      // The relays' sign-in settings first (also takes up a stored sign-in), then who this app is.
      const signin = await invoke<SignIn>("team_signin_status", { check: true }).catch(() => undefined);
      if (signin) team.signin = signin;
      team.me = await invoke<TeamInfo["me"]>("team_me");
    } catch (e) {
      team.me = null;
      team.error = errorText(e);
      set({ team: keep(), org: [], status: [], statusRelays: [], statusError: undefined });
      void loadPerms();
      return;
    }
    set({ team: keep() });
    void loadPerms();
    if (get().store.team?.showOrg !== false) {
      const org = await invoke<OrgDevice[]>("team_devices").catch(() => null);
      if (org) set({ org });
      try {
        const r = await invoke<Parameters<typeof mergeStatus>[0]>("team_status");
        set({ status: mergeStatus(r), statusRelays: (r ?? []).map((x) => x.relay), statusError: statusNote(r) });
      } catch (e) {
        // statusNote has its own words for `unsupported:`; errorText would take the prefix off.
        const error = String(e).startsWith("unsupported: ") ? String(e) : errorText(e);
        set({ status: [], statusRelays: [], statusError: statusNote([{ relay: "", error }]) });
      }
    }
    await teamSync();
  },
};

const sameDoc = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** The merge base for `relay`'s document. None when nothing was synced there yet, or when its document
 *  is older than that (restored from a backup): the merge is then a union and deletes nothing.
 *  The base of 0.6 does not name its relay: it counts when there is `only` this one.
 *  shortcut: a restored relay whose revision has caught up is not noticed; a document id would show it. */
function baseFor(s: Store, relay: string, rev: number, only?: boolean): SharedDoc | null {
  const t = s.team;
  const b = t?.bases?.[relay] ?? (only && !t?.bases && t?.base ? { rev: t.rev ?? 0, doc: t.base } : null);
  return b && b.rev <= rev ? b.doc : null;
}

function synced(s: Store, relay: string, rev: number, doc: SharedDoc): Store {
  const { base: _base, rev: _rev, ...team } = s.team!;
  return { ...s, team: { ...team, bases: { ...team.bases, [relay]: { rev, doc } }, synced: Date.now() } };
}

/** Pull, merge, push (on a conflict: merge again with what won, up to 3 times), all with the one
 *  relay that answered the pull. */
export async function teamSync(): Promise<void> {
  const st = get();
  if (!st.store.team?.enabled || st.team.syncing || !st.team.me) return;
  set({ team: { ...st.team, syncing: true } });
  try {
    let cur = await invoke<{ relay: string; only?: boolean; rev: number; doc: unknown }>("team_tags_get");
    const { relay, only } = cur;
    for (let attempt = 0; attempt < 3; attempt++) {
      const remote = readShared(cur.doc);
      const store = get().store;
      const base = baseFor(store, relay, cur.rev, only);
      // Never synced as far as this file tells: what is here can be old, so the team's names win.
      const merged: SharedDoc = merge3(base, shared(store), remote, !base && !store.team?.bases);
      const canWrite = !!get().team.me?.write;
      if (!canWrite || sameDoc(merged, remote)) {
        // Read-only members take the team's doc as it is.
        const doc = canWrite ? merged : (remote ?? merged);
        commit(synced(applyShared(store, doc), relay, cur.rev, doc), false);
        break;
      }
      const r = await invoke<{ ok: boolean; rev?: number; conflict?: { rev: number; doc: unknown } }>("team_tags_put", { relay, rev: cur.rev, doc: JSON.stringify(merged) });
      if (r.ok) {
        const now = get().store;
        // What was edited here during the push is kept on top of what was sent.
        commit(synced(applyShared(now, merge3(shared(store), shared(now), merged)), relay, r.rev ?? cur.rev + 1, merged), false);
        break;
      }
      if (r.conflict) cur = { relay, ...r.conflict };
    }
    set({ team: { ...get().team, syncing: false, error: undefined } });
  } catch (e) {
    set({ team: { ...get().team, syncing: false, error: errorText(e) } });
  }
}
