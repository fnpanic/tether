import { useEffect, useRef, useState } from "react";
import { routeLabel } from "../lib/route";
import {
  Activity,
  AppWindow,
  Check,
  ChevronDown,
  Expand,
  FolderSync,
  Gauge,
  Keyboard,
  Maximize,
  MessageSquare,
  Minimize,
  Minus,
  MonitorCog,
  MonitorSmartphone,
  Pin,
  PinOff,
  Power,
  Scan,
  Send,
  ShieldCheck,
  SlidersHorizontal,
  Video,
  X,
  SquareTerminal,
} from "lucide-react";
import { api, closeWindow, formatId, inTauri, invoke, subscribe, tellSecond, videoChannel } from "../lib/ipc";
import { decimal, fromCore, lang, t, TEXTS } from "../lib/lang";
import { probeCodecs } from "../lib/video";
import { SHARPEN_MODES, type SharpenMode } from "../lib/sharpen";
import { Button, Fingerprint, IconButton, Logo, TitleBar, useToast } from "../components/ui";
import { BarHandle, Picture, toggleFullscreen, useAutoHide, usePicture, usePictureInput, useSharpening, type Display, type Fit } from "../components/picture";
import { RecordingSaved } from "../components/RecordingSaved";
import { CodeForm } from "../components/CodeForm";
import { KeyForm } from "../components/KeyForm";
import { WindowsSessions } from "../components/WindowsSessions";
import { FileTransfer } from "./FileTransfer";
import { canRetry, classify, failureText, onFailure, reconnectMinutes, type Series } from "../lib/reconnect";
import { warningKey } from "../lib/power";
import { passwordWhy, RESUME_GRACE_MS } from "../lib/login";
import { SWITCH_LIMIT_MIN, windowGate, type WinQuestion, type WinSession } from "../lib/winsession";
import { errorText, isOn, usePolicy } from "../lib/policy";
import { buildHosts, emptyStore, label, type Host, type StatusSummary } from "../lib/hosts/model";
import { HealthDot, HEALTH_LABEL } from "../components/hosts/bits";
import { HealthSection, useStatusHost } from "../components/hosts/Health";
import { AgentDialog } from "../components/AgentDialog";
import { AGENT_MENU, agentMenu } from "../lib/agent";
import { loadPerms, useAgentBuild, usePerms } from "../lib/signin";
import { sessionOptions, TOGGLES, type SessionOption } from "../lib/sessionOptions";
import { ADMIN_ON, elevationError, hostNote, NOTE_TEXT, UAC_SETTLE_MS, uacOutcome, type HostNote } from "../lib/elevation";

interface PeerInfo {
  hostname: string;
  username: string;
  platform: string;
  displays: Display[];
  current_display: number;
  /** The remote side runs as a service (SYSTEM): Ctrl+Alt+Del, lock screen and UAC work. */
  sas_enabled?: boolean;
  can_block_input?: boolean;
  /** It would let this app's user open a terminal: the right and its policy. */
  can_terminal?: boolean;
}

interface Quality {
  fps?: Record<string, number>;
  delay?: number;
  target_bitrate?: number;
  codec?: string;
  speed?: string;
}

/** What the first window tells the second one (event `main`). `live`: there is a picture to work on. */
export interface MainState {
  live: boolean;
  name: string;
  displays: Display[];
  /** The monitor in the first window. */
  display: number;
  viewOnly: boolean;
  pointer: boolean;
  sharpen: SharpenMode;
}

type Phase =
  | { kind: "connecting"; text: string }
  | { kind: "password"; wrong: boolean; why: string | null }
  | { kind: "code"; wrong: boolean }
  | { kind: "key" }
  | { kind: "connected" }
  | { kind: "windows-sessions"; q: WinQuestion }
  | { kind: "reconnecting"; attempt: number; text: string }
  | { kind: "error"; title: string; text: string; retry: boolean };

/** idle → pending (asked the host user) → on (core recorder running). */
type Rec = { state: "idle" | "pending" | "on"; since: number };

const QUALITY = [
  { value: "best", label: t("quality.best"), hint: t("quality.best.hint") },
  { value: "balanced", label: t("quality.balanced"), hint: t("quality.balanced.hint") },
  { value: "low", label: t("quality.low"), hint: t("quality.low.hint") },
];

const SHARPEN: Record<SharpenMode, { label: string; hint: string }> = {
  off: { label: t("sharpen.off"), hint: t("sharpen.off.hint") },
  auto: { label: t("sharpen.auto"), hint: t("sharpen.auto.hint") },
  strong: { label: t("sharpen.strong"), hint: t("sharpen.strong.hint") },
};

const stored = (k: string) => {
  try {
    return sessionStorage.getItem(k) === "1";
  } catch {
    return false;
  }
};
const store = (k: string) => {
  try {
    sessionStorage.setItem(k, "1");
  } catch {}
};

export function Session({ sessionKey, peer, conn, viewOnly = false }: { sessionKey: string; peer: string; conn: string; viewOnly?: boolean }) {
  if (conn === "file-transfer") return <FileTransfer sessionKey={sessionKey} peer={peer} />;
  return <RemoteView sessionKey={sessionKey} peer={peer} viewOnly={viewOnly} />;
}

/** `viewOnly`: opened as "View only" (Advanced mode, `--view-only`): the core's per-peer view-only
 *  option is switched on for this session (the host then refuses input) and back off when it ends;
 *  a normal session switches a left-over saved view-only off at start. */
function RemoteView({ sessionKey: key, peer, viewOnly }: { sessionKey: string; peer: string; viewOnly: boolean }) {
  const [phase, setPhase] = useState<Phase>({ kind: "connecting", text: t("connecting") });
  const phaseRef = useRef(phase);
  phaseRef.current = phase;
  const [info, setInfo] = useState<PeerInfo | null>(null);
  const [fit, setFit] = useState<Fit>("fit");
  const [quality, setQuality] = useState<Quality>({});
  const [route, setRoute] = useState<string | null>(null);
  const [secured, setSecured] = useState<boolean | null>(null);
  const [fingerprint, setFingerprint] = useState("");
  const [showStats, setShowStats] = useState(false);
  const [toolbar, setToolbar] = useState(true);
  const barRef = useRef<HTMLDivElement>(null);
  const [pinned, setPinned] = useState(false);
  const [chat, setChat] = useState<{ open: boolean; unread: number; msgs: { me: boolean; text: string }[] }>({ open: false, unread: 0, msgs: [] });
  // Health of this peer from the host list's last summary (no request, no team key for non-team users).
  const [health, setHealth] = useState<{ h: Host; open: boolean } | null>(null);
  useEffect(() => {
    // Every device linked to this ID: two or more are a link conflict (shown as such, no device's health).
    invoke<StatusSummary[]>("team_status_find", { id: peer }).then(
      (list) => {
        const h = list?.length ? buildHosts(emptyStore(), [], [], null, Date.now() / 1000, list).find((x) => x.id === peer) : undefined;
        if (h) setHealth({ h, open: false });
      },
      () => {},
    );
  }, [peer]);
  const [kbd, setKbd] = useState<KbdSettings | null>(null);
  // The person at the remote computer turned "Control mouse and keyboard" off.
  const [controlOff, setControlOff] = useState(false);
  // Session options (toolbar): this side's switches, what the host's person or policy turned off, and
  // whether the host blocks its own mouse and keyboard (only the host's answer changes that).
  const [toggles, setToggles] = useState<Record<string, boolean>>({});
  const [denied, setDenied] = useState<string[]>([]);
  const [blocked, setBlocked] = useState(false);
  const readToggles = () =>
    Promise.all(TOGGLES.map(async (name) => [name, await invoke<boolean>("session_get_toggle", { key, name })] as const)).then((all) => setToggles(Object.fromEntries(all)), () => {});
  const toggle = (name: string) => act(invoke<boolean>("session_toggle", { key, name }).then((on) => setToggles((v) => ({ ...v, [name]: on }))));
  // Windows admin prompt notices from a TetherQS host (lib/elevation); the session goes on.
  const [notes, setNotes] = useState<HostNote[]>([]);
  const notesRef = useRef(notes);
  const note = (n: HostNote, on: boolean) => {
    const ns = notesRef.current.filter((x) => x !== n).concat(on ? [n] : []);
    notesRef.current = ns;
    setNotes(ns);
  };
  // The host's admin access (portable service): null until it reports, i.e. not a TetherQS on Windows.
  const [adminOn, setAdminOnState] = useState<boolean | null>(null);
  const adminRef = useRef<boolean | null>(null);
  const uacTimer = useRef(0);
  // The host accepted our "Request admin access" (wait-uac) and admin access has not come yet.
  const elevRequested = useRef(false);
  const [imageQuality, setImageQuality] = useState("balanced");
  const picture = usePicture(key);
  const { canvasRef, stageRef, pipeRef, setDisplay, displayIdx, setDisplayIdx, displayIdxRef, frameSize, vstats, cursors, cursorEvent, sharpen, setSharpen, localKeys, blank, open } = picture;
  const [fullscreen, setFullscreen] = useState(false);
  // The second window (SecondView): its monitor, null once it was closed. Every request to the host names the
  // monitor shown here; the backend adds the other one (second.rs).
  const [second, setSecondState] = useState<{ display: number | null } | null>(null);
  const secondRef = useRef(second);
  /** The second window the host was last asked about. */
  const askedFor = useRef(second);
  // The host ignores every other request until it knows the chosen Windows session, and calls can overtake each other.
  const answered = useRef<Promise<unknown>>(Promise.resolve());
  const askDisplay = () => {
    askedFor.current = secondRef.current;
    answered.current.then(() => act(invoke("session_switch_display", { key, display: pipeRef.current!.display })));
  };
  // Reconnect: the running series, its timer and the policy limit (event handlers read refs).
  const series = useRef<Series | null>(null);
  const retryTimer = useRef(0);
  const restoreView = useRef(false);
  const limitMin = useRef(10);
  const [gate] = useState(() => windowGate(key));
  /** The monitor to go back to, once the Windows session is settled. */
  const monitor = useRef<number | null>(null);
  /** After a login or an answer: the dialog, the wait for the host's switch, or the session itself. */
  const enter = ({ ask, select }: { ask?: WinQuestion; select?: number }) => {
    // First: with the answer the clipboard and the sound of that session start.
    act(invoke("session_windows_held", { key, held: !!gate.held }));
    if (select !== undefined) answered.current = act(invoke("session_select_windows_session", { key, sid: select }));
    if (ask) return setPhase({ kind: "windows-sessions", q: ask });
    if (gate.held) return setPhase({ kind: "connecting", text: t("windows.switching") });
    setPhase({ kind: "connected" });
    if (monitor.current !== null || secondRef.current?.display != null) askDisplay();
    monitor.current = null;
    // Policy "always": ask right away; the host user still has to allow it.
    if (recModeRef.current === "always" && recRef.current.state === "idle") answered.current.then(startRecording);
  };
  const chooseWindows = (s: WinSession, q: WinQuestion) => {
    enter(gate.pick(s, Date.now()));
    if (gate.held) blank();
    // Its first pictures came while the dialog was open, maybe before the window was told.
    if (q.shown) invoke("session_refresh", { key, display: pipeRef.current?.display ?? 0 }).catch(() => {});
  };
  // Survives a reload of this window (F5), which continues the same session.
  const everConnected = useRef(stored(`connected-${key}`));
  // A password typed in this window (only then can a rejection say "wrong"), and the delayed screen.
  const typed = useRef(false);
  const pwTimer = useRef(0);
  // Recording: policy mode and state (mirrored in a ref for the event listener).
  const [recMode, setRecMode] = useState("off");
  const recModeRef = useRef("off");
  const [rec, setRecState] = useState<Rec>({ state: "idle", since: 0 });
  // One recording command after the other: a slow start must not overtake the stop after it.
  const recCall = useRef<Promise<unknown>>(Promise.resolve());
  const record = (start: boolean) => (recCall.current = recCall.current.catch(() => {}).then(() => invoke("session_record", { key, start })));
  const recRef = useRef(rec);
  const setRec = (r: Rec) => {
    recRef.current = r;
    setRecState(r);
  };
  const toast = useToast();
  const chatOn = isOn(usePolicy(), "connect.chat");
  /** Every toolbar action either works or says why not. */
  const act = (p: Promise<unknown>) => p.catch((e) => toast.show(errorText(e)));
  const [ask, setAsk] = useState<"lock" | "restart" | null>(null);
  const [agentOpen, setAgentOpen] = useState(false);
  // Local keyboard (docs/keyboard.md): after Ctrl+Alt+Home the keys work this window's toolbar,
  // menus and dialogs instead of going to the remote computer, until Escape or a click into the picture.
  const [local, setLocal] = useState(false);
  const enterLocal = () => {
    setLocal(true);
    toast.show(t("bar.local.toast"));
  };
  /** `by`: the key that ended it and is still down (its release is not the remote's). */
  const leaveLocal = (by?: string) => {
    // Anything else in the set had its release missed (focus was elsewhere): forget it.
    localKeys.current = new Set(by ? [by] : []);
    setLocal(false);
    canvasRef.current?.focus();
    invoke("session_keyboard", { key, pause: false }).catch(() => {});
  };
  useEffect(() => {
    if (local && toolbar && !ask && !agentOpen && !barRef.current?.contains(document.activeElement)) barRef.current?.querySelector("button")?.focus();
  }, [local, toolbar, ask, agentOpen]);
  // A reconnect must not bring a dialog back: it asked about the connection that ended.
  useEffect(() => {
    if (phase.kind !== "connected") (setAgentOpen(false), setAsk(null));
  }, [phase.kind]);
  /** What the host said is missing (a Mac without Screen Recording / Accessibility). */
  const [hostMissing, setHostMissing] = useState<string[]>([]);

  // ---------------------------------------------------------------- connection + events
  useEffect(() => {
    let alive = true;
    let greeted = false; // this window had a peer_info: the next one is a reconnect
    const { pipe, run } = open(toast);
    const sub = subscribe("session", (e) => {
      const p = e.payload;
      switch (e.name) {
        case "msgbox":
          onMsgbox(p.type, p.title, p.text, p.retry);
          break;
        // Another key answered under this ID: nothing goes on before the technician has asked there.
        case "key_changed":
          series.current = null;
          clearTimeout(retryTimer.current);
          clearTimeout(pwTimer.current);
          setPhase({ kind: "key" });
          break;
        case "cancel_msgbox": {
          const n = hostNote(p.tag ?? "");
          if (!n) break;
          note(n, false);
          if (n !== "uac") break;
          // Yes to our request: admin access is reported within a few seconds; without it, it was No or closed.
          clearTimeout(uacTimer.current);
          uacTimer.current = window.setTimeout(() => {
            const m = uacOutcome(!!adminRef.current, elevRequested.current);
            elevRequested.current = false;
            if (m) toast.show(m);
          }, UAC_SETTLE_MS);
          break;
        }
        case "portable_service":
          if (p.running && adminRef.current === false) toast.show(ADMIN_ON);
          if (p.running) elevRequested.current = false;
          adminRef.current = !!p.running;
          setAdminOnState(!!p.running);
          break;
        case "peer_info":
          setInfo(p);
          // The host ends a block with the connection it was asked on.
          setBlocked(false);
          readToggles();
          setWindowTitle(`${p.hostname || formatId(peer)} — Tether`);
          invoke("session_apply_fluxrt", { key }).catch(() => {});
          if (p.displays?.length) {
            const current = Math.min(p.current_display ?? 0, p.displays.length - 1);
            // Reconnected: the host starts with its main monitor again; back to the one watched before.
            const i = greeted && pipe.display < p.displays.length ? pipe.display : current;
            greeted = true;
            monitor.current = i !== current ? i : null;
            // Only when it differs: it asks for a key frame, which restarts the host's video service (~1 s).
            if (i !== pipe.display) pipe.setDisplay(i);
            setDisplayIdx(i);
            setDisplay(p.displays[i]);
          }
          pipe.connected();
          // Reconnected: same decoder and canvas; the new stream starts with a key frame.
          if (series.current) pipe.resync();
          series.current = null;
          everConnected.current = true;
          store(`connected-${key}`);
          typed.current = false;
          clearTimeout(pwTimer.current);
          enter(gate.login(p, Date.now()));
          if (gate.held) blank();
          break;
        case "record_status":
          if (p.start) {
            setRec({ state: "on", since: Date.now() });
            // A recording file has to start with a key frame.
            for (const display of [displayIdxRef.current, secondRef.current?.display]) if (display != null) invoke("session_refresh", { key, display }).catch(() => {});
          } else recordingStopped();
          break;
        case "record_error": // record_status (stopped) follows
          toast.show(t("rec.stopped", { why: fromCore(p.text) }), 8000);
          break;
        case "permission":
          if (p.name === "keyboard") setControlOff(!p.value);
          setDenied((d) => d.filter((n) => n !== p.name).concat(p.value ? [] : [p.name]));
          if (p.name !== "recording" || recRef.current.state !== "pending") break;
          // The host user answered our request (see cm_record_consent).
          if (p.value) startRecording();
          else {
            setRec({ state: "idle", since: 0 });
            toast.show(t("rec.declined"));
          }
          break;
        case "block_input":
          setBlocked(!!p.on);
          break;
        case "displays":
          setInfo((i) => (i ? { ...i, displays: p.displays } : i));
          if ((secondRef.current?.display ?? -1) >= p.displays.length) invoke("session_second_close", { key }).catch(() => {});
          // The monitor shown here is gone: another one, or the last picture would stand still.
          if (p.displays.length && displayIdxRef.current >= p.displays.length) {
            pipeRef.current?.setDisplay(0);
            setDisplayIdx(0);
            setDisplay(p.displays[0]);
            invoke("session_switch_display", { key, display: 0 }).catch(() => {});
          }
          break;
        // The second window started (also after a reload), shows another monitor, or was closed (null).
        case "second":
          setSecondState((secondRef.current = p));
          if (p.display !== null) for (const c of cursors.current.values()) tellSecond(key, "cursor_data", c);
          break;
        case "switch_display":
          setDisplayIdx(p.display);
          setDisplay({ x: p.x, y: p.y, width: p.width, height: p.height, cursor_embedded: p.cursor_embedded });
          pipeRef.current?.setDisplay(p.display);
          break;
        case "close_success": // the first picture
          if (!gate.held) setPhase({ kind: "connected" });
          break;
        case "connection_type":
          setRoute(routeLabel(p.direct, p.stream_type));
          setSecured(p.secured);
          break;
        case "fingerprint":
          setFingerprint(p.fingerprint ?? "");
          break;
        case "quality":
          setQuality((q) => ({ ...q, ...Object.fromEntries(Object.entries(p).filter(([, v]) => v != null)) }));
          break;
        case "cursor_data":
        case "cursor_id":
          cursorEvent(e.name, p);
          break;
        case "chat":
          setChat((c) => ({ ...c, unread: c.open ? 0 : c.unread + 1, msgs: [...c.msgs, { me: false, text: p.text }] }));
          break;
        // The system-key hook saw Ctrl+Alt+Home (it swallows the keys, so the page did not).
        case "local_escape":
          enterLocal();
          break;
      }
    });
    (async () => {
      const formats = await probeCodecs();
      limitMin.current = reconnectMinutes(await invoke<string>("session_policy_get", { id: "connect.reconnect-minutes" }).catch(() => ""));
      const mode = (await invoke<string>("session_policy_get", { id: "recording.mode" }).catch(() => "")) || "off";
      recModeRef.current = mode;
      setRecMode(mode);
      // Uploads left over from a closed window or an earlier run.
      if (mode !== "off") invoke("recording_finished").catch(() => {});
      await sub.ready;
      // StrictMode's discarded first run must not start (and consume the pending login of) a session.
      if (!alive) return;
      const ch = videoChannel((buf) => {
        const ask = gate.data();
        if (ask) enter({ ask });
        pipe.push(buf);
      });
      await invoke("session_start", { key, peer, windowsSid: gate.sid, webcodecs: formats, video: ch });
      // The core keeps view-only per peer, saved. A view-only session that did not end cleanly
      // (app quit, crash) left it on, and every later normal session to that peer was silently
      // view-only: the host dropped all input (2026-11-08). Tether has no other switch for it, so
      // the session's mode always wins, both ways.
      const saved = await invoke<boolean>("session_get_toggle", { key, name: "view-only" }).catch(() => viewOnly);
      if (saved !== viewOnly) {
        await invoke("session_toggle", { key, name: "view-only" });
        restoreView.current = viewOnly;
      }
      setImageQuality((await invoke<string>("session_quality_get", { key }).catch(() => "")) || "balanced");
    })().catch((e) => alive && setPhase({ kind: "error", title: t("start.failed"), text: errorText(e), retry: false }));
    const stop = run(() => phaseRef.current.kind === "connected" && !viewOnly);
    return () => {
      alive = false;
      sub.off();
      stop();
      clearTimeout(retryTimer.current);
      clearTimeout(pwTimer.current);
      clearTimeout(uacTimer.current);
      if (recRef.current.state === "on") invoke("recording_finished").catch(() => {});
      pipe.close();
      // Same IPC order: the option is back to the user's choice before the session goes.
      if (restoreView.current) invoke("session_toggle", { key, name: "view-only" }).catch(() => {});
      restoreView.current = false;
      invoke("session_close", { key });
    };
  }, [key, peer]); // eslint-disable-line react-hooks/exhaustive-deps

  useSharpening(picture);

  const onMsgbox = (type: string, title: string, text: string, retry: boolean) => {
    // Sent by a Mac host that lacks permissions (the session itself keeps running).
    if (type === "tether-mac-permission") {
      const missing = title.split(",");
      setHostMissing(missing);
      if (!missing.includes("screen-recording")) toast.show(t("mac.input"));
      return;
    }
    if (type === "connecting" && series.current) return; // keep the reconnect overlay
    const n = hostNote(type);
    if (n) {
      if (n === "uac") clearTimeout(uacTimer.current);
      return note(n, true);
    }
    // Answers to "Request admin access" (the "Elevate successfully" box duplicates portable_service).
    if (type === "wait-uac") {
      elevRequested.current = true;
      return toast.show(t("uac.requested"));
    }
    if (type === "elevation-error") return toast.show(elevationError(text));
    if (type === "custom-nocancel-success") return;
    if (type === "input-password" || type === "re-input-password") {
      const show = () => {
        series.current = null;
        clearTimeout(retryTimer.current);
        setPhase({ kind: "password", wrong: type === "re-input-password" && typed.current, why: passwordWhy(text, everConnected.current) });
      };
      clearTimeout(pwTimer.current);
      // Reconnecting a session accepted by click: the host lets this client back in by itself.
      if (everConnected.current && type === "input-password" && !text) pwTimer.current = window.setTimeout(show, RESUME_GRACE_MS);
      else show();
      return;
    }
    // The password is right, and the host has two-factor authentication on.
    if (type === "input-2fa") {
      series.current = null;
      clearTimeout(retryTimer.current);
      clearTimeout(pwTimer.current);
      return setPhase({ kind: "code", wrong: title === "Wrong 2FA Code" });
    }
    // A copy here or there was too large to be sent.
    if (type === "info" && title === "tether-clipboard-large") return toast.show(fromCore(text), 8000);
    // The host dropped a click or key aimed at its own Tether window (only its user may use it).
    if (type === "info" && title === "tether-own-window") return toast.show(fromCore(text));
    // Files copied here or there did not all arrive on the Mac they were pasted on.
    if (type === "info" && title === "tether-paste-failed") return toast.show(fromCore(text), 8000);
    // The host could not block its mouse and keyboard, or not free them; the session goes on.
    if (title === "Block user input") return toast.show(t("opt.block.failed", { why: fromCore(text) }), 8000);
    if (title === "Unblock user input") return toast.show(t("opt.unblock.failed", { why: fromCore(text) }), 8000);
    if (type === "connecting") return setPhase({ kind: "connecting", text: failureText(text) || t("connecting") });
    if (type === "success" || type === "info" || type === "nocancel-info") return;
    if (text.toLowerCase().includes("waiting") || type.includes("wait")) return setPhase({ kind: "connecting", text: t("waiting") });
    setDenied([]); // the next connection reports its own
    // Only a session that was working reconnects on its own; a first connect shows the error.
    if (everConnected.current) {
      const step = onFailure(series.current, classify({ type, title, text, retry }), Date.now(), limitMin.current || (gate.held === "switching" ? SWITCH_LIMIT_MIN : 0));
      if (step.kind === "retry") {
        if (!series.current) {
          // The old connection's recorder is gone; a new one needs consent again.
          if (recRef.current.state === "on") recordingStopped();
          else setRec({ state: "idle", since: 0 });
        }
        series.current = step.series;
        clearTimeout(retryTimer.current);
        retryTimer.current = window.setTimeout(() => invoke("session_reconnect", { key, forceRelay: step.forceRelay }), step.delayMs);
        return setPhase({ kind: "reconnecting", attempt: step.series.attempt, text: failureText(text) });
      }
    }
    const gaveUp = series.current != null;
    series.current = null;
    setPhase({ kind: "error", title: fromCore(title) || t("failed"), text: failureText(text), retry: retry || gaveUp || canRetry({ type, title, text }) });
    // Refused by the access list: with what the administrator needs to list this app.
    if (text === TEXTS["core.access.refused"].en)
      invoke<{ fingerprint: string }>("team_identity").then(({ fingerprint: v }) => setPhase((p) => (p.kind === "error" && p.text === fromCore(text) ? { ...p, text: `${p.text} ${t("team.fingerprint")}: ${v}` } : p)), () => {});
  };

  const startRecording = () => {
    setRec({ state: "pending", since: 0 });
    record(true).catch((e) => {
      setRec({ state: "idle", since: 0 });
      toast.show(errorText(e));
    });
  };

  const recordingStopped = () => {
    if (recRef.current.state === "on") invoke("recording_finished").catch(() => {});
    setRec({ state: "idle", since: 0 });
  };

  const toggleRecording = () => {
    if (rec.state === "idle") return startRecording();
    // Stopping (or withdrawing a pending request) is always allowed.
    act(record(false));
    if (rec.state === "pending") setRec({ state: "idle", since: 0 });
  };

  /** A question of this window is open: the keys answer it and none goes to the remote computer. */
  const dialog = !!ask || agentOpen;
  usePictureInput(picture, {
    connected: phase.kind === "connected",
    viewOnly,
    local,
    dialog,
    onChord: enterLocal,
    // Escape closes what is open (confirmation, menu) first, then returns the keyboard.
    onEscape: (code) => {
      const menu = barRef.current?.querySelector<HTMLElement>('[aria-expanded="true"]');
      if (ask) setAsk(null);
      else if (agentOpen) setAgentOpen(false);
      else if (menu) (menu.click(), menu.focus());
      else leaveLocal(code);
    },
    onPress: () => setLocal(false),
    fresh: [chat.open, ask, agentOpen],
  });
  // Keyboard settings; asked again once the peer's platform is known (PC/Mac mapping).
  useEffect(() => {
    if (phase.kind !== "connected") return;
    invoke<KbdSettings>("session_keyboard", { key }).then(setKbd).catch(() => {});
  }, [phase.kind, key, info?.platform]);
  const setKeyboard = (v: Partial<Record<"shortcuts" | "systemKeys" | "altTabRemote", boolean>>) =>
    act(invoke<KbdSettings>("session_keyboard", { key, ...v }).then(setKbd));

  const handle = useAutoHide(barRef, pinned || local || phase.kind !== "connected", setToolbar);

  // Leave full screen first: a window minimized from full screen does not restore cleanly (and
  // macOS cannot minimize one at all). It goes back to full screen when it is restored.
  const refullscreen = useRef(false);
  const minimize = () =>
    act(
      (async () => {
        if (!inTauri) return; // a browser tab cannot be minimized
        const w = (await import("@tauri-apps/api/window")).getCurrentWindow();
        if (await w.isFullscreen()) {
          await w.setFullscreen(false);
          setFullscreen(false);
          refullscreen.current = true;
        }
        await w.minimize();
      })(),
    );
  // Restored (taskbar, Dock or unminimize) = focused again and no longer minimized.
  useEffect(() => {
    let off = () => {};
    let gone = false;
    import("@tauri-apps/api/window")
      .then(({ getCurrentWindow }) => {
        const w = getCurrentWindow();
        return w.onFocusChanged(async ({ payload }) => {
          if (!payload || !refullscreen.current || (await w.isMinimized())) return;
          refullscreen.current = false;
          await w.setFullscreen(true);
          setFullscreen(true);
        });
      })
      .then((u) => (gone ? u() : (off = u)))
      .catch(() => {}); // outside Tauri
    return () => {
      gone = true;
      off();
    };
  }, []);

  const switchDisplay = (i: number) => {
    act(invoke("session_switch_display", { key, display: i }));
    pipeRef.current?.setDisplay(i);
    setDisplayIdx(i);
    if (info?.displays[i]) setDisplay(info.displays[i]);
  };

  const setQ = (v: string) => {
    setImageQuality(v);
    act(invoke("session_quality", { key, quality: v }));
  };

  const name = info?.hostname || formatId(peer);
  const connected = phase.kind === "connected";
  const pointer = viewOnly || !!toggles["show-remote-cursor"];
  useEffect(() => {
    if (second && connected && askedFor.current !== second) askDisplay();
    if (second && second.display !== null) tellSecond(key, "main", { live: connected, name, displays: info?.displays ?? [], display: displayIdx, viewOnly, pointer, sharpen } satisfies MainState);
  }, [second, connected, name, info, displayIdx, viewOnly, pointer, sharpen]);
  /** A monitor that is not shown here, for the second window. */
  const next = info && info.displays.length > 1 ? (displayIdx + 1) % info.displays.length : null;
  const openSecond = (display: number) => act(invoke("session_second_open", { key, display }));
  /** The buttons that not every session has are there: the toolbar gives way earlier. */
  const more = next !== null || !!info?.can_terminal || undefined;
  const agentAllowed = usePerms((p) => p.agent);
  const agentBuild = useAgentBuild();
  useEffect(() => {
    if (connected) void loadPerms();
  }, [connected]);
  const delay = quality.delay;
  const latencyColor = delay == null ? "bg-muted" : delay < 40 ? "bg-ok" : delay < 120 ? "bg-warn" : "bg-danger";

  return (
    // "dark": the session surface uses the dark palette whatever the app's theme (DESIGN.md).
    <div className="dark relative flex h-full flex-col bg-black text-white">
      {/* stage */}
      <div ref={stageRef} className={`relative min-h-0 flex-1 ${fit === "original" ? "overflow-auto" : "overflow-hidden"} grid place-items-center`}>
        <Picture picture={picture} fit={fit} connected={connected} dim={phase.kind === "reconnecting"} viewOnly={viewOnly} pointer={pointer} />
        {phase.kind === "reconnecting" ? (
          <ReconnectOverlay attempt={phase.attempt} text={phase.text} />
        ) : phase.kind !== "connected" || !frameSize.w ? (
          <Overlay phase={phase} name={name} peer={peer} sessionKey={key} hostMissing={hostMissing} onLogin={() => (typed.current = true)} onCode={() => setPhase((p) => (p === phase ? { kind: "connecting", text: t("connecting") } : p)) /* the answer may already be here */} onTrusted={() => (setPhase({ kind: "connecting", text: t("connecting") }), invoke("session_reconnect", { key, forceRelay: false }))} />
        ) : null}
        {rec.state === "on" && connected && <RecPill since={rec.since} />}
        {rec.state !== "on" && connected && recMode === "always" && (
          <div role="status" data-testid="not-recorded" className="pointer-events-none absolute left-3 top-3 z-10 glass rounded-full border border-white/10 px-3 py-1 text-footnote text-white/80">
            {t("rec.not")}
          </div>
        )}
        {connected && (controlOff || blocked || notes.length > 0) && (
          // Narrow window: lower while the "Keyboard: this window" note hangs below the toolbar.
          <div className={`pointer-events-none absolute top-16 left-1/2 z-10 flex w-max max-w-[min(640px,calc(100%-32px))] -translate-x-1/2 flex-col items-center gap-2 ${local ? "max-[1100px]:top-[84px]" : ""}`}>
            {[...(controlOff ? [t("control.off")] : []), ...(blocked ? [t("opt.block.on")] : []), ...notes.map((n) => NOTE_TEXT[n])].map((text) => (
              <div key={text} role="status" data-testid="host-note" className="rounded-2xl border border-white/10 bg-black/75 px-4 py-2 text-center text-footnote text-white/85 backdrop-blur">
                {text}
              </div>
            ))}
          </div>
        )}
        {toast.node}
        <RecordingSaved />
      </div>

      {connected && !!frameSize.w && !(toolbar || chat.unread > 0) && <BarHandle {...handle} />}

      {/* floating toolbar */}
      <div
        className={`pointer-events-none absolute inset-x-0 top-0 z-20 flex justify-center transition duration-200 ${
          (toolbar || chat.unread > 0) && connected && frameSize.w ? "translate-y-0 opacity-100" : "pointer-events-none invisible -translate-y-3 opacity-0"
        }`}
      >
        <div
          ref={barRef}
          role="toolbar"
          aria-label={t("bar")}
          data-testid="toolbar"
          data-more={more}
          className="drag pointer-events-auto relative mt-2 flex items-center gap-1 glass rounded-full border border-white/10 p-1 shadow-float group/bar max-[800px]:gap-0 data-more:max-[1140px]:gap-0"
          data-tauri-drag-region
          // Local keyboard: arrows move along the toolbar and through an open menu.
          onKeyDown={(e) => {
            const d = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
            if (!d || !local) return;
            e.preventDefault();
            const bs = [...e.currentTarget.querySelectorAll<HTMLElement>("button:not(:disabled)")];
            bs[(bs.indexOf(document.activeElement as HTMLElement) + d + bs.length) % bs.length]?.focus();
          }}
        >
          <div className="flex items-center gap-2 pl-2 pr-3 group-data-more/bar:max-[700px]:gap-1 group-data-more/bar:max-[700px]:pr-1" data-tauri-drag-region>
            <span className={`h-2 w-2 rounded-full ${connected ? latencyColor : "bg-warn"}`} />
            {/* Narrow window: the name gives way so the toolbar fits (the window title has it too). */}
            <span className="max-w-[180px] truncate text-caption font-normal max-[800px]:hidden group-data-more/bar:max-[1140px]:hidden" title={name}>
              {name}
            </span>
            {secured && (
              <span title={fingerprint ? t("encrypted.fingerprint", { v: fingerprint }) : t("encrypted")} className="text-white/70">
                <ShieldCheck size={14} />
              </span>
            )}
            {route && <span className="group-data-more/bar:max-[700px]:hidden rounded-[5px] bg-white/10 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-white/70">{route}</span>}
            {viewOnly && <span className="rounded-[5px] bg-white/10 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-white/70">{t("viewonly")}</span>}
            {local && (
              // Below the toolbar where it does not fit in it.
              <span role="status" data-testid="kbd-local" className="whitespace-nowrap rounded-sm max-[1100px]:absolute max-[1100px]:left-1/2 max-[1100px]:top-full max-[1100px]:mt-1 max-[1100px]:-translate-x-1/2 bg-accent px-1.5 py-0.5 text-footnote text-on-accent">
                {t("bar.local")}
              </span>
            )}
          </div>
          <Sep />
          {info && next !== null && (
            <>
              {info.displays.map((_, i) => {
                const other = i === second?.display;
                return (
                  <TB key={i} label={t(other ? "second.front" : "display", { n: i + 1 })} active={i === displayIdx} onClick={() => (other ? openSecond(i) : switchDisplay(i))}>
                    <span className="text-caption font-semibold">{i + 1}</span>
                  </TB>
                );
              })}
              {second && second.display !== null ? (
                <TB label={t("second.close")} active onClick={() => act(invoke("session_second_close", { key }))}>
                  <AppWindow size={17} />
                </TB>
              ) : (
                <TB label={t("second.open", { n: next + 1 })} active={false} onClick={() => openSecond(next)}>
                  <AppWindow size={17} />
                </TB>
              )}
              <Sep />
            </>
          )}
          <TB label={fit === "fit" ? t("fit.original") : t("fit.window")} onClick={() => setFit(fit === "fit" ? "original" : "fit")}>
            {fit === "fit" ? <Scan size={17} /> : <Expand size={17} />}
          </TB>
          <QualityMenu
            value={imageQuality}
            onChange={setQ}
            sharpen={sharpen}
            onSharpen={setSharpen}
          />
          <TB label={t("statistics")} active={showStats} onClick={() => setShowStats(!showStats)}>
            <Activity size={17} />
          </TB>
          {health && (
            <TB label={t("health.is", { state: HEALTH_LABEL[health.h.health] })} active={health.open} onClick={() => setHealth({ ...health, open: !health.open })}>
              <HealthDot s={health.h.health} size={17} label="" />
            </TB>
          )}
          <Sep />
          {(chatOn || chat.msgs.length > 0) && (
            <TB label={chat.unread ? t("chat.unread", { n: chat.unread }) : t("chat")} active={chat.open} onClick={() => setChat((c) => ({ ...c, open: !c.open, unread: 0 }))}>
              <MessageSquare size={17} />
              {chat.unread > 0 && (
                <span data-testid="chat-unread" className="absolute -right-0.5 -top-0.5 grid h-4 min-w-4 place-items-center rounded-full bg-danger px-1 text-footnote font-semibold leading-none text-on-accent">
                  {chat.unread}
                </span>
              )}
            </TB>
          )}
          <TB label={t("files")} onClick={() => act(api.openSession(peer, "file-transfer", key))}>
            <FolderSync size={17} />
          </TB>
          {info?.can_terminal && (
            <TB label={t("term.title")} onClick={() => act(api.openSession(peer, "terminal", key))}>
              <SquareTerminal size={17} />
            </TB>
          )}
          {recMode !== "off" && (
            <TB
              label={rec.state === "on" ? t("rec.stop") : rec.state === "pending" ? t("rec.wait") : t("rec.start")}
              active={rec.state !== "idle"}
              onClick={toggleRecording}
            >
              <Video size={17} className={rec.state === "on" ? "text-danger" : rec.state === "pending" ? "animate-pulse" : ""} />
            </TB>
          )}
          {kbd && <KeyboardMenu kbd={kbd} mac={/mac/i.test(info?.platform ?? "")} onChange={setKeyboard} onForceQuit={() => act(invoke("session_mac_force_quit", { key }))} onType={viewOnly || controlOff ? undefined : () => act(invoke("session_type_clipboard", { key }))} />}
          <OptionsMenu
            items={sessionOptions({ toggles, denied, blocked, viewOnly, controlOff, canBlock: !!info?.can_block_input })}
            onToggle={(name) => (name === "block-input" ? act(invoke("session_toggle", { key, name: blocked ? "unblock-input" : "block-input" })) : toggle(name))}
          />
          <ActionsMenu
            windows={(info?.platform ?? "").toLowerCase().startsWith("windows")}
            service={!!info?.sas_enabled}
            adminOn={adminOn}
            onCad={() => act(invoke("session_ctrl_alt_del", { key }))}
            onElevate={() => act(invoke("session_elevate", { key }))}
            onAsk={(a) => (setAgentOpen(false), setAsk(a))}
            agent={agentBuild ? agentMenu(viewOnly, controlOff, agentAllowed) : null}
            onAgent={() => (setAsk(null), setAgentOpen(true))}
          />
          <Sep />
          <TB label={fullscreen ? t("full.exit") : t("full")} onClick={() => act(toggleFullscreen().then(setFullscreen))}>
            {fullscreen ? <Minimize size={17} /> : <Maximize size={17} />}
          </TB>
          <TB label={t("minimize")} onClick={minimize}>
            <Minus size={17} />
          </TB>
          <TB label={pinned ? t("bar.unpin") : t("bar.pin")} onClick={() => setPinned(!pinned)}>
            {pinned ? <PinOff size={17} /> : <Pin size={17} />}
          </TB>
          <button
            aria-label={t("disconnect")}
            title={t("disconnect")}
            onClick={() => act(closeWindow())}
            className="no-drag ml-1 grid h-9 w-9 place-items-center rounded-full bg-danger text-white transition hover:brightness-110"
          >
            <Power size={16} />
          </button>
        </div>
      </div>

      {phase.kind === "windows-sessions" && <WindowsSessions q={phase.q} onChoose={(s) => chooseWindows(s, phase.q)} />}

      {ask && connected && (
        <ConfirmAction
          what={ask}
          windows={(info?.platform ?? "").toLowerCase().startsWith("windows")}
          service={!!info?.sas_enabled}
          onCancel={() => setAsk(null)}
          onConfirm={() => {
            setAsk(null);
            act(invoke(ask === "lock" ? "session_lock_screen" : "session_restart_remote", { key }));
          }}
        />
      )}

      {agentOpen && connected && <AgentDialog sessionKey={key} onClose={() => setAgentOpen(false)} />}

      {showStats && connected && (
        <div className="animate-fade pointer-events-none absolute bottom-3 left-3 z-10 rounded-xl border border-white/10 bg-black/70 px-3.5 py-2.5 font-mono text-footnote leading-[1.7] text-white/85 backdrop-blur">
          <Stat k={t("stat.fps")} v={vstats ? t("stat.fps.v", { shown: vstats.fps, recv: vstats.inFps }) : "–"} />
          <Stat k={t("stat.latency")} v={delay != null ? `${delay} ms` : "–"} />
          <Stat k={t("stat.decode")} v={vstats ? `${decimal(String(vstats.decodeMs))} ms` : "–"} />
          <Stat k={t("stat.render")} v={vstats ? t("stat.render.v", { ms: decimal(String(vstats.renderMs)), mode: sharpenStat(vstats.sharpen) }) : "–"} />
          <Stat k={t("stat.stall")} v={vstats ? t("stat.stall.v", { gap: vstats.maxGapMs, keys: vstats.keyRequests, dropped: vstats.dropped }) : "–"} />
          <Stat k={t("stat.codec")} v={vstats?.codec || quality.codec || "–"} />
          <Stat k={t("stat.bitrate")} v={quality.target_bitrate ? `${decimal((quality.target_bitrate / 1000).toFixed(1))} Mbps` : "–"} />
          <Stat k={t("stat.speed")} v={quality.speed ? decimal(quality.speed) : "–"} />
          <Stat k={t("stat.frame")} v={vstats?.width ? t("stat.frame.v", { w: vstats.width, h: vstats.height, coded: vstats.coded }) : "–"} />
          <Stat k={t("stat.route")} v={route ?? "–"} />
          <Stat k={t("stat.encryption")} v={secured == null ? "–" : secured ? t("stat.e2e") : t("stat.none")} />
          {fingerprint && <Stat k={t("stat.fingerprint")} v={<Fingerprint v={fingerprint} />} />}
        </div>
      )}

      {health?.open && <HealthPanel h={health.h} shifted={chat.open} onClose={() => setHealth({ ...health, open: false })} />}

      {chat.open && (
        <ChatPanel
          msgs={chat.msgs}
          onClose={() => {
            // Before its field is gone: leaving the field gives the system keys back to the session.
            if (!local) canvasRef.current?.focus();
            setChat((c) => ({ ...c, open: false }));
          }}
          onSend={(text) =>
            // Listed only once it was sent (too long, or chat turned off by the organisation).
            invoke("session_chat", { key, text }).then(
              () => (setChat((c) => ({ ...c, msgs: [...c.msgs, { me: true, text }] })), true),
              (e) => (toast.show(errorText(e)), false),
            )
          }
        />
      )}
    </div>
  );
}

/** The sharpening the pipeline reports (`auto 0.35`, `unavailable (2D canvas)`): its first word is the mode. */
const sharpenStat = (s: string) => decimal(s.replace(/^\w+/, (m) => (`stat.sharpen.${m}` in TEXTS ? t(`stat.sharpen.${m}` as "stat.sharpen.off") : m)));

export async function setWindowTitle(title: string) {
  try {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    await getCurrentWindow().setTitle(title);
  } catch {
    /* not in tauri */
  }
}

function Sep() {
  return <div className="mx-1 group-data-more/bar:max-[700px]:mx-0 h-5 w-px bg-white/10" />;
}

/** `expanded`: this button opens a menu (the local keyboard's Escape closes the open one). */
export function TB({ label, active, expanded, children, onClick }: { label: string; active?: boolean; expanded?: boolean; children: React.ReactNode; onClick?: () => void }) {
  return (
    <button
      aria-label={label}
      title={label}
      aria-expanded={expanded}
      aria-pressed={expanded === undefined ? active : undefined}
      onClick={onClick}
      className={`no-drag relative grid h-9 min-w-9 place-items-center rounded-full px-2 transition group-data-more/bar:max-[980px]:min-w-7 group-data-more/bar:max-[980px]:px-1 ${active ? "bg-white/15 text-white" : "text-white/70 hover:bg-white/10 hover:text-white"}`}
    >
      {children}
    </button>
  );
}

function Stat({ k, v }: { k: string; v: React.ReactNode }) {
  return (
    <div className="flex justify-between gap-6">
      <span className="text-white/45">{k}</span>
      <span>{v}</span>
    </div>
  );
}

type KbdSettings = { dir: "pc-mac" | "mac-pc" | ""; shortcuts: boolean; system_keys: boolean; alt_tab_remote: boolean; hook: boolean };

/** One line of a toolbar menu; `on`: a switch and its state. */
function MenuItem({ label, hint, on, disabled, onClick }: { label: string; hint: string; on: boolean | null; disabled?: boolean; onClick: () => void }) {
  return (
    <button
      role={on == null ? "menuitem" : "menuitemcheckbox"}
      aria-checked={on ?? undefined}
      disabled={disabled}
      onClick={onClick}
      className="flex w-full items-start gap-2 rounded-lg px-3 py-2 text-left transition hover:bg-white/10 disabled:pointer-events-none disabled:opacity-45"
    >
      <span className="mt-0.5 w-4 shrink-0">{on && <Check size={15} />}</span>
      <span className="flex flex-col">
        <span className="text-caption font-normal">{label}</span>
        <span className="text-footnote text-white/50">{hint}</span>
      </span>
    </button>
  );
}

/** Sound, clipboard, files, pointer, block input: stays open, so that the new state is seen. */
function OptionsMenu({ items, onToggle }: { items: SessionOption[]; onToggle: (name: string) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="no-drag relative">
      <TB label={t("opt")} active={open} expanded={open} onClick={() => setOpen(!open)}>
        <SlidersHorizontal size={17} />
      </TB>
      {open && (
        <div role="menu" className="animate-fade absolute right-0 top-11 z-30 max-h-[calc(100vh-7rem)] w-80 overflow-y-auto rounded-xl border border-white/10 bg-tile p-1 shadow-float" onMouseLeave={() => setOpen(false)}>
          {items.map(({ name, ...i }) => (
            <MenuItem key={name} {...i} onClick={() => onToggle(name)} />
          ))}
        </div>
      )}
    </div>
  );
}

/** Keyboard: typing the clipboard (`onType`: none while the host takes no input), PC/Mac shortcut
 *  mapping, system keys (hook) and Alt+Tab. See docs/keyboard.md. */
function KeyboardMenu({ kbd, mac, onChange, onForceQuit, onType }: { kbd: KbdSettings; mac: boolean; onChange: (v: Partial<Record<"shortcuts" | "systemKeys" | "altTabRemote", boolean>>) => void; onForceQuit: () => void; onType?: () => void }) {
  const [open, setOpen] = useState(false);
  const item = (label: string, hint: string, on: boolean | null, run: () => void) => (
    <MenuItem key={label} label={label} hint={hint} on={on} onClick={() => (setOpen(false), run())} />
  );
  return (
    <div className="no-drag relative">
      <TB label={t("kbd")} active={open} expanded={open} onClick={() => setOpen(!open)}>
        <Keyboard size={17} />
      </TB>
      {open && (
        <div role="menu" className="animate-fade absolute right-0 top-11 z-30 max-h-[calc(100vh-7rem)] w-80 overflow-y-auto rounded-xl border border-white/10 bg-tile p-1 shadow-float" onMouseLeave={() => setOpen(false)}>
          {onType && item(t("kbd.type"), t("kbd.type.hint"), null, onType)}
          {kbd.dir === "pc-mac" && item(t("kbd.pcmac"), t("kbd.pcmac.hint"), kbd.shortcuts, () => onChange({ shortcuts: !kbd.shortcuts }))}
          {kbd.dir === "mac-pc" && item(t("kbd.macpc"), t("kbd.macpc.hint"), kbd.shortcuts, () => onChange({ shortcuts: !kbd.shortcuts }))}
          {kbd.hook && item(t("kbd.system"), t("kbd.system.hint"), kbd.system_keys, () => onChange({ systemKeys: !kbd.system_keys }))}
          {kbd.hook && kbd.system_keys && item(t("kbd.alttab"), t("kbd.alttab.hint"), kbd.alt_tab_remote, () => onChange({ altTabRemote: !kbd.alt_tab_remote }))}
          {mac && item(t("kbd.quit"), t("kbd.quit.hint"), null, onForceQuit)}
        </div>
      )}
    </div>
  );
}

/** Ctrl+Alt+Del, lock and restart: disruptive, so grouped, explained and (lock, restart) confirmed. */
function ActionsMenu({ windows, service, adminOn, onCad, onElevate, onAsk, agent, onAgent }: { windows: boolean; service: boolean; adminOn: boolean | null; onCad: () => void; onElevate: () => void; onAsk: (a: "lock" | "restart") => void; agent: { disabled: boolean; hint: string } | null; onAgent: () => void }) {
  const [open, setOpen] = useState(false);
  const item = (label: string, hint: string, run: () => void, disabled = false) => (
    <button
      key={label}
      disabled={disabled}
      onClick={() => {
        setOpen(false);
        run();
      }}
      className="flex w-full flex-col items-start rounded-lg px-3 py-2 text-left transition hover:bg-white/10 disabled:pointer-events-none disabled:opacity-45"
    >
      <span className="text-caption font-normal">{label}</span>
      <span className="text-footnote text-white/50">{hint}</span>
    </button>
  );
  return (
    <div className="no-drag relative">
      <TB label={t("actions")} active={open} expanded={open} onClick={() => setOpen(!open)}>
        <MonitorCog size={17} />
      </TB>
      {open && (
        <div role="menu" className="animate-fade absolute right-0 top-11 z-30 w-72 overflow-hidden rounded-xl border border-white/10 bg-tile p-1 shadow-float" onMouseLeave={() => setOpen(false)}>
          {windows &&
            item(
              t("actions.cad"),
              service ? t("actions.cad.hint") : t("actions.cad.no"),
              onCad,
              !service,
            )}
          {/* Only a TetherQS host reports admin access (portable service); an installed Tether has it. */}
          {windows &&
            !service &&
            adminOn !== null &&
            item(
              t("actions.admin"),
              adminOn ? t("actions.admin.on") : t("actions.admin.hint"),
              onElevate,
              adminOn,
            )}
          {item(t("actions.lock"), service || !windows ? t("actions.lock.hint") : t("actions.lock.no"), () => onAsk("lock"))}
          {item(t("actions.restart"), t("actions.restart.hint"), () => onAsk("restart"))}
          {agent && item(AGENT_MENU, agent.hint, onAgent, agent.disabled)}
        </div>
      )}
    </div>
  );
}

function ConfirmAction({ what, windows, service, onCancel, onConfirm }: { what: "lock" | "restart"; windows: boolean; service: boolean; onCancel: () => void; onConfirm: () => void }) {
  const lock = what === "lock";
  const title = lock ? t("lock.title") : t("restart.title");
  const text = t(warningKey(what, windows, service));
  return (
    <div role="dialog" aria-label={title} className="animate-rise absolute left-1/2 top-16 z-30 w-[360px] -translate-x-1/2 rounded-2xl border border-white/10 glass p-4 text-center shadow-float">
      <div className="text-callout font-semibold">{title}</div>
      <div className={`mt-1 text-caption ${service ? "text-white/60" : "text-warn"}`}>{text}</div>
      <div className="mt-4 flex justify-center gap-2">
        <Button variant="ghost" size="sm" className="!text-white/70 hover:!bg-white/10" autoFocus onClick={onCancel}>
          {t("cancel")}
        </Button>
        <Button variant="primary" size="sm" onClick={onConfirm}>
          {lock ? (service ? t("lock.do") : t("lock.anyway")) : service ? t("restart.do") : t("restart.anyway")}
        </Button>
      </div>
    </div>
  );
}

function QualityMenu({ value, onChange, sharpen, onSharpen }: { value: string; onChange: (v: string) => void; sharpen: SharpenMode; onSharpen: (m: SharpenMode) => void }) {
  const [open, setOpen] = useState(false);
  const cur = QUALITY.find((q) => q.value === value) ?? QUALITY[1];
  return (
    <div className="no-drag relative">
      <button
        title={t("quality")}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="flex h-9 items-center gap-1.5 rounded-full px-3 text-caption text-white/75 transition hover:bg-white/10 hover:text-white"
      >
        <Gauge size={16} />
        <span className="max-[800px]:hidden">{cur.label}</span>
        <ChevronDown size={14} />
      </button>
      {open && (
        <div className="animate-fade absolute left-0 top-11 w-56 overflow-hidden rounded-xl border border-white/10 bg-tile p-1 shadow-float" onMouseLeave={() => setOpen(false)}>
          {QUALITY.map((q) => (
            <button
              key={q.value}
              onClick={() => {
                onChange(q.value);
                setOpen(false);
              }}
              aria-pressed={q.value === value}
              className={`flex w-full flex-col items-start rounded-lg px-3 py-2 text-left transition hover:bg-white/10 ${q.value === value ? "bg-white/10" : ""}`}
            >
              <span className="text-caption font-normal">{q.label}</span>
              <span className="text-footnote text-white/50">{q.hint}</span>
            </button>
          ))}
          <div className="mx-3 mb-1 mt-2 border-t border-white/10 pt-2 text-footnote text-white/50">{t("sharpen")}</div>
          <div className="flex gap-1 px-2 pb-1" role="radiogroup" aria-label={t("sharpen")}>
            {SHARPEN_MODES.map((m) => (
              <button
                key={m}
                role="radio"
                aria-checked={m === sharpen}
                title={SHARPEN[m].hint}
                onClick={() => onSharpen(m)}
                className={`flex-1 rounded-lg px-2 py-1.5 text-caption transition hover:bg-white/10 ${m === sharpen ? "bg-white/10 text-white" : "text-white/70"}`}
              >
                {SHARPEN[m].label}
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}

function Overlay({ phase, name, peer, sessionKey: key, hostMissing, onLogin, onCode, onTrusted }: { phase: Phase; name: string; peer: string; sessionKey: string; hostMissing: string[]; onLogin: () => void; onCode: () => void; onTrusted: () => void }) {
  const [pw, setPw] = useState("");
  const [remember, setRemember] = useState(false);
  const close = closeWindow;
  return (
    <div className="absolute inset-0 flex flex-col">
      <TitleBar className="text-white">
        <Logo size={20} />
        <span className="text-caption font-normal text-white/80">{name}</span>
      </TitleBar>
      <div className="flex min-h-0 flex-1 overflow-y-auto p-6">
        <div className="animate-rise m-auto w-[380px] max-w-full text-center">
          <div className="mx-auto grid h-16 w-16 place-items-center rounded-2xl bg-white/5">
            <MonitorSmartphone size={28} className="text-white/80" />
          </div>
          <div className={`mt-4 text-headline font-semibold ${name === formatId(peer) ? "font-mono" : ""}`}>{name}</div>
          {name !== formatId(peer) && <div className="font-mono text-caption text-white/50">{formatId(peer)}</div>}

          {phase.kind === "connecting" && (
            <div className="mt-8 flex flex-col items-center gap-4">
              <Spinner />
              <div role="status" className="text-caption text-white/70">
                {phase.text}
              </div>
              <Button variant="ghost" size="sm" className="!text-white/60 hover:!bg-white/10" onClick={close}>
                {t("cancel")}
              </Button>
            </div>
          )}

          {phase.kind === "connected" && <FirstImage hostMissing={hostMissing} />}

          {phase.kind === "code" && <CodeForm sessionKey={key} wrong={phase.wrong} onSent={onCode} className="mt-7 text-white" />}

          {phase.kind === "key" && <KeyForm sessionKey={key} onTrusted={onTrusted} className="mt-7 text-white" />}

          {phase.kind === "password" && (
            <form
              className="mt-7 text-left"
              onSubmit={(e) => {
                e.preventDefault();
                if (!pw) return;
                onLogin();
                invoke("session_login", { key, password: pw, remember });
                setPw("");
              }}
            >
              <label className="text-caption text-white/60" htmlFor="pw">
                {phase.wrong ? <span className="text-danger">{t("login.wrong")}</span> : t("login.enter")}
              </label>
              {phase.why && <p className="mt-1 text-footnote text-white/70">{phase.why}</p>}
              <p className="mt-1 text-footnote text-white/45">{t("login.click")}</p>
              <input
                id="pw"
                type="password"
                autoFocus
                value={pw}
                onChange={(e) => setPw(e.target.value)}
                className={`mt-2 h-12 w-full rounded-xl border bg-white/5 px-4 text-callout text-white outline-none transition focus:border-accent ${phase.wrong ? "border-danger" : "border-white/10"}`}
              />
              <label className="mt-3 flex items-center gap-2 text-caption text-white/60">
                <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} className="accent-[var(--accent)]" />
                {t("login.remember")}
              </label>
              <div className="mt-5 flex gap-2">
                <Button type="button" variant="ghost" className="flex-1 !text-white/70 hover:!bg-white/10" onClick={close}>
                  {t("cancel")}
                </Button>
                <Button type="submit" variant="primary" className="flex-1" disabled={!pw}>
                  {t("login.connect")}
                </Button>
              </div>
            </form>
          )}

          {phase.kind === "error" && (
            <div className="mt-7" role="alert">
              <div className="text-callout font-normal text-danger">{phase.title}</div>
              <div className="mt-1.5 text-caption leading-relaxed text-white/65">{phase.text}</div>
              <div className="mt-6 flex justify-center gap-2">
                <Button variant="ghost" className="!text-white/70 hover:!bg-white/10" onClick={close}>
                  {t("close")}
                </Button>
                {phase.retry !== false && (
                  <Button variant="primary" onClick={() => invoke("session_reconnect", { key, forceRelay: false })}>
                    {t("again")}
                  </Button>
                )}
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

/** Connected, no picture yet. A Mac without Screen Recording permission never sends one. */
function FirstImage({ hostMissing }: { hostMissing: string[] }) {
  const [late, setLate] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setLate(true), 8000);
    return () => clearTimeout(timer);
  }, []);
  const screen = hostMissing.includes("screen-recording");
  return (
    <div className="mt-8 flex flex-col items-center gap-4">
      <Spinner />
      <div className="text-caption text-white/70">{screen ? t("first.mac") : t("first.wait")}</div>
      {(screen || late) && (
        <div role="status" className="max-w-[420px] rounded-xl border border-white/10 bg-white/5 px-4 py-3 text-left text-footnote leading-relaxed text-white/70">
          {screen ? t("mac.screen") : t("mac.late")}
          {t("mac.ask.1")}
          <b className="font-semibold text-white/85">{t("mac.ask.path")}</b>
          {t("mac.ask.2")}
          {hostMissing.includes("accessibility") ? <>{t("mac.ask.3")}<b className="font-semibold text-white/85">{t("mac.ask.accessibility")}</b>{t("mac.ask.4")}</> : null}
          {t("mac.ask.5")}
        </div>
      )}
    </div>
  );
}

function Spinner() {
  return <div className="h-7 w-7 animate-spin rounded-full border-2 border-white/15 border-t-accent" />;
}

/** Over the dimmed last frame while the session reconnects on its own. */
function ReconnectOverlay({ attempt, text }: { attempt: number; text: string }) {
  const close = closeWindow;
  return (
    <div className="absolute inset-0 grid place-items-center p-6">
      <div role="status" className="animate-rise flex w-[320px] max-w-full flex-col items-center gap-3 rounded-2xl border border-white/10 glass p-6 text-center shadow-float">
        <Spinner />
        <div className="text-callout font-semibold">{t("reconnecting", { n: attempt })}</div>
        {text && <div className="text-caption text-white/60">{text}</div>}
        <Button variant="ghost" size="sm" className="!text-white/60 hover:!bg-white/10" onClick={close}>
          {t("disconnect")}
        </Button>
      </div>
    </div>
  );
}

function RecPill({ since }: { since: number }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => tick((x) => x + 1), 1000);
    return () => clearInterval(timer);
  }, []);
  const s = Math.max(0, Math.floor((Date.now() - since) / 1000));
  const mmss = `${String(Math.floor(s / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`;
  return (
    <div className="pointer-events-none absolute left-3 top-3 z-10 flex items-center gap-2 rounded-full border border-white/10 glass px-3 py-1 font-mono text-footnote">
      <span className="h-2 w-2 animate-pulse rounded-full bg-danger" />
      <span className="font-semibold text-danger">REC</span>
      <span className="text-white/80">{mmss}</span>
    </div>
  );
}

/** The host list's Health section in a floating panel (same frame as the chat; left of it when both are open).
 *  It only shows: link, unlink and remove (and their questions) need the team membership, which only the host list loads. */
function HealthPanel({ h, shifted, onClose }: { h: Host; shifted: boolean; onClose: () => void }) {
  const reply = useStatusHost(h);
  return (
    <div role="dialog" aria-label={t("health")} className={`animate-rise absolute bottom-3 z-20 flex h-[min(560px,calc(100%-72px))] w-[340px] flex-col overflow-hidden rounded-2xl border border-white/10 glass shadow-float ${shifted ? "right-[344px]" : "right-3"}`}>
      <div className="flex items-center justify-between border-b border-white/10 px-4 py-2.5">
        <span className="min-w-0 truncate text-caption font-normal">{t("health.of", { name: label(h) })}</span>
        <IconButton label={t("health.close")} onClick={onClose} className="!text-white/60 hover:!bg-white/10">
          <X size={16} />
        </IconButton>
      </div>
      <div className="flex-1 overflow-y-auto px-4 pb-4 [&>section]:mt-2">
        {h.status ? (
          <HealthSection h={h} reply={reply} lang={lang} />
        ) : (
          <p data-testid="session-health-conflict" role="alert" className="mt-3 text-caption text-white/80">
            {t("health.conflict.text")}
          </p>
        )}
      </div>
    </div>
  );
}

/** `onSend` resolves to whether the message went out (a refused one stays in the field). */
function ChatPanel({ msgs, onSend, onClose }: { msgs: { me: boolean; text: string }[]; onSend: (t: string) => Promise<boolean>; onClose: () => void }) {
  const [v, setV] = useState("");
  const field = useRef<HTMLInputElement>(null);
  const end = useRef<HTMLDivElement>(null);
  // Braces: scrollIntoView returns a Promise in current WebView2, which React would call as cleanup.
  useEffect(() => {
    end.current?.scrollIntoView({ behavior: "smooth" });
  }, [msgs.length]);
  return (
    <div className="animate-rise absolute bottom-3 right-3 z-20 flex h-[min(380px,calc(100%-72px))] w-[320px] flex-col overflow-hidden rounded-2xl border border-white/10 glass shadow-float">
      <div className="flex items-center justify-between border-b border-white/10 px-4 py-2.5">
        <span className="text-caption font-normal">{t("chat")}</span>
        <IconButton label={t("chat.close")} onClick={onClose} className="!text-white/60 hover:!bg-white/10">
          <X size={16} />
        </IconButton>
      </div>
      <div className="flex-1 space-y-2 overflow-y-auto p-3">
        {msgs.length === 0 && <div className="pt-10 text-center text-caption text-white/40">{t("chat.empty")}</div>}
        {msgs.map((m, i) => (
          <div key={i} className={`flex ${m.me ? "justify-end" : ""}`}>
            <div className={`max-w-[80%] rounded-2xl px-3 py-1.5 text-caption ${m.me ? "bg-accent text-on-accent" : "bg-white/10"}`}>{m.text}</div>
          </div>
        ))}
        <div ref={end} />
      </div>
      <form
        className="flex gap-2 border-t border-white/10 p-2"
        onSubmit={(e) => {
          e.preventDefault();
          const msg = v.trim();
          if (msg) void onSend(msg).then((ok) => ok && setV(""));
          field.current?.focus();
        }}
      >
        {/* Only the technician opens this panel: what they type next belongs here, not to the remote computer. */}
        <input ref={field} autoFocus value={v} onChange={(e) => setV(e.target.value)} placeholder={t("message")} aria-label={t("message")} className="h-9 flex-1 rounded-xl bg-white/5 px-3 text-caption text-white outline-none placeholder:text-white/35" />
        <button aria-label={t("send")} className="grid h-9 w-9 place-items-center rounded-full bg-accent text-on-accent">
          <Send size={15} />
        </button>
      </form>
    </div>
  );
}
