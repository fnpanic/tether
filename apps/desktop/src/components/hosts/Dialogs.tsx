// Advanced mode dialogs: bulk tags, rules, import/export, team, add host, sessions, help.
import { useEffect, useMemo, useState } from "react";
import { Copy, Keyboard, Lock, Plus, Power, RefreshCw, Trash2, Users } from "lucide-react";
import { Button, copyText, IconButton, Modal, Segmented, TextField, Toggle } from "../ui";
import { formatId, inTauri, invoke } from "../../lib/ipc";
import { label, newId, normTag, TAG_COLORS, tagColor, type Host, type Store, type TagColor } from "../../lib/hosts/model";
import { exportCsv, exportFaultsCsv, exportJson, mergeImport, parseImport, type Imported } from "../../lib/hosts/io";
import { parse, search } from "../../lib/hosts/query";
import { actions, teamSync, useHosts, useReadOnly } from "../../lib/hosts/store";
import { count, fromCore, num, t } from "../../lib/lang";
import { errorText } from "../../lib/policy";
import { signInView, type SignIn } from "../../lib/signin";
import { ago, Kbd, TagChip, TagDot, TagInput } from "./bits";

const H = ({ children }: { children: React.ReactNode }) => <h2 className="text-headline font-semibold">{children}</h2>;
const P = ({ children }: { children: React.ReactNode }) => <p className="mt-1 text-caption text-muted">{children}</p>;
/** Shown instead of the controls for what a team shares, to a member who may not change it. */
const Managed = ({ what }: { what: string }) => <p className="mt-4 rounded-xl bg-parchment px-4 py-3 text-caption text-muted">{t("managed.write", { what })}</p>;

/** Add/remove tags on many hosts. Shows how many of the selection carry each tag now. */
export function BulkTags({ hosts, meta, known, onClose }: { hosts: Host[]; meta: Store["tags"]; known: string[]; onClose: () => void }) {
  const ids = hosts.map((h) => h.id);
  const ro = useReadOnly();
  const counts = useMemo(() => {
    const m = new Map<string, number>();
    for (const h of hosts) for (const t of h.tags) m.set(t, (m.get(t) ?? 0) + 1);
    return [...m.entries()].sort((a, b) => b[1] - a[1]);
  }, [hosts]);
  return (
    <Modal onClose={onClose} width={480}>
      <H>{t("bulk", { hosts: count("hosts.count", ids.length) })}</H>
      <P>{t("bulk.hint")}</P>
      {ro ? (
        <Managed what={t("managed.tags")} />
      ) : (
        <div className="mt-4">
          <TagInput autoFocus known={known} onAdd={(t) => actions.addTags(ids, [t])} placeholder={t("bulk.add")} />
        </div>
      )}
      <div className="mt-4 max-h-[280px] space-y-1 overflow-y-auto" aria-label={t("bulk.list")}>
        {counts.length === 0 && <div className="text-caption text-muted">{t("bulk.none")}</div>}
        {counts.map(([tag, n]) => (
          <div key={tag} className="flex h-8 items-center gap-2 rounded-md px-1 hover:bg-tile-2">
            <TagChip tag={tag} meta={meta} />
            <span className="text-footnote text-muted">{n === ids.length ? t("bulk.all") : t("bulk.of", { n: num(n), all: num(ids.length) })}</span>
            <span className="flex-1" />
            {n < ids.length && !ro && (
              <Button size="sm" variant="ghost" onClick={() => actions.addTags(ids, [tag])}>
                {t("bulk.addall")}
              </Button>
            )}
            {!ro && (
              <Button size="sm" variant="ghost" className="!text-danger" onClick={() => actions.removeTags(ids, [tag])}>
                {t("agent.ask.remove.do")}
              </Button>
            )}
          </div>
        ))}
      </div>
      <div className="mt-6 flex justify-end">
        <Button variant="primary" onClick={onClose}>
          {t("done")}
        </Button>
      </div>
    </Modal>
  );
}

export function TagColors({ tags, meta, onClose }: { tags: string[]; meta: Store["tags"]; onClose: () => void }) {
  const nss = [...new Set(tags.map((t) => (t.includes(":") ? t.slice(0, t.indexOf(":")) : t)))].sort();
  const setColor = (k: string, color: TagColor) => actions.setStore((s) => ({ ...s, tags: { ...s.tags, [k]: { ...s.tags[k], color } } }));
  const ro = useReadOnly();
  return (
    <Modal onClose={onClose} width={460}>
      <H>{t("colors")}</H>
      <P>{t("colors.hint")}</P>
      {ro && <Managed what={t("colors")} />}
      <div className="mt-4 max-h-[360px] space-y-1 overflow-y-auto">
        {nss.map((k) => (
          <div key={k} className="flex h-9 items-center gap-3">
            <span className="w-32 truncate text-caption">{k}</span>
            <div className="flex gap-1" role="radiogroup" aria-label={t("colors.of", { name: k })}>
              {TAG_COLORS.map((c) => (
                <button
                  key={c}
                  role="radio"
                  aria-checked={tagColor(k, meta) === c}
                  aria-label={t(`color.${c}`)}
                  disabled={ro}
                  onClick={() => setColor(k, c)}
                  className={`grid h-6 w-6 place-items-center rounded-full ${tagColor(k, meta) === c ? "ring-2 ring-focus" : ""}`}
                >
                  <span className="h-3 w-3 rounded-full" style={{ background: `var(--tag-${c})` }} />
                </button>
              ))}
            </div>
          </div>
        ))}
      </div>
      <div className="mt-6 flex justify-end">
        <Button variant="primary" onClick={onClose}>
          {t("done")}
        </Button>
      </div>
    </Modal>
  );
}

export function Rules({ hosts, store, onClose }: { hosts: Host[]; store: Store; onClose: () => void }) {
  const [tag, setTag] = useState("");
  const [when, setWhen] = useState("");
  const ro = useReadOnly();
  // As a rule reads it: health terms are plain words there (older desktops of the team read them so).
  const p = useMemo(() => parse(when, true), [when]);
  const n = useMemo(() => (p.node ? search(hosts, p, undefined, true).length : 0), [hosts, p]);
  const add = () => {
    const t = normTag(tag);
    if (!t || !p.node) return;
    actions.setStore((s) => ({ ...s, rules: [...s.rules, { id: newId(), tag: t, when: when.trim() }] }));
    setTag("");
    setWhen("");
  };
  const counts = useMemo(() => new Map(store.rules.map((r) => [r.id, search(hosts, `#${r.tag}`).length])), [store.rules, hosts]);
  return (
    <Modal onClose={onClose} width={620}>
      <H>{t("rules")}</H>
      <P>{t("rules.text")}</P>
      <div className="mt-4 space-y-1">
        {store.rules.length === 0 && <div className="text-caption text-muted">{t("rules.none")}</div>}
        {store.rules.map((r) => (
          <div key={r.id} className="flex h-10 items-center gap-3 rounded-md px-2 hover:bg-tile-2">
            <Toggle
              label={t("rules.on", { tag: r.tag })}
              disabled={ro}
              checked={!r.off}
              onChange={(v) => actions.setStore((s) => ({ ...s, rules: s.rules.map((x) => (x.id === r.id ? { ...x, off: !v } : x)) }))}
            />
            <TagChip tag={r.tag} meta={store.tags} />
            <span className="text-footnote text-muted">{t("rules.when")}</span>
            <code className="min-w-0 flex-1 truncate font-mono text-footnote">{r.when}</code>
            <span className="text-footnote text-muted">{r.off ? t("rules.off") : count("hosts.count", counts.get(r.id) ?? 0)}</span>
            <IconButton label={t("rules.delete", { tag: r.tag })} className="disabled:opacity-40" disabled={ro} onClick={() => actions.setStore((s) => ({ ...s, rules: s.rules.filter((x) => x.id !== r.id) }))}>
              <Trash2 size={15} />
            </IconButton>
          </div>
        ))}
      </div>
      {ro && <Managed what={t("rules")} />}
      <form
        hidden={ro}
        className="mt-5 grid grid-cols-[160px_1fr_auto] items-start gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          add();
        }}
      >
        <TextField className="!h-9 !text-caption" placeholder={t("rules.tag")} aria-label={t("rules.tag.label")} value={tag} onChange={(e) => setTag(e.target.value.slice(0, 64))} />
        <div>
          <TextField className="!h-9 font-mono !text-caption" placeholder={t("rules.search")} title={t("rules.search.hint")} aria-label={t("rules.search.label")} value={when} onChange={(e) => setWhen(e.target.value.slice(0, 1000))} />
          <div className="mt-1 text-footnote text-muted">{when ? (p.error ? `${p.error}. ` : "") + count("rules.match", n) : " "}</div>
        </div>
        <Button type="submit" variant="primary" size="md" disabled={!normTag(tag) || !p.node}>
          <Plus size={15} /> {t("rules.add")}
        </Button>
      </form>
      <div className="mt-2 text-footnote text-muted">{t("rules.limits")}</div>
      <div className="mt-4 flex justify-end">
        <Button variant="pearl" onClick={onClose}>
          {t("close")}
        </Button>
      </div>
    </Modal>
  );
}

/** Rows of an export, for the team audit log (self-reported, design 12.5): hosts in a JSON file, lines after the header of a CSV. */
export function exportRows(fmt: "json" | "csv" | "faults", content: string): number {
  if (fmt === "json") return Object.keys((JSON.parse(content) as { hosts?: object }).hosts ?? {}).length;
  return Math.max(0, content.trimEnd().split("\n").length - 1);
}

export async function saveFile(name: string, content: string, type: string): Promise<boolean> {
  if (inTauri) return invoke<boolean>("hosts_export", { name, content });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([content], { type }));
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  (globalThis as { __lastExport?: unknown }).__lastExport = { name, content };
  return true;
}

export function Export({
  store,
  selection,
  shown = [],
  hosts,
  health = false,
  onClose,
  onToast,
}: {
  store: Store;
  selection: string[];
  /** The rows of the current search, in list order. */
  shown?: Host[];
  hosts?: Map<string, Host>;
  /** Health data exists: health fields and the failing-checks CSV are offered. */
  health?: boolean;
  onClose: () => void;
  onToast: (m: string) => void;
}) {
  const [fmt, setFmt] = useState<"json" | "csv" | "faults">("json");
  // With health data, "All with tags or names" would silently leave out agent-only and untagged rows.
  const [scope, setScope] = useState<"all" | "shown" | "sel">(selection.length > 1 ? "sel" : health ? "shown" : "all");
  const [notes, setNotes] = useState(false);
  const go = async () => {
    const ids = scope === "sel" ? selection : scope === "shown" ? shown.map((h) => h.id) : undefined;
    const o = { notes, ids, hosts: health ? hosts : undefined };
    // Failing checks: "All" means every host with health data, not only those with tags or names.
    const list = ids ? ids.map((id) => hosts?.get(id)).filter((h): h is Host => !!h) : [...(hosts?.values() ?? [])];
    const content = fmt === "json" ? exportJson(store, o) : fmt === "csv" ? exportCsv(store, o) : exportFaultsCsv(list);
    const day = new Date().toISOString().slice(0, 10);
    try {
      if (await saveFile(fmt === "faults" ? `tether-health-faults-${day}.csv` : `tether-hosts-${day}.${fmt}`, content, fmt === "json" ? "application/json" : "text/csv")) {
        if (useHosts.getState().store.team?.enabled) void invoke("team_audit_export", { what: fmt === "faults" ? "failing" : "hosts", rows: exportRows(fmt, content) }).catch(() => {});
        onToast(t("export.done"));
        onClose();
      }
    } catch (e) {
      onToast(errorText(e));
    }
  };
  return (
    <Modal onClose={onClose} width={580}>
      <H>{t("export")}</H>
      <P>{health ? t("export.text.health") : t("export.text")} {t("export.nopw")}</P>
      <div className="mt-5 space-y-4">
        <div className="flex items-center justify-between">
          <span className="text-caption">{t("export.format")}</span>
          <Segmented
            value={fmt}
            onChange={setFmt}
            options={[{ value: "json", label: t("export.json") }, { value: "csv", label: t("export.csv") }, ...(health ? [{ value: "faults" as const, label: t("export.faults") }] : [])]}
          />
        </div>
        <div className="flex items-center justify-between">
          <span className="text-caption">{t("hosts")}</span>
          <Segmented
            value={scope}
            onChange={setScope}
            options={[
              { value: "all", label: fmt === "faults" ? t("export.all") : t("export.named") },
              { value: "shown" as const, label: t("export.shown", { n: num(shown.length) }) },
              ...(selection.length ? [{ value: "sel" as const, label: t("export.selected", { n: num(selection.length) }) }] : []),
            ]}
          />
        </div>
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-caption">{t("export.notes")}</div>
            <div className="text-footnote text-muted">{t("export.notes.hint")}</div>
          </div>
          <Toggle label={t("export.notes")} checked={notes && fmt !== "faults"} disabled={fmt === "faults"} onChange={setNotes} />
        </div>
      </div>
      <div className="mt-7 flex justify-end gap-2">
        <Button variant="pearl" onClick={onClose}>
          {t("cancel")}
        </Button>
        <Button variant="primary" onClick={go}>
          {t("export.do")}
        </Button>
      </div>
    </Modal>
  );
}

export function Import({ store, onClose, onToast }: { store: Store; onClose: () => void; onToast: (m: string) => void }) {
  const [imp, setImp] = useState<Imported | null>(null);
  const [err, setErr] = useState("");
  const ro = useReadOnly();
  const read = (text: string) => {
    try {
      setImp(parseImport(text));
      setErr("");
    } catch (e) {
      setErr((e as Error).message);
    }
  };
  const pick = async () => {
    if (inTauri) {
      const text = await invoke<string | null>("hosts_import").catch((e) => (setErr(errorText(e)), null));
      if (text != null) read(text);
    }
  };
  const n = imp ? Object.keys(imp.hosts).length : 0;
  const isNew = imp ? Object.keys(imp.hosts).filter((id) => !store.hosts[id]).length : 0;
  return (
    <Modal onClose={onClose} width={480}>
      <H>{t("import")}</H>
      <P>{t("import.text")}</P>
      {ro && <Managed what={t("import.managed")} />}
      <div className="mt-5">
        {inTauri ? (
          <Button variant="secondary" onClick={pick}>
            {t("import.choose")}
          </Button>
        ) : (
          <input type="file" accept=".json,.csv,.txt" aria-label={t("import.file")} onChange={(e) => e.target.files?.[0]?.text().then(read)} className="text-caption" />
        )}
      </div>
      {err && <div className="mt-3 text-caption text-danger">{err}</div>}
      {imp && (
        <div className="mt-4 rounded-xl bg-parchment px-4 py-3 text-caption" data-testid="import-preview">
          <div>
            <b>{count("hosts.count", n)}</b> ({t("import.new", { n: num(isNew) })}), {count("rules.count", imp.rules.length)}, {count("searches.count", imp.searches.length)}
          </div>
          {imp.skipped.length > 0 && (
            <div className="mt-1 text-footnote text-warn">
              {t("import.skipped", { n: imp.skipped.length, list: imp.skipped.slice(0, 3).join("; ") })}
              {imp.skipped.length > 3 ? " …" : ""}
            </div>
          )}
        </div>
      )}
      <div className="mt-7 flex justify-end gap-2">
        <Button variant="pearl" onClick={onClose}>
          {t("cancel")}
        </Button>
        <Button
          variant="primary"
          disabled={!imp || (!n && !imp.rules.length && !imp.searches.length)}
          onClick={() => {
            actions.setStore((s) => mergeImport(s, imp!));
            onToast(count("import.done", n));
            onClose();
          }}
        >
          {t("import.do")}
        </Button>
      </div>
    </Modal>
  );
}

export function Team({ onClose, onToast }: { onClose: () => void; onToast: (m: string) => void }) {
  const team = useHosts((s) => s.team);
  const cfg = useHosts((s) => s.store.team);
  const org = useHosts((s) => s.org.length);
  useEffect(() => {
    if (!team.identity) invoke<{ key: string; fingerprint: string }>("team_identity").then((identity) => useHosts.setState({ team: { ...useHosts.getState().team, identity } }), () => {});
  }, [team.identity]);
  // Whether the relays offer sign-in (also with team sync off: signing in is how a person joins).
  useEffect(() => {
    if (!team.signin) invoke<SignIn>("team_signin_status", { check: true }).then((signin) => signin && useHosts.setState({ team: { ...useHosts.getState().team, signin } }), () => {});
  }, [team.signin]);
  const sv = signInView(team.signin, !!team.me && !team.signin?.signed_in);
  const enable = (v: boolean) => {
    actions.setTeam({ enabled: v });
    if (v) void actions.teamRefresh();
    else useHosts.setState({ org: [] });
  };
  return (
    <Modal onClose={onClose} width={520}>
      <div className="flex items-center gap-3">
        <Users size={20} className="text-muted" />
        <H>{t("team")}</H>
      </div>
      <P>{t("team.text")}</P>
      <div className="mt-5 rounded-xl bg-parchment px-4 py-3">
        <div className="text-footnote text-muted">{t("team.key")}</div>
        <div className="mt-1 flex items-center gap-2">
          <code className="min-w-0 flex-1 truncate font-mono text-footnote">{team.identity?.key ?? "…"}</code>
          <IconButton label={t("team.key.copy")} onClick={() => team.identity && copyText(team.identity.key, t("team.key.copied"), onToast)}>
            <Copy size={14} />
          </IconButton>
        </div>
        <div className="mt-1 text-footnote text-muted">
          {t("team.fingerprint")} <span className="font-mono text-ink">{team.identity?.fingerprint ?? "…"}</span> {t("team.fingerprint.hint")}
        </div>
      </div>
      {team.signin?.alarm && (
        <div role="alert" className="mt-3 rounded-xl bg-danger/10 px-4 py-3 text-caption font-semibold text-danger" data-testid="signin-alarm">
          {fromCore(team.signin.alarm)}
        </div>
      )}
      {sv.show && (
        <div className="mt-3 rounded-xl bg-parchment px-4 py-3" data-testid="signin">
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0">
              <div className="text-caption font-semibold">{sv.title}</div>
              {sv.lines.map((l) => (
                <div key={l} className="mt-0.5 text-footnote text-muted">
                  {l}
                </div>
              ))}
            </div>
            {sv.action === "sign-in" && (
              <Button size="sm" variant="primary" className="shrink-0" onClick={() => void actions.signIn()}>
                {t("team.signin")}
              </Button>
            )}
            {sv.action === "sign-out" && (
              <Button size="sm" variant="pearl" className="shrink-0" onClick={() => void actions.signOut()}>
                {t("team.signout")}
              </Button>
            )}
            {sv.action === "cancel" && (
              <Button size="sm" variant="pearl" className="shrink-0" onClick={() => void actions.signInCancel()}>
                {t("cancel")}
              </Button>
            )}
          </div>
          {sv.warn.map((w) => (
            <div key={w} className="mt-1 text-footnote text-warn">
              {w}
            </div>
          ))}
        </div>
      )}
      <div className="mt-5 space-y-3">
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-caption">{t("team.sync")}</div>
            <div className="text-footnote text-muted" data-testid="team-status">
              {!cfg?.enabled
                ? t("team.sync.off")
                : team.me
                  ? `${t("signin.as", { name: team.me.name })}${team.me.write ? "" : t("team.readonly")}${cfg.synced ? t("team.synced", { ago: ago(cfg.synced / 1000) }) : ""}${team.syncing ? t("team.syncing") : ""}`
                  : (team.error ?? t("set.checking"))}
            </div>
          </div>
          <Toggle label={t("team.sync")} checked={!!cfg?.enabled} onChange={enable} />
        </div>
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-caption">{t("team.devices")}</div>
            <div className="text-footnote text-muted">{org ? count("team.devices.count", org) : t("team.devices.hint")}</div>
          </div>
          <Toggle
            label={t("team.devices")}
            disabled={!cfg?.enabled}
            checked={!!cfg?.enabled && cfg.showOrg !== false}
            onChange={(v) => {
              actions.setTeam({ showOrg: v });
              if (v) void actions.teamRefresh();
              else useHosts.setState({ org: [] });
            }}
          />
        </div>
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-caption">{t("team.notify")}</div>
            <div className="text-footnote text-muted">{t("team.notify.hint")}</div>
          </div>
          <Toggle label={t("team.notify")} disabled={!cfg?.enabled} checked={!!cfg?.enabled && cfg.healthNotify !== false} onChange={(v) => actions.setTeam({ healthNotify: v })} />
        </div>
      </div>
      <div className="mt-7 flex justify-end gap-2">
        <Button variant="pearl" disabled={!cfg?.enabled || team.syncing} onClick={() => void actions.teamRefresh().then(() => teamSync())}>
          <RefreshCw size={14} /> {t("team.sync.now")}
        </Button>
        <Button variant="primary" onClick={onClose}>
          {t("done")}
        </Button>
      </div>
    </Modal>
  );
}

export function AddHost({ known, onClose, onAdded }: { known: string[]; onClose: () => void; onAdded: (id: string) => void }) {
  const [id, setId] = useState("");
  const [name, setName] = useState("");
  const [tags, setTags] = useState<string[]>([]);
  const ro = useReadOnly();
  const clean = id.replace(/\s/g, "");
  const ok = /^[A-Za-z0-9_.@:-]{6,64}$/.test(clean);
  return (
    <Modal onClose={onClose} width={440}>
      <H>{t("hosts.add")}</H>
      <P>{t("add.text")}</P>
      <form
        className="mt-5 space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (!ok) return;
          actions.addHost(clean, name, tags);
          onAdded(clean);
          onClose();
        }}
      >
        <TextField autoFocus placeholder="ID" aria-label={t("add.id")} className="font-mono" value={/^\d[\d\s]*$/.test(id) ? formatId(id) : id} onChange={(e) => setId(e.target.value.slice(0, 64))} />
        {ro ? (
          <Managed what={t("managed.names")} />
        ) : (
          <>
            <TextField placeholder={t("add.name")} aria-label={t("add.name.label")} value={name} onChange={(e) => setName(e.target.value.slice(0, 64))} />
            <div className="flex flex-wrap gap-1">
              {tags.map((t) => (
                <TagChip key={t} tag={t} meta={{}} onRemove={() => setTags(tags.filter((x) => x !== t))} />
              ))}
            </div>
            <TagInput known={known} onAdd={(t) => !tags.includes(t) && setTags([...tags, t])} placeholder={t("add.tags")} />
          </>
        )}
        <div className="flex justify-end gap-2 pt-4">
          <Button type="button" variant="pearl" onClick={onClose}>
            {t("cancel")}
          </Button>
          <Button type="submit" variant="primary" disabled={!ok}>
            {t("hosts.add")}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

export function SaveSearch({ query, onClose }: { query: string; onClose: () => void }) {
  const [name, setName] = useState("");
  return (
    <Modal onClose={onClose} width={420}>
      <H>{t("save")}</H>
      <P>
        <code className="font-mono text-footnote">{query}</code>
      </P>
      <form
        className="mt-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (!name.trim()) return;
          actions.setStore((s) => ({ ...s, searches: [...s.searches, { id: newId(), name: name.trim().slice(0, 64), query }] }));
          onClose();
        }}
      >
        <TextField autoFocus placeholder={t("save.name")} aria-label={t("save.name.label")} value={name} onChange={(e) => setName(e.target.value)} />
        <div className="mt-6 flex justify-end gap-2">
          <Button type="button" variant="pearl" onClick={onClose}>
            {t("cancel")}
          </Button>
          <Button type="submit" variant="primary" disabled={!name.trim()}>
            {t("save.do")}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

interface OpenSession {
  key: string;
  peer: string;
  conn: string;
}

/** Open session windows with what can be sent to each without switching to it. */
export function Sessions({ hosts, onClose, onToast }: { hosts: Map<string, Host>; onClose: () => void; onToast: (m: string) => void }) {
  const [list, setList] = useState<OpenSession[]>([]);
  // "lock:<key>" or "restart:<key>": the action that waits for its second click.
  const [confirm, setConfirm] = useState<string | null>(null);
  useEffect(() => {
    const load = () => invoke<OpenSession[]>("sessions_open").then((l) => setList(l ?? []), () => {});
    load();
    const timer = setInterval(load, 2000);
    return () => clearInterval(timer);
  }, []);
  const act = (p: Promise<unknown>, ok: string) => p.then(() => onToast(ok), (e) => onToast(errorText(e)));
  return (
    <Modal onClose={onClose} width={600}>
      <H>{t("sessions")}</H>
      <P>{t("sessions.text")}</P>
      <div className="mt-4 space-y-1" aria-label={t("sessions")}>
        {list.length === 0 && <div className="rounded-xl bg-parchment px-4 py-6 text-center text-caption text-muted">{t("sessions.none")}</div>}
        {list.map((s) => {
          const h = hosts.get(s.peer);
          const remote = s.conn === "default";
          return (
            <div key={s.key} className="flex h-11 items-center gap-3 rounded-md px-2 hover:bg-tile-2">
              <div className="min-w-0 flex-1">
                <div className="truncate text-caption font-semibold" title={h ? label(h) : formatId(s.peer)}>
                  {h ? label(h) : formatId(s.peer)}
                </div>
                <div className="font-mono text-footnote text-muted">
                  {formatId(s.peer)} · {remote ? t("conn.control") : t("ft.title")}
                </div>
              </div>
              <Button size="sm" variant="pearl" onClick={() => invoke<boolean>("session_focus_window", { key: s.key }).then((ok) => !ok && onToast(t("sessions.gone")))}>
                {t("sessions.show")}
              </Button>
              {remote && (
                <>
                  <IconButton label={t("actions.cad")} onClick={() => act(invoke("session_ctrl_alt_del", { key: s.key }), t("sessions.cad.sent"))}>
                    <Keyboard size={15} />
                  </IconButton>
                  {confirm === `lock:${s.key}` ? (
                    <Button size="sm" variant="danger" title={t("sessions.lock.hint")} onClick={() => (setConfirm(null), act(invoke("session_lock_screen", { key: s.key }), t("sessions.locked")))}>
                      {t("sessions.lock.ask")}
                    </Button>
                  ) : (
                    <IconButton label={t("sessions.lock")} onClick={() => setConfirm(`lock:${s.key}`)}>
                      <Lock size={15} />
                    </IconButton>
                  )}
                  {confirm === `restart:${s.key}` ? (
                    <Button size="sm" variant="danger" onClick={() => (setConfirm(null), act(invoke("session_restart_remote", { key: s.key }), t("sessions.restarted")))}>
                      {t("sessions.restart.ask")}
                    </Button>
                  ) : (
                    <IconButton label={t("sessions.restart")} onClick={() => setConfirm(`restart:${s.key}`)}>
                      <Power size={15} />
                    </IconButton>
                  )}
                </>
              )}
            </div>
          );
        })}
      </div>
      <div className="mt-6 flex justify-end">
        <Button variant="primary" onClick={onClose}>
          {t("done")}
        </Button>
      </div>
    </Modal>
  );
}

const SHORTCUTS: [string, string][] = [
  ["Ctrl K", t("help.palette")],
  ["/  or  Ctrl F", t("search")],
  ["↑ ↓  Page Up/Down  Home End", t("help.move")],
  ["Shift ↑ ↓", t("help.extend")],
  ["Space", t("help.select")],
  ["Ctrl A", t("hosts.selectall")],
  ["Enter", t("login.connect")],
  ["Shift Enter", t("files")],
  ["Alt Enter", t("viewonly")],
  ["T", t("help.tags")],
  ["P", t("hosts.pin.toggle")],
  ["N", t("help.notes")],
  ["E", t("help.rename")],
  ["Delete", t("help.remove")],
  ["Esc", t("help.escape")],
  ["?", t("help.this")],
];

const SYNTAX: [string, string][] = [
  ["berlin srv", t("syntax.words")],
  ["#site:berlin", t("syntax.tag")],
  ["#customer:ac*", t("syntax.prefix")],
  ["a | b,  a OR b", t("syntax.or")],
  ["-#env:prod,  NOT x", t("syntax.not")],
  ["( … )", t("syntax.group", { example: "(#site:berlin | #site:munich) -#env:test" })],
  ["is:online  is:offline  is:pinned  is:org  is:recent  is:manual", t("syntax.is")],
  ["os:mac  host:BER-  user:anna  id:1234  name:\"front desk\"", t("syntax.fields")],
  ["ver:<0.5.21  ver:0.5", t("syntax.version")],
  ["seen:<7d  seen:>30d", t("syntax.seen")],
  ["has:notes  has:tags  has:name", t("syntax.has")],
  ["health:crit  health:stale  health:none", t("syntax.health")],
  ["health:attention", t("syntax.attention")],
  ["product:records  version:26.3  role:server", t("syntax.product")],
  ["check:backup  check:backup=crit", t("syntax.check")],
  ["software:garnet  software:\"garnet browser\"@126", t("syntax.software")],
  ["agent:0.1  agent:none", t("syntax.agent")],
  ["since:3d", t("syntax.since")],
];

export function Help({ onClose }: { onClose: () => void }) {
  return (
    <Modal onClose={onClose} width={720}>
      <H>{t("help")}</H>
      {/* Scrolls on a short window (1366x768 at 150 %), so Done stays on screen. */}
      <div className="mt-5 grid max-h-[calc(100vh-200px)] grid-cols-2 gap-8 overflow-y-auto">
        <div>
          <div className="text-footnote font-semibold text-muted">{t("help.shortcuts")}</div>
          <dl className="mt-2 space-y-1.5">
            {SHORTCUTS.map(([k, v]) => (
              <div key={k} className="flex items-center justify-between gap-3 text-caption">
                <dt className="flex gap-1">
                  {k.split("  ").map((x) => (
                    <Kbd key={x}>{x}</Kbd>
                  ))}
                </dt>
                <dd className="text-right text-muted">{v}</dd>
              </div>
            ))}
          </dl>
        </div>
        <div>
          <div className="text-footnote font-semibold text-muted">{t("help.syntax")}</div>
          <dl className="mt-2 space-y-2">
            {SYNTAX.map(([k, v]) => (
              <div key={k}>
                <dt className="font-mono text-footnote text-ink">{k}</dt>
                <dd className="text-footnote text-muted">{v}</dd>
              </div>
            ))}
          </dl>
        </div>
      </div>
      <div className="mt-6 flex justify-end">
        <Button variant="primary" onClick={onClose}>
          {t("done")}
        </Button>
      </div>
    </Modal>
  );
}

export { TagDot };
