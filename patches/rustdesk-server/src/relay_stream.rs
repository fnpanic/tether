//! Tether: hbbr's side of a client connection. Frames are passed on piece by piece through a fixed
//! buffer, so what a session costs does not depend on the frame sizes its clients announce (the
//! server key is public: anyone can pair two connections of their own). Upstream put every frame
//! together in memory, and let a TCP client announce one of 1 GiB.
//!
//! TCP clients use BytesCodec (1-4 byte length), WebSocket clients one binary message per frame.
//! A pair of two TCP clients is copied without looking at the frames.
use hbb_common::{
    bail, timeout,
    tokio::{
        self,
        io::{AsyncReadExt, AsyncWriteExt},
        net::{
            tcp::{OwnedReadHalf, OwnedWriteHalf},
            TcpStream,
        },
    },
    ResultType,
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Mutex,
};

/// A client's first message (its RelayRequest).
const MAX_FIRST: usize = 64 << 10;
/// What the clients' WebSocket library accepts; larger frames never got through.
pub const MAX_FRAME: usize = 16 << 20;
const BUF: usize = 32 << 10;
const FIRST_BUF: usize = 4 << 10;
/// A receiver is dropped after this long without progress. The kernel reports progress in steps of
/// about 1 MB, so on loopback (Caddy) that is below some 15 kB/s.
pub const STALL_MS: u64 = if cfg!(test) { 2_000 } else { 60_000 };

// ---- connections per address ----

static OPEN: Mutex<Option<HashMap<IpAddr, usize>>> = Mutex::new(None);

/// One counted connection of an address.
pub struct Admitted(Option<IpAddr>);

/// None: the address has `max` connections open.
pub fn admit(ip: IpAddr, max: usize) -> Option<Admitted> {
    let Some(ip) = group(ip) else { return Some(Admitted(None)) };
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let n = open.get_or_insert_with(Default::default).entry(ip).or_default();
    if *n >= max {
        return None;
    }
    *n += 1;
    Some(Admitted(Some(ip)))
}

impl Drop for Admitted {
    fn drop(&mut self) {
        let Some(ip) = self.0 else { return };
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        let open = open.get_or_insert_with(Default::default);
        if let Some(n) = open.get_mut(&ip) {
            *n -= 1;
            if *n == 0 {
                open.remove(&ip);
            }
        }
    }
}

/// IPv6 counts per /64. None: not counted. Loopback, private and carrier-NAT addresses can be a
/// proxy or load balancer that hides the clients'.
fn group(ip: IpAddr) -> Option<IpAddr> {
    match ip {
        IpAddr::V4(a) => {
            let cgnat = a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64;
            (!(a.is_loopback() || a.is_private() || a.is_link_local() || cgnat)).then_some(ip)
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return group(v4.into());
            }
            let s = a.segments();
            let local = a.is_loopback() || s[0] & 0xfe00 == 0xfc00 || s[0] & 0xffc0 == 0xfe80;
            (!local).then(|| [s[0], s[1], s[2], s[3], 0, 0, 0, 0].into())
        }
    }
}

// ---- frames ----

/// Told of all traffic of a session: limits, statistics, idle time.
#[async_trait::async_trait]
pub trait Traffic: Sync {
    /// `n` payload bytes came in and are about to be passed on. An error ends the session.
    async fn received(&self, n: usize) -> ResultType<()>;
    /// A write started (true) or ended (false).
    fn writing(&self, on: bool);
}

pub struct Side {
    pub ws: bool,
    rd: Reader,
    wr: Writer,
    _admitted: Admitted,
}

struct Reader {
    s: OwnedReadHalf,
    buf: Vec<u8>,
    at: usize,
    end: usize,
}

struct Writer {
    s: tokio::sync::Mutex<OwnedWriteHalf>,
    /// Answer to the last ping, for the next gap between two frames.
    pong: Mutex<Option<Vec<u8>>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Data,
    Continuation,
    Text,
    Ping,
    Pong,
    Close,
}

#[derive(Clone, Copy)]
struct Head {
    kind: Kind,
    fin: bool,
    len: usize,
    mask: [u8; 4],
}

impl Reader {
    /// At least `n` bytes in `buf[at..end]`; false: the connection ended before.
    async fn fill(&mut self, n: usize) -> ResultType<bool> {
        while self.end - self.at < n {
            if self.at > 0 && (self.at == self.end || self.at + n > self.buf.len()) {
                self.buf.copy_within(self.at..self.end, 0);
                self.end -= self.at;
                self.at = 0;
            }
            if self.buf.len() < n {
                self.buf.resize(n, 0);
            }
            let got = self.s.read(&mut self.buf[self.end..]).await?;
            if got == 0 {
                return Ok(false);
            }
            self.end += got;
        }
        Ok(true)
    }

    async fn head(&mut self, ws: bool) -> ResultType<Option<Head>> {
        let first = if ws { 2 } else { 1 };
        if !self.fill(first).await? {
            return Ok(None);
        }
        let b = &self.buf[self.at..];
        if !ws {
            let size = (b[0] & 3) as usize + 1;
            if !self.fill(size).await? {
                return Ok(None);
            }
            let mut n = [0; 4];
            n[..size].copy_from_slice(&self.buf[self.at..self.at + size]);
            self.at += size;
            return Ok(Some(Head { kind: Kind::Data, fin: true, len: (u32::from_le_bytes(n) >> 2) as usize, mask: [0; 4] }));
        }
        let (b0, b1) = (b[0], b[1]);
        if b0 & 0x70 != 0 || b1 & 0x80 == 0 {
            bail!("invalid WebSocket frame");
        }
        let kind = match b0 & 0xf {
            0 => Kind::Continuation,
            1 => Kind::Text,
            2 => Kind::Data,
            8 => Kind::Close,
            9 => Kind::Ping,
            10 => Kind::Pong,
            _ => bail!("invalid WebSocket frame"),
        };
        let ext = match b1 & 0x7f { 126 => 2, 127 => 8, _ => 0 };
        if !self.fill(2 + ext + 4).await? {
            return Ok(None);
        }
        let b = &self.buf[self.at + 2..];
        let len = if ext == 0 { (b1 & 0x7f) as u64 } else { b[..ext].iter().fold(0, |n, x| n << 8 | *x as u64) };
        let mask = [b[ext], b[ext + 1], b[ext + 2], b[ext + 3]];
        let fin = b0 & 0x80 != 0;
        if matches!(kind, Kind::Ping | Kind::Pong | Kind::Close) && (len > 125 || !fin) {
            bail!("invalid WebSocket control frame");
        }
        if len > MAX_FRAME as u64 {
            bail!("frame of {len} bytes");
        }
        self.at += 2 + ext + 4;
        Ok(Some(Head { kind, fin, len: len as usize, mask }))
    }

    /// The next piece of a payload of which `left` bytes are missing, unmasked; empty: ended.
    async fn piece(&mut self, left: usize, mask: &mut [u8; 4]) -> ResultType<&[u8]> {
        if left == 0 || !self.fill(1).await? {
            return Ok(&[]);
        }
        let n = left.min(self.end - self.at);
        let b = &mut self.buf[self.at..self.at + n];
        self.at += n;
        if *mask != [0; 4] {
            for c in b.chunks_mut(4) {
                for (x, m) in c.iter_mut().zip(mask.iter()) {
                    *x ^= m;
                }
            }
            mask.rotate_left(n % 4);
        }
        Ok(b)
    }

    /// A whole small payload.
    async fn small(&mut self, h: Head) -> ResultType<Option<Vec<u8>>> {
        let (mut out, mut mask) = (Vec::with_capacity(h.len), h.mask);
        while out.len() < h.len {
            let b = self.piece(h.len - out.len(), &mut mask).await?;
            if b.is_empty() {
                return Ok(None);
            }
            out.extend_from_slice(b);
        }
        Ok(Some(out))
    }
}

/// Every write that takes a byte is progress: a limit per frame would cut slow receivers.
async fn write(s: &mut OwnedWriteHalf, mut b: &[u8]) -> ResultType<()> {
    while !b.is_empty() {
        match timeout(STALL_MS, s.write(b)).await {
            Ok(Ok(0)) => bail!("closed while sending"),
            Ok(n) => b = &b[n?..],
            Err(_) => {
                crate::metrics::LIMITED[1].inc();
                bail!("receiver stalled");
            }
        }
    }
    Ok(())
}

impl Writer {
    async fn pong(&self, payload: Vec<u8>) -> ResultType<()> {
        *self.pong.lock().unwrap_or_else(|e| e.into_inner()) = Some(payload);
        self.send_pong().await
    }

    /// Sends a waiting pong unless a frame is being written; whoever writes it calls this after.
    async fn send_pong(&self) -> ResultType<()> {
        if let Ok(mut s) = self.s.try_lock() {
            let payload = self.pong.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(p) = payload {
                write(&mut s, &[&[0x8a, p.len() as u8], &p[..]].concat()).await?;
            }
        }
        Ok(())
    }
}

fn put_head(out: &mut Vec<u8>, ws: bool, h: Head) {
    let n = h.len;
    if ws {
        out.push((h.fin as u8) << 7 | if h.kind == Kind::Continuation { 0 } else { 2 });
        match n {
            0..=125 => out.push(n as u8),
            126..=0xffff => {
                out.push(126);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            }
            _ => {
                out.push(127);
                out.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
    } else {
        let size = match n { 0..=0x3f => 1, 0x40..=0x3fff => 2, 0x4000..=0x3f_ffff => 3, _ => 4 };
        out.extend_from_slice(&((n as u32) << 2 | (size as u32 - 1)).to_le_bytes()[..size]);
    }
}

impl Side {
    pub fn new(stream: TcpStream, ws: bool, admitted: Admitted) -> Self {
        let (r, w) = stream.into_split();
        Self {
            ws,
            rd: Reader { s: r, buf: vec![0; FIRST_BUF], at: 0, end: 0 },
            wr: Writer { s: tokio::sync::Mutex::new(w), pong: Default::default() },
            _admitted: admitted,
        }
    }

    /// The client's first message.
    pub async fn first(&mut self) -> ResultType<Option<Vec<u8>>> {
        while let Some(h) = self.rd.head(self.ws).await? {
            match h.kind {
                Kind::Data if h.fin && h.len <= MAX_FIRST => return self.rd.small(h).await,
                Kind::Ping => match self.rd.small(h).await? {
                    Some(p) => self.wr.pong(p).await?,
                    None => return Ok(None),
                },
                Kind::Pong => { self.rd.small(h).await?; }
                _ => bail!("unexpected first message"),
            }
        }
        Ok(None)
    }
}

/// Passes frames on in both directions until one side ends.
pub async fn relay(a: &mut Side, b: &mut Side, t: &impl Traffic) -> ResultType<()> {
    let raw = !a.ws && !b.ws;
    tokio::select! {
        r = pump(&mut a.rd, a.ws, &a.wr, b.ws, &b.wr, raw, t) => r,
        r = pump(&mut b.rd, b.ws, &b.wr, a.ws, &a.wr, raw, t) => r,
    }
}

async fn send(t: &impl Traffic, s: &mut OwnedWriteHalf, b: &[u8]) -> ResultType<()> {
    t.writing(true);
    let r = write(s, b).await;
    t.writing(false);
    r
}

/// From one side (`rd`, answers to its pings on `back`) to the other.
async fn pump(rd: &mut Reader, ws: bool, back: &Writer, to_ws: bool, to: &Writer, raw: bool, t: &impl Traffic) -> ResultType<()> {
    if rd.buf.len() < BUF {
        rd.buf.resize(BUF, 0);
    }
    if raw {
        let mut s = to.s.lock().await;
        loop {
            let b = rd.piece(usize::MAX, &mut [0; 4]).await?;
            if b.is_empty() {
                return Ok(());
            }
            t.received(b.len()).await?;
            send(t, &mut s, b).await?;
        }
    }
    let mut out = Vec::with_capacity(BUF);
    let mut open = None; // kind of the message whose continuations follow
    while let Some(h) = rd.head(ws).await? {
        let kind = match h.kind {
            Kind::Ping | Kind::Pong | Kind::Close => {
                let Some(p) = rd.small(h).await? else { return Ok(()) };
                t.received(0).await?;
                match h.kind {
                    Kind::Ping => back.pong(p).await?,
                    Kind::Close => {
                        if let Ok(mut s) = back.s.try_lock() {
                            write(&mut s, &[&[0x88, p.len().min(2) as u8], &p[..p.len().min(2)]].concat()).await?;
                        }
                        return Ok(());
                    }
                    _ => {}
                }
                continue;
            }
            Kind::Continuation => match open { Some(k) => k, None => bail!("continuation of nothing") },
            k if open.is_none() => k,
            _ => bail!("message inside another one"),
        };
        let alone = open.is_none() && h.fin;
        open = (!h.fin).then_some(kind);
        // Text is no Tether message, and an empty frame is a client's heartbeat to the relay.
        let pass = kind == Kind::Data && !(alone && h.len == 0);
        if h.len > MAX_FRAME || (pass && !to_ws && !alone) {
            bail!("frame of {} bytes cannot be passed on", h.len);
        }
        let (mut left, mut mask) = (h.len, h.mask);
        if !pass {
            t.received(0).await?;
            while left > 0 {
                let n = rd.piece(left, &mut mask).await?.len();
                if n == 0 {
                    return Ok(());
                }
                left -= n;
            }
            continue;
        }
        // The first piece goes out together with the head, in one packet.
        out.clear();
        put_head(&mut out, to_ws, h);
        let b = rd.piece(left, &mut mask).await?;
        if b.is_empty() && left > 0 {
            return Ok(());
        }
        out.extend_from_slice(b);
        left -= b.len();
        t.received(b.len()).await?;
        let mut s = to.s.lock().await;
        send(t, &mut s, &out).await?;
        while left > 0 {
            let b = rd.piece(left, &mut mask).await?;
            if b.is_empty() {
                return Ok(());
            }
            left -= b.len();
            t.received(b.len()).await?;
            send(t, &mut s, b).await?;
        }
        drop(s);
        to.send_pong().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_grouped_and_counted() {
        let g = |s: &str| group(s.parse().unwrap()).map(|a| a.to_string());
        for s in ["127.0.0.1", "10.1.2.3", "100.64.0.1", "::ffff:192.168.0.1", "fd00::1", "fe80::1"] {
            assert_eq!(g(s), None, "{s}");
        }
        assert_eq!(g("::ffff:198.51.100.9").as_deref(), Some("198.51.100.9"));
        assert_eq!(g("2001:db8:1:2:3:4:5:6").as_deref(), Some("2001:db8:1:2::"));

        let ip = "198.51.100.77".parse().unwrap();
        let open: Vec<_> = (0..3).map(|_| admit(ip, 3).unwrap()).collect();
        assert!(admit(ip, 3).is_none());
        assert!(admit("198.51.100.78".parse().unwrap(), 3).is_some());
        drop(open);
        assert!(admit(ip, 1).is_some(), "closed connections still count");
    }

    #[test]
    fn tcp_heads_match_the_codec() {
        use hbb_common::{bytes::{Bytes, BytesMut}, bytes_codec::BytesCodec, tokio_util::codec::Encoder};
        for n in [1, 0x3f, 0x40, 0x3fff, 0x4000, 0x3f_ffff, 0x40_0000] {
            let (mut want, mut got) = (BytesMut::new(), Vec::new());
            BytesCodec::new().encode(Bytes::from(vec![0; n]), &mut want).unwrap();
            put_head(&mut got, false, Head { kind: Kind::Data, fin: true, len: n, mask: [0; 4] });
            assert_eq!(got[..], want[..want.len() - n], "{n}");
        }
    }
}
