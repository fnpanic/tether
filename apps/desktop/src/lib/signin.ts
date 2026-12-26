// Staff sign-in (design 12.2, 12.4): what the Team dialog says about it, and what this app's team
// permissions allow in any window. The backend (oidc.rs, team.rs) holds the session and the tokens;
// none of them reaches the webview.
import { create } from "zustand";
import { invoke } from "./ipc";
import { fromCore, locale, t } from "./lang";
import { clean } from "./hosts/sbom";

export interface RelayAnswer {
  relay: string;
  ok: boolean;
  text: string;
}

/** `team_signin_status`: no token, only what may be shown. */
export interface SignIn {
  /** Whether the relays offer sign-in (null: not checked yet). */
  offered: boolean | null;
  /** Why sign-in cannot be used (unsigned, older or disagreeing settings, a provider address not allowed). */
  problem?: string | null;
  busy: boolean;
  signed_in: boolean;
  name?: string;
  upn?: string;
  roles?: string[];
  exp?: number;
  write?: boolean;
  audit?: boolean;
  sbom?: boolean;
  agent?: boolean;
  customers?: string[];
  relays: RelayAnswer[];
  /** Why the last sign-in failed or the session ended. */
  note?: string | null;
  /** A relay saw this sign-in used by another key. */
  alarm?: string | null;
}

export type Perm = "write" | "audit" | "sbom" | "agent";
export type Perms = Record<Perm, boolean>;

/** What each permission stands for, and the sentence when it is missing. */
export const PERM_TEXT: Record<Perm, { what: string; missing: string }> = {
  write: { what: t("perm.write"), missing: t("perm.write.missing") },
  audit: { what: t("perm.audit"), missing: t("perm.audit.missing") },
  sbom: { what: t("perm.sbom"), missing: t("software.role") },
  agent: { what: t("perm.agent"), missing: t("agent.menu.role") },
};

/** This app's permissions as the backend knows them (the session's, else the roster entry's; all
 *  allowed without team access). Any window: the session window has no host list of its own. */
export const usePerms = create<Perms>(() => ({ write: true, audit: true, sbom: true, agent: true }));
/** This build installs and removes the health monitoring agent (`TETHER_HEALTH_AGENT`, docs/health.md). */
export const useAgentBuild = create<boolean>(() => false);
export const loadPerms = () => {
  void invoke<boolean>("health_agent_build").then((on) => useAgentBuild.setState(on === true), () => {});
  return invoke<Perms & { signed_in: boolean }>("team_permissions").then(
    (p) => p && usePerms.setState({ write: p.write !== false, audit: p.audit !== false, sbom: p.sbom !== false, agent: p.agent !== false }),
    () => {},
  );
};

/** A backend sentence without the state prefix it carries (`provider:`, `timeout:`, …), or one per relay (`<relay>: … · <relay>: …`). */
const plain = (s: string) => {
  const text = s.replace(/^[a-z-]+: /, "");
  const whole = fromCore(text);
  return whole !== text ? whole : text.split(" · ").map((x) => x.replace(/^(\S+\.\S+: )?(.*)$/s, (_, relay = "", said) => relay + fromCore(said))).join(" · ");
};

const time = (at: number) => new Date(at * 1000).toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });

/** "May …; not: …" for a signed-in person, and the customers the relay limits them to. */
export function permissionLine(s: Partial<Perms> & { customers?: string[] }): string {
  const all: Perm[] = ["write", "audit", "sbom", ...(useAgentBuild.getState() ? (["agent"] as const) : [])];
  const may = all.filter((p) => s[p]).map((p) => PERM_TEXT[p].what);
  const not = all.filter((p) => !s[p]).map((p) => PERM_TEXT[p].what);
  const c = s.customers ?? ["*"];
  const scope = c.includes("*") ? "" : t("signin.scope", { list: c.join(", ") });
  return `${may.length ? t("signin.may", { list: may.join(", ") }) : t("signin.may.see")}${not.length ? t("signin.maynot", { list: not.join(", ") }) : ""}${scope}`;
}

export interface SignInView {
  /** Show the sign-in part at all (no relay offers sign-in: the team works as before, by key). */
  show: boolean;
  title: string;
  lines: string[];
  /** Sentences that need attention (a refusal, an ended session). */
  warn: string[];
  action: "sign-in" | "sign-out" | "cancel" | null;
}

/** The Team dialog's sign-in part. `member`: this app's key is on the team roster (it works without signing in). */
export function signInView(s: SignIn | undefined, member: boolean): SignInView {
  const none: SignInView = { show: false, title: "", lines: [], warn: [], action: null };
  if (!s || s.offered === null) return none;
  const refused = s.relays.filter((r) => !r.ok).map((r) => `${r.relay}: ${fromCore(r.text)}`);
  if (s.signed_in) {
    const roles = (s.roles ?? []).join(", ");
    return {
      show: true,
      // The provider's name and UPN without hidden characters (bidi, zero-width): they could make one person look like another.
      title: t("signin.as", { name: `${clean(s.name ?? "?", 128)}${s.upn ? ` (${clean(s.upn, 128)})` : ""}` }),
      lines: [roles ? t("signin.roles", { roles }) : t("signin.noroles"), permissionLine(s), ...(s.exp ? [t("signin.until", { time: time(s.exp) })] : [])],
      warn: refused,
      action: "sign-out",
    };
  }
  if (s.busy) return { show: true, title: t("signin.busy"), lines: [t("signin.busy.hint")], warn: [], action: "cancel" };
  if (s.problem) return { show: true, title: t("signin.no"), lines: [], warn: [fromCore(s.problem)], action: null };
  if (!s.offered) return none;
  const note = s.note ? [plain(s.note)] : [];
  const out = s.note === "Signed out.";
  return {
    show: true,
    title: t("signin.not"),
    lines: [member ? t("signin.member") : t("signin.ask"), ...(out ? note : [])],
    warn: note.length && !out ? note : refused,
    action: "sign-in",
  };
}
