// Right-hand panel for the host under the cursor: actions, name, tags, notes, facts, history.
import { useEffect, useRef, useState } from "react";
import { ArrowRight, Copy, Eye, FolderSync, History, Pin, PinOff, SquareTerminal, Trash2 } from "lucide-react";
import { Button, copyText, IconButton, PlatformIcon } from "../ui";
import { api, formatId, invoke } from "../../lib/ipc";
import { label, type Host, type StatusSummary, type Store } from "../../lib/hosts/model";
import { actions, useHosts, useReadOnly } from "../../lib/hosts/store";
import { errorText, isOn, usePolicy } from "../../lib/policy";
import { lang, locale, t } from "../../lib/lang";
import { ago, OnlineDot, osName, TagChip, TagInput } from "./bits";
import { HealthSection, useStatusHost } from "./Health";

interface AuditRow {
  ts: number;
  action: string;
  peer_id?: string;
  peer_name?: string;
  conn_type?: string;
  session_id?: string;
  ip?: string;
}
/** `missing`: the relays whose records could not be read. */
interface AuditLog {
  rows: AuditRow[];
  missing: string[];
}

const CONN: Record<string, string> = { default: t("conn.control"), "file-transfer": t("ft.title"), "view-only": t("viewonly"), remote: t("conn.control"), file_transfer: t("ft.title"), terminal: t("conn.terminal"), port_forward: t("conn.port"), view_camera: t("conn.camera") };

export function Detail({
  h,
  meta,
  known,
  canConnect,
  mayTerminal,
  onConnect,
  onToast,
  onRemove,
  nameOf,
  holderOf,
}: {
  h: Host;
  meta: Store["tags"];
  known: string[];
  canConnect: boolean;
  /** The access list gives this app the right to terminals. */
  mayTerminal: boolean;
  onConnect: (id: string, kind: "default" | "file-transfer" | "view-only" | "terminal") => void;
  onToast: (m: string) => void;
  onRemove: (ids: string[]) => void;
  /** A host row's name by its ID (the host an agent claims to be). */
  nameOf?: (id: string) => string | undefined;
  /** The health summary already joined to a host row (a claim to it cannot be linked). */
  holderOf?: (id: string) => StatusSummary | "conflict" | undefined;
}) {
  const entry = useHosts((s) => (Object.hasOwn(s.store.hosts, h.id) ? s.store.hosts[h.id] : undefined));
  const me = useHosts((s) => s.team.me);
  const teamOn = useHosts((s) => !!s.store.team?.enabled);
  const [name, setName] = useState(h.name);
  const [notes, setNotes] = useState(h.notes);
  const [audit, setAudit] = useState<AuditLog | string | null>(null);
  // This app's own ID, once the log is there: one can add a note to one's own sessions.
  const [ownId, setOwnId] = useState("");
  const mayNote = isOn(usePolicy(), "session.note", false) && me?.notes === true;
  const ro = useReadOnly();
  const report = useStatusHost(h);
  // Mounted per host (key = id). What was typed and is not saved yet: saved on blur, and on unmount,
  // because clicking another row removes this panel before the field loses the focus.
  const edit = useRef<{ name?: string; notes?: string }>({});
  const save = () => {
    const e = edit.current;
    edit.current = {};
    if (e.name !== undefined) actions.setName(h.id, e.name);
    if (e.notes !== undefined) actions.setNotes(h.id, e.notes);
  };
  useEffect(() => save, []); // eslint-disable-line react-hooks/exhaustive-deps

  const loadAudit = () => {
    setAudit(t("loading"));
    api.status().then((s) => setOwnId(s.id), () => {});
    invoke<AuditLog>("team_audit", { device: h.id, since: Math.floor(Date.now() / 1000) - 90 * 86400 })
      .then(setAudit)
      .catch((e) => setAudit(errorText(e)));
  };
  const why = canConnect ? undefined : t("hosts.noconnect");
  const history = entry?.history ?? [];

  return (
    <aside aria-label={t("detail")} className="flex w-[320px] shrink-0 flex-col overflow-y-auto *:shrink-0 border-l border-hairline bg-canvas px-5 py-5">
      <div className="flex items-start gap-3">
        <div className="grid h-11 w-11 shrink-0 place-items-center rounded-xl bg-parchment text-muted">
          <PlatformIcon platform={h.os} size={22} />
        </div>
        <div className="min-w-0 flex-1">
          <div className="truncate text-callout font-semibold" title={label(h)}>
            {label(h)}
          </div>
          <div className="flex items-center gap-1.5 font-mono text-footnote text-muted">
            <OnlineDot s={h.online} />
            {formatId(h.id)}
            <IconButton
              label={t("home.id.copy")}
              className="!h-6 !w-6"
              onClick={() => copyText(h.id, t("copied", { what: "ID" }), onToast)}
            >
              <Copy size={12} />
            </IconButton>
          </div>
        </div>
        {!h.agentOnly && (
          <IconButton label={h.pinned ? t("unpin") : t("pin")} active={h.pinned} onClick={() => actions.setPinned([h.id], !h.pinned)}>
            {h.pinned ? <PinOff size={16} /> : <Pin size={16} />}
          </IconButton>
        )}
      </div>

      {h.agentOnly ? (
        <div className="mt-4 rounded-xl bg-parchment px-3 py-2 text-footnote text-muted">
          {h.conflict
            ? t("detail.agent.conflict", { name: nameOf?.(h.status?.tether_id ?? "") || h.status?.tether_id || "" })
            : h.status?.claimed_id
              ? t("detail.agent.unlinked")
              : h.status?.no_claim || (typeof report === "object" && report?.no_claim)
                ? t("detail.agent.dismissed")
                : t("detail.agent.only")}
        </div>
      ) : (
        <>
          <div className="mt-4 flex gap-2" title={why}>
            <Button variant="primary" size="md" className="flex-1" disabled={!canConnect} onClick={() => onConnect(h.id, "default")}>
              {t("login.connect")} <ArrowRight size={15} />
            </Button>
            <Button variant="secondary" size="md" className="!px-3" disabled={!canConnect} onClick={() => onConnect(h.id, "file-transfer")} aria-label={t("files")} title={t("detail.files.keys")}>
              <FolderSync size={16} />
            </Button>
            <Button variant="secondary" size="md" className="!px-3" disabled={!canConnect} onClick={() => onConnect(h.id, "view-only")} aria-label={t("viewonly")} title={t("detail.view.keys")}>
              <Eye size={16} />
            </Button>
            {mayTerminal && (
              <Button variant="secondary" size="md" className="!px-3" disabled={!canConnect} onClick={() => onConnect(h.id, "terminal")} aria-label={t("term.title")} title={t("detail.terminal")}>
                <SquareTerminal size={16} />
              </Button>
            )}
          </div>
          <div className="mt-2 text-footnote text-muted">{t("detail.keys")}</div>
        </>
      )}

      {/* An agent-only row is not a host of the list: no name, tags, notes or pin (never stored or shared). */}
      {!h.agentOnly && (
        <>
      <label className="mt-6 flex items-center justify-between text-footnote font-semibold text-muted" htmlFor="host-name">
        {t("software.name")} {ro && <span className="font-normal">{t("team.managed")}</span>}
      </label>
      <input
        id="host-name"
        value={name}
        placeholder={h.hostname || t("detail.name")}
        disabled={ro}
        onChange={(e) => setName((edit.current.name = e.target.value.slice(0, 64)))}
        onBlur={save}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter" || e.key === "Escape") (e.target as HTMLInputElement).blur();
        }}
        className="mt-1 h-8 rounded-xl border border-hairline bg-parchment px-3 text-caption outline-none placeholder:text-faint focus-visible:border-focus disabled:text-muted"
      />

      <div className="mt-5 flex items-center justify-between text-footnote font-semibold text-muted">
        {t("tags")} {ro && <span className="font-normal">{t("team.managed")}</span>}
      </div>
      <div className="mt-1.5 flex flex-wrap gap-1">
        {h.tags.map((t) => (
          <TagChip key={t} tag={t} meta={meta} onRemove={ro ? undefined : () => actions.removeTags([h.id], [t])} />
        ))}
        {h.auto.map((t) => (
          <TagChip key={t} tag={t} meta={meta} auto />
        ))}
      </div>
      {!ro && (
        <div className="mt-2">
          <TagInput inputId="detail-tag" known={known} onAdd={(t) => actions.addTags([h.id], [t])} placeholder={t("detail.tag")} />
        </div>
      )}
        </>
      )}

      {h.conflict && !h.status && (
        <div data-testid="health-conflict-host" role="alert" className="mt-5 rounded-xl bg-parchment px-3 py-2 text-footnote text-danger">
          {t("detail.conflict.1")} <span className="font-mono">id:m:</span>{t("detail.conflict.2")}
        </div>
      )}
      {h.status && <HealthSection h={h} reply={report} lang={lang} nameOf={nameOf} holderOf={holderOf} />}

      {!h.agentOnly && (
        <>
      <label className="mt-5 flex items-center justify-between text-footnote font-semibold text-muted" htmlFor="host-notes">
        {t("detail.notes")} <span className="font-normal">{t("detail.notes.local")}</span>
      </label>
      <textarea
        id="host-notes"
        value={notes}
        rows={4}
        placeholder={t("detail.notes.hint")}
        onChange={(e) => setNotes((edit.current.notes = e.target.value.slice(0, 4000)))}
        onBlur={save}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Escape") (e.target as HTMLTextAreaElement).blur();
        }}
        className="mt-1 resize-none rounded-xl border border-hairline bg-parchment px-3 py-2 text-caption outline-none placeholder:text-faint focus-visible:border-focus"
      />
        </>
      )}

      <dl className="mt-5 grid grid-cols-[88px_1fr] gap-x-3 gap-y-1.5 text-footnote">
        {(
          [
            [t("detail.hostname"), h.hostname],
            [t("detail.user"), h.user],
            [t("detail.os"), h.os && `${osName(h.os)} · ${h.os}`],
            [t("software.version"), h.version],
            [t("detail.last"), h.last ? `${ago(h.last)} · ${new Date(h.last * 1000).toLocaleString(locale)}` : ""],
            [t("detail.heartbeat"), h.seen ? ago(h.seen) : ""],
            [t("detail.source"), [h.recent || h.last ? t("hosts.recent") : "", h.manual ? t("detail.source.manual") : "", h.org ? `${t("hosts.org")} (${h.profile})` : ""].filter(Boolean).join(" · ")],
          ] as const
        )
          .filter(([, v]) => v)
          .map(([k, v]) => (
            <div key={k} className="contents">
              <dt className="text-muted">{k}</dt>
              <dd className="min-w-0 truncate text-ink-80" title={String(v)}>
                {v}
              </dd>
            </div>
          ))}
      </dl>

      <div className="mt-5 flex items-center gap-2 text-footnote font-semibold text-muted">
        <History size={13} /> {t("detail.history")}
      </div>
      {history.length === 0 && <div className="mt-1 text-footnote text-muted">{t("detail.history.none")}</div>}
      <ul className="mt-1 space-y-0.5">
        {history.slice(0, 8).map((x) => (
          <li key={x.t + x.conn} className="flex justify-between text-footnote">
            <span className="text-ink-80">{CONN[x.conn] ?? x.conn}</span>
            <span className="text-muted">{ago(x.t)}</span>
          </li>
        ))}
      </ul>
      {teamOn && me?.audit && !h.agentOnly && (
        <div className="mt-3">
          {audit === null ? (
            <Button size="sm" variant="pearl" onClick={loadAudit}>
              {t("detail.log.load")}
            </Button>
          ) : typeof audit === "string" ? (
            <div className="text-footnote text-muted">{audit}</div>
          ) : (
            <ul aria-label={t("detail.log")} className="space-y-0.5">
              {audit.missing.length > 0 && <li className="text-footnote text-muted">{t("detail.log.missing", { relays: audit.missing.join(", ") })}</li>}
              {audit.rows.length === 0 && <li className="text-footnote text-muted">{audit.missing.length ? t("detail.log.noother") : t("detail.log.none")}</li>}
              {audit.rows.slice(0, 20).map((r, i) => (
                <li key={i} className="flex justify-between gap-2 text-footnote">
                  <span className="truncate text-ink-80" title={r.ip}>
                    {r.action === "login" ? `${r.peer_name || r.peer_id || t("detail.log.someone")} · ${CONN[r.conn_type ?? ""] ?? t("detail.log.session")}` : r.action === "disconnect" ? t("detail.log.disconnect") : r.action}
                  </span>
                  <span className="shrink-0 text-muted">
                    {mayNote && r.action === "login" && r.peer_id === ownId && Number(r.session_id) > 0 && (
                      <button aria-label={`${t("note.write")} ${ago(r.ts)}`} className="mr-2 text-accent underline-offset-2 hover:underline" onClick={() => invoke("note_open", { peer: h.id, session: r.session_id, name: label(h) }).catch((e) => onToast(errorText(e)))}>
                        {t("note.write")}
                      </button>
                    )}
                    {ago(r.ts)}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {!h.agentOnly && (
        <div className="mt-auto pt-6">
          <Button size="sm" variant="danger" onClick={() => onRemove([h.id])}>
            <Trash2 size={14} /> {t("detail.remove")}
          </Button>
        </div>
      )}
    </aside>
  );
}
