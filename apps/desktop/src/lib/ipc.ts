import { Channel, invoke as tauriInvoke } from "@tauri-apps/api/core";
import { emitTo, listen as tauriListen, type UnlistenFn } from "@tauri-apps/api/event";
import { t } from "./lang";
import { mock } from "./mock";

export const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** Close this window. In a browser (mock): the tab if a script opened it, else back to the home view. */
export async function closeWindow() {
  if (inTauri) return (await import("@tauri-apps/api/window")).getCurrentWindow().close();
  window.close();
  if (!window.closed) {
    location.hash = "";
    location.reload(); // the route is read once at start
  }
}

export function invoke<T = void>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return inTauri ? tauriInvoke<T>(cmd, args) : mock.invoke<T>(cmd, args);
}

export interface Evt<T = any> {
  name: string;
  payload: T;
}

/** Events the core sent to this window only: a plain `listen` (target Any) also receives every
 *  other session window's events in the same process. */
export async function listen(event: "session" | "cm" | "password", cb: (e: Evt) => void): Promise<UnlistenFn> {
  if (!inTauri) return mock.listen(event, cb);
  const { getCurrentWebviewWindow } = await import("@tauri-apps/api/webviewWindow");
  const label = getCurrentWebviewWindow().label;
  return tauriListen<Evt>(event, (e) => cb(e.payload), { target: { kind: "WebviewWindow", label } });
}

/** A `session` event from the first window of a session to its second one (label as in second.rs). */
export function tellSecond(key: string, name: string, payload: unknown) {
  const sent = inTauri ? emitTo({ kind: "WebviewWindow", label: `s-${key}-2` }, "session", { name, payload }) : mock.invoke("tell_second", { name, payload });
  sent.catch(() => {});
}

/** `listen` for effects: `off` is synchronous and also works before the listener is registered
 *  (React StrictMode runs cleanup right away), so no listener leaks and no event arrives twice.
 *  `ready` resolves once events are delivered; it rejects when `off` came first. */
export function subscribe(event: "session" | "cm" | "password", cb: (e: Evt) => void): { off: () => void; ready: Promise<void> } {
  let un: UnlistenFn | null = null;
  let dead = false;
  const ready = listen(event, (e) => !dead && cb(e)).then((u) => {
    if (dead) {
      u();
      throw new Error("unsubscribed");
    }
    un = u;
  });
  ready.catch(() => {});
  return {
    off: () => {
      dead = true;
      un?.();
    },
    ready,
  };
}

export function videoChannel(onPacket: (buf: ArrayBuffer) => void): Channel<ArrayBuffer> | null {
  // Mock mode: a plain object the mock backend calls (see mock.ts session_start).
  if (!inTauri) return { onmessage: onPacket } as unknown as Channel<ArrayBuffer>;
  const ch = new Channel<ArrayBuffer>();
  ch.onmessage = onPacket;
  return ch;
}

export interface Status {
  id: string;
  password: string;
  status: number;
  key_confirmed: boolean;
  /** "" | "held <code>" | "held-partly <code>" | "moved": what the servers say about this ID. */
  id_notice: string;
  /** "" | "sign-in" | "pac" | "wpad": see [proxyText]. */
  proxy_notice: string;
  installed: boolean;
  /** Windows asks for an administrator before protected settings change. */
  needs_admin: boolean;
  version: string;
  /** Where the source code of this build is. */
  source: string;
}

/** What the hosting process says about the network's proxy, for the user ("": nothing to do). */
export function proxyText(notice: string | undefined): string {
  switch (notice) {
    case "sign-in":
      return t("proxy.signin");
    case "pac":
      return t("proxy.pac");
    case "wpad":
      return t("proxy.wpad");
    default:
      return "";
  }
}

export interface Peer {
  id: string;
  hostname: string;
  username: string;
  platform: string;
}

export const api = {
  status: () => invoke<Status>("status"),
  takeNewId: () => invoke("take_new_id"),
  refreshPassword: () => invoke("refresh_password"),
  setPermanentPassword: (password: string) => invoke("set_permanent_password", { password }),
  getOption: (key: string) => invoke<string>("get_option", { key }),
  setOption: (key: string, value: string) => invoke("set_option", { key, value }),
  tfaEnabled: () => invoke<boolean>("tfa_enabled"),
  tfaBegin: () => invoke<string>("tfa_begin"),
  tfaConfirm: (code: string) => invoke("tfa_confirm", { code }),
  tfaDisable: () => invoke("tfa_disable"),
  recentPeers: () => invoke<Peer[]>("recent_peers"),
  removePeer: (id: string) => invoke("remove_peer", { id }),
  /** Undo of the last removePeer. */
  restorePeer: (id: string) => invoke("restore_peer", { id }),
  installService: () => invoke("install_service"),
  /** `from`: live session key whose login a file transfer to the same peer reuses. */
  openSession: (peer: string, conn?: string, from?: string) => invoke<string>("open_session", { peer, conn, from }),
};

/** Display an ID as `123 456 789`. */
export function formatId(id: string): string {
  const d = id.replace(/\s+/g, "");
  if (!/^\d+$/.test(d)) return d;
  return d.replace(/\B(?=(\d{3})+(?!\d))/g, " ");
}
