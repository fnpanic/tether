// Invitation links (docs/invitations.md): the button in the title bar and its dialog, both only
// while the feature is on (lib/invite.ts).
import { useEffect, useState } from "react";
import { Link2, X } from "lucide-react";
import { formatId, invoke } from "../lib/ipc";
import { locale, t } from "../lib/lang";
import { errorText } from "../lib/policy";
import { createInvite, note, now, phase, refresh, useInvites, withdraw, type Invite, type Note } from "../lib/invite";
import { Button, copyText, IconButton, Modal, Segmented, TextField, useToast } from "./ui";

export function InviteButton() {
  const { on, rows, notes } = useInvites();
  if (!on) return null;
  const ready = rows.filter((r) => phase(r, notes[r.id], now()) === "ready").length;
  return (
    <Button size="sm" variant="ghost" className="no-drag" onClick={() => useInvites.setState({ dialog: true })} title={t("invite.hint")}>
      <Link2 size={16} /> {t("invite")}
      {ready > 0 && <span className="rounded-full bg-accent px-2 text-footnote text-on-accent">{t("invite.ready.n", { n: ready })}</span>}
    </Button>
  );
}

const time = (at: number) => {
  const d = new Date(at * 1000);
  const hm = d.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString() ? hm : `${d.toLocaleDateString(locale)} ${hm}`;
};

interface RowProps {
  r: Invite;
  n?: Note;
  at: number;
  busy: boolean;
  onCopy: (text: string, done: string) => void;
  onConnect: () => void;
  onWithdraw: () => void;
  onDone: () => void;
}

/** One invitation. Names and versions in it were sent by the customer's computer. */
export function InviteRow({ r, n, at, busy, onCopy, onConnect, onWithdraw, onDone }: RowProps) {
  const p = phase(r, n, at);
  const c = r.claim;
  return (
    <li data-phase={p} className={`rounded-xl border p-4 ${p === "ready" ? "border-accent" : "border-hairline"} ${p === "done" || p === "ended" ? "text-muted" : ""}`}>
      <div className="flex items-baseline gap-3">
        <span className="min-w-0 flex-1 truncate text-callout font-semibold">{n?.label || (c ? c.name : t("invite.one"))}</span>
        <span className="shrink-0 text-footnote text-muted">
          {p === "open" ? t("invite.waiting", { time: time(r.expires) }) : p === "ended" ? t("invite.unused", { time: time(r.expires) }) : t(p === "done" ? "invite.used.done" : "invite.used.ready", { time: time(c!.at) })}
        </span>
      </div>
      {c && (
        <div className="mt-1 text-caption">
          <span className="font-semibold">{c.name}</span> · {formatId(c.tether_id)} · {c.os} · TetherQS {c.version}
        </div>
      )}
      {p === "ready" && <p className="mt-2 text-caption text-muted">{t("invite.check")}</p>}
      {r.refused > 0 && <p className="mt-2 text-caption text-warn">{t("invite.refused")}</p>}
      {c && r.opened_again > 0 && <p className="mt-2 text-footnote text-muted">{t("invite.opened")}</p>}
      {p === "open" && r.link && (
        <>
          <div className="mt-2 select-text break-all rounded-md bg-parchment px-3 py-2 font-mono text-footnote">{r.link}</div>
          <p className="mt-2 text-footnote text-muted">
            {t("invite.help.1")} <span className="select-text font-mono">{r.code}</span> {t("invite.help.2")}
          </p>
        </>
      )}
      {p === "open" && !r.link && <p className="mt-2 text-footnote text-muted">{t("invite.nolink")}</p>}
      {r.error && <p className="mt-2 text-footnote text-warn">{t("invite.stale", { error: errorText(r.error) })}</p>}
      {p !== "ended" && (
        <div className="mt-3 flex flex-wrap gap-2">
          {p === "open" && r.link && (
            <>
              <Button size="sm" variant="secondary" onClick={() => onCopy(r.link!, t("invite.link.copied"))}>
                {t("invite.link.copy")}
              </Button>
              <Button size="sm" onClick={() => onCopy(r.code!, t("code.copied"))}>
                {t("code.copy")}
              </Button>
            </>
          )}
          {p === "open" && (
            <Button size="sm" variant="danger" disabled={busy} onClick={onWithdraw}>
              {t("invite.withdraw")}
            </Button>
          )}
          {p === "ready" && (
            <>
              <Button size="sm" variant="primary" disabled={busy} onClick={onConnect}>
                {t("invite.connect")}
              </Button>
              <Button size="sm" onClick={onDone}>
                {t("invite.done")}
              </Button>
            </>
          )}
          {p === "done" && (
            <Button size="sm" disabled={busy} onClick={onConnect}>
              {t("invite.connect.again")}
            </Button>
          )}
        </div>
      )}
    </li>
  );
}

const ORDER = { ready: 0, open: 1, done: 2, ended: 3 };

/** Mounted in the main window, in either view. */
export function InviteDialog() {
  const { on, dialog } = useInvites();
  return on && dialog ? <Dialog /> : null;
}

function Dialog() {
  const { rows, missing, notes, err } = useInvites();
  const [life, setLife] = useState<"60" | "240" | "1440">("60");
  const [label, setLabel] = useState("");
  const [busy, setBusy] = useState(false);
  const [fail, setFail] = useState<string | null>(null);
  const [at, setAt] = useState(now);
  const toast = useToast();
  useEffect(() => {
    refresh(true);
    const t = setInterval(() => setAt(now()), 5000);
    return () => clearInterval(t);
  }, []);
  const close = () => useInvites.setState({ dialog: false });
  const act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    setFail(null);
    await f().catch((e) => setFail(errorText(e)));
    setBusy(false);
    setAt(now());
  };
  const copy = (text: string, done: string) => copyText(text, done, toast.show);
  const sorted = [...rows].sort((a, b) => ORDER[phase(a, notes[a.id], at)] - ORDER[phase(b, notes[b.id], at)] || b.created - a.created);
  return (
    <Modal onClose={close} width={640}>
      <div className="flex items-start gap-3">
        <h2 className="flex-1 text-title font-semibold">{t("invite")}</h2>
        <IconButton label={t("close")} onClick={close}>
          <X size={18} />
        </IconButton>
      </div>
      <p className="mt-1 text-caption text-muted">
        {t("invite.how")}
      </p>
      <form
        className="mt-5 flex flex-wrap items-center gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          act(async () => {
            const r = await createInvite(Number(life), label.trim());
            setLabel("");
            copy(r.link!, t("invite.created"));
          });
        }}
      >
        <TextField value={label} onChange={(e) => setLabel(e.target.value.slice(0, 60))} placeholder={t("invite.for")} aria-label={t("invite.for")} data-autofocus className="!h-9 min-w-64 flex-1" />
        <Segmented
          value={life}
          onChange={setLife}
          options={[
            { value: "60", label: t("invite.h1") },
            { value: "240", label: t("invite.h4") },
            { value: "1440", label: t("invite.h24") },
          ]}
        />
        <Button type="submit" variant="primary" disabled={busy}>
          {t("invite.create")}
        </Button>
      </form>
      {(fail ?? err) && (
        <p role="alert" className="mt-3 text-caption text-danger">
          {fail ?? err}
        </p>
      )}
      {missing.map((m) => (
        <p key={m.relay} className="mt-3 text-caption text-warn">
          {t("invite.missing", { relay: m.relay, error: errorText(m.error) })}
        </p>
      ))}
      {sorted.length > 0 && (
        <ul className="mt-5 flex flex-col gap-3">
          {sorted.map((r) => (
            <InviteRow
              key={r.id}
              r={r}
              n={notes[r.id]}
              at={at}
              busy={busy}
              onCopy={copy}
              onWithdraw={() => act(() => withdraw(r))}
              onDone={() => note(r, { done: true })}
              onConnect={() => act(() => invoke("invites_connect", { relay: r.relay, id: r.id }).then(() => note(r, { done: true })))}
            />
          ))}
        </ul>
      )}
      {toast.node}
    </Modal>
  );
}
