import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CODEC, decoderConfig, FPS_MAX, FPS_MIN, KEY_RETRY_MAX_MS, KEY_RETRY_MS, ExactRows, KeyRecovery, Pace, PACE_QUIET_S, PACE_SETTLE_MS, NATIVE_MS, PKT_RGBA, STALL_FRAMES, STALL_MS, watchdog, WATCH0, VideoPipeline, watchNative, type Watch } from "./video";

describe("decoderConfig", () => {
  it("decodes the software codecs with the host's BT.601 limited-range matrix", () => {
    for (const c of [CODEC.vp8, CODEC.vp9, CODEC.av1]) {
      expect(decoderConfig(c).colorSpace).toEqual({ primaries: "bt709", transfer: "iec61966-2-1", matrix: "smpte170m", fullRange: false });
    }
    for (const c of [CODEC.h264, CODEC.h265]) expect(decoderConfig(c).colorSpace).toBeUndefined();
    expect(decoderConfig(CODEC.av1).codec).toBe("av01.0.08M.08");
  });
});

describe("KeyRecovery", () => {
  it("after a reconnect waits for the stream's key frame and asks only if it is late", () => {
    const k = new KeyRecovery();
    k.expect(0);
    expect(k.waiting).toBe(true);
    expect(k.poll(KEY_RETRY_MS - 1)).toBe(false); // no refresh (it restarts the host's video)
    expect(k.poll(KEY_RETRY_MS)).toBe(true); // late: ask now
    expect(k.requests).toBe(1);
    expect(k.gotKey(KEY_RETRY_MS + 50)).toBe(KEY_RETRY_MS + 50);
    expect(k.waiting).toBe(false);
  });

  it("requests a key frame at once and repeats until one arrives", () => {
    const k = new KeyRecovery();
    expect(k.need(0)).toBe(true);
    expect(k.need(10)).toBe(false); // already asked
    expect(k.poll(KEY_RETRY_MS - 1)).toBe(false);
    expect(k.poll(KEY_RETRY_MS)).toBe(true); // first request presumably lost: ask again
    expect(k.poll(KEY_RETRY_MS + 5)).toBe(false);
    expect(k.poll(3 * KEY_RETRY_MS)).toBe(true);
    expect(k.requests).toBe(3);
    expect(k.gotKey(3500)).toBe(3500);
    expect(k.waiting).toBe(false);
    expect(k.poll(10_000)).toBe(false); // nothing pending any more
  });

  it("asks less and less often while none arrives, and starts over after one", () => {
    const asked = (k: KeyRecovery, from: number, to: number) => {
      const at: number[] = [];
      for (let t = from; t <= to; t += 500) if (k.poll(t)) at.push(t - from);
      return at;
    };
    const k = new KeyRecovery();
    k.need(0);
    expect(asked(k, 0, 32_000)).toEqual([1000, 3000, 7000, 15_000, 23_000, 31_000]);
    expect(KEY_RETRY_MAX_MS).toBe(8000);
    k.gotKey(32_000);
    k.need(40_000);
    expect(asked(k, 40_000, 43_000)).toEqual([1000, 3000]);
  });

  it("ignores key frames nobody waited for", () => {
    const k = new KeyRecovery();
    expect(k.gotKey(100)).toBe(0);
    expect(k.requests).toBe(0);
  });

  it("starts a new wait after recovering", () => {
    const k = new KeyRecovery();
    k.need(0);
    k.gotKey(50);
    expect(k.need(60)).toBe(true);
    expect(k.gotKey(160)).toBe(100);
  });
});

describe("Pace", () => {
  /** A viewer that decodes `can` pictures a second of a screen that changes all the time. */
  function run(p: Pace, can: number, secs: number, t0 = 0) {
    const asked: number[] = [];
    let queue = 0;
    for (let ms = 0; ms < secs * 1000; ms += 500) {
      queue = Math.max(0, queue + (p.fps - can) / 2);
      const now = t0 + ms;
      const fps = (queue >= 3 ? p.behind(can, now) : null) ?? (ms % 1000 === 0 ? p.second(Math.min(can, p.fps), now) : null);
      if (fps !== null) asked.push(fps);
    }
    return asked;
  }

  it("asks for less than the decoder manages, once, and then tries more ever more rarely", () => {
    const p = new Pace();
    const asked = run(p, 30, 120);
    expect(asked.slice(0, 2)).toEqual([30, 24]);
    expect(asked.length).toBeLessThan(16);
    expect(Math.max(...asked)).toBeLessThan(45);
    expect(p.fps).toBeGreaterThanOrEqual(24);
  });

  it("goes back to the full rate when the decoder keeps up again", () => {
    const p = new Pace();
    run(p, 10, 3);
    expect(p.fps).toBe(8);
    run(p, 200, 60, 10_000);
    expect(p.fps).toBe(FPS_MAX);
    expect(run(p, 200, 60, 80_000)).toEqual([]);
  });

  it("stays above the floor, lets the queue drain, and learns nothing from a still screen", () => {
    const p = new Pace();
    expect(p.behind(3, 0)).toBe(30); // half at most the first time
    expect(p.behind(3, PACE_SETTLE_MS)).toBe(FPS_MIN);
    expect(p.behind(3, 2 * PACE_SETTLE_MS)).toBe(null); // already there
    const q = new Pace();
    expect(q.behind(45, 0)).toBe(36);
    expect(q.behind(10, PACE_SETTLE_MS - 1)).toBe(null);
    expect(q.behind(10, PACE_SETTLE_MS)).toBe(8);
    for (let s = 3; s < 100; s++) q.second(1, s * 1000);
    expect(q.fps).toBe(8);
  });

  it("says when its limit stands for nothing, as another window of the session may need more", () => {
    const p = new Pace();
    p.behind(3, 0);
    expect(p.behind(3, PACE_SETTLE_MS)).toBe(FPS_MIN);
    const told = (n: number, drawn: number) => Array.from({ length: n }, (_, s) => p.second(drawn, 5000 + s * 1000));
    expect(told(PACE_QUIET_S, 2)).toEqual([null, null, FPS_MIN]);
    expect(p.quiet).toBe(true);
    expect(told(100, 0).every((f) => f === null)).toBe(true);
    // Something moves again: the limit counts from the first second or the first picture behind.
    expect(p.second(FPS_MIN, 200_000)).toBe(FPS_MIN);
    expect(p.quiet).toBe(false);
    told(PACE_QUIET_S, 0);
    expect([p.quiet, p.behind(3, 300_000), p.quiet]).toEqual([true, FPS_MIN, false]);
    const fast = new Pace();
    for (let s = 0; s < 10; s++) expect(fast.second(0, s * 1000)).toBe(null);
    expect(fast.quiet).toBe(false);
  });
});

describe("VideoPipeline", () => {
  /** Milliseconds the mock decoder needs for its next picture. */
  let cost = () => 5;
  const closers: (() => void)[] = [];

  class MockDecoder {
    state = "configured";
    decodeQueueSize = 0;
    private free = 0;
    constructor(private init: { output: (f: unknown) => void }) {}
    configure() {}
    close() {
      this.state = "closed";
    }
    decode(chunk: { timestamp: number }) {
      this.decodeQueueSize++;
      this.free = Math.max(this.free, performance.now()) + cost();
      setTimeout(() => {
        this.decodeQueueSize--;
        if (this.state !== "closed") this.init.output({ timestamp: chunk.timestamp, codedWidth: 64, codedHeight: 64, close() {} });
      }, this.free - performance.now());
    }
  }

  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.stubGlobal("VideoDecoder", MockDecoder);
    vi.stubGlobal("EncodedVideoChunk", class {
      timestamp: number;
      constructor(o: { timestamp: number }) {
        this.timestamp = o.timestamp;
      }
    });
    vi.stubGlobal("ImageData", class {});
  });
  afterEach(() => {
    closers.splice(0).forEach((c) => c());
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  function packet(codec: number, key: boolean, pts: number, kind = 0) {
    const v = new DataView(new ArrayBuffer(16 + (kind === PKT_RGBA ? 4 : 0)));
    v.setUint8(0, kind);
    v.setUint8(1, codec);
    v.setUint8(2, key ? 1 : 0);
    v.setUint32(4, 1, true);
    v.setUint32(8, 1, true);
    v.setUint32(12, pts, true);
    return v.buffer;
  }

  /** The session window's wiring, and a host that sends at the rate asked for (`max` at most) and a
   * key frame one second after each request. */
  function session(max: number) {
    const s = { asked: [] as number[], keys: 0, fps: 60, keyAt: 0, pace: new Pace() };
    const ask = (fps: number | null) => {
      if (fps !== null) s.asked.push((s.fps = fps));
    };
    const canvas = { getContext: () => ({ drawImage() {}, putImageData() {} }) } as unknown as HTMLCanvasElement;
    const pipe = new VideoPipeline(canvas, {
      onFail: () => {},
      onSize: () => {},
      onNeedKey: () => {
        s.keys++;
        s.keyAt = performance.now() + 1000;
      },
      onBehind: (drawn) => ask(s.pace.behind(drawn, performance.now())),
      onDecoder: () => {
        if (s.pace.fps !== FPS_MAX) ask(FPS_MAX);
        s.pace = new Pace();
      },
    });
    closers.push(() => pipe.close());
    let pts = 0;
    let nextStats = performance.now() + 1000;
    const run = (secs: number, codec: number = CODEC.vp9) => {
      const end = performance.now() + secs * 1000;
      while (performance.now() < end) {
        const key = performance.now() >= s.keyAt;
        if (key) s.keyAt = Infinity;
        pipe.push(packet(codec, key, ++pts));
        vi.advanceTimersByTime(Math.round(1000 / Math.min(max, s.fps)));
        if (performance.now() >= nextStats) {
          nextStats += 1000;
          ask(s.pace.second(pipe.sample().fps, performance.now()));
        }
      }
    };
    return { s, pipe, run };
  }

  it("asks for a key frame once when the host confirms a switch of the display", () => {
    const { s, pipe } = session(60);
    pipe.setDisplay(1);
    vi.advanceTimersByTime(60);
    pipe.setDisplay(1);
    expect(s.keys).toBe(1);
    pipe.setDisplay(2); // another one: its own request
    expect(s.keys).toBe(2);
  });

  it("gets a very slow decoder out of dropping frames and asking for key frames", () => {
    cost = () => 200;
    const { s, run } = session(60);
    run(10);
    expect(s.fps).toBeLessThanOrEqual(6);
    const keys = s.keys;
    expect(keys).toBeLessThan(5);
    run(20);
    expect(s.keys - keys).toBeLessThan(3);
  });

  it("does not slow down for a decoder that only starts slowly", () => {
    let first = true;
    cost = () => (first ? ((first = false), 600) : 5);
    const { s, run } = session(30);
    run(10);
    expect(s.asked).toEqual([]);
  });

  it("is back at the full rate soon after one hiccup", () => {
    let n = 0;
    cost = () => (++n > 60 && n <= 64 ? 220 : 5);
    const { s, run } = session(60);
    run(20);
    expect(s.asked[0]).toBe(30);
    expect(Math.min(...s.asked)).toBe(30);
    expect(s.fps).toBe(FPS_MAX);
  });

  it("starts at the full rate with another codec or native decoding", () => {
    cost = () => 200;
    const { s, pipe, run } = session(60);
    run(10);
    expect(s.fps).toBeLessThan(10);
    cost = () => 5;
    s.keyAt = 0;
    run(1, CODEC.vp8);
    expect(s.fps).toBe(FPS_MAX);
    cost = () => 200;
    run(10, CODEC.vp8);
    expect(s.fps).toBeLessThan(10);
    pipe.push(packet(0, false, 0, PKT_RGBA));
    expect(s.fps).toBe(FPS_MAX);
  });
});

describe("watchdog", () => {
  /** Run once-a-second checks; `fps` frames fed per second, `draws` whether they are drawn. */
  function run(w: Watch, secs: number, fps: number, draws: boolean, t0 = 0, active = true) {
    const acts: string[] = [];
    let fed = w.fed;
    let drawn = w.drawn;
    for (let i = 1; i <= secs; i++) {
      fed += fps;
      if (draws) drawn += fps;
      const [n, a] = watchdog(w, fed, drawn, t0 + i * 1000, active);
      w = n;
      if (a) acts.push(`${i}:${a}`);
    }
    return { w, acts };
  }

  it("leaves a healthy stream and a still screen alone", () => {
    expect(run(WATCH0, 120, 30, true).acts).toEqual([]);
    // Still screen: the host sends nothing, for minutes.
    const live = run(WATCH0, 10, 30, true).w;
    expect(run(live, 300, 0, false, 10_000).acts).toEqual([]);
  });

  it("falls back to native decoding when fed frames are not drawn, then asks for another codec", () => {
    const { w, acts } = run(WATCH0, STALL_MS / 1000 + 1, 30, false);
    expect(acts).toEqual([`${STALL_MS / 1000 + 1}:native`]);
    expect(w.stage).toBe(1);
    // Native decoding draws nothing either (no frames reach the page at all).
    const t0 = (STALL_MS / 1000 + 1) * 1000;
    const r = run(w, NATIVE_MS / 1000, 0, false, t0);
    expect(r.acts).toEqual([`${NATIVE_MS / 1000}:codec`]);
    // Then nothing more, whatever happens.
    expect(run(r.w, 60, 30, false, t0 + NATIVE_MS).acts).toEqual([]);
  });

  it("is healthy again once native decoding draws", () => {
    const w = run(WATCH0, 4, 30, false).w;
    const r = run(w, 30, 30, true, 4000);
    expect(r.acts).toEqual([]);
    expect(r.w.stage).toBe(0);
  });

  it("needs enough frames, not just time", () => {
    // A frame or two fed with nothing drawn and then a still screen: below STALL_FRAMES.
    const [w] = watchdog(WATCH0, STALL_FRAMES - 1, 0, 1000, true);
    expect(run(w, 30, 0, false, 1000).acts).toEqual([]);
  });

  it("does nothing while inactive (connecting, reconnecting, view-only) and restarts its clocks", () => {
    expect(run(WATCH0, 30, 30, false, 0, false).acts).toEqual([]);
    const native = watchNative(WATCH0, 0);
    // Reconnecting long after the fallback: the native picture gets its full NATIVE_MS again.
    const off = run(native, 20, 0, false, 0, false).w;
    expect(run(off, NATIVE_MS / 1000 - 1, 0, false, 20_000).acts).toEqual([]);
  });

  it("escalates a decoder error's native fallback too, but never after the codec request", () => {
    expect(run(watchNative(WATCH0, 0), NATIVE_MS / 1000, 0, false).acts).toEqual([`${NATIVE_MS / 1000}:codec`]);
    const done: Watch = { ...WATCH0, stage: 2 };
    expect(watchNative(done, 0)).toBe(done);
  });
});

describe("ExactRows", () => {
  // A picture 2 px wide and 16 rows high: two strips of 8 rows.
  const rows = (fill: number) => new Uint8Array(2 * 8 * 4).fill(fill);
  const list = (...pairs: number[]) => new DataView(new Uint32Array(pairs).buffer);
  const drawn = (e: ExactRows, flush = true) => e.after(flush).map((r) => [r.y, r.rows[0]]);
  const fresh = () => {
    const e = new ExactRows();
    e.size(2, 16);
    return e;
  };

  it("draws new rows at once, or after the frame that is still in the decoder", () => {
    const e = fresh();
    expect(e.strip(2, 0, 8, 11, rows(1), false)).toMatchObject({ y: 0, h: 8 });
    expect(e.strip(2, 8, 8, 12, rows(2), true)).toBeNull();
    expect(drawn(e, false)).toEqual([]); // another frame is still in the decoder
    expect(drawn(e)).toEqual([[8, 2]]);
    expect(drawn(e)).toEqual([]); // once
  });

  it("puts back over every frame only what the host's last list names with the copy's hash", () => {
    const e = fresh();
    e.strip(2, 0, 8, 11, rows(1), false);
    e.strip(2, 8, 8, 12, rows(2), false);
    // Not listed yet: a frame replaces the picture and nothing goes back over it.
    e.video(false);
    expect(drawn(e)).toEqual([]);
    e.list(2, list(0, 11, 8, 12));
    e.video(false);
    expect(drawn(e)).toEqual([[0, 1], [8, 2]]);
    e.video(false);
    expect(drawn(e)).toEqual([[0, 1], [8, 2]]);
    // Row 8 changed on the host: the list without it comes before the frame that shows the change.
    e.list(2, list(0, 11));
    e.video(false);
    expect(drawn(e)).toEqual([[0, 1]]);
    // A hash that is not the copy's (a strip that never arrived here): not drawn.
    e.list(2, list(0, 11, 8, 99));
    e.video(false);
    expect(drawn(e)).toEqual([[0, 1]]);
    // A list for another width names nothing.
    e.list(3, list(0, 11));
    e.video(false);
    expect(drawn(e)).toEqual([]);
  });

  it("drops the list at every key frame, and on reconnect, display or size change", () => {
    const held = () => {
      const e = fresh();
      e.strip(2, 0, 8, 11, rows(1), false);
      e.list(2, list(0, 11));
      e.video(false);
      expect(drawn(e)).toEqual([[0, 1]]);
      return e;
    };
    // A key frame: the host's video service started anew, or it is another connection.
    let e = held();
    e.video(true);
    expect(drawn(e)).toEqual([]);
    // Also when a list arrived right before it (a list of the stream before, e.g. the last one
    // of the connection before a reconnect that did not pass through `reconnect`).
    e = held();
    e.list(2, list(0, 11));
    e.video(true);
    expect(drawn(e)).toEqual([]);
    // The host sends its list again after a key frame: from then on the rows go back.
    e.list(2, list(0, 11));
    e.video(false);
    expect(drawn(e)).toEqual([[0, 1]]);
    // Rows and a list of the display shown before that arrive after the switch, then the key frame.
    e = held();
    e.clear();
    e.strip(2, 0, 8, 11, rows(1), false);
    e.list(2, list(0, 11));
    e.video(true);
    expect(drawn(e)).toEqual([]);
    e = held();
    e.reconnect();
    e.video(false);
    expect(drawn(e)).toEqual([]);
    // After a reconnect the copy is still there for a list of the new connection.
    e.list(2, list(0, 11));
    e.video(false);
    expect(drawn(e)).toEqual([[0, 1]]);
    e = held();
    e.clear();
    e.list(2, list(0, 11));
    e.video(false);
    expect(drawn(e)).toEqual([]);
    e = held();
    e.size(2, 24);
    e.list(2, list(0, 11));
    e.video(false);
    expect(drawn(e)).toEqual([]);
    // The same size again (a new canvas) keeps everything.
    e = held();
    e.size(2, 16);
    e.video(false);
    expect(drawn(e)).toEqual([[0, 1]]);
  });

  it("refuses rows that are not for this picture and forgets rows that waited when a new frame comes", () => {
    const e = fresh();
    expect(e.strip(3, 0, 8, 1, rows(1), false)).toBeNull(); // another width
    expect(e.strip(2, 16, 8, 1, rows(1), false)).toBeNull(); // below the picture
    expect(e.strip(2, 0, 8, 1, new Uint8Array(5), false)).toBeNull(); // wrong size
    expect(e.strip(2, 0, 0, 1, new Uint8Array(0), false)).toBeNull();
    e.list(2, list(0, 1, 16, 1));
    e.video(false);
    expect(drawn(e)).toEqual([]);
    // Rows that waited are not drawn over a newer frame, but they are kept for the list.
    e.strip(2, 8, 8, 12, rows(2), true);
    e.video(false);
    expect(drawn(e)).toEqual([]);
    e.list(2, list(8, 12));
    e.video(false);
    expect(drawn(e)).toEqual([[8, 2]]);
  });
});
