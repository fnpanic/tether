import { t } from "./lang";

/** The core's per-computer switches behind the menu. */
export const TOGGLES = ["disable-audio", "disable-clipboard", "enable-file-copy-paste", "show-remote-cursor"];

export interface SessionOption {
  name: string;
  label: string;
  hint: string;
  on: boolean;
  disabled: boolean;
}

/** The lines of the "Session options" menu. `denied`: permissions the host reported as off;
 *  `blocked`: the host's own answer about its mouse and keyboard. */
export function sessionOptions(s: { toggles: Record<string, boolean>; denied: string[]; blocked: boolean; viewOnly: boolean; controlOff: boolean; canBlock: boolean }): SessionOption[] {
  const line = (name: string, label: string, hint: string, on: boolean, permission?: string, needs = true): SessionOption => {
    const off = !!permission && s.denied.includes(permission);
    return { name, label, hint: off ? t("opt.denied") : hint, on: on && !off && needs, disabled: off || !needs };
  };
  // The host shares copied files only while the clipboard is on too.
  const clipboard = !s.toggles["disable-clipboard"] && !s.denied.includes("clipboard");
  const lines = [
    line("disable-audio", t("opt.audio"), t("opt.audio.hint"), !s.toggles["disable-audio"], "audio"),
    line("disable-clipboard", t("opt.clipboard"), t(s.viewOnly ? "opt.viewonly" : "opt.clipboard.hint"), !s.toggles["disable-clipboard"], "clipboard", !s.viewOnly),
    line("enable-file-copy-paste", t("opt.files"), t(s.viewOnly ? "opt.viewonly" : clipboard ? "opt.files.hint" : "opt.files.needs"), !!s.toggles["enable-file-copy-paste"], "file", !s.viewOnly && clipboard),
    // View only always shows it.
    { ...line("show-remote-cursor", t("opt.pointer"), t("opt.pointer.hint"), s.viewOnly || !!s.toggles["show-remote-cursor"]), disabled: s.viewOnly },
  ];
  // A block that is on can always be ended.
  if (s.canBlock) lines.push(s.blocked ? { name: "block-input", label: t("opt.block"), hint: t("opt.block.hint"), on: true, disabled: false } : line("block-input", t("opt.block"), t(s.viewOnly ? "opt.viewonly" : "opt.block.hint"), false, "block_input", !s.viewOnly && !s.controlOff));
  return lines;
}
