//! Tether: the exact pixels of the parts of the picture that stand still.
//!
//! Video is lossy and 4:2:0: small coloured text and photos stay a little off however long the
//! picture stands. The host therefore sends the captured pixels themselves, in strips of a few
//! rows, for every strip that has not changed for a moment (`STILL`), at a limited byte rate, to
//! the viewers that asked for them (`SupportedDecoding.exact_stills`).
//!
//! A list must never outlive the stream it was sent for. The viewer drops its list at every key
//! frame (`ExactRows.video` in the app), at every new connection and display switch; so after a
//! key frame has gone out the host sends its list again (`key_frame_sent`, `relist`). And the
//! host tells a connection that has just subscribed, before its first frame, even when this
//! run continues and that frame is no key frame (`exact_before_frame` counts the connections
//! that still wait for their first frame; other viewers than before => `forget`). Known
//! limit: a connection that subscribes in the few milliseconds between `exact_before_frame`
//! and the frame's snapshot of the same pass gets that one frame first; the viewer's own rule
//! (list dropped at every new connection) is what covers it.
//!
//! Every video frame replaces the viewer's whole picture, so the host keeps the viewer told
//! which strips have not changed since they were sent (`ExactStrips.same`: row and hash, sent
//! before a frame whenever the list differs from the last one); the viewer puts those back over
//! every frame from its own copy. A blinking cursor or a clock therefore costs the strips it
//! touches, not the whole picture, and does not keep the rest from becoming exact.
//! docs/performance.md "Exact still pictures".
use base::message_proto::{video_frame, ExactStrip, ExactStrips, Message, VideoFrame};
use std::time::{Duration, Instant};

/// Rows per strip: small, so that a strip of a photo (which hardly compresses) is a few tens of
/// kB and the first frame of new motion never waits long behind one.
pub const ROWS: usize = 8;
/// A strip is sent once it has not changed for this long (not a whole second: a clock that
/// ticks every second would have its strip sent and thrown away each time).
pub(super) const STILL: Duration = Duration::from_millis(1500);
/// Bytes of strips per loop pass, about: while the whole picture stands, and while something
/// else on it still changes (then a changed part's next frame waits behind less).
pub(super) const PASS_BYTES: usize = 32 * 1024;
pub(super) const PASS_BYTES_BUSY: usize = 8 * 1024;
/// Bytes per second the strips may use at least; normally the video bitrate of the moment, so a
/// link the QoS controller has throttled gets its exact picture slowly instead of being flooded.
pub(super) const MIN_RATE: f64 = 16_000.0;

#[derive(Default)]
pub(super) struct ExactStill {
    cur: Vec<u8>,
    prev: Vec<u8>,
    stride: usize,
    w: usize,
    h: usize, // 0: no pixels kept
    /// Per strip: the hash of the rows the viewers hold (sent, and unchanged since).
    held: Vec<Option<u32>>,
    /// Per strip: when its pixels last changed.
    changed: Vec<Instant>,
    /// The list of held strips the viewers were last told; None: they must be told (again).
    listed: Option<Vec<u32>>,
    debt: f64, // bytes sent ahead of the rate
    last: Option<Instant>,
}

impl ExactStill {
    /// A captured picture: keep its pixels if a viewer wants them; strips that changed are no
    /// longer held and start their still time over.
    pub(super) fn keep(&mut self, frame: &scrap::Frame, wanted: bool) {
        let px = if wanted { pixels(frame) } else { None };
        self.keep_pixels(px, Instant::now());
    }

    fn keep_pixels(&mut self, px: Option<(&[u8], usize, usize, usize)>, now: Instant) {
        let Some((data, w, h, stride)) = px else {
            self.h = 0;
            self.held.clear();
            self.changed.clear();
            return;
        };
        let same_shape = (self.w, self.h, self.stride) == (w, h, stride);
        std::mem::swap(&mut self.cur, &mut self.prev);
        self.cur.clear();
        self.cur.extend_from_slice(&data[..stride * h]);
        (self.w, self.h, self.stride) = (w, h, stride);
        if !same_shape || self.prev.len() != self.cur.len() {
            self.held = vec![None; h.div_ceil(ROWS)];
            self.changed = vec![now; h.div_ceil(ROWS)];
            return;
        }
        for i in 0..self.held.len() {
            // Row by row without the padding behind a row, which a capturer may leave as it is.
            let differs = (i * ROWS..((i + 1) * ROWS).min(h)).any(|r| {
                let row = r * stride..r * stride + w * 4;
                self.cur[row.clone()] != self.prev[row]
            });
            if differs {
                self.held[i] = None;
                self.changed[i] = now;
            }
        }
    }

    /// Other viewers than before: nobody is known to hold anything, and they are told so.
    pub(super) fn forget(&mut self) {
        self.held.iter_mut().for_each(|h| *h = None);
        self.listed = None;
    }

    /// A key frame went out: the viewers dropped their list and get it again before the next frame.
    pub(super) fn relist(&mut self) {
        self.listed = None;
    }

    /// The strips the viewers hold: pairs of first row and hash.
    fn same(&self) -> Vec<u32> {
        self.held.iter().enumerate().filter_map(|(i, h)| h.map(|h| [(i * ROWS) as u32, h])).flatten().collect()
    }

    /// For before a video frame: the list of held strips, if it is not the one the viewers were
    /// told last (an empty one too: a viewer may remember strips from before a restart).
    pub(super) fn list_if_changed(&mut self, display: usize) -> Option<Message> {
        let same = self.same();
        if self.listed.as_ref() == Some(&same) {
            return None;
        }
        self.listed = Some(same.clone());
        Some(self.message(display, Vec::new(), same))
    }

    /// The strips the viewers do not hold and that have stood still for `still`, as far as
    /// `budget` bytes go in this pass and the byte rate allows: one message, or none.
    pub(super) fn next_strips(&mut self, display: usize, rate: f64, budget: usize, still: Duration) -> Option<Message> {
        self.strips_at(display, rate, budget, still, Instant::now())
    }

    fn strips_at(&mut self, display: usize, rate: f64, budget: usize, still: Duration, now: Instant) -> Option<Message> {
        if self.h == 0 {
            return None;
        }
        if let Some(last) = self.last.replace(now) {
            self.debt = (self.debt - rate * now.duration_since(last).as_secs_f64().min(1.0)).max(0.0);
        }
        if self.debt > 0.0 {
            return None;
        }
        let (mut strips, mut bytes) = (Vec::new(), 0);
        for i in 0..self.held.len() {
            if bytes >= budget {
                break;
            }
            if self.held[i].is_some() || now.duration_since(self.changed[i]) < still {
                continue;
            }
            let rows = ROWS.min(self.h - i * ROWS);
            let raw = filtered(&self.cur, self.stride, self.w, i * ROWS, rows);
            let data = hbb_common::compress::compress(&raw);
            if data.is_empty() {
                continue; // not compressed: not sent, not held
            }
            let hash = fnv1a(&raw);
            bytes += data.len();
            self.held[i] = Some(hash);
            strips.push(ExactStrip { y: (i * ROWS) as _, height: rows as _, data: data.into(), hash, ..Default::default() });
        }
        self.debt = bytes as f64;
        (!strips.is_empty()).then(|| self.message(display, strips, Vec::new()))
    }

    fn message(&self, display: usize, strips: Vec<ExactStrip>, same: Vec<u32>) -> Message {
        let mut vf = VideoFrame::new();
        vf.display = display as _;
        vf.union = Some(video_frame::Union::Exact(ExactStrips {
            width: self.w as _,
            rows: ROWS as _,
            strips,
            same,
            ..Default::default()
        }));
        let mut msg = Message::new();
        msg.set_video_frame(vf);
        msg
    }
}

thread_local! {
    /// The video thread sent a key frame since `key_frame_sent` was last asked.
    static KEY_SENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Called with every encoded frame the video thread sends.
pub(super) fn note_frame(vf: &VideoFrame) {
    use video_frame::Union::*;
    let key = match &vf.union {
        Some(Vp8s(f)) | Some(Vp9s(f)) | Some(Av1s(f)) | Some(H264s(f)) | Some(H265s(f)) => f.frames.iter().any(|f| f.key),
        _ => false,
    };
    if key {
        KEY_SENT.with(|k| k.set(true));
    }
}

/// Whether this thread sent a key frame since the last call.
pub(super) fn key_frame_sent() -> bool {
    KEY_SENT.with(|k| k.replace(false))
}

/// The CPU pixels of a captured frame (BGRA): data, width, height, stride. None for texture
/// frames (GPU encoders) and other formats: no exact picture there.
fn pixels<'a>(frame: &'a scrap::Frame) -> Option<(&'a [u8], usize, usize, usize)> {
    use scrap::TraitPixelBuffer;
    let scrap::Frame::PixelBuffer(f) = frame else {
        return None;
    };
    if f.pixfmt() != scrap::Pixfmt::BGRA {
        return None;
    }
    let (w, h) = (f.width(), f.height());
    let stride = f.stride().first().copied().unwrap_or(0);
    let data = f.data();
    (w > 0 && h > 0 && stride >= w * 4 && data.len() >= stride * h).then_some((data, w, h, stride))
}

/// RGB of `rows` rows from row `y`, each pixel minus the one to its left (wrapping): flat areas
/// and text become runs of zeros, photos small numbers. `exact_rows` is the inverse.
fn filtered(bgra: &[u8], stride: usize, w: usize, y: usize, rows: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * rows * 3);
    for row in bgra[y * stride..].chunks(stride).take(rows) {
        let mut prev = [0u8; 3];
        for p in row[..w * 4].chunks_exact(4) {
            let rgb = [p[2], p[1], p[0]];
            for c in 0..3 {
                out.push(rgb[c].wrapping_sub(prev[c]));
            }
            prev = rgb;
        }
    }
    out
}

fn fnv1a(data: &[u8]) -> u32 {
    data.iter().fold(0x811c_9dc5u32, |h, b| (h ^ *b as u32).wrapping_mul(0x0100_0193))
}

/// The viewer side: opaque RGBA rows from a strip's decompressed data; `None` if the size is wrong.
pub fn exact_rows(filtered: &[u8], w: usize, rows: usize) -> Option<Vec<u8>> {
    if w == 0 || filtered.len() != w * rows * 3 {
        return None;
    }
    let mut out = Vec::with_capacity(w * rows * 4);
    for row in filtered.chunks_exact(w * 3) {
        let mut px = [0u8; 3];
        for d in row.chunks_exact(3) {
            for c in 0..3 {
                px[c] = px[c].wrapping_add(d[c]);
            }
            out.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Duration = Duration::ZERO;

    fn exact(m: &Message) -> &ExactStrips {
        match &m.video_frame().union {
            Some(video_frame::Union::Exact(s)) => s,
            _ => panic!("not exact strips"),
        }
    }

    fn rows(m: &Option<Message>) -> Vec<(u32, u32)> {
        m.as_ref().map_or(Vec::new(), |m| exact(m).strips.iter().map(|s| (s.y, s.height)).collect())
    }

    #[test]
    fn strip_round_trip_with_a_wide_stride() {
        // 3x2 picture, stride 16 (4 bytes of padding per row), BGRA.
        let mut bgra = vec![0u8; 32];
        let px = [[10u8, 20, 30], [10, 20, 30], [250, 0, 7], [1, 2, 3], [255, 255, 255], [0, 0, 0]];
        for (i, p) in px.iter().enumerate() {
            let o = (i / 3) * 16 + (i % 3) * 4;
            bgra[o..o + 4].copy_from_slice(&[p[2], p[1], p[0], 0]);
        }
        let f = filtered(&bgra, 16, 3, 0, 2);
        assert_eq!(&f[3..6], &[0, 0, 0]); // the second pixel equals the first
        let rgba = exact_rows(&f, 3, 2).unwrap();
        for (i, p) in px.iter().enumerate() {
            assert_eq!(&rgba[i * 4..i * 4 + 4], &[p[0], p[1], p[2], 255]);
        }
        assert!(exact_rows(&f, 3, 3).is_none());
    }

    #[test]
    fn strips_cover_the_picture_once_in_one_message_and_respect_rate_and_budget() {
        // 4 px wide, 20 rows: strips of 8, 8 and 4 rows.
        let t = Instant::now();
        let pic = vec![7u8; 16 * 20];
        let mut e = ExactStill::default();
        e.keep_pixels(Some((&pic, 4, 20, 16)), t);
        let m = e.strips_at(0, 1e9, 1 << 20, NONE, t);
        assert_eq!(rows(&m), [(0, 8), (8, 8), (16, 4)]);
        assert_eq!((exact(m.as_ref().unwrap()).width, exact(m.as_ref().unwrap()).rows), (4, 8));
        // Sent ahead of a tiny rate: nothing more for now; and nothing is left anyway.
        assert!(e.strips_at(0, 1.0, 1 << 20, NONE, t).is_none());
        e.debt = 0.0;
        assert!(e.strips_at(0, 1e9, 1 << 20, NONE, t).is_none());
        // A budget of one byte: one strip per pass.
        let mut e = ExactStill::default();
        e.keep_pixels(Some((&pic, 4, 20, 16)), t);
        for want in [vec![(0, 8)], vec![(8, 8)], vec![(16, 4)], vec![]] {
            assert_eq!(rows(&e.strips_at(0, 1e9, 1, NONE, t)), want);
            e.debt = 0.0;
        }
    }

    #[test]
    fn only_changed_strips_are_sent_again_and_the_rest_is_named_as_held() {
        let t = Instant::now();
        let mut e = ExactStill::default();
        // 3 px wide with a stride of 16: 4 bytes of padding behind each row.
        let mut pic = vec![7u8; 16 * 20];
        e.keep_pixels(Some((&pic, 3, 20, 16)), t);
        // Nothing held before anything was sent; the viewers are told once (they may remember
        // strips from before), not again while nothing changes.
        assert!(exact(&e.list_if_changed(0).unwrap()).same.is_empty());
        assert!(e.list_if_changed(0).is_none());
        let first = e.strips_at(0, 1e9, 1 << 20, NONE, t).unwrap();
        let hash = |y: u32| exact(&first).strips.iter().find(|s| s.y == y).unwrap().hash;
        // The same picture again, with other bytes in the padding behind each row: all held.
        for r in 0..20 {
            pic[r * 16 + 12] = r as u8;
        }
        e.keep_pixels(Some((&pic, 3, 20, 16)), t);
        assert_eq!(exact(&e.list_if_changed(0).unwrap()).same, [0, hash(0), 8, hash(8), 16, hash(16)]);
        assert!(e.list_if_changed(0).is_none());
        e.debt = 0.0;
        assert!(e.strips_at(0, 1e9, 1 << 20, NONE, t).is_none());
        // A change in row 9: the middle strip is no longer held and is the only one sent again.
        pic[9 * 16 + 4] = 99;
        e.keep_pixels(Some((&pic, 3, 20, 16)), t);
        assert_eq!(exact(&e.list_if_changed(0).unwrap()).same, [0, hash(0), 16, hash(16)]);
        e.debt = 0.0;
        let again = e.strips_at(0, 1e9, 1 << 20, NONE, t).unwrap();
        assert_eq!(rows(&Some(again.clone())), [(8, 8)]);
        assert_ne!(exact(&again).strips[0].hash, hash(8));
        // A key frame went out (the viewers dropped their list): the same list is sent again.
        e.relist();
        assert_eq!(exact(&e.list_if_changed(0).unwrap()).same, [0, hash(0), 8, exact(&again).strips[0].hash, 16, hash(16)]);
        assert!(e.list_if_changed(0).is_none());
        // Other viewers: nothing is held and they are told, even though the list was empty before.
        e.forget();
        assert!(exact(&e.list_if_changed(0).unwrap()).same.is_empty());
        e.forget();
        assert!(exact(&e.list_if_changed(0).unwrap()).same.is_empty());
        e.debt = 0.0;
        assert_eq!(rows(&e.strips_at(0, 1e9, 1 << 20, NONE, t)).len(), 3);
        assert_eq!(exact(&e.list_if_changed(0).unwrap()).same.len(), 6);
        // Another size, or no pixels: nothing is held.
        e.keep_pixels(Some((&pic[..16 * 16], 3, 16, 16)), t);
        assert!(exact(&e.list_if_changed(0).unwrap()).same.is_empty());
        e.keep_pixels(None, t);
        assert!(e.list_if_changed(0).is_none() && e.strips_at(0, 1e9, 1 << 20, NONE, t).is_none());
    }

    #[test]
    fn a_strip_waits_until_it_has_stood_still_while_another_keeps_changing() {
        let t = Instant::now();
        let sec = Duration::from_secs(1);
        let mut e = ExactStill::default();
        let mut pic = vec![7u8; 16 * 20];
        e.keep_pixels(Some((&pic, 4, 20, 16)), t);
        // Too early for all of them.
        assert!(e.strips_at(0, 1e9, 1 << 20, sec, t + sec / 2).is_none());
        // A cursor blinks in the last strip every half second: the other two become exact.
        pic[17 * 16] = 1;
        e.keep_pixels(Some((&pic, 4, 20, 16)), t + sec / 2);
        assert_eq!(rows(&e.strips_at(0, 1e9, 1 << 20, sec, t + sec)), [(0, 8), (8, 8)]);
        pic[17 * 16] = 2;
        e.keep_pixels(Some((&pic, 4, 20, 16)), t + sec);
        e.debt = 0.0;
        assert!(e.strips_at(0, 1e9, 1 << 20, sec, t + sec * 3 / 2).is_none());
        // The cursor stops: a second later its strip follows.
        e.debt = 0.0;
        assert_eq!(rows(&e.strips_at(0, 1e9, 1 << 20, sec, t + sec * 2)), [(16, 4)]);
    }
}
