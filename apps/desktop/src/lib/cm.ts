// Connection manager window: which requester is shown, and what the request says.
// The shown client never changes by itself: a request or message from someone else must not put
// its Accept button under a click or key press meant for the one on screen. Others get a mark.

import { t } from "./lang";

export interface CmClient {
  id: number;
  peer_id: string;
  name: string;
  authorized: boolean;
  is_file_transfer: boolean;
  is_view_camera?: boolean;
  is_terminal?: boolean;
  /** A terminal that runs as SYSTEM, not under the account of this computer's user. */
  terminal_full_rights?: boolean;
  /** Who the organisation's access list says it is; `name` is then the listed one. Only the core fills it. */
  verified?: { name: string; org: string; in_area: boolean } | null;
  /** Target of a port forward ("host:port"), empty otherwise. */
  port_forward?: string;
}

export interface CmState<C extends CmClient> {
  clients: C[];
  active: number | null;
  /** Clients that asked or wrote while another one was shown. */
  attention: number[];
}

export const cmEmpty = { clients: [], active: null, attention: [] };

/** A new client, or new facts about a known one (accepted, permission changed). */
export function cmAdd<C extends CmClient>(s: CmState<C>, c: C): CmState<C> {
  const known = s.clients.some((x) => x.id === c.id);
  const active = s.active ?? c.id;
  return {
    clients: known ? s.clients.map((x) => (x.id === c.id ? c : x)) : [...s.clients, c],
    active,
    attention: known || active === c.id || c.authorized ? s.attention : [...s.attention, c.id],
  };
}

/** The shown client went away: a running session takes its place, never a waiting request (its
 *  Accept would appear where End session just was); with only requests left the user picks one. */
export function cmRemove<C extends CmClient>(s: CmState<C>, id: number): CmState<C> {
  const clients = s.clients.filter((x) => x.id !== id);
  const active = s.active === id ? ([...clients].reverse().find((x) => x.authorized)?.id ?? null) : s.active;
  return { clients, active, attention: clients.filter((x) => s.attention.includes(x.id) || (active === null && !x.authorized)).map((x) => x.id) };
}

/** A chat message from `id`. */
export function cmNote<C extends CmClient>(s: CmState<C>, id: number): CmState<C> {
  return s.active === id || s.attention.includes(id) ? s : { ...s, attention: [...s.attention, id] };
}

export function cmShow<C extends CmClient>(s: CmState<C>, id: number): CmState<C> {
  return { ...s, active: id, attention: s.attention.filter((x) => x !== id) };
}

/** The request in one sentence: who (the ID is the fact, a name that is not verified is their claim) and what for. */
export function requestText(c: CmClient, id: string): string {
  const what = c.is_file_transfer
    ? t("cm.ask.files")
    : c.is_view_camera
      ? t("cm.ask.camera")
      : c.is_terminal
        ? t(c.terminal_full_rights ? "cm.ask.terminal.full" : "cm.ask.terminal")
        : c.port_forward
          ? t("cm.ask.network", { target: c.port_forward })
          : t("cm.ask.screen");
  if (c.verified) return t("cm.ask.verified", { who: t("cm.verified", c.verified), id, what }) + (c.verified.in_area ? "" : ` ${t("cm.verified.area")}`);
  return c.name ? t("cm.ask", { name: c.name, id, what }) : t("cm.ask.noname", { id, what });
}

/** The `health_agent` CM event (`{id, action, outcome}`, sent only when the host acted on a
 *  technician's install or remove): one line for this computer's user. Its fields come from the
 *  core but are not shown: only a known action gives a line, only its known success a specific one. */
export function agentLine(p: unknown): string | null {
  const { action, outcome } = (p && typeof p === "object" ? p : {}) as { action?: unknown; outcome?: unknown };
  if (action === "install") return outcome === "installed" ? t("cm.agent.installed") : t("cm.agent.install");
  if (action === "remove") return outcome === "removed-by-tether" ? t("cm.agent.removed") : t("cm.agent.remove");
  return null;
}
