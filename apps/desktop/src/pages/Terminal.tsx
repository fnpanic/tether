import { useEffect, useRef, useState } from "react";
import { SquareTerminal } from "lucide-react";
import { Terminal as Xterm } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { formatId, invoke, subscribe, videoChannel } from "../lib/ipc";
import { Button, isMac, Logo, Modal, TextField, TitleBar, useToast } from "../components/ui";
import { fromCore, t, TEXTS } from "../lib/lang";
import { CodeForm } from "../components/CodeForm";
import { KeyForm } from "../components/KeyForm";
import { errorText } from "../lib/policy";
import { failureText } from "../lib/reconnect";
import { passwordWhy } from "../lib/login";
import { bytes, cleanPaste, pasteLines } from "../lib/terminal";

/** What the host's words mean for a terminal, where the general text would be wrong or not plain. */
const WORDS: Record<string, string> = {
  [TEXTS["core.terminal.here"].en]: t("term.refused.here"),
  [TEXTS["core.nouser"].en]: t("term.nobody"),
  [TEXTS["core.terminal.login"].en]: t("term.login.failed"),
};

/** `ask`: the technician types something; `open`: the shell runs; `closed`: it ended, the connection stays;
 *  `down`: no connection. */
type Phase =
  | { kind: "connecting"; text: string }
  | { kind: "password"; wrong: boolean; why: string | null }
  | { kind: "admin"; tether: boolean }
  | { kind: "code"; wrong: boolean }
  | { kind: "key" }
  | { kind: "open" }
  | { kind: "closed" }
  | { kind: "down"; text: string };

/** Only full rights open a terminal there: nobody is signed in, or somebody who has them anyway. */
const FULL_ONLY = [t("term.nobody"), t("core.terminal.elevated")];
/** Written output the core hears of, in bytes: it leaves out what comes while far more waits. */
const WRITTEN = 1 << 18;

/** One shell on the other computer (docs/advanced.md). It ends with its connection, so nothing reconnects by itself. */
export function Terminal({ sessionKey: key, peer }: { sessionKey: string; peer: string }) {
  const [phase, setPhase] = useState<Phase>({ kind: "connecting", text: t("connecting") });
  const phaseRef = useRef(phase);
  const show = (p: Phase) => setPhase((phaseRef.current = p));
  /** Runs as SYSTEM, after the login of a Windows administrator. */
  const [full, setFull] = useState(false);
  const [host, setHost] = useState({ name: "", windows: false });
  const [askFull, setAskFull] = useState(false);
  const [paste, setPaste] = useState<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  const term = useRef<Xterm | null>(null);
  const typed = useRef(false);
  const written = useRef(0);
  /** The size the shell was opened with. */
  const opened = useRef({ rows: 0, cols: 0 });
  /** A shell ran in this window: its output stays readable. */
  const [ran, setRan] = useState(false);
  const toast = useToast();
  const say = useRef(toast.show);
  say.current = toast.show;

  const down = (text: string) => show({ kind: "down", text });
  const input = (data: string) => {
    if (phaseRef.current.kind === "open") invoke("session_terminal_input", { key, data }).catch((e) => say.current(errorText(e)));
  };
  const resize = ({ rows, cols }: { rows: number; cols: number }) => {
    if (phaseRef.current.kind === "open") invoke("session_terminal_resize", { key, rows, cols }).catch(() => {});
  };
  const openShell = () => {
    const x = term.current;
    if (!x) return;
    x.reset();
    opened.current = { rows: x.rows, cols: x.cols };
    invoke("session_terminal_open", { key, ...opened.current }).catch((e) => down(errorText(e)));
  };
  /** Another connection in this window; the core still knows the login of the one before. */
  const start = (asSystem: boolean) => {
    setFull(asSystem);
    typed.current = false;
    show({ kind: "connecting", text: t("connecting") });
    return invoke("session_start", { key, peer, conn: "terminal", fullRights: asSystem, webcodecs: [], video: videoChannel(() => {}) }).catch((e) => down(errorText(e)));
  };

  useEffect(() => {
    const x = new Xterm({
      fontFamily: getComputedStyle(document.documentElement).getPropertyValue("--font-mono") || "monospace",
      fontSize: 14,
      scrollback: 10_000,
      screenReaderMode: true,
      theme: { background: "#111113", foreground: "#e8e8ea" },
    });
    Xterm.strings.promptLabel = t("term.input");
    Xterm.strings.tooMuchOutput = t("term.much");
    const fit = new FitAddon();
    x.loadAddon(fit);
    // Links sent by the other computer are plain text here. Without a handler xterm.js would open them after a question;
    // titles and the clipboard (OSC 52) it leaves alone by itself.
    x.parser.registerOscHandler(8, () => true);
    x.open(box.current!);
    fit.fit();
    term.current = x;
    x.onData(input);
    x.onResize(resize);
    x.attachCustomKeyEventHandler((e) => {
      const k = e.key.toLowerCase();
      // The shell gets every other key, Tab too: as in a session, this one leaves it.
      if (e.ctrlKey && e.altKey && e.code === "Home") {
        // The bar itself where it has no button (Mac).
        if (e.type === "keydown") (bar.current?.querySelector("button") ?? bar.current)?.focus();
        e.preventDefault();
        return false;
      }
      if (isMac ? e.metaKey && k === "c" : e.ctrlKey && e.shiftKey && k === "c") {
        if (e.type === "keydown" && x.hasSelection()) navigator.clipboard.writeText(x.getSelection()).catch(() => say.current(t("copy.failed")));
        e.preventDefault();
        return false;
      }
      // To the browser, which pastes; xterm.js would send the control character.
      return !(!isMac && e.ctrlKey && !e.altKey && k === "v");
    });
    const onPaste = (e: ClipboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const text = cleanPaste(e.clipboardData?.getData("text/plain") ?? "");
      if (!text || phaseRef.current.kind !== "open") return;
      if (pasteLines(text) > 1 && !x.modes.bracketedPasteMode) setPaste(text);
      else x.paste(text);
    };
    // Text without a key: emoji panel, dictation. xterm.js takes it only without screenReaderMode; the same condition here.
    let keyDown = false;
    const onKey = (e: KeyboardEvent) => void (keyDown = e.type === "keydown");
    const onText = (e: Event) => {
      const { data, inputType, composed } = e as InputEvent;
      if (data && inputType === "insertText" && !(composed && keyDown)) x.input(data);
    };
    const el = box.current!;
    el.addEventListener("keydown", onKey, true);
    el.addEventListener("keyup", onKey, true);
    el.addEventListener("input", onText, true);
    el.addEventListener("paste", onPaste, true);
    const size = new ResizeObserver(() => fit.fit());
    size.observe(el);
    return () => {
      size.disconnect();
      el.removeEventListener("keydown", onKey, true);
      el.removeEventListener("keyup", onKey, true);
      el.removeEventListener("input", onText, true);
      el.removeEventListener("paste", onPaste, true);
      term.current = null;
      x.dispose();
    };
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    let alive = true;
    const sub = subscribe("session", (e) => {
      const p = e.payload;
      switch (e.name) {
        case "peer_info":
          setHost({ name: p.hostname ?? "", windows: (p.platform ?? "").toLowerCase().includes("win") });
          openShell();
          break;
        case "terminal":
          if (p.type === "data") {
            const data = bytes(p.data);
            term.current?.write(data, () => {
              written.current += data.length;
              if (written.current < WRITTEN) return;
              invoke("session_terminal_written", { key, bytes: written.current }).catch(() => {});
              written.current = 0;
            });
            if (p.lost) say.current(t("term.left.out"));
          } else if (p.type === "opened" && p.success) {
            show({ kind: "open" });
            setRan(true);
            term.current?.focus();
            // The window changed while the shell started.
            const x = term.current;
            if (x && (x.rows !== opened.current.rows || x.cols !== opened.current.cols)) resize(x);
          } else if (p.type === "opened") down(errorText(p.message));
          else if (p.type === "closed") show({ kind: "closed" });
          // A message about the input leaves the shell as it is; without one nothing was opened.
          else if (phaseRef.current.kind === "open") say.current(errorText(p.message));
          else down(errorText(p.message));
          break;
        case "key_changed":
          show({ kind: "key" });
          break;
        case "msgbox":
          // Only as the answer to "Open with full rights": the other computer can send it at any time.
          if (p.type.startsWith("terminal-admin-login")) fullRef.current && phaseRef.current.kind === "connecting" && show({ kind: "admin", tether: p.type === "terminal-admin-login-password" });
          else if (p.type === "input-password" || p.type === "re-input-password") {
            // The Windows password is not kept, so with full rights all of it is asked for again.
            const wrong = p.type === "re-input-password" && typed.current;
            if (wrong && fullRef.current) say.current(t("login.wrong"));
            show(fullRef.current ? { kind: "admin", tether: true } : { kind: "password", wrong, why: passwordWhy(p.text, false) ?? (p.type === "re-input-password" && !typed.current ? t("login.why.session") : null) });
          } else if (p.type === "input-2fa") show({ kind: "code", wrong: p.title === "Wrong 2FA Code" });
          else if (p.type.startsWith("wait")) show({ kind: "connecting", text: p.text === TEXTS["core.terminal.asks"].en ? fromCore(p.text) : t("waiting") });
          else if (p.type === "error") {
            const was = phaseRef.current.kind;
            const text = WORDS[p.text] ?? failureText(p.text);
            // The host's own reason first (the right was taken, the user ended it), else what it means for the shell.
            down(was !== "open" ? text : p.text === TEXTS["core.access.ended"].en ? `${t("term.closed")} ${text}` : `${t("term.lost")} ${text}`);
            if (p.text === TEXTS["core.access.refused"].en)
              invoke<{ fingerprint: string }>("team_identity").then(({ fingerprint: v }) => setPhase((x) => (x.kind === "down" && x.text === text ? { ...x, text: `${text} ${t("team.fingerprint")}: ${v}` } : x)), () => {});
          }
          break;
      }
    });
    sub.ready.then(
      () => void (alive && start(false)),
      () => {},
    );
    return () => {
      alive = false;
      sub.off();
      invoke("session_close", { key });
    };
  }, [key, peer]); // eslint-disable-line react-hooks/exhaustive-deps

  const fullRef = useRef(full);
  fullRef.current = full;

  const over = phase.kind !== "open" && phase.kind !== "closed" && !(phase.kind === "down" && ran);
  const ended = phase.kind === "closed" ? t("term.closed") : phase.kind === "down" && ran ? phase.text : null;
  const again = () => (phase.kind === "closed" ? openShell() : start(full));
  const fullOnly = phase.kind === "down" && FULL_ONLY.includes(phase.text);

  const other = full ? (
    <Button size="sm" onClick={() => start(false)}>
      {t("term.as.user")}
    </Button>
  ) : host.windows || fullOnly ? (
    <Button size="sm" onClick={() => (phase.kind === "open" ? setAskFull(true) : start(true))}>
      {t("term.full.open")}
    </Button>
  ) : null;

  return (
    <div className="flex h-full flex-col">
      <div ref={bar} data-testid="term-bar" tabIndex={-1}>
      <TitleBar>
        <Logo size={20} />
        <span className="text-caption font-semibold">{t("term.title")}</span>
        <span className="truncate text-caption text-muted" title={host.name || undefined}>
          {host.name ? `${host.name} \u00b7 ${formatId(peer)}` : formatId(peer)}
        </span>
        {(phase.kind === "open" || phase.kind === "closed") && (
          <span data-testid="term-account" className={`shrink-0 rounded-lg px-2 py-0.5 text-footnote ${full ? "bg-danger/10 text-danger" : "bg-parchment text-muted"}`}>
            {full ? t("term.full") : t("term.user")}
          </span>
        )}
        {phase.kind === "open" && !full && host.windows && (
          <Button size="sm" className="no-drag ml-auto shrink-0" onClick={() => setAskFull(true)}>
            {t("term.full.open")}
          </Button>
        )}
      </TitleBar>
      </div>
      {ended && (
        <div role="status" className="mx-4 mb-2 flex flex-wrap items-center gap-2 rounded-xl bg-danger/10 px-3 py-2 text-caption text-danger">
          <SquareTerminal size={15} className="shrink-0" />
          <span className="min-w-0 flex-1">{ended}</span>
          {other}
          <Button size="sm" onClick={again}>
            {t("term.new")}
          </Button>
        </div>
      )}
      <div className="relative min-h-0 flex-1 bg-[#111113] p-2">
        <div ref={box} data-testid="term" className="h-full w-full" />
        {over && (
          <div className="absolute inset-0 flex overflow-y-auto bg-canvas p-6">
            {phase.kind === "connecting" && (
              <div role="status" className="m-auto max-w-[420px] text-center text-callout text-muted">
                {phase.text}
              </div>
            )}
            {phase.kind === "down" && (
              <div role="alert" className="m-auto max-w-[420px] text-center">
                <div className="text-callout">{phase.text}</div>
                <div className="mt-4 flex flex-wrap justify-center gap-2">
                  {other}
                  <Button size="sm" onClick={again}>
                    {t("again")}
                  </Button>
                </div>
              </div>
            )}
            {phase.kind === "key" && <KeyForm sessionKey={key} onTrusted={() => start(full)} className="m-auto w-[380px] max-w-full" />}
            {phase.kind === "code" && <CodeForm sessionKey={key} wrong={phase.wrong} onSent={() => phaseRef.current === phase /* else the answer is already here */ && show({ kind: "connecting", text: t("connecting") })} className="m-auto w-[340px]" />}
            {phase.kind === "password" && (
              <PasswordForm
                {...phase}
                onSend={(password, remember) => {
                  typed.current = true;
                  show({ kind: "connecting", text: t("connecting") });
                  invoke("session_login", { key, password, remember }).catch((e) => down(errorText(e)));
                }}
              />
            )}
            {phase.kind === "admin" && (
              <AdminForm
                tether={phase.tether}
                onSend={(login) => {
                  typed.current = !!login.password;
                  show({ kind: "connecting", text: login.password || !phase.tether ? t("connecting") : t("waiting") });
                  invoke("session_admin_login", { key, ...login }).catch((e) => down(errorText(e)));
                }}
              />
            )}
          </div>
        )}
      </div>
      {toast.node}
      {askFull && (
        <Question text={t("term.full.close")} yes={t("term.full.open")} onNo={() => setAskFull(false)} onYes={() => (setAskFull(false), start(true))} />
      )}
      {paste !== null && (
        <Question
          text={t("term.paste", { n: pasteLines(paste) })}
          yes={t("term.paste.yes")}
          onNo={() => (setPaste(null), term.current?.focus())}
          onYes={() => (setPaste(null), term.current?.paste(paste), term.current?.focus())}
        />
      )}
    </div>
  );
}

function Question({ text, yes, onYes, onNo }: { text: string; yes: string; onYes: () => void; onNo: () => void }) {
  return (
    <Modal width={420} onClose={onNo}>
      <p className="text-callout">{text}</p>
      <div className="mt-6 flex gap-2">
        <Button className="flex-1" onClick={onNo}>
          {t("cancel")}
        </Button>
        <Button variant="primary" className="flex-1 whitespace-nowrap" onClick={onYes}>
          {yes}
        </Button>
      </div>
    </Modal>
  );
}

function Remember({ on, onChange }: { on: boolean; onChange: (on: boolean) => void }) {
  return (
    <label className="mt-3 flex items-center gap-2 text-caption text-muted">
      <input type="checkbox" checked={on} onChange={(e) => onChange(e.target.checked)} className="accent-[var(--accent)]" />
      {t("login.remember")}
    </label>
  );
}

function PasswordForm({ wrong, why, onSend }: { wrong: boolean; why: string | null; onSend: (password: string, remember: boolean) => void }) {
  const [pw, setPw] = useState("");
  const [remember, setRemember] = useState(false);
  return (
    <form className="m-auto w-[340px]" onSubmit={(e) => (e.preventDefault(), onSend(pw, remember))}>
      <div className="text-callout font-semibold">{t("login.required")}</div>
      <div className={`mt-1 text-caption ${wrong ? "text-danger" : "text-muted"}`}>{wrong ? t("login.wrong") : t("login.enter")}</div>
      {why && <div className="mt-1 text-footnote">{why}</div>}
      <TextField className="mt-3" type="password" autoFocus aria-label={t("login.password")} value={pw} onChange={(e) => setPw(e.target.value)} />
      <Remember on={remember} onChange={setRemember} />
      <Button type="submit" variant="primary" className="mt-3 w-full" disabled={!pw}>
        {t("login.connect")}
      </Button>
    </form>
  );
}

/** `tether`: the core has no password for the other Tether either. */
function AdminForm({ tether, onSend }: { tether: boolean; onSend: (login: { user: string; userPassword: string; password: string; remember: boolean }) => void }) {
  const [user, setUser] = useState("");
  const [userPassword, setUserPassword] = useState("");
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(false);
  return (
    <form className="m-auto w-[380px] max-w-full" onSubmit={(e) => (e.preventDefault(), onSend({ user: user.trim(), userPassword, password, remember }))}>
      <div className="text-callout font-semibold">{t("term.full.open")}</div>
      <p className="mt-1 text-caption text-muted">{t("term.full.hint")}</p>
      <TextField className="mt-3" autoFocus autoComplete="off" spellCheck={false} maxLength={256} aria-label={t("term.full.user")} placeholder={t("term.full.user")} value={user} onChange={(e) => setUser(e.target.value)} />
      <TextField className="mt-2" type="password" autoComplete="off" maxLength={256} aria-label={t("term.full.password")} placeholder={t("term.full.password")} value={userPassword} onChange={(e) => setUserPassword(e.target.value)} />
      {tether && (
        <>
          <label className="mt-4 block text-caption text-muted" htmlFor="term-tether">
            {t("term.full.tether")}
          </label>
          <TextField id="term-tether" className="mt-1" type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
          <Remember on={remember} onChange={setRemember} />
        </>
      )}
      <Button type="submit" variant="primary" className="mt-4 w-full" disabled={!user.trim() || !userPassword}>
        {t("login.connect")}
      </Button>
    </form>
  );
}
