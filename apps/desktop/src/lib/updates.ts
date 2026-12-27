// Update status text (Settings › About, Diagnostics). Kept out of UpdateCard.tsx for unit tests.
import type { UpdateStatus } from "../components/UpdateCard";
import { t } from "./lang";

/** One line for Settings and Diagnostics: where the update stands. */
export function updateLine(s: UpdateStatus): string {
  const parts = [s.version ? t("update.line.new", { v: s.version }) : t("update.line.current", { v: s.current })];
  if (s.rollout) parts.push(t("update.line.rollout", { v: s.rollout.version, n: s.rollout.percent }));
  if (s.phase === "staged") parts.push(t("update.line.staged"));
  if (s.phase === "halted") parts.push(t("update.line.halted"));
  if (s.stale) parts.push(t("update.line.stale"));
  return parts.join(" ");
}
