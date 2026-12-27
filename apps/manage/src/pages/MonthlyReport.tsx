import { useEffect, useState } from "react";
import { Download, RefreshCw } from "lucide-react";
import { save } from "@tauri-apps/plugin-dialog";
import { useApp } from "../App";
import { inTauri, invoke } from "../lib/ipc";
import type { RelayState } from "../lib/activity";
import { fileName, gaps, lasted, months, notes, period, records, reportCsv, reportRows, summary, type ReportRow, type SessionReport } from "../lib/report";
import { paginate } from "../lib/paging";
import { Button, ErrorText, IconButton, Label, Pager, Select, Sub, Table } from "../components/ui";

const ALL = "*";
const monthName = (m: string) => new Date(period(m).from * 1000).toLocaleDateString("en", { month: "long", year: "numeric" });

/** Every session of a month with its notes, for one customer or all. */
export function MonthlyReport() {
  const { toast } = useApp();
  // The last month that is over.
  const [month, setMonth] = useState(() => months()[1]);
  const [customer, setCustomer] = useState(ALL);
  const [data, setData] = useState<{ rows: ReportRow[]; gaps: string[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [again, setAgain] = useState(0);
  const [page, setPage] = useState(0);

  useEffect(() => {
    let current = true;
    setError(null);
    setData(null);
    const p = period(month);
    (async () => {
      const report = await invoke<SessionReport>("session_report", { since: p.since, until: p.until });
      // To the end of the log: a note may be corrected long after the month.
      const team = await invoke<{ relays: RelayState[] }>("team_activity", { filter: { since: p.since, event: "session-note", lines: true }, deep: true });
      if (current) setData({ rows: reportRows(records(report), notes(team.relays), report.customers, p), gaps: gaps(report, team.relays) });
    })().catch((e) => current && setError(e.message));
    return () => void (current = false);
  }, [month, again]);
  useEffect(() => setPage(0), [month, customer]);

  const count = new Map<string, number>();
  for (const r of data?.rows ?? []) count.set(r.customer, (count.get(r.customer) ?? 0) + 1);
  // Chosen for another month and not in this one: stays, with nothing in it.
  if (customer !== ALL && customer) count.set(customer, count.get(customer) ?? 0);
  const names = [...count.keys()].filter(Boolean).sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
  const rows = (data?.rows ?? []).filter((r) => customer === ALL || r.customer === customer);
  const pg = paginate(rows, page);

  const exportCsv = async () => {
    const name = fileName(month, customer === ALL ? null : customer, !!data?.gaps.length);
    const path = inTauri ? await save({ defaultPath: name, filters: [{ name: "CSV", extensions: ["csv"] }] }) : name;
    if (!path) return;
    try {
      await invoke("text_save", { path, text: reportCsv(rows) });
      // Recorded on the relays as this person's export.
      invoke("audit_export", { what: "sessions", rows: rows.length }).catch(() => {});
      toast(`Saved ${rows.length} rows`);
    } catch (e: any) {
      setError(e.message);
    }
  };

  return (
    <>
      <div className="mb-3 flex flex-wrap items-end gap-3">
        <Label text="Month">
          <Select value={month} onChange={(e) => setMonth(e.target.value)}>
            {months().map((m) => (
              <option key={m} value={m}>
                {monthName(m)}
              </option>
            ))}
          </Select>
        </Label>
        <Label text="Customer">
          <Select value={customer} onChange={(e) => setCustomer(e.target.value)}>
            <option value={ALL}>All customers{data && ` (${data.rows.length})`}</option>
            <option value="">No customer{data && ` (${count.get("") ?? 0})`}</option>
            {names.map((c) => (
              <option key={c} value={c}>
                {c} ({count.get(c)})
              </option>
            ))}
          </Select>
        </Label>
        <div className="ml-auto flex items-center gap-2">
          <Button size="sm" onClick={exportCsv} disabled={!rows.length}>
            <Download size={14} /> Export CSV
          </Button>
          <IconButton label="Refresh" onClick={() => setAgain(again + 1)}>
            <RefreshCw size={16} />
          </IconButton>
        </div>
      </div>
      <p className="mb-2 text-caption text-muted" role="status" data-testid="report-summary">
        {data ? summary(rows) + (month === months()[0] ? " so far" : "") : error ? null : "Reading the whole month from every relay…"}
      </p>
      <ErrorText error={error} />
      {data?.gaps.map((g, i) => (
        <p key={i} role="alert" className="mb-2 select-text break-words rounded-lg border border-danger/50 p-3 text-caption text-danger">
          This report is incomplete: {g}
        </p>
      ))}
      <Table head={["Start", "Computer", "Technician", "Ticket", "Outcome", "Note", "Duration"]} empty={data && !rows.length ? customer === ALL ? "No session in this month." : "No session of this choice in this month." : false}>
        {pg.items.map((r) => (
          <tr key={r.key} className="align-top" data-testid="report-row">
            <td className="whitespace-nowrap">
              <p>{new Date(r.start * 1000).toLocaleDateString()}</p>
              <Sub>{new Date(r.start * 1000).toLocaleTimeString()}</Sub>
            </td>
            <td className="select-text">
              <p className="whitespace-nowrap font-mono">{r.id}</p>
              <Sub>{r.customer ? `Customer ${r.customer}` : "No customer"}</Sub>
            </td>
            <td className="select-text">
              {r.peer_name && <p>{r.peer_name}</p>}
              <Sub mono>{r.peer_id || "–"}</Sub>
            </td>
            <Each r={r} show="reference" />
            <Each r={r} show="outcome" />
            <td className="max-w-[320px] select-text">
              {r.notes.map((n, i) => (
                <div key={i} className="mb-1 last:mb-0">
                  <p className="whitespace-pre-line break-words">{n.text}</p>
                  <Sub>{n.author}</Sub>
                </div>
              ))}
              {!r.notes.length && <span className="text-muted">none</span>}
            </td>
            <td className={r.seconds === null ? "" : "whitespace-nowrap"}>{lasted(r)}</td>
          </tr>
        ))}
      </Table>
      <Pager {...pg} onPage={setPage} noun="sessions" />
      <p className="mt-3 text-footnote text-muted">
        Times and computers are what the customers' computers reported. The note and its author are signed by the technician's app; whether they were in that session is not checked.
      </p>
    </>
  );
}

/** What each person wrote; whose it is as soon as there are several. */
function Each({ r, show }: { r: ReportRow; show: "reference" | "outcome" }) {
  return (
    <td className="select-text break-words">
      {r.notes.map((n, i) => n[show] && (
        <div key={i} className="mb-1 last:mb-0">
          <p>{n[show]}</p>
          {r.notes.length > 1 && <Sub>{n.author}</Sub>}
        </div>
      ))}
    </td>
  );
}
