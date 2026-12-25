import { fromCore, t } from "./lang";

/**
 * Windows admin prompts (UAC) on a TetherQS host. The core reports them as msgboxes
 * (`custom-uac-nocancel`, `custom-elevated-foreground-nocancel`) and withdraws them with
 * `cancel_msgbox` (tag `<type>-<title>-<text>-<link>`). They are notices: the session goes on.
 */
export type HostNote = "uac" | "elevated-window";

/** The notice a msgbox type or cancel_msgbox tag is about, or null. */
export function hostNote(typeOrTag: string): HostNote | null {
  if (typeOrTag.startsWith("custom-uac-nocancel")) return "uac";
  if (typeOrTag.startsWith("custom-elevated-foreground-nocancel")) return "elevated-window";
  return null;
}

export const NOTE_TEXT: Record<HostNote, string> = {
  uac: t("uac.note"),
  "elevated-window": t("uac.window"),
};

export const ADMIN_ON = t("uac.on");
export const DECLINED = t("uac.declined");
// Any other prompt (a program, a protected folder): its answer stays on the remote computer.
export const CLOSED = t("uac.closed");

/** Time for the host to report admin access after a UAC prompt closed (helper start, 1 s polling). */
export const UAC_SETTLE_MS = 5000;

/**
 * What to tell the technician once a UAC prompt closed and settled. Only Tether's own request has a
 * known meaning: no admin access afterwards means No (or closed). The host cannot learn how other
 * prompts were answered (consent.exe runs as SYSTEM).
 */
export function uacOutcome(adminOn: boolean, requested: boolean): string | null {
  if (adminOn) return null; // portable_service says so (ADMIN_ON)
  return requested ? DECLINED : CLOSED;
}

/** The host's answer to "Request admin access" (core ElevationResponse) when it failed. */
export function elevationError(text: string): string {
  if (/no need/i.test(text)) return t("uac.already");
  if (/no permission/i.test(text)) return t("uac.nocontrol");
  return t("uac.failed", { error: fromCore(text) });
}
