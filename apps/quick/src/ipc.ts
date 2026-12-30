import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Lang } from "./lang";

export const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export interface Perm {
  name: "keyboard" | "clipboard" | "file" | "audio" | "restart";
  allowed: boolean;
  locked: boolean;
}

export interface Client {
  id: number;
  peer_id: string;
  name: string;
  authorized: boolean;
  is_file_transfer: boolean;
  is_view_camera: boolean;
  is_terminal: boolean;
  /** Port forwarding target, "" = none. */
  port_forward: string;
  /** Who the organisation's access list says it is; `name` is then the listed one. Only the core fills it. */
  verified?: { name: string; org: string; in_area: boolean } | null;
  /** The user allowed recording (the core also keeps it over a reconnect). */
  recording?: boolean;
  /** The user wants TetherQS back after a restart by this technician. */
  after_restart?: boolean;
  [perm: string]: unknown;
}

export interface State {
  /** The system's language: German, or English for any other. */
  lang: Lang;
  id: string;
  /** The ID was replaced, because a server knows the old one as another device. */
  moved: boolean;
  /** What stands in the way at the proxy: a key of PROXY (App.tsx), or "". */
  proxy: string;
  password: string;
  /** 1 registered at a relay, 0 connecting, below 0 offline. */
  status: number;
  version: string;
  elevated: boolean;
  blocked: boolean;
  /** Policy connect.incoming is off: every connection is refused. */
  incoming_off: boolean;
  /** macOS only. */
  mac: { screen: boolean; accessibility: boolean } | null;
  branding: {
    title: string;
    accent: string;
    welcome: string;
    elevate: boolean;
    approve_mode: string;
    consent_text: string;
    diagnostics: boolean;
    /** Help › Send to support (policy diagnostics.upload). */
    diagnostics_upload: boolean;
    /** Policy connect.chat. */
    chat: boolean;
    perms: Perm[];
    /** Custom app name (signed profile in this exe), null for plain TetherQS. */
    custom_app: string | null;
    /** data: URL of the custom app's logo, "" = none. */
    logo: string;
  };
  update: { available: string | null; notes: string; required: boolean; forced_at: number | null; installing: boolean; error: string | null; last_check: string | null; check_failed: boolean; progress: [number, number] | null; serial: number; stale: boolean; phase: string; waiting_idle: boolean };
  clients: Client[];
  /** What to say about an invitation link, null: none was used. */
  invite: { tone: "ok" | "wait" | "error"; text: string } | null;
  /** An invitation code can be typed (policy connect.invitations is not switched off). */
  invite_code: boolean;
  /** TetherQS can open again after a restart (Windows). */
  after_restart: boolean;
}

export interface Diagnostics {
  version: string;
  /** Where the source code of this build is. */
  source: string;
  id: string;
  /** This device's key fingerprint as the technician's session window shows it; "" until the first registration. */
  fingerprint: string;
  servers: string[];
  proxy: string;
  proxy_notice: string;
  elevated: boolean;
  policy_serial: number;
  policy_group: string | null;
}

export interface Probe {
  reachable: boolean;
  ms: number | null;
  error: string | null;
}

export const api = {
  state: () => invoke<State>("state"),
  refreshPassword: () => invoke("refresh_password"),
  /** Rejects when it cannot be a code; the rest is told in `State.invite`. */
  inviteCode: (code: string) => invoke("invite_code", { code }),
  authorize: (id: number) => invoke("cm_authorize", { id }),
  close: (id: number) => invoke("cm_close", { id }),
  chat: (id: number, text: string) => invoke("cm_chat", { id, text }),
  permission: (id: number, name: string, enabled: boolean) => invoke("cm_permission", { id, name, enabled }),
  afterRestart: (id: number, on: boolean) => invoke("after_restart", { id, on }),
  recordConsent: (connId: number, allow: boolean) => invoke("cm_record_consent", { connId, allow }),
  elevate: () => invoke("elevate"),
  macFix: (which: "screen" | "accessibility") => invoke("mac_fix", { which }),
  /** Result text ("… is up to date", "Version … is available"), also in `last_check`; rejects with the reason. */
  checkUpdate: () => invoke<string>("update_check"),
  /** Rejects while a session runs (the update restarts TetherQS). */
  installUpdate: () => invoke("update_install"),
  diagnostics: () => invoke<Diagnostics>("diagnostics"),
  diagnosticsProbe: (server: string) => invoke<Probe>("diagnostics_probe", { server }),
  openSource: () => invoke("source_open"),
  /** Upload the diagnostics bundle for a support ticket code; rejects with the message to show. */
  diagUpload: (ticket: string) => invoke("diag_upload", { ticket }),
  /** The health agent's pre-dialog waiting for an answer (spec 11.2), or null. */
  agentConsent: () => invoke<AgentConsent | null>("health_agent_consent_pending"),
  /** false: that dialog no longer waits (answered elsewhere or timed out). */
  agentConsentAnswer: (id: number, yes: boolean) => invoke<boolean>("health_agent_consent_answer", { id, yes }),
};

/** The health agent's pre-dialog: plain text from TetherQS's own backend. */
export interface AgentConsent {
  id: number;
  title: string;
  paragraphs: string[];
  yes: string;
  no: string;
}

/** A technician's question to record connection `conn_id`. */
export interface RecordConsent {
  conn_id: number;
  peer_name: string;
  text: string;
}

/** A pre-dialog is waiting: fetch it with `api.agentConsent`. */
export function onAgentConsent(cb: () => void) {
  return listen("health_agent_consent", () => cb());
}

/** Connection-manager events: add_connection, remove_connection, refused, policy, record_consent_request, health_agent. */
export function onCm(cb: (name: string, payload: any) => void) {
  return listen<{ name: string; payload: any }>("cm", (e) => cb(e.payload.name, e.payload.payload));
}

/** `123456789` → `123 456 789`. */
export function formatId(id: string): string {
  const d = id.replace(/\s+/g, "");
  return /^\d+$/.test(d) ? d.replace(/\B(?=(\d{3})+(?!\d))/g, " ") : d;
}
