// The remote picture of a session window with its mouse and keyboard: what a window needs to show and
// work one monitor. The connection, the questions and the toolbar's actions are pages/Session.tsx.
import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { ChevronDown } from "lucide-react";
import { inTauri, invoke, subscribe } from "../lib/ipc";
import { t } from "../lib/lang";
import { CODEC, FPS_MAX, Pace, VideoPipeline, watchdog, watchNative, WATCH0, type VideoStats } from "../lib/video";
import { loadSharpen, saveSharpen, type SharpenMode } from "../lib/sharpen";
import { mouseMask, MOUSE, wheelSteps, lockModes, remoteKey } from "../lib/input";

export interface Display {
  x: number;
  y: number;
  width: number;
  height: number;
  /** The pointer is part of the host's picture. */
  cursor_embedded?: boolean;
}

export type Fit = "fit" | "original";

interface CursorShape {
  id: string;
  png: string;
  hotx: number;
  hoty: number;
}

/** Text fields (chat) get the keys: the system-key hook pauses and held keys are released. */
const isText = (e: EventTarget | null) => e instanceof HTMLInputElement || e instanceof HTMLTextAreaElement;

/** The picture's state. Order of the effects in the window: this hook, the effect that opens the
 *  connection (it calls `open`), `useSharpening`, `usePictureInput`. */
export function usePicture(key: string) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const pipeRef = useRef<VideoPipeline | null>(null);
  const pace = useRef(new Pace());
  /** The frame rate this window keeps up with. */
  const askFps = (fps: number | null) => {
    if (fps !== null) invoke("session_fps", { key, fps, quiet: pace.current.quiet }).catch(() => {});
  };
  const [display, setDisplay] = useState<Display>({ x: 0, y: 0, width: 1920, height: 1080 });
  const [displayIdx, setDisplayIdx] = useState(0);
  const [frameSize, setFrameSize] = useState({ w: 0, h: 0 });
  const [vstats, setVstats] = useState<VideoStats | null>(null);
  const [cursor, setCursor] = useState("default");
  const [sharpen, setSharpenState] = useState<SharpenMode>(loadSharpen);
  // WebGL unavailable or its context lost: draw with the 2D canvas for the rest of this window.
  const [glFailed, setGlFailed] = useState(false);
  const useGl = sharpen !== "off" && !glFailed;
  const glRef = useRef({ sharpen, useGl });
  /** The host sends every shape once; the last is the one shown (`cursor_id` moves it there). */
  const cursors = useRef(new Map<string, CursorShape>());
  const displayRef = useRef(display);
  displayRef.current = display;
  // The host's display size sizes the picture when the decoder reports a wrong visible rect.
  useEffect(() => pipeRef.current?.expect(display.width, display.height), [display]);
  // Fit: scale the picture to the stage, up as well as down (a small remote screen fills the window).
  const [stage, setStage] = useState({ w: 0, h: 0 });
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => setStage({ w: e.contentRect.width, h: e.contentRect.height }));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const displayIdxRef = useRef(displayIdx);
  displayIdxRef.current = displayIdx;
  // Keys pressed while the keyboard is this window's and still down (lib/input remoteKey).
  const localKeys = useRef(new Set<string>());
  /** Pictures of another Windows session than the one to come must not show again. */
  const blank = () => {
    pipeRef.current?.blank();
    setFrameSize({ w: 0, h: 0 });
  };
  const setSharpen = (m: SharpenMode) => {
    setSharpenState(m);
    saveSharpen(m);
  };
  /** `cursor_data` (a new shape) and `cursor_id` (one sent before). */
  const cursorEvent = (name: "cursor_data" | "cursor_id", p: CursorShape) => {
    const shape = name === "cursor_data" ? p : cursors.current.get(p.id);
    if (!shape) return setCursor("default");
    cursors.current.delete(p.id);
    cursors.current.set(p.id, shape);
    setCursor(`url(data:image/png;base64,${shape.png}) ${shape.hotx} ${shape.hoty}, default`);
  };
  /** The pipeline of a new connection. `run` starts its work of every second and returns what ends it;
   *  `live`: a picture must be there. The caller closes `pipe`. */
  const open = (toast: { show: (m: string) => void }) => {
    let watch = WATCH0;
    const pipe = new VideoPipeline(canvasRef.current!, {
      onFail: (codec, d) => {
        watch = watchNative(watch, performance.now());
        invoke("session_webcodecs_failed", { key, codec, display: d }).catch(() => {});
      },
      onNeedKey: (d) => invoke("session_refresh", { key, display: d }).catch(() => {}),
      onSize: (w, h) => setFrameSize({ w, h }),
      onRgbaDrawn: () => invoke("session_frame_drawn", { key, display: pipe.display }).catch(() => {}),
      onGlLost: () => setGlFailed(true),
      onBehind: (drawn) => askFps(pace.current.behind(drawn, performance.now())),
      onDecoder: () => {
        const limited = pace.current.fps !== FPS_MAX;
        pace.current = new Pace();
        if (limited) askFps(FPS_MAX);
      },
    }, glRef.current.sharpen, glRef.current.useGl);
    if (glRef.current.useGl && !pipe.webgl) setGlFailed(true);
    pipeRef.current = pipe;
    invoke<string>("dev_video_stall").then((v) => (pipe.devStall = v ?? "")).catch(() => {});
    const run = (live: () => boolean) => {
      const timer = setInterval(() => {
        const stats = pipe.sample();
        setVstats({ ...stats });
        askFps(pace.current.second(stats.fps, performance.now()));
        // Frames arrive but no picture is drawn (a silently failing decoder): heal (lib/video watchdog).
        const [w, act] = watchdog(watch, pipe.fed, pipe.drawn, performance.now(), live());
        watch = w;
        if (act === "native") {
          console.warn(`[video] watchdog: ${pipe.fed} frames decoded, none drawn: native decoding`);
          toast.show(t("video.software"));
          invoke("session_webcodecs_failed", { key, codec: pipe.lastCodec, display: pipe.display }).catch(() => {});
        } else if (act === "codec") {
          const codec = pipe.lastCodec === CODEC.vp9 ? "vp8" : "vp9";
          console.warn(`[video] watchdog: still no picture: asking the host for ${codec}`);
          toast.show(t("video.codec", { codec: codec.toUpperCase() }));
          invoke("session_codec", { key, codec }).catch(() => {});
        }
      }, 1000);
      return () => clearInterval(timer);
    };
    return { pipe, run };
  };
  return {
    key, canvasRef, stageRef, pipeRef, display, setDisplay, displayIdx, setDisplayIdx, displayRef, displayIdxRef, frameSize, stage,
    vstats, cursor, cursors, cursorEvent, sharpen, setSharpen, setGlFailed, useGl, localKeys, blank, open,
  };
}
type PictureState = ReturnType<typeof usePicture>;

/** Off draws with the 2D canvas, Auto/Strong with WebGL; a switch remounts the canvas (key in `Picture`),
 *  whose new element the pipeline takes over with the current picture. */
export function useSharpening({ pipeRef, canvasRef, sharpen, useGl, setGlFailed }: PictureState) {
  useEffect(() => {
    const p = pipeRef.current;
    if (!p) return;
    p.setSharpen(sharpen);
    if (!p.attach(canvasRef.current!, useGl) && useGl) setGlFailed(true);
  }, [sharpen, useGl]);
}

/** Mouse and keyboard of the picture. `local`: the keys work this window; `dialog`: a question of this
 *  window is open. `onChord`: Ctrl+Alt+Home; `onEscape`: Escape while the keys are this window's;
 *  `onPress`: a click into the picture. The callbacks are those of the last change of `fresh`.
 *  `second`: the second window of a session, which must not touch the keys while the first is in front. */
export function usePictureInput(
  { key, canvasRef, displayRef, useGl, localKeys }: PictureState,
  { connected, viewOnly, local, dialog, onChord, onEscape, onPress, fresh, second = false }: {
    connected: boolean;
    viewOnly: boolean;
    local: boolean;
    dialog: boolean;
    onChord: () => void;
    onEscape: (code: string) => void;
    onPress: () => void;
    fresh: [unknown, unknown, unknown];
    second?: boolean;
  },
) {
  const toRemote = useCallback((e: { clientX: number; clientY: number }) => {
    const c = canvasRef.current!;
    const r = c.getBoundingClientRect();
    const d = displayRef.current;
    const x = d.x + ((e.clientX - r.left) / r.width) * d.width;
    const y = d.y + ((e.clientY - r.top) / r.height) * d.height;
    return { x: Math.round(x), y: Math.round(y) };
  }, []);

  /** Buttons held on the remote computer, by pointer, and where that pointer was last. */
  const pressed = useRef(new Map<number, { button: number; clientX: number; clientY: number }>());
  useEffect(() => {
    const c = canvasRef.current;
    if (!c || !connected) return;
    const here = local || dialog;
    let pending: PointerEvent | null = null;
    let raf = 0;
    let wheelAcc = { x: 0, y: 0 };
    const mods = (e: MouseEvent | KeyboardEvent) => ({ alt: e.altKey, ctrl: e.ctrlKey, shift: e.shiftKey, command: e.metaKey });
    const send = (mask: number, e: MouseEvent, xy = toRemote(e)) => !viewOnly && invoke("session_mouse", { key, mask, ...xy, ...mods(e) });

    // Coalesce moves to one per frame; button events go out immediately.
    const flush = () => {
      raf = 0;
      if (pending) send(MOUSE.MOVE, pending);
      pending = null;
    };
    const move = (e: PointerEvent) => {
      const held = pressed.current.get(e.pointerId);
      if (held) Object.assign(held, { clientX: e.clientX, clientY: e.clientY });
      pending = e;
      if (!raf) raf = requestAnimationFrame(flush);
    };
    // A press or release goes out after the last position, never before it.
    const flushNow = () => {
      cancelAnimationFrame(raf);
      flush();
    };
    const down = (e: PointerEvent) => {
      flushNow();
      c.setPointerCapture(e.pointerId);
      c.focus();
      // A click into the picture always gives the session the keyboard (ends a local escape).
      localKeys.current.clear();
      onPress();
      if (!dialog) invoke("session_keyboard", { key, pause: false }).catch(() => {});
      pressed.current.set(e.pointerId, { button: e.button, clientX: e.clientX, clientY: e.clientY });
      send(mouseMask(MOUSE.DOWN, e.button), e);
    };
    const up = (e: PointerEvent) => {
      flushNow();
      pressed.current.delete(e.pointerId);
      send(mouseMask(MOUSE.UP, e.button), e);
    };
    // The system took a touch or pen over: no pointerup follows, and the event names neither the
    // button nor a position.
    const cancel = (e: PointerEvent) => {
      flushNow();
      const held = pressed.current.get(e.pointerId);
      pressed.current.delete(e.pointerId);
      if (held) send(mouseMask(MOUSE.UP, held.button), e, toRemote(held));
    };
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      const s = wheelSteps(e, wheelAcc);
      wheelAcc = s.acc;
      if ((s.x || s.y) && !viewOnly) invoke("session_mouse", { key, mask: MOUSE.WHEEL, x: s.x, y: s.y, ...mods(e) });
    };
    const ctx = (e: MouseEvent) => e.preventDefault();
    const key_ = (down: boolean) => (e: KeyboardEvent) => {
      const chord = !here && down && e.code === "Home" && e.ctrlKey && e.altKey;
      const remote = remoteKey(localKeys.current, here || chord, e.code, down);
      if (here && down && e.key === "Escape") {
        e.preventDefault();
        onEscape(e.code);
        return;
      }
      // Local: the browser handles the key; only the release of a key held from before goes out.
      if (here && !remote) return;
      if (!here && isText(e.target)) return;
      e.preventDefault();
      if (chord) return onChord();
      if (remote && !viewOnly) invoke("session_key", { key, code: e.code, down, lockModes: lockModes(e), character: e.key.length === 1 ? e.key : "" });
    };
    const kd = key_(true);
    const ku = key_(false);
    const fin = (e: FocusEvent) => {
      if (isText(e.target)) invoke("session_keyboard", { key, pause: true }).catch(() => {});
    };
    const fout = (e: FocusEvent) => {
      if (!here && isText(e.target) && !isText(e.relatedTarget)) invoke("session_keyboard", { key, pause: false }).catch(() => {});
    };
    document.addEventListener("focusin", fin);
    document.addEventListener("focusout", fout);
    c.addEventListener("pointermove", move);
    c.addEventListener("pointerdown", down);
    c.addEventListener("pointerup", up);
    c.addEventListener("pointercancel", cancel);
    c.addEventListener("wheel", wheel, { passive: false });
    c.addEventListener("contextmenu", ctx);
    window.addEventListener("keydown", kd);
    window.addEventListener("keyup", ku);
    return () => {
      cancelAnimationFrame(raf);
      c.removeEventListener("pointermove", move);
      c.removeEventListener("pointerdown", down);
      c.removeEventListener("pointerup", up);
      c.removeEventListener("pointercancel", cancel);
      c.removeEventListener("wheel", wheel);
      c.removeEventListener("contextmenu", ctx);
      window.removeEventListener("keydown", kd);
      window.removeEventListener("keyup", ku);
      document.removeEventListener("focusin", fin);
      document.removeEventListener("focusout", fout);
    };
  }, [connected, key, toRemote, useGl, viewOnly, local, ...fresh]); // eslint-disable-line react-hooks/exhaustive-deps

  // Without a picture to work on (reconnecting, the Windows session dialog) or with a question open
  // the system-key hook leaves the keys alone. It resumes with the picture, which gets the focus
  // back, unless something in this window has them.
  const live = connected && !dialog;
  const localRef = useRef(local);
  localRef.current = local;
  const pause = (pause: boolean) => {
    if (!second || document.hasFocus()) invoke("session_keyboard", { key, pause }).catch(() => {});
  };
  useEffect(() => {
    if (live) return;
    pause(true);
    return () => {
      if (localRef.current || isText(document.activeElement)) return;
      canvasRef.current?.focus();
      pause(false);
    };
  }, [live, key]);
  useEffect(() => {
    if (local) pause(true);
  }, [local]);
  // The backend knows this per session, not per window: of two windows the one in front says it.
  useEffect(() => {
    const report = () => pause(!live || localRef.current || isText(document.activeElement));
    window.addEventListener("focus", report);
    return () => window.removeEventListener("focus", report);
  }, [live, key]);
}

/** Switches this window's full screen; resolves to whether it is on now. */
export async function toggleFullscreen(): Promise<boolean> {
  if (!inTauri) {
    // Browser (mock): the page's own full screen.
    const f = !document.fullscreenElement;
    await (f ? document.documentElement.requestFullscreen() : document.exitFullscreen());
    return f;
  }
  const w = (await import("@tauri-apps/api/window")).getCurrentWindow();
  const f = !(await w.isFullscreen());
  await w.setFullscreen(f);
  return f;
}

/** The bar at the top (toolbar), which hides by itself unless it has to `stay`.
 *  Only the small handle at the top centre brings it back (hover ~300 ms or click): the top edge belongs to
 *  the remote picture (title bars, tabs). */
export function useAutoHide(barRef: RefObject<HTMLElement | null>, stay: boolean, show: (on: boolean) => void) {
  const reveal = useRef(() => {});
  useEffect(() => {
    if (stay) return show(true);
    const hide = () => {
      timer = 0;
      show(false);
    };
    let timer = window.setTimeout(hide, 2200);
    reveal.current = () => {
      show(true);
      clearTimeout(timer);
      timer = window.setTimeout(hide, 2200); // time to reach the bar
    };
    const m = (e: MouseEvent) => {
      // Over the bar or one of its open menus it stays up (a menu must not vanish under the
      // pointer); once the pointer has left it, it hides shortly after.
      if (barRef.current?.contains(e.target as Node)) {
        clearTimeout(timer);
        timer = -1;
      } else if (timer === -1) timer = window.setTimeout(hide, 800);
    };
    window.addEventListener("mousemove", m);
    return () => {
      clearTimeout(timer);
      reveal.current = () => {};
      window.removeEventListener("mousemove", m);
    };
  }, [stay]); // eslint-disable-line react-hooks/exhaustive-deps
  const hoverTimer = useRef(0);
  useEffect(() => () => clearTimeout(hoverTimer.current), []);
  return { reveal, hoverTimer };
}

/** The only place that reveals a hidden bar. */
export function BarHandle({ reveal, hoverTimer }: ReturnType<typeof useAutoHide>) {
  return (
    <button
      aria-label={t("bar.show")}
      title={t("bar.show")}
      // A held button is a drag on the remote picture, not a request for the toolbar.
      onPointerMove={(e) => {
        if (!e.buttons && !hoverTimer.current) hoverTimer.current = window.setTimeout(() => {
            hoverTimer.current = 0;
            reveal.current();
          }, 300);
      }}
      onPointerLeave={() => {
        clearTimeout(hoverTimer.current);
        hoverTimer.current = 0;
      }}
      onClick={() => reveal.current()}
      onFocus={() => reveal.current()}
      className="animate-fade absolute left-1/2 top-0 z-20 grid h-3.5 w-16 -translate-x-1/2 place-items-center rounded-b-lg border border-t-0 border-white/10 bg-black/45 text-white/60 backdrop-blur transition hover:h-5 hover:bg-black/70 hover:text-white"
    >
      <ChevronDown size={12} />
    </button>
  );
}

/** The canvas and the host's pointer. `dim`: the last picture while the session reconnects; `pointer`: draw the host's. */
export function Picture({ picture, fit, connected, dim, viewOnly, pointer }: { picture: PictureState; fit: Fit; connected: boolean; dim: boolean; viewOnly: boolean; pointer: boolean }) {
  const { canvasRef, useGl, cursor, frameSize, stage, display } = picture;
  return (
    <div className="relative">
      <canvas
        key={useGl ? "gl" : "2d"}
        ref={canvasRef}
        tabIndex={0}
        style={{
          cursor: viewOnly ? "default" : cursor, // the remote pointer is drawn by itself then
          touchAction: "none", // a finger or pen drags on the remote computer; the browser would pan and cancel it
          ...(fit === "fit"
            ? fitSize(frameSize, stage)
            : { width: frameSize.w / devicePixelRatio, height: frameSize.h / devicePixelRatio }),
          opacity: connected && frameSize.w ? 1 : dim ? 0.35 : 0,
        }}
        className="block outline-none transition-opacity duration-300"
      />
      <RemotePointer display={display} show={connected && !!frameSize.w && pointer} />
    </div>
  );
}

/** Largest size of a w×h picture inside the stage, keeping its aspect ratio. */
export function fitSize(f: { w: number; h: number }, stage: { w: number; h: number }) {
  // No picture yet: no size (a WebGL canvas sizes itself to its box, which must not follow it).
  if (!f.w || !f.h) return { width: 0, height: 0 };
  if (!stage.w || !stage.h) return { maxWidth: "100%", maxHeight: "100%" };
  const s = Math.min(stage.w / f.w, stage.h / f.h);
  return { width: Math.floor(f.w * s), height: Math.floor(f.h * s) };
}

/** The host's pointer over the picture (its parent has the picture's size). It has its own state:
 *  positions come many times a second. Gone while this side's own mouse is over the picture and moves. */
function RemotePointer({ display: d, show }: { display: Display; show: boolean }) {
  const [at, setAt] = useState<{ x: number; y: number } | null>(null);
  const [img, setImg] = useState<{ png: string; hotx: number; hoty: number; width: number; height: number } | null>(null);
  const node = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    const known = new Map<string, typeof img>();
    const sub = subscribe("session", ({ name, payload: p }) => {
      if (name === "cursor_position") setAt({ x: p.x, y: p.y });
      else if (name === "peer_info") setAt(null);
      else if (name === "cursor_data") (known.set(p.id, p), setImg(p));
      else if (name === "cursor_id" && known.has(p.id)) setImg(known.get(p.id)!);
    });
    const own = () => setAt(null);
    const picture = node.current!.parentElement!;
    picture.addEventListener("pointermove", own);
    return () => {
      sub.off();
      picture.removeEventListener("pointermove", own);
    };
  }, []);
  const pct = (v: number, of: number) => `${(v / of) * 100}%`;
  const seen = show && !d.cursor_embedded && at && img && at.x >= d.x && at.y >= d.y && at.x < d.x + d.width && at.y < d.y + d.height;
  return (
    <span ref={node} aria-hidden className="pointer-events-none absolute inset-0 overflow-hidden">
      {seen && (
        <img
          data-testid="remote-pointer"
          alt=""
          src={`data:image/png;base64,${img.png}`}
          className="absolute max-w-none"
          style={{ left: pct(at.x - d.x - img.hotx, d.width), top: pct(at.y - d.y - img.hoty, d.height), width: pct(img.width, d.width), height: pct(img.height, d.height) }}
        />
      )}
    </span>
  );
}
