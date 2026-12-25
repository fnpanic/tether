// The software list (SBOM) of a host, a part of its Health section (docs/health.md, "Software"). Everything
// from the document is plain text, cut by the reader (lib/hosts/sbom.ts).
import { useEffect, useMemo, useRef, useState } from "react";
import { Download } from "lucide-react";
import { Button } from "../ui";
import { invoke } from "../../lib/ipc";
import { fromCore, t } from "../../lib/lang";
import { errorText } from "../../lib/policy";
import { clip } from "../../lib/hosts/health";
import type { Host } from "../../lib/hosts/model";
import { exportName, filterPrograms, MAX_PROGRAMS, parse, sbomPlan, visibleRows } from "../../lib/hosts/sbom";
import { saveFile } from "./Dialogs";
import { day, Fold } from "./bits";

/** What a load for `sha` came back with: the text, or a line to show. */
type Load = { sha: string; raw: string } | { sha: string; note: string };

/** Asked for from the relay with the newest list when opened, and again when the summary says it changed
 *  (`sbom.sha`). A loaded document belongs to its `sha`: when the summary moves on, it is dropped, so neither the
 *  count nor Export can belong to an older list than the header's date. Export saves the text as the relay sent it. */
export function SoftwarePart({ h }: { h: Host }) {
  const s = h.status!;
  const sb = s.sbom!;
  const relay = s.sbomRelay ?? s.relay;
  const [open, setOpen] = useState(false);
  const [load, setLoad] = useState<Load | null>(null);
  const [filter, setFilter] = useState("");
  const [all, setAll] = useState(false);
  const [saved, setSaved] = useState("");
  const have = useRef<string | null>(null);
  const cur = load?.sha === sb.sha ? load : null;
  const raw = cur && "raw" in cur ? cur.raw : null;
  have.current = raw === null ? null : sb.sha;
  useEffect(() => {
    if (!sbomPlan(open, sb.sha, have.current).load) return;
    let live = true;
    const sha = sb.sha;
    setLoad(null);
    setSaved("");
    invoke<string>("team_status_sbom", { relay, uuid: s.uuid }).then(
      (text) => live && setLoad({ sha, raw: text }),
      (e) => {
        const m = errorText(e);
        if (live) setLoad({ sha, note: m.startsWith("none: ") ? t("software.none") : m.startsWith("too-large: ") ? t("software.large") : clip(fromCore(m.replace(/^[a-z-]+: /, "")), 300) });
      },
    );
    return () => {
      live = false;
    };
  }, [open, relay, s.uuid, sb.sha]);
  const doc = useMemo(() => (raw === null ? null : parse(raw)), [raw]);
  const rows = useMemo(() => (doc ? filterPrograms(doc.programs, filter) : []), [doc, filter]);
  const shown = visibleRows(rows, all);
  const d = doc?.device;
  const gb = d?.memory ? Math.max(1, Math.round(d.memory / 2 ** 30)) : 0;
  const device = d ? [[d.manufacturer, d.model].filter(Boolean).join(" "), d.serial && t("software.serial", { v: d.serial }), gb && `${gb} GB`].filter(Boolean).join(", ") : "";
  const n = doc?.programs.length ?? 0;
  const save = () => {
    setSaved("");
    saveFile(exportName(s.host, new Date().toISOString().slice(0, 10)), raw!, "application/vnd.cyclonedx+json").then(
      (ok) => {
        if (!ok) return;
        setSaved(t("software.exported"));
        void invoke("team_audit_export", { what: "sbom", rows: n, uuid: s.uuid }).catch(() => {});
      },
      (e) => setSaved(clip(errorText(e), 200)),
    );
  };
  return (
    <section aria-label={t("software")} className="mt-3 border-t border-hairline pt-2" data-testid="software-section">
      <div className="flex flex-wrap items-center justify-end gap-2">
        <h3 className="min-w-0 basis-full">
          <Fold label={t("software")} open={open} onToggle={() => setOpen((o) => !o)} extra={<span className="shrink-0 pl-2">{doc?.readable ? t(n === 1 ? "software.1" : "software.n", { n, day: day(sb.at) }) : t("software.date", { day: day(sb.at) })}</span>} />
        </h3>
        {raw !== null && (
          <Button size="sm" variant="secondary" className="shrink-0" onClick={save}>
            <Download size={14} /> {t("software.export")}
          </Button>
        )}
      </div>
      {open && (
        <div className="pb-2">
          {cur === null && <div className="text-footnote text-muted">{t("software.loading")}</div>}
          {cur && "note" in cur && <div className="text-footnote text-warn">{cur.note}</div>}
          {doc && !doc.readable && <div className="text-footnote text-warn">{t("software.unreadable")}</div>}
          {saved && (
            <div role="status" className="text-footnote text-muted">
              {saved}
            </div>
          )}
          {doc?.readable && (
            <>
              <input
                value={filter}
                onChange={(e) => setFilter(e.target.value.slice(0, 64))}
                onKeyDown={(e) => e.stopPropagation()}
                placeholder={t("software.filter")}
                aria-label={t("software.filter.label")}
                spellCheck={false}
                className="mt-1 h-8 w-full rounded-xl border border-hairline bg-parchment px-3 text-footnote text-ink outline-none placeholder:text-faint focus-visible:border-focus"
              />
              {rows.length === 0 && <div className="mt-1 text-footnote text-muted">{filter.trim() ? t("software.nomatch") : t("software.empty")}</div>}
              {rows.length > 0 && (
                <div role="region" aria-label={t("software.programs")} tabIndex={0} className="mt-1 max-h-[320px] overflow-auto rounded-xl border border-hairline">
                  <table className="w-full table-fixed text-left text-footnote">
                    <caption className="sr-only">{t("software.installed")}</caption>
                    <thead className="sticky top-0 bg-parchment text-muted">
                      <tr>
                        <th scope="col" className="w-[44%] px-2 py-1 font-semibold">
                          {t("software.name")}
                        </th>
                        <th scope="col" className="w-[20%] px-2 py-1 font-semibold">
                          {t("software.version")}
                        </th>
                        <th scope="col" className="w-[36%] px-2 py-1 font-semibold">
                          {t("software.publisher")}
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {shown.map((p, i) => (
                        <tr key={i} className="border-t border-hairline align-top">
                          <td className="break-words px-2 py-1 text-ink">
                            {p.name}
                            {p.product && <span className="ml-1 rounded bg-parchment px-1 text-muted">{p.role ? t("software.product.role", { role: p.role }) : t("software.product")}</span>}
                          </td>
                          <td className="break-words px-2 py-1 text-ink-80">{p.version}</td>
                          <td className="break-words px-2 py-1 text-ink-80">{p.publisher}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
              {rows.length > shown.length && (
                <Button size="sm" variant="ghost" className="mt-1" onClick={() => setAll(true)}>
                  {t("software.all", { n: rows.length })}
                </Button>
              )}
              {doc.capped && <div className="mt-1 text-footnote text-muted">{t("software.capped", { n: MAX_PROGRAMS })}</div>}
              {doc.truncated && (
                <div className="mt-1 text-footnote text-muted">
                  {t(doc.omitted === 1 ? "software.omitted.1" : "software.omitted.n", { n: doc.omitted })}
                </div>
              )}
              {device && (
                <div className="mt-1 break-words text-footnote text-ink-80">
                  <span className="font-semibold text-muted">{t("software.device")}</span> {device}
                </div>
              )}
            </>
          )}
        </div>
      )}
    </section>
  );
}
