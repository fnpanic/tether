// TetherQS: one 420×560 window. Visual rules: /DESIGN.md.
import { type ButtonHTMLAttributes, type ReactNode, useEffect, useRef, useState } from "react";
import { ArrowLeft, Check, Copy, Eye, EyeOff, FolderSync, HelpCircle, Keyboard, Minus, RefreshCw, Send, ShieldAlert, ShieldCheck, X } from "lucide-react";
import { accentText, onAccent } from "./color";
import { setLang, t } from "./lang";
import { agentLine, consentsAfter, filesOffCloses } from "./perms";
import { type AgentConsent, api, type Client, type Diagnostics, formatId, type Probe, inTauri, onAgentConsent, onCm, type RecordConsent, type State } from "./ipc";

type Msg = { me: boolean; text: string };

async function win() {
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  return getCurrentWindow();
}

export function App() {
  const [s, setS] = useState<State | null>(null);
  const [help, setHelp] = useState(false);
  const [consents, setConsents] = useState<RecordConsent[]>([]);
  const consent = consents[0];
  const [agentAsk, setAgentAsk] = useState<AgentConsent | null>(null);
  // Per connection: what became of the technician's health agent request.
  const [agentLines, setAgentLines] = useState<Record<number, ReturnType<typeof agentLine>>>({});
  const [toast, setToast] = useState<string | null>(null);
  const [chat, setChat] = useState<Record<number, Msg[]>>({});
  const addMsg = (id: number, m: Msg) => setChat((c) => ({ ...c, [id]: [...(c[id] ?? []), m] }));
  const since = useRef(new Map<number, number>());

  const refresh = () => api.state().then((s) => (setLang(s.lang), setS(s))).catch(() => {});
  const toastTimer = useRef(0);
  const toastEl = useRef<HTMLDivElement>(null);
  const say = (m: string) => {
    setToast(m);
    // An earlier message's timer must not hide this one.
    clearTimeout(toastTimer.current);
    // Long messages stay long enough to read: about 90 ms per character, at least 3 s (as in Tether).
    toastTimer.current = window.setTimeout(() => setToast(null), Math.max(3000, m.length * 90));
  };

  useEffect(() => {
    if (!inTauri) return;
    refresh();
    const poll = setInterval(refresh, 1000);
    const un = onCm((name, p) => {
      setConsents((cs) => consentsAfter(cs, name, p));
      if (name === "health_agent" && agentLine(p)) setAgentLines((x) => ({ ...x, [p.id]: agentLine(p) }));
      if (name === "chat") {
        addMsg(p.id, { me: false, text: p.text });
        say(t("chat.new"));
      }
      else if (name === "refused") say(p.reason === "update-required" ? t("refused.update") : t("refused.off"));
      refresh();
    });
    // The health agent's pre-dialog: on the event, and once at start (a reload while it waits).
    const ask = () => api.agentConsent().then(setAgentAsk, () => {});
    ask();
    const unAsk = onAgentConsent(ask);
    return () => {
      clearInterval(poll);
      un.then((f) => f());
      unAsk.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (!s) return;
    const r = document.documentElement.style;
    // The brand colour can be anything: its text is black or white, whichever reads better, in
    // both themes. As text and as the focus ring it is used only where it can be read. Not a colour:
    // the theme's own accent.
    const c = s.branding.accent;
    const on = onAccent(c);
    for (const [k, v] of [["--accent", on && c], ["--on-accent", on], ["--brand-link-light", accentText(c, false)], ["--brand-link-dark", accentText(c, true)]] as const) {
      if (v) r.setProperty(k, v);
      else r.removeProperty(k);
    }
    document.title = s.branding.title;
  }, [s?.branding.accent, s?.branding.title]);

  // A request or a session start must be seen (Accept, Disconnect): leave the Help view.
  const sessions = s?.clients.map((c) => `${c.id}:${c.authorized}`).join() ?? "";
  useEffect(() => {
    if (sessions) setHelp(false);
  }, [sessions]);

  // Into the top layer, above the consent dialog; again when the dialog opens after the toast
  // (its own effect ran first). Without popover support (older macOS): a plain fixed element.
  useEffect(() => {
    const el = toastEl.current;
    if (!el?.showPopover) return;
    if (el.matches(":popover-open")) el.hidePopover();
    el.showPopover();
  }, [toast, consent]);

  if (!s) return <div className="h-full bg-canvas" />;

  // File transfer opened from an accepted session joins that session's card (no second entry).
  const companionOf = (c: Client) => (c.is_file_transfer ? s.clients.find((m) => m.authorized && !m.is_file_transfer && m.peer_id === c.peer_id) : undefined);
  const companions = (m: Client) => s.clients.filter((c) => c.authorized && companionOf(c) === m);
  const pending = s.clients.find((c) => !c.authorized);
  const active = s.clients.filter((c) => c.authorized && !companionOf(c));
  for (const c of active) if (!since.current.has(c.id)) since.current.set(c.id, Date.now());

  return (
    <div className="flex h-full flex-col">
      <TitleBar title={s.branding.title} logo={s.branding.logo} onHelp={s.branding.diagnostics ? () => setHelp(!help) : undefined} helpOpen={help} />
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto px-6 pb-5">
        {help ? (
          <Help customApp={s.branding.custom_app} upload={s.branding.diagnostics_upload} status={s.status} lastCheck={s.update.last_check} checkFailed={s.update.check_failed} stale={s.update.stale} onBack={() => setHelp(false)} />
        ) : (
          <>
            {s.incoming_off && (
              <div data-testid="qs-incoming-off" className="mb-2 flex items-center gap-3 rounded-xl border border-hairline bg-parchment px-3 py-2.5 text-caption">
                <Dot tone="warn" /> {t("refused.off")}
              </div>
            )}
            <UpdateBanner s={s} onError={say} />
            <MacBanner s={s} onError={say} />
            {/* Above the sessions, never instead of them: their Disconnect stays reachable. */}
            {pending && <Request key={pending.id} c={pending} s={s} onError={say} />}
            {active.length > 0 && (
              // Several cards: they keep their full height and the list scrolls (squeezed into the
              // window, each card's permission list shrank to nothing); below a request the whole
              // view scrolls.
              <div className={`-mx-2 flex flex-col px-2 ${pending ? "shrink-0" : "min-h-0 flex-1 overflow-y-auto"}`}>
              {active.map((c) => (
                <InSession
                  key={c.id}
                  stacked={active.length > 1 || !!pending}
                  c={c}
                  files={companions(c)}
                  agent={[c, ...companions(c)].map((x) => agentLines[x.id]).find(Boolean)}
                  s={s}
                  since={since.current.get(c.id)!}
                  onError={say}
                  msgs={chat[c.id] ?? []}
                  onSend={(text) =>
                    api.chat(c.id, text).then(
                      () => (addMsg(c.id, { me: true, text }), true),
                      (e) => (say(String(e)), false),
                    )
                  }
                />
              ))}
              </div>
            )}
            {!pending && !active.length && <Idle s={s} onCopied={say} onHelp={s.branding.diagnostics ? () => setHelp(true) : undefined} />}
            <Footer s={s} onError={say} />
          </>
        )}
      </div>
      {consent && (
        <ConsentDialog
          key={consent.conn_id}
          c={consent}
          fallback={s.branding.consent_text}
          onAnswer={async (allow) => {
            setConsents((cs) => cs.filter((c) => c.conn_id !== consent.conn_id));
            try {
              await api.recordConsent(consent.conn_id, allow);
              refresh();
            } catch (e) {
              say(String(e));
            }
          }}
        />
      )}
      {agentAsk && !consent && (
        <AgentConsentDialog
          key={agentAsk.id}
          d={agentAsk}
          onAnswer={(yes) => {
            setAgentAsk(null);
            api.agentConsentAnswer(agentAsk.id, yes).then(
              (ok) => !ok && say(t("question.closed")),
              (e) => say(String(e)),
            );
          }}
        />
      )}
      {toast && (
        <div ref={toastEl} popover="manual" role="status" className="pointer-events-none fixed inset-x-0 bottom-6 top-auto z-50 flex w-full justify-center overflow-visible bg-transparent px-6">
          <div className="animate-rise rounded-full bg-ink px-5 py-2.5 text-center text-caption text-canvas shadow-float">{toast}</div>
        </div>
      )}
    </div>
  );
}

function TitleBar({ title, logo, onHelp, helpOpen }: { title: string; logo: string; onHelp?: () => void; helpOpen: boolean }) {
  const base = "no-drag grid h-8 w-9 place-items-center rounded-md hover:bg-parchment";
  const btn = `${base} text-muted hover:text-ink`;
  return (
    <div data-tauri-drag-region className="drag flex h-11 shrink-0 items-center gap-2 pl-6 pr-2">
      {logo && <img data-tauri-drag-region data-testid="qs-logo" src={logo} alt="" className="h-5 max-w-20 shrink-0 object-contain" draggable={false} />}
      <span data-tauri-drag-region data-testid="qs-title" className="min-w-0 flex-1 truncate text-caption font-semibold" title={title}>
        {title}
      </span>
      {onHelp && (
        <button aria-label={t("help")} title={t("help")} className={helpOpen ? `${base} text-link` : btn} onClick={onHelp}>
          <HelpCircle size={16} />
        </button>
      )}
      <button aria-label={t("minimize")} className={btn} onClick={async () => (await win()).minimize()}>
        <Minus size={15} />
      </button>
      <button aria-label={t("close")} className={`${btn} hover:!bg-danger hover:!text-white dark:hover:!text-black`} onClick={async () => (await win()).close()}>
        <X size={16} />
      </button>
    </div>
  );
}

function Button({ variant = "pearl", className = "", ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: "primary" | "pearl" | "secondary" | "disconnect" }) {
  const v = {
    primary: "rounded-full bg-accent text-on-accent hover:brightness-110",
    secondary: "rounded-full border border-link text-link hover:bg-accent/10",
    pearl: "rounded-xl border border-hairline bg-tile-2 text-ink-80 hover:bg-parchment",
    // DESIGN.md: the in-session disconnect is the one red control. Not on-accent (that follows
    // the brand colour): white on the light theme's red, black on the dark theme's.
    disconnect: "rounded-full bg-danger text-white dark:text-black hover:brightness-110",
  }[variant];
  return <button className={`inline-flex h-11 select-none items-center justify-center gap-2 px-[22px] text-callout disabled:pointer-events-none disabled:opacity-40 ${v} ${className}`} {...rest} />;
}

function Toggle({ checked, onChange, label, disabled }: { checked: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative h-6 w-10 shrink-0 rounded-full disabled:opacity-40 ${checked ? "bg-accent" : "bg-faint"}`}
    >
      <span className={`absolute left-0.5 top-0.5 h-5 w-5 rounded-full bg-white transition-transform duration-150 ${checked ? "translate-x-4" : ""}`} />
    </button>
  );
}

function Dot({ tone }: { tone: "ok" | "warn" | "danger" }) {
  return <span className={`inline-block h-1.5 w-1.5 shrink-0 rounded-full ${{ ok: "bg-ok", warn: "bg-warn", danger: "bg-danger" }[tone]}`} />;
}

function Card({ children, className = "" }: { children: ReactNode; className?: string }) {
  return <div className={`animate-rise rounded-2xl border border-hairline bg-tile p-6 ${className}`}>{children}</div>;
}

function CopyButton({ text, label, onCopied }: { text: string; label: string; onCopied: (m: string) => void }) {
  const [done, setDone] = useState(false);
  return (
    <button
      aria-label={t("copy", { what: label })}
      title={t("copy", { what: label })}
      className="grid h-9 w-9 shrink-0 place-items-center rounded-full text-muted hover:bg-parchment hover:text-ink"
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
        } catch {
          return onCopied(t("copy.failed"));
        }
        setDone(true);
        onCopied(t("copied", { what: label }));
        setTimeout(() => setDone(false), 1500);
      }}
    >
      {done ? <Check size={16} className="text-ok" /> : <Copy size={16} />}
    </button>
  );
}

/** What to say about `State.proxy` and `Diagnostics.proxy_notice`. */
const PROXY: Record<string, "offline.proxy" | "offline.pac" | "diag.proxy.wpad"> = { "sign-in": "offline.proxy", pac: "offline.pac", wpad: "diag.proxy.wpad" };

function Idle({ s, onCopied, onHelp }: { s: State; onCopied: (m: string) => void; onHelp?: () => void }) {
  const clickOnly = s.branding.approve_mode === "click";
  // Not for a relay restart, which is over in a second or two.
  const [offline, setOffline] = useState(false);
  const ready = s.status === 1;
  useEffect(() => {
    if (ready) return setOffline(false);
    const timer = setTimeout(() => setOffline(true), 5000);
    return () => clearTimeout(timer);
  }, [ready]);
  // Hidden by default like the technician app (shoulder-surfing, screen sharing).
  const [reveal, setReveal] = useState(false);
  const [movedSeen, setMovedSeen] = useState(false);
  const icon = "grid h-9 w-9 shrink-0 place-items-center rounded-full text-muted hover:bg-parchment hover:text-ink";
  return (
    <>
      {offline ? (
        <p role="alert" data-testid="qs-offline" className="mb-5 mt-2 text-callout text-danger">
          {t(s.status === -1 ? "offline.host" : s.proxy === "wpad" ? "offline" : (PROXY[s.proxy] ?? "offline"))}{" "}
          {onHelp && (
            <button className="text-link underline underline-offset-2" onClick={onHelp}>
              {t("help")}
            </button>
          )}
        </p>
      ) : (
        <p className="mb-5 mt-2 text-callout text-muted">{s.branding.welcome}</p>
      )}
      <Card>
        <div className="text-footnote text-muted">{t("id.yours")}</div>
        <div className="mt-1 flex items-center gap-2">
          <span data-testid="qs-id" className="flex-1 select-text font-mono text-title font-semibold">
            {s.id ? formatId(s.id) : "—"}
          </span>
          {s.id && <CopyButton text={s.id} label={t("id")} onCopied={onCopied} />}
        </div>
        {s.moved && !movedSeen && (
          <div role="status" data-testid="qs-id-moved" className="mt-2 flex items-start gap-1 text-caption text-ink-80">
            <span className="flex-1">{t("id.moved")}</span>
            <button aria-label={t("close")} title={t("close")} className={icon} onClick={() => setMovedSeen(true)}>
              <X size={15} />
            </button>
          </div>
        )}
        {!clickOnly && (
          <>
            <div className="my-5 h-px bg-hairline" />
            <div id="qs-password-label" className="text-footnote text-muted">{t("password.once")}</div>
            {/* The label names the group: on the value itself it would be read instead of the password. */}
            <div role="group" aria-labelledby="qs-password-label" className="mt-1 flex items-center gap-1">
              <span
                data-testid="qs-password"
                data-password={s.password}
                className={`flex-1 font-mono text-headline font-semibold tabular-nums ${reveal ? "select-text" : "select-none tracking-[0.12em]"}`}
              >
                {!s.password ? (
                  "—"
                ) : reveal ? (
                  s.password
                ) : (
                  <>
                    <span aria-hidden>{"•".repeat(s.password.length)}</span>
                    <span className="sr-only">{t("password.hidden")}</span>
                  </>
                )}
              </span>
              <button aria-label={reveal ? t("password.hide") : t("password.show")} title={reveal ? t("password.hide") : t("password.show")} aria-pressed={reveal} className={icon} onClick={() => setReveal(!reveal)}>
                {reveal ? <EyeOff size={16} /> : <Eye size={16} />}
              </button>
              <CopyButton text={s.password} label={t("password")} onCopied={onCopied} />
              <button aria-label={t("password.new")} title={t("password.new")} className={icon} onClick={() => api.refreshPassword()}>
                <RefreshCw size={15} />
              </button>
            </div>
          </>
        )}
      </Card>
      {clickOnly && <p className="mt-4 text-caption text-muted">{t("click.only")}</p>}
      <Invitation s={s} />
    </>
  );
}

/** Below the ID and password, which stay as they are: what became of an invitation link, and a small
 *  link to type its code. */
function Invitation({ s }: { s: State }) {
  const [open, setOpen] = useState(false);
  const [code, setCode] = useState("");
  const [err, setErr] = useState("");
  return (
    <div className="mt-3 text-caption">
      <p role="status" data-testid="qs-invite" className={s.invite?.tone === "error" ? "text-danger" : "text-ink-80"}>
        {s.invite?.text}
      </p>
      {s.invite_code && !open && s.invite?.tone !== "ok" && (
        <button data-testid="qs-invite-link" className="mt-1 text-footnote text-muted underline underline-offset-2 hover:text-ink" onClick={() => setOpen(true)}>
          {t("invite.link")}
        </button>
      )}
      {s.invite_code && open && (
        <form
          className="mt-1 flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            api.inviteCode(code).then(
              () => (setOpen(false), setCode(""), setErr("")),
              (e) => setErr(String(e)),
            );
          }}
        >
          <input
            autoFocus
            data-testid="qs-invite-code"
            aria-label={t("invite.code")}
            placeholder="XXXX-XXXX-XXXX"
            value={code}
            maxLength={100}
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => setCode(e.target.value.toUpperCase())}
            className="h-9 min-w-0 flex-1 rounded-xl border border-hairline bg-parchment px-3.5 font-mono text-caption tracking-wider focus-visible:border-focus focus-visible:outline-offset-0"
          />
          <Button className="!h-9" type="submit" disabled={!code.trim()}>
            {t("invite.use")}
          </Button>
        </form>
      )}
      {err && open && (
        <p role="alert" className="mt-1 text-footnote text-danger">
          {err}
        </p>
      )}
    </div>
  );
}

function Avatar({ c }: { c: Client }) {
  const initials = (c.name || c.peer_id).replace(/[^\p{L}\p{N}]/gu, "").slice(0, 2).toUpperCase();
  return <div className="grid h-11 w-11 shrink-0 place-items-center rounded-full bg-accent text-callout font-semibold text-on-accent">{initials}</div>;
}

function Perms({ c, s, onError, also = [] }: { c: Client; s: State; onError: (m: string) => void; also?: Client[] }) {
  return (
    <div className="mt-3 space-y-0.5">
      {/* Only to take it back: recording is allowed by answering the technician's question. */}
      {!!c.recording && (
        <div className="flex h-9 items-center gap-3 rounded-md px-1">
          <span className="flex-1 text-caption">{t("perm.recording")}</span>
          <Toggle label={t("perm.recording")} checked onChange={() => api.permission(c.id, "recording", false).catch((e) => onError(String(e)))} />
        </div>
      )}
      {s.branding.perms.map((p) => {
        // What the connection has, not what policy defaults to. Locked off by policy: no switching
        // on, but one that is on all the same can still be switched off.
        const on = !!c[p.name];
        const off = p.locked && !p.allowed && !on;
        return (
        <div key={p.name} className="flex h-9 items-center gap-3 rounded-md px-1">
          <span className={`flex-1 text-caption ${off ? "text-faint" : ""}`}>{t(`perm.${p.name}`)}</span>
          <Toggle
            label={t(`perm.${p.name}`)}
            checked={on}
            disabled={off}
            onChange={(v) => {
              [c, ...also].forEach((x) => api.permission(x.id, p.name, v).catch((e) => onError(String(e))));
              // A running file transfer does not check the switch: Files off ends it.
              if (p.name === "file" && !v) filesOffCloses(c, also).forEach((x) => api.close(x.id));
            }}
          />
        </div>
        );
      })}
      {/* The user's choice for this session; a file transfer or tunnel restarts nothing. */}
      {s.after_restart && !!c.restart && !c.is_file_transfer && !c.port_forward && s.branding.perms.some((p) => p.name === "restart") && (
        <div className="flex h-9 items-center gap-3 rounded-md px-1">
          <span className="flex-1 text-caption">{t("after.restart")}</span>
          <Toggle label={t("after.restart")} checked={!!c.after_restart} onChange={(v) => api.afterRestart(c.id, v).catch((e) => onError(String(e)))} />
        </div>
      )}
    </div>
  );
}

function Verified({ c }: { c: Client }) {
  if (!c.verified) return null;
  return (
    <div data-testid="qs-verified" className="mt-1 text-footnote">
      <div className="flex items-start gap-1.5 text-ok">
        <ShieldCheck size={14} className="mt-0.5 shrink-0" />
        <span className="min-w-0 break-words">{t("verified", c.verified)}</span>
      </div>
    </div>
  );
}

function Request({ c, s, onError }: { c: Client; s: State; onError: (m: string) => void }) {
  const what = c.is_file_transfer
    ? t("ask.files")
    : c.is_view_camera
      ? t("ask.camera")
      : c.is_terminal
        ? t("ask.terminal")
        : c.port_forward
          ? t("ask.network", { target: c.port_forward })
          : t("ask.screen");
  return (
    // Not min-h-0: the card never shrinks below the permission list's minimum; the column scrolls.
    <Card className="mt-2 flex flex-1 flex-col !p-5">
      <div className="flex items-center gap-3">
        <Avatar c={c} />
        <div className="min-w-0 flex-1">
          <div className="truncate text-callout font-semibold" title={c.name || undefined}>
            {c.name || t("name.unknown")}
          </div>
          <div className="font-mono text-footnote text-muted">ID {formatId(c.peer_id)}</div>
          <Verified c={c} />
        </div>
      </div>
      <div data-testid="qs-request-text" role="alert" className="mt-3 flex items-start gap-2 rounded-xl border border-hairline bg-parchment px-3 py-2.5 text-caption">
        <ShieldAlert size={16} className="mt-0.5 shrink-0 text-warn" />
        <span>
          <b className="font-semibold">{c.verified ? t("verified", c.verified) : c.name || t("name.someone")}</b> {t(c.verified ? "ask.verified" : "ask", { id: formatId(c.peer_id), what })}
          {c.verified && !c.verified.in_area && <b className="font-semibold"> {t("verified.area")}</b>}
        </span>
      </div>
      <p className="mt-2 text-footnote text-muted">
        {s.branding.approve_mode === "click" ? t("ask.click") : t("ask.both")} {t("ask.perms")}
      </p>
      {/* At least three switches stay in view before Accept, however many banners sit above. */}
      <div className="min-h-[7.75rem] flex-1 overflow-y-auto">
        <Perms c={c} s={s} onError={onError} />
      </div>
      <div className="mt-3 flex gap-2">
        <Button className="flex-1" onClick={() => api.close(c.id)}>
          {t("decline")}
        </Button>
        {/* No autoFocus: the window takes the focus when a request arrives, and a key typed at that moment must not accept. */}
        <Button variant="primary" className="flex-1" disabled={s.blocked} onClick={() =>
            api.authorize(c.id).then(
              () => onError(t("accepted", { name: c.name || formatId(c.peer_id) })),
              (e) => onError(String(e)),
            )
          }
        >
          {t("accept")}
        </Button>
      </div>
    </Card>
  );
}

function useElapsed(since: number) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((x) => x + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const sec = Math.floor((Date.now() - since) / 1000);
  return `${String(Math.floor(sec / 60)).padStart(2, "0")}:${String(sec % 60).padStart(2, "0")}`;
}

function Indicator({ on, icon, label, tone = "accent" }: { on: boolean; icon?: ReactNode; label: string; tone?: "accent" | "danger" }) {
  if (!on) return null;
  return (
    <span className="inline-flex items-center gap-1.5 rounded-sm border border-hairline bg-parchment px-2 py-1 text-footnote">
      <span className={`inline-flex ${tone === "danger" ? "text-danger" : "text-link"}`}>{icon ?? <span className="h-1.5 w-1.5 rounded-full bg-current" />}</span>
      {label}
    </span>
  );
}

function InSession({ c, files, agent, s, since, onError, msgs, onSend, stacked }: { c: Client; files: Client[]; agent?: ReturnType<typeof agentLine>; s: State; since: number; onError: (m: string) => void; msgs: Msg[]; onSend: (t: string) => Promise<boolean>; stacked: boolean }) {
  const elapsed = useElapsed(since);
  const [view, setView] = useState<"perm" | "chat">("perm");
  const [seen, setSeen] = useState(0);
  const incoming = msgs.filter((m) => !m.me).length;
  // Each message from the technician opens the chat (the backend restores the window).
  useEffect(() => {
    if (incoming && chat) setView("chat");
  }, [incoming]);
  useEffect(() => {
    if (view === "chat") setSeen(msgs.length);
  }, [view, msgs.length]);
  const unread = msgs.slice(seen).filter((m) => !m.me).length;
  const chat = s.branding.chat;
  return (
    <Card className={`mt-2 flex flex-col !p-5 ${stacked ? "shrink-0" : "min-h-0 flex-1"}`}>
      <div className="flex items-center gap-3">
        <Avatar c={c} />
        <div className="min-w-0 flex-1">
          <div className="truncate text-callout font-semibold" title={c.name || undefined}>
            {c.name || formatId(c.peer_id)}
          </div>
          <div className="text-footnote text-muted">
            <span data-testid="qs-session-id" className="font-mono">ID {formatId(c.peer_id)}</span> · {t("session.connected")} · {elapsed}
          </div>
          <Verified c={c} />
        </div>
      </div>
      <div className="mt-3 flex flex-wrap gap-1.5">
        <Indicator on={!!c.keyboard && !c.is_file_transfer} icon={<Keyboard size={12} />} label={t("session.control")} />
        <Indicator on={files.length > 0 || c.is_file_transfer} icon={<FolderSync size={12} />} label={t("session.files")} />
        {/* Set once the user allowed it; the technician may record from then on. */}
        <Indicator on={!!c.recording} label={t("session.recording")} tone="danger" />
      </div>
      {agent && (
        <p data-testid="qs-agent-line" role="status" className="mt-2 text-footnote text-ink-80">
          {t(agent)}
        </p>
      )}
      {chat && <div className="mt-3 flex gap-1 rounded-full bg-parchment p-1">
        {(["perm", "chat"] as const).map((v) => (
          <button
            key={v}
            data-testid={`qs-tab-${v}`}
            aria-pressed={view === v}
            onClick={() => setView(v)}
            className={`inline-flex h-8 flex-1 items-center justify-center gap-1.5 rounded-full text-caption ${view === v ? "bg-accent font-semibold text-on-accent" : "text-muted hover:text-ink"}`}
          >
            {t(`tab.${v}`)}
            {v === "chat" && unread > 0 && (
              <span data-testid="qs-chat-unread" aria-label={t("chat.unread", { n: unread })} className="grid h-4 min-w-4 place-items-center rounded-full bg-danger px-1 text-footnote font-semibold leading-none text-white dark:text-black">
                {unread}
              </span>
            )}
          </button>
        ))}
      </div>}
      {view === "perm" || !chat ? (
        <div className={stacked ? "" : "min-h-0 flex-1 overflow-y-auto"}>
          <Perms c={c} s={s} onError={onError} also={files} />
        </div>
      ) : (
        <div className={`flex flex-col ${stacked ? "h-64" : "min-h-0 flex-1"}`}>
          <Chat msgs={msgs} onSend={onSend} />
        </div>
      )}
      <Button variant="disconnect" className="mt-3 w-full" onClick={() => [c, ...files].forEach((x) => api.close(x.id))}>
        {t("disconnect")}
      </Button>
    </Card>
  );
}

function Chat({ msgs, onSend }: { msgs: Msg[]; onSend: (t: string) => Promise<boolean> }) {
  const [v, setV] = useState("");
  const end = useRef<HTMLDivElement>(null);
  // Braces: scrollIntoView may return a Promise, which React would call as cleanup.
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [msgs.length]);
  return (
    <div className="mt-2 flex min-h-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 space-y-2 overflow-y-auto py-1">
        {msgs.length === 0 && <div className="pt-6 text-center text-caption text-muted">{t("chat.empty")}</div>}
        {msgs.map((m, i) => (
          <div key={i} className={`flex ${m.me ? "justify-end" : ""}`}>
            <div data-testid="qs-chat-msg" data-me={m.me} className={`max-w-[80%] select-text whitespace-pre-wrap break-words rounded-2xl px-3 py-1.5 text-caption ${m.me ? "bg-accent text-on-accent" : "bg-parchment"}`}>
              {m.text}
            </div>
          </div>
        ))}
        <div ref={end} />
      </div>
      <form
        className="mt-2 flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          // Cleared only once it was sent (too long, or chat turned off meanwhile: the text stays).
          if (v.trim()) onSend(v.trim()).then((ok) => ok && setV(""));
        }}
      >
        <input
          data-testid="qs-chat-input"
          aria-label={t("chat.label")}
          value={v}
          onChange={(e) => setV(e.target.value)}
          placeholder={t("chat.reply")}
          maxLength={4096}
          className="h-9 min-w-0 flex-1 rounded-xl border border-hairline bg-parchment px-3.5 text-caption focus-visible:border-focus focus-visible:outline-offset-0"
        />
        <button aria-label={t("send")} className="grid h-9 w-9 shrink-0 place-items-center rounded-full bg-accent text-on-accent">
          <Send size={15} />
        </button>
      </form>
    </div>
  );
}

/** A Mac that has not allowed screen recording sends the technician no picture, silently. */
function MacBanner({ s, onError }: { s: State; onError: (m: string) => void }) {
  const m = s.mac;
  if (!m || (m.screen && m.accessibility)) return null;
  const fix = (w: "screen" | "accessibility") => api.macFix(w).catch((e) => onError(String(e)));
  return (
    <div role="alert" data-testid="qs-mac-perms" className="mb-2 rounded-xl border border-hairline bg-parchment px-3 py-2.5 text-caption">
      <div className="flex items-center gap-2 font-semibold">
        <Dot tone="warn" />
        {m.screen ? t("mac.control") : t("mac.screen")}
      </div>
      <div className="mt-0.5 text-footnote text-muted">
        {t("mac.how")}
      </div>
      <div className="mt-1.5 flex flex-wrap gap-x-3">
        {!m.screen && (
          <button className="text-caption text-link" onClick={() => fix("screen")}>
            {t("mac.fix.screen")}
          </button>
        )}
        {!m.accessibility && (
          <button className="text-caption text-link" onClick={() => fix("accessibility")}>
            {t("mac.fix.accessibility")}
          </button>
        )}
      </div>
    </div>
  );
}

function UpdateBanner({ s, onError }: { s: State; onError: (m: string) => void }) {
  const u = s.update;
  const [now, setNow] = useState(Date.now() / 1000);
  useEffect(() => {
    if (!u.forced_at) return;
    const t = setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => clearInterval(t);
  }, [u.forced_at]);
  if (!s.blocked && !u.available) return null;
  const countdown = u.forced_at ? Math.max(0, Math.round(u.forced_at - now)) : null;
  return (
    <div className="mb-2 flex items-center gap-3 rounded-xl border border-hairline bg-parchment px-3 py-2.5">
      <Dot tone={s.blocked ? "warn" : "ok"} />
      <div className="min-w-0 flex-1 text-caption">
        {s.blocked ? t("update.required") : t("update.available", { version: u.available! })}
        {countdown !== null && <span className="text-muted"> {t("update.restart", { n: countdown })}</span>}
        {u.waiting_idle && countdown === null && <span className="text-muted"> {t("update.waiting")}</span>}
        {u.error && <div className="text-footnote text-danger">{u.error}</div>}
      </div>
      {u.available &&
        (u.installing ? (
          <span className="shrink-0 text-caption">{u.progress?.[1] ? t("update.percent", { n: Math.floor((100 * u.progress[0]) / u.progress[1]) }) : t("update.running")}</span>
        ) : (
          <button className="shrink-0 text-caption text-link" onClick={() => api.installUpdate().catch((e) => onError(String(e)))}>
            {t("update.do")}
          </button>
        ))}
    </div>
  );
}

function Footer({ s, onError }: { s: State; onError: (m: string) => void }) {
  const pill =
    s.clients.some((c) => c.authorized) ? (["ok", t("status.active")] as const) : s.status === 1 ? (["ok", t("status.ready")] as const) : s.status === 0 ? (["warn", t("status.connecting")] as const) : (["danger", t("status.offline")] as const);
  const [elevating, setElevating] = useState(false);
  const elevate = () => {
    setElevating(true);
    api.elevate().catch((e) => onError(String(e))).finally(() => setElevating(false));
  };
  return (
    <div className="mt-auto flex items-center gap-3 pt-4">
      <div data-testid="qs-status" className="inline-flex shrink-0 items-center gap-2 whitespace-nowrap rounded-full bg-parchment px-3 py-1.5 text-footnote">
        <Dot tone={pill[0]} />
        {pill[1]}
      </div>
      <div className="flex-1" />
      {s.branding.elevate &&
        (s.elevated ? (
          <span className="inline-flex items-center gap-1.5 text-footnote text-muted">
            <ShieldCheck size={14} className="text-ok" /> {t("admin.on")}
          </span>
        ) : (
          <div className="flex min-w-0 flex-col items-end gap-0.5 text-right">
            <button className="inline-flex items-center gap-1.5 text-caption text-link disabled:opacity-40" disabled={elevating} onClick={elevate}>
              <ShieldCheck size={14} /> {t("admin.allow")}
            </button>
            <span className="text-footnote text-muted">{t("admin.hint")}</span>
          </div>
        ))}
    </div>
  );
}

function Help({ customApp, upload, status, lastCheck, checkFailed, stale, onBack }: { customApp: string | null; upload: boolean; status: number; lastCheck: string | null; checkFailed: boolean; stale?: boolean; onBack: () => void }) {
  const [d, setD] = useState<Diagnostics | null>(null);
  const [err, setErr] = useState("");
  // Per server; missing = checking. The local rows never wait for it.
  const [p, setP] = useState<Record<string, Probe>>({});
  const probe = (server: string) => {
    setP(({ [server]: _, ...rest }) => rest);
    api.diagnosticsProbe(server).then(
      (r) => setP((x) => ({ ...x, [server]: r })),
      (e) => setP((x) => ({ ...x, [server]: { reachable: false, ms: null, error: String(e) } })),
    );
  };
  useEffect(() => {
    api.diagnostics().then((d) => {
      setD(d);
      d.servers.forEach(probe);
    }, (e) => setErr(String(e)));
  }, []);
  const host = (u: string) => u.replace(/^https?:\/\//, "");
  const rows: [string, ReactNode][] = d
    ? [
        ...(customApp ? ([[t("diag.app"), customApp]] as [string, ReactNode][]) : []),
        [t("diag.version"), d.version],
        [t("diag.updates"), <UpdateCheck last={lastCheck} failed={checkFailed} stale={stale} />],
        [t("id"), formatId(d.id)],
        ...(d.fingerprint
          ? ([[
              t("diag.fingerprint"),
              <>
                <span data-testid="fingerprint" className="block w-[19ch] font-mono text-footnote">
                  {d.fingerprint}
                </span>
                <span className="text-footnote text-muted">{t("diag.fingerprint.how")}</span>
              </>,
            ]] as [string, ReactNode][])
          : []),
        [t("diag.connection"), status === 1 ? t("status.ready") : status === 0 ? t("diag.connecting") : t("status.offline")],
        ...(d.servers.length ? d.servers : [""]).map((sv, i): [string, ReactNode] => [
          d.servers.length > 1 ? t("diag.server.n", { n: i + 1 }) : t("diag.server"),
          !sv ? (
            "—"
          ) : (
            <span className="flex flex-col gap-0.5">
              <span>{host(sv)}</span>
              {p[sv] ? (
                <span className="inline-flex flex-wrap items-center gap-1.5 text-muted">
                  <Dot tone={p[sv].reachable ? "ok" : "danger"} />
                  {p[sv].reachable ? t("diag.reachable", { ms: p[sv].ms ?? 0 }) : t("diag.unreachable", { error: p[sv].error ?? "" })}
                  <button className="text-link" onClick={() => probe(sv)}>
                    {t("diag.retry")}
                  </button>
                </span>
              ) : (
                <span className="text-muted">{t("checking")}</span>
              )}
            </span>
          ),
        ]),
        [
          t("diag.proxy"),
          <>
            {d.proxy}
            {PROXY[d.proxy_notice] && <span className="mt-1 block text-footnote text-muted">{t(PROXY[d.proxy_notice])}</span>}
          </>,
        ],
        [t("admin"), d.elevated ? t("diag.on") : t("diag.off")],
        [t("diag.policy"), d.policy_serial ? `#${d.policy_serial}${d.policy_group ? ` (${d.policy_group})` : ""}` : t("diag.defaults")],
      ]
    : [];
  return (
    <div className="-mx-2 flex min-h-0 flex-1 flex-col overflow-y-auto px-2">
      <button className="mb-3 inline-flex items-center gap-1.5 self-start text-caption text-link" onClick={onBack}>
        <ArrowLeft size={14} /> {t("back")}
      </button>
      <Card className="!p-5">
        <div className="mb-2 text-callout font-semibold">{t("diag")}</div>
        {!d && <div className="text-caption text-muted">{err || t("loading")}</div>}
        {rows.map(([k, v]) => (
          <div key={k} className="flex gap-3 border-t border-hairline py-2 text-caption first-of-type:border-t-0">
            <span className="w-32 shrink-0 text-muted">{k}</span>
            <span className="min-w-0 flex-1 select-text break-words">{v}</span>
          </div>
        ))}
      </Card>
      {upload && <SendDiagnostics />}
      <p className="mt-4 text-footnote text-muted">{t("admin.help")}</p>
      {d && (
        <p className="mt-2 break-words text-footnote text-muted">
          {t("license")}{" "}
          <a
            href={d.source}
            className="text-link"
            onClick={(e) => {
              e.preventDefault();
              api.openSource().catch(() => {});
            }}
          >
            {t("source")} <span className="break-all">{d.source}</span>
          </a>
        </p>
      )}
      <details className="mt-2 text-footnote text-muted">
        <summary className="cursor-pointer text-accent">{t("licenses")}</summary>
        <iframe src="/third-party.html" sandbox="" loading="lazy" title={t("licenses")} className="mt-2 h-48 w-full rounded-lg border border-hairline" />
      </details>
    </div>
  );
}

/** Help › Send to support: the ticket code from support, then the diagnostics bundle (logs, settings without secrets). */
function SendDiagnostics() {
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  return (
    <Card className="mt-3 !p-5">
      <div className="mb-1 text-callout font-semibold">{t("support")}</div>
      <p className="mb-2 text-caption text-muted">{t("support.how")}</p>
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          setBusy(true);
          setMsg(null);
          api.diagUpload(code).then(
            () => {
              setMsg({ ok: true, text: t("support.sent") });
              setCode("");
              setBusy(false);
            },
            (err) => {
              setMsg({ ok: false, text: String(err) });
              setBusy(false);
            },
          );
        }}
      >
        <input
          data-testid="qs-diag-code"
          aria-label={t("support.code")}
          value={code}
          onChange={(e) => setCode(e.target.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8))}
          placeholder={t("support.placeholder")}
          className="h-9 min-w-0 flex-1 rounded-xl border border-hairline bg-parchment px-3.5 font-mono text-caption tracking-wider focus-visible:border-focus focus-visible:outline-offset-0"
        />
        <Button variant="primary" className="!h-9" type="submit" disabled={busy || code.length !== 8}>
          {busy ? t("sending") : t("send")}
        </Button>
      </form>
      {msg && (
        <p data-testid="qs-diag-result" role="status" className={`mt-2 text-caption ${msg.ok ? "text-ink-80" : "text-danger"}`}>
          {msg.text}
        </p>
      )}
    </Card>
  );
}

/** "Check for updates": the last result (also of the automatic check) and a button to check now. */
function UpdateCheck({ last, failed, stale }: { last: string | null; failed: boolean; stale?: boolean }) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const check = () => {
    setBusy(true);
    setErr(null);
    api.checkUpdate().then(
      () => setBusy(false),
      (e) => {
        setErr(String(e));
        setBusy(false);
      },
    );
  };
  const error = err ?? (failed ? last : null);
  const text = busy ? t("checking") : error ? t("check.failed", { error }) : (last ?? t("check.never"));
  return (
    <span className="flex flex-col gap-0.5">
      <span data-testid="qs-update-check" className={!busy && error ? "text-danger" : "text-muted"}>
        {text}
      </span>
      {stale && <span className="text-warn">{t("check.stale")}</span>}
      <button className="self-start text-link disabled:opacity-40" disabled={busy} onClick={check}>
        {t("check")}
      </button>
    </span>
  );
}

/** Control, bidi, line-separator and zero-width characters out (the backend's `invisible` set in
 *  agent_elevated.rs, as in the desktop's AgentHere.tsx): they could reorder or hide what is read. */
function plainText(s: string): string {
  return s.replace(/[\u0000-\u001f\u007f-\u009f\u061c\u200b-\u200f\u2028-\u202e\u2060-\u2064\u2066-\u2069\ufeff]/g, "");
}

/** The health agent's pre-dialog (spec 11.2): only the person here answers it (remote input never
 *  reaches this window). Like the recording consent: Escape and the first, focused button decline. */
/** False in the first half second a question is on screen: the second click of a double click on the
 *  question before it must not answer this one. */
function useSettled() {
  const [since] = useState(() => performance.now());
  return () => performance.now() - since > 500;
}

function AgentConsentDialog({ d, onAnswer }: { d: AgentConsent; onAnswer: (yes: boolean) => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const settled = useSettled();
  useEffect(() => {
    if (!ref.current?.open) ref.current?.showModal();
    ref.current?.querySelector("button")?.focus(); // not the text, which can scroll
  }, []);
  return (
    <dialog
      ref={ref}
      aria-labelledby="qs-agent-title"
      aria-describedby="qs-agent-text"
      className="animate-rise m-auto flex max-h-[calc(100%-2rem)] w-[calc(100%-2rem)] max-w-none flex-col rounded-2xl border border-hairline bg-tile p-5 text-ink shadow-float backdrop:bg-black/40"
      onCancel={(e) => {
        e.preventDefault();
        onAnswer(false);
      }}
    >
      <h2 id="qs-agent-title" className="text-headline font-semibold">
        {plainText(d.title)}
      </h2>
      {/* Only the text scrolls: the question and both buttons stay in view. */}
      <div id="qs-agent-text" className="min-h-0 overflow-y-auto">
        {d.paragraphs.map((p, i) => (
          <p key={i} className="mt-2 text-caption text-ink-80">
            {plainText(p)}
          </p>
        ))}
      </div>
      <div className="mt-6 flex gap-2">
        {/* First, with the focus: a key typed as the question appears must not install. */}
        <Button className="flex-1" autoFocus onClick={() => onAnswer(false)}>
          {plainText(d.no)}
        </Button>
        <Button variant="primary" className="flex-1" onClick={() => settled() && onAnswer(true)}>
          {plainText(d.yes)}
        </Button>
      </div>
    </dialog>
  );
}

function ConsentDialog({ c, fallback, onAnswer }: { c: RecordConsent; fallback: string; onAnswer: (allow: boolean) => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const settled = useSettled();
  // Native modal: focus moves in and stays in, the page behind is inert.
  useEffect(() => {
    if (!ref.current?.open) ref.current?.showModal();
  }, []);
  return (
    <dialog
      ref={ref}
      aria-labelledby="qs-consent-title"
      className="animate-rise m-auto w-[calc(100%-3rem)] max-w-none rounded-2xl border border-hairline bg-tile p-8 text-ink shadow-float backdrop:bg-black/40"
      // Escape answers "Don't allow"; the dialog never closes without an answer.
      onCancel={(e) => {
        e.preventDefault();
        onAnswer(false);
      }}
    >
      <div className="mb-1 inline-flex items-center gap-2 text-footnote text-danger">
        <span className="h-1.5 w-1.5 rounded-full bg-danger" /> {t("record")}
      </div>
      <div id="qs-consent-title" className="text-headline font-semibold">
        {c.peer_name || t("name.technician")}
      </div>
      <p className="mt-2 text-callout text-ink-80">{c.text || fallback}</p>
      <div className="mt-6 flex gap-2">
        {/* First in the dialog, so it gets the focus: a key typed as the question appears must not allow. */}
        <Button className="flex-1" autoFocus onClick={() => onAnswer(false)}>
          {t("record.deny")}
        </Button>
        <Button variant="primary" className="flex-1" onClick={() => settled() && onAnswer(true)}>
          {t("record.allow")}
        </Button>
      </div>
    </dialog>
  );
}
