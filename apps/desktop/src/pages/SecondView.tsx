import { useEffect, useRef, useState } from "react";
import { Maximize, Minimize, X } from "lucide-react";
import { closeWindow, invoke, subscribe, videoChannel } from "../lib/ipc";
import { t } from "../lib/lang";
import { errorText } from "../lib/policy";
import { TitleBar, useToast } from "../components/ui";
import { BarHandle, Picture, toggleFullscreen, useAutoHide, usePicture, usePictureInput, useSharpening } from "../components/picture";
import { setWindowTitle, TB, type MainState } from "./Session";

/** The second window of a session: another monitor, with mouse and keyboard. The connection, its questions and the
 *  toolbar are the first window's (pages/Session.tsx), which says in `main` whether there is a picture to work on. */
export function SecondView({ sessionKey: key }: { sessionKey: string }) {
  const picture = usePicture(key);
  const { stageRef, pipeRef, displayIdx, setDisplayIdx, setDisplay, frameSize, cursorEvent, setSharpen, blank, open } = picture;
  const [main, setMain] = useState<MainState | null>(null);
  const live = !!main?.live;
  const watched = useRef(false);
  watched.current = live && !main!.viewOnly;
  const [fullscreen, setFullscreen] = useState(false);
  const [bar, setBar] = useState(true);
  const barRef = useRef<HTMLDivElement>(null);
  const handle = useAutoHide(barRef, !fullscreen, setBar);
  const toast = useToast();
  const act = (p: Promise<unknown>) => p.catch((e) => toast.show(errorText(e)));

  useEffect(() => {
    let alive = true;
    const { pipe, run } = open(toast);
    const show = (display: number) => {
      pipe.setDisplay(display);
      setDisplayIdx(display);
    };
    const sub = subscribe("session", ({ name, payload: p }) => {
      switch (name) {
        case "main":
          setMain(p);
          break;
        case "second":
          show(p.display);
          break;
        // This monitor has another size or place.
        case "switch_display":
          setDisplay({ x: p.x, y: p.y, width: p.width, height: p.height, cursor_embedded: p.cursor_embedded });
          pipe.setDisplay(p.display);
          break;
        case "cursor_data":
        case "cursor_id":
          cursorEvent(name, p);
          break;
      }
    });
    (async () => {
      await sub.ready;
      if (!alive) return;
      const display = await invoke<number | null>("session_second_start", { key, video: videoChannel((buf) => pipe.push(buf)) });
      if (display === null) return closeWindow(); // closed again before this page was ready
      show(display);
    })().catch((e) => alive && toast.show(errorText(e)));
    const stop = run(() => watched.current);
    return () => {
      alive = false;
      sub.off();
      stop();
      pipe.close();
    };
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps

  useSharpening(picture);
  usePictureInput(picture, {
    connected: live,
    viewOnly: !!main?.viewOnly,
    local: false,
    dialog: false,
    onChord: () => invoke("session_local_escape", { key }).catch(() => {}),
    onEscape: () => {},
    onPress: () => {},
    fresh: [null, null, null],
    second: true,
  });

  // After an interruption: never the old picture again (it may be another Windows session's). The
  // new connection's stream starts with a key frame.
  const wasLive = useRef(false);
  useEffect(() => {
    if (!live || wasLive.current) blank();
    if (live && wasLive.current) (pipeRef.current?.connected(), pipeRef.current?.resync());
    if (live) wasLive.current = true;
  }, [live]);

  // Only a change counts: the first window's list keeps the size from before a `switch_display`.
  const rect = main?.displays[displayIdx];
  useEffect(() => {
    if (rect) setDisplay(rect);
  }, [displayIdx, JSON.stringify(rect)]);
  useEffect(() => {
    if (main) setSharpen(main.sharpen);
  }, [main?.sharpen]);
  const title = t("display", { n: displayIdx + 1 });
  useEffect(() => {
    if (main) setWindowTitle(`${main.name} · ${title} — Tether`);
  }, [main?.name, title]);

  const items = (
    <>
      <span className="truncate text-caption font-normal text-white/80">{main ? `${main.name} · ${title}` : ""}</span>
      <span className="flex-1" />
      {main && main.displays.length > 2 && main.displays.map((_, i) => {
        const first = i === main.display;
        return (
          <TB key={i} label={t(first ? "second.main" : "display", { n: i + 1 })} active={i === displayIdx} onClick={() => act(first ? invoke("session_focus_window", { key }) : invoke("session_second_open", { key, display: i }))}>
            <span className="text-caption font-semibold">{i + 1}</span>
          </TB>
        );
      })}
      <TB label={fullscreen ? t("full.exit") : t("full")} onClick={() => act(toggleFullscreen().then(setFullscreen))}>
        {fullscreen ? <Minimize size={17} /> : <Maximize size={17} />}
      </TB>
    </>
  );
  return (
    <div className="dark relative flex h-full flex-col bg-black text-white">
      {!fullscreen ? (
        <TitleBar dark>{items}</TitleBar>
      ) : bar ? (
        // No minimize here: a window minimized from full screen does not come back cleanly.
        <div ref={barRef} data-testid="second-bar" className="animate-fade glass absolute inset-x-0 top-0 z-20 flex h-11 items-center gap-3 px-4">
          {items}
          <TB label={t("second.close")} onClick={() => act(closeWindow())}>
            <X size={17} />
          </TB>
        </div>
      ) : (
        <BarHandle {...handle} />
      )}
      <div ref={stageRef} className="relative grid min-h-0 flex-1 place-items-center overflow-hidden">
        <Picture picture={picture} fit="fit" connected={live} dim={false} viewOnly={!!main?.viewOnly} pointer={!!main?.pointer} />
        {(!live || !frameSize.w) && (
          <div role="status" className="absolute inset-0 grid place-items-center p-6 text-center text-caption text-white/70">
            {live ? t("first.wait") : t("second.wait")}
          </div>
        )}
        {toast.node}
      </div>
    </div>
  );
}
