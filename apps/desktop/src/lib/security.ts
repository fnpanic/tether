// Mirrors src-tauri/src/security.rs::check_password_strength so the UI can guide before submit.
// The Rust check is authoritative.

import { t } from "./lang";

export function passwordStrength(pw: string): { ok: boolean; hint: string } {
  if (!pw) return { ok: false, hint: t("pw.rule") };
  const n = [...pw].length;
  if (n < 12) return { ok: false, hint: t(n === 11 ? "pw.more.1" : "pw.more.n", { n: 12 - n }) };
  if (pw.length > 128) return { ok: false, hint: t("pw.max") };
  const classes = [/[a-z]/, /[A-Z]/, /[0-9]/, /[^A-Za-z0-9]/].filter((r) => r.test(pw)).length;
  if (classes < 3) return { ok: false, hint: t("pw.mix") };
  return { ok: true, hint: t("pw.strong") };
}
