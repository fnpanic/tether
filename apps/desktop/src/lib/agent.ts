// The health monitoring agent through Tether (spec 7.3, 7.4): what the session dialog and the
// practice's Settings line say. Everything in an answer comes from the other computer: the state
// picks the sentence, `detail` is only an added line, every field is clipped plain text.
import { clean } from "./hosts/sbom";
import { fromCore, locale, t } from "./lang";
import { PERM_TEXT } from "./signin";

/** `session_agent` (and the local status): `at` is unix seconds of the last change, 0 for none. */
export interface AgentAnswer {
  state: string;
  version: string;
  installed_by: string;
  detail: string;
  at: number;
}

export type AgentAction = "status" | "install" | "remove";
/** What a dialog button does: ask again (`status`), or open a confirmation. */
export type AgentOffer = "again" | "install" | "reinstall" | "remove";

export const AGENT_MENU = t("agent.menu");

export const OFFER_LABEL: Record<AgentOffer, string> = { again: t("agent.offer.again"), install: t("agent.offer.install"), reinstall: t("agent.offer.reinstall"), remove: t("agent.offer.remove") };

export const PROGRESS: Record<AgentAction, string> = {
  status: t("agent.progress.status"),
  install: t("agent.progress.install"),
  remove: t("agent.progress.remove"),
};

/** Text from the other computer: plain string, hidden characters (control, bidi, zero-width) removed, clipped. */
export const str = (v: unknown, n: number) => (typeof v === "string" ? clean(v, n) : "");

/** A unix time as a date; anything that is not one says so. */
export function agentDate(at: unknown): string {
  const d = typeof at === "number" && at > 0 && at < 1e11 ? new Date(at * 1000) : null;
  return d && !Number.isNaN(d.getTime()) ? d.toLocaleDateString(locale, { dateStyle: "medium" }) : "";
}

const BY: Record<string, string> = { policy: t("agent.by.policy"), session: t("agent.by.session") };
/** `installed_by` is the other side's word: only an own key of BY counts ("constructor" does not). */
const by = (v: unknown): string => (typeof v === "string" && Object.hasOwn(BY, v) ? BY[v] : "");

export interface AgentView {
  text: string;
  /** The remote computer's own line, clipped; empty when the state's sentence says it all or the same. */
  detail: string;
  /** Not what was asked for (the text says so in words too). */
  problem: boolean;
  offers: AgentOffer[];
}

const onDate = (a: AgentAnswer) => {
  const date = agentDate(a.at);
  return date && t("agent.on", { date });
};

/** The dialog for an answer; `did`: the action that brought it (an install's own result reads differently). */
export function agentView(a: AgentAnswer, did: AgentAction = "status"): AgentView {
  const version = str(a.version, 32);
  const v = version && t("agent.v", { v: version });
  const on = onDate(a);
  const detail = str(a.detail, 300);
  const line = fromCore(detail);
  const view = (text: string, offers: AgentOffer[], withDetail = false, problem = false): AgentView => ({ text, detail: withDetail && line !== text ? line : "", problem, offers });
  switch (a.state) {
    case "not-installed":
      return view(t("agent.none"), ["install"], did !== "status");
    case "installed": {
      // The host's own success line says the same once more.
      if (did === "install") return view(t("agent.done", { v }), ["remove"], !/^Installed .+; first report within five minutes\.$/.test(detail));
      const who = by(a.installed_by);
      // The agent's link names another Tether ID than this host's (spec 11.4): only a plain ID is shown.
      const id = /^linked to another ID \(([0-9A-Za-z_-]{1,40})\)$/.exec(detail)?.[1];
      return view(t("agent.installed", { v, on, who: who && ` (${who})`, other: id ? t("agent.other", { id }) : "" }), ["remove"], did !== "status");
    }
    case "installed-by-hand":
      return view(t("agent.byhand", { v }), ["remove"], did !== "status");
    case "removed-locally":
      return view(t("agent.removedlocally", { on }), ["reinstall"]);
    case "removed-by-tether":
      return view(did === "remove" ? t("agent.removed.now") : t("agent.removed", { on }), ["install"], did !== "status");
    case "failed":
      return view(t("agent.failed"), ["again", "install"], true, true);
    case "running":
      return view(t("agent.running"), ["again"]);
    case "unchanged":
      // A no-op: nothing was done on the remote computer (not recorded as an action).
      return view(did === "remove" ? t("agent.nothing.remove") : t("agent.nothing.install"), ["again"]);
    case "busy":
      // The host's reason (what runs, or "ask again in N minutes") is the added line.
      return view(t("agent.busy"), ["again"], true);
    case "not-allowed":
      return view(t("agent.notallowed"), [], true, true);
    case "needs-service":
      return view(t("agent.service"), [], false, true);
    case "not-supported":
      return view(t("agent.notsupported"), [], false, true);
    case "too-old":
      return view(t("agent.old"), [], false, true);
    default:
      return view(t("agent.unknown"), ["again"], true, true);
  }
}

export interface AgentConfirm {
  title: string;
  /** The warning that must be read first (install again after the practice removed it). */
  warn?: string;
  text: string;
  button: string;
  action: "install" | "remove";
}

/** The confirmation for a dialog button (not for "Ask again"). */
export function agentConfirm(offer: Exclude<AgentOffer, "again">, a: AgentAnswer): AgentConfirm {
  if (offer === "remove")
    return {
      title: t("agent.ask.remove"),
      text: t("agent.ask.remove.text") + (a.state === "installed-by-hand" ? t("agent.ask.remove.byhand") : ""),
      button: t("agent.ask.remove.do"),
      action: "remove",
    };
  if (offer === "reinstall")
    return {
      title: t("agent.ask.reinstall"),
      warn: t("agent.ask.reinstall.warn", { on: onDate(a) }),
      text: t("agent.ask.install.text"),
      button: t("agent.ask.reinstall.do"),
      action: "install",
    };
  return { title: t("agent.ask.install"), text: t("agent.ask.install.text"), button: t("agent.ask.install.do"), action: "install" };
}

/** The session menu item: the host takes the message only with control of mouse and keyboard; the
 *  team's `agent` permission is the viewer's to keep (the host cannot check it, design 12.4). */
export function agentMenu(viewOnly: boolean, controlOff: boolean, allowed = true): { disabled: boolean; hint: string } {
  if (!allowed) return { disabled: true, hint: PERM_TEXT.agent.missing };
  if (viewOnly) return { disabled: true, hint: t("agent.menu.viewonly") };
  if (controlOff) return { disabled: true, hint: t("agent.menu.control") };
  return { disabled: false, hint: t("agent.menu.hint") };
}

/** Settings on this computer (spec 7.3): read-only, only for an agent Tether installed. The main window: English. */
export function practiceLine(a: AgentAnswer | null | undefined): string | null {
  if (!a || a.state !== "installed") return null;
  const date = agentDate(a.at);
  const who = by(a.installed_by);
  return `Health monitoring agent: installed by Tether${date ? ` on ${date}` : ""} at your organisation's request${who ? ` (${who})` : ""}. What it reports: the health of this computer's software and, if your organisation collects it, the list of installed programs (see Tether's privacy policy). Remove it in Settings › Apps (Tether Monitor).`;
}
