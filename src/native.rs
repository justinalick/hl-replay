//! Opt-in single-market block stream over Unix sockets. See docs/native-feed.md.
use crate::Side;
use crate::live::LiveBlock;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{self, ErrorKind, IoSlice, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

const DEPTH: usize = 20;
const LIMIT: usize = 1 << 20;
const MAGIC: &[u8; 4] = b"HGB1";
const HEADER: usize = 52;

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "invalid native block or stream gap")
}

/// One completed block. Prices and quantities use the included decimal scales.
#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// Operator-controlled definition revision, nonzero.
    pub revision: u64,
    /// Chain height.
    pub height: u64,
    /// Exchange time, nanoseconds.
    pub ts_ns: u64,
    /// Last matched checkpoint.
    pub verified: u64,
    /// Decimal places for prices.
    pub px_decimals: u32,
    /// Decimal places for lots.
    pub sz_decimals: u32,
    /// Symbol including DEX prefix.
    pub coin: String,
    /// Best first (price, lots, orders).
    pub bids: Vec<(i64, u64, u32)>,
    /// Best first (price, lots, orders).
    pub asks: Vec<(i64, u64, u32)>,
    /// Native order (maker oid, maker is ask, price, filled lots).
    pub fills: Vec<(u64, bool, i64, u64)>,
}

impl Frame {
    /// Reuse storage across blocks.
    /// # Errors
    /// Requires exactly one market and a representable block.
    pub fn capture(&mut self, b: &LiveBlock<'_>, revision: u64) -> io::Result<()> {
        let [m] = b.markets.as_slice() else {
            return Err(invalid());
        };
        self.revision = revision;
        self.height = b.height;
        self.ts_ns = b.ts_ns;
        self.verified = b.verified;
        self.px_decimals = m.scale.px_decimals;
        self.sz_decimals = m.scale.sz_decimals;
        self.coin.clear();
        self.coin.push_str(m.coin);
        for (side, out) in [(Side::Bid, &mut self.bids), (Side::Ask, &mut self.asks)] {
            out.clear();
            out.extend(
                m.book
                    .levels_best_first(side)
                    .take(DEPTH)
                    .map(|(p, l)| (p.0, l.total, l.count)),
            );
        }
        self.fills.clear();
        for e in m.events {
            if let crate::EventKind::Fill { before, after } = e.kind {
                let lots = before.0.checked_sub(after.0).ok_or_else(invalid)?;
                if lots == 0
                    || self.fills.len() >= LIMIT / 25
                    || e.block != Some(b.height)
                    || e.ts_ns != b.ts_ns
                {
                    return Err(invalid());
                }
                self.fills.push((e.oid, e.side == Side::Ask, e.px.0, lots));
            }
        }
        self.size().map(|_| ())
    }

    fn valid_levels(&self) -> bool {
        // A level may have zero-sized orders, but cannot exist without orders.
        self.bids.iter().chain(&self.asks).all(|level| level.2 != 0)
            && self.bids.windows(2).all(|pair| pair[0].0 > pair[1].0)
            && self.asks.windows(2).all(|pair| pair[0].0 < pair[1].0)
    }

    fn size(&self) -> io::Result<usize> {
        if self.revision == 0
            || self.verified > self.height
            || self.fills.iter().any(|f| f.3 == 0)
            || self.coin.is_empty()
            || self.coin.len() > 255
            || self.bids.len() > DEPTH
            || self.asks.len() > DEPTH
            || !self.valid_levels()
            || self.fills.len() > LIMIT / 25
        {
            return Err(invalid());
        }
        let n = HEADER
            + self.coin.len()
            + 20 * (self.bids.len() + self.asks.len())
            + 25 * self.fills.len();
        if n > LIMIT {
            return Err(invalid());
        }
        Ok(n)
    }

    /// Encode with length prefix into a reusable buffer.
    /// # Errors
    /// Returns invalid data on oversize or missing definition.
    pub fn encode(&self, out: &mut Vec<u8>) -> io::Result<()> {
        out.clear();
        let n = self.size()?;
        out.reserve(n + 4);
        out.extend(u32::try_from(n).unwrap().to_le_bytes());
        out.extend(MAGIC);
        for v in [self.revision, self.height, self.ts_ns, self.verified] {
            out.extend(v.to_le_bytes());
        }
        for v in [self.px_decimals, self.sz_decimals] {
            out.extend(v.to_le_bytes());
        }
        for v in [self.coin.len(), self.bids.len(), self.asks.len(), 0] {
            out.push(u8::try_from(v).unwrap());
        }
        out.extend(u32::try_from(self.fills.len()).unwrap().to_le_bytes());
        out.extend(self.coin.as_bytes());
        for &(p, q, c) in self.bids.iter().chain(&self.asks) {
            out.extend(p.to_le_bytes());
            out.extend(q.to_le_bytes());
            out.extend(c.to_le_bytes());
        }
        for &(oid, ask, p, q) in &self.fills {
            out.extend(oid.to_le_bytes());
            out.push(u8::from(ask));
            out.extend(p.to_le_bytes());
            out.extend(q.to_le_bytes());
        }
        Ok(())
    }

    fn decode(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        fn take<const N: usize>(s: &mut &[u8]) -> io::Result<[u8; N]> {
            let (v, rest) = s.split_first_chunk::<N>().ok_or_else(invalid)?;
            *s = rest;
            Ok(*v)
        }
        if &take(&mut bytes)? != MAGIC {
            return Err(invalid());
        }
        let revision = u64::from_le_bytes(take(&mut bytes)?);
        let height = u64::from_le_bytes(take(&mut bytes)?);
        let ts_ns = u64::from_le_bytes(take(&mut bytes)?);
        let verified = u64::from_le_bytes(take(&mut bytes)?);
        if verified > height || verified < self.verified || ts_ns < self.ts_ns {
            return Err(invalid());
        }
        self.ts_ns = ts_ns;
        self.verified = verified;
        let px = u32::from_le_bytes(take(&mut bytes)?);
        let sz = u32::from_le_bytes(take(&mut bytes)?);
        let [name, bids, asks, flags] = take(&mut bytes)?;
        let fills = u32::from_le_bytes(take(&mut bytes)?) as usize;
        if flags != 0
            || revision == 0
            || name == 0
            || usize::from(bids.max(asks)) > DEPTH
            || fills > LIMIT / 25
            || bytes.len() != usize::from(name) + 20 * usize::from(bids + asks) + 25 * fills
        {
            return Err(invalid());
        }
        let (symbol, rest) = bytes.split_at(usize::from(name));
        bytes = rest;
        let coin = std::str::from_utf8(symbol).map_err(|_| invalid())?;
        if self.revision != 0
            && (self.height.checked_add(1) != Some(height)
                || revision != self.revision
                || self.coin != coin
                || px != self.px_decimals
                || sz != self.sz_decimals)
        {
            return Err(invalid());
        }
        self.coin.clear();
        self.coin.push_str(coin);
        self.height = height;
        self.revision = revision;
        self.px_decimals = px;
        self.sz_decimals = sz;
        for (count, out) in [(bids, &mut self.bids), (asks, &mut self.asks)] {
            out.clear();
            for _ in 0..count {
                out.push((
                    i64::from_le_bytes(take(&mut bytes)?),
                    u64::from_le_bytes(take(&mut bytes)?),
                    u32::from_le_bytes(take(&mut bytes)?),
                ));
            }
        }
        if !self.valid_levels() {
            return Err(invalid());
        }
        self.fills.clear();
        for _ in 0..fills {
            let oid = u64::from_le_bytes(take(&mut bytes)?);
            let ask = match take(&mut bytes)? {
                [0] => false,
                [1] => true,
                _ => return Err(invalid()),
            };
            let price = i64::from_le_bytes(take(&mut bytes)?);
            let lots = u64::from_le_bytes(take(&mut bytes)?);
            if lots == 0 {
                return Err(invalid());
            }
            self.fills.push((oid, ask, price, lots));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub mod linux;

/// Decode one complete HGB1 packet on the producer thread, without a
/// socket, extra body copy or scheduler handoff. Keep one per stream and
/// discard it on stop, reseed or error, just like a socket reader.
#[derive(Default)]
pub struct InlineReader {
    frame: Frame,
    failed: bool,
}

impl InlineReader {
    /// Accept exactly one length-prefixed block. Borrow it until the next call.
    ///
    /// # Errors
    /// Malformed, truncated, concatenated or discontinuous input permanently
    /// invalidates this reader.
    pub fn read(&mut self, packet: &[u8]) -> io::Result<&Frame> {
        if self.failed {
            return Err(invalid());
        }
        self.failed = true;
        let (prefix, body) = packet.split_first_chunk::<4>().ok_or_else(invalid)?;
        if !(HEADER..=LIMIT).contains(&body.len())
            || u32::from_le_bytes(*prefix) as usize != body.len()
        {
            return Err(invalid());
        }
        self.frame.decode(body)?;
        self.failed = false;
        Ok(&self.frame)
    }
}

/// Blocking consumer. Use a fresh reader after any error or reconnect.
pub struct Reader<R> {
    input: R,
    buf: Vec<u8>,
    frame: Frame,
    failed: bool,
}
impl<R: Read> Reader<std::io::BufReader<R>> {
    /// Read ahead across frames to avoid a second syscall for the body.
    /// Keep one reader for the connection: discarding it loses prefetched bytes.
    pub fn buffered(input: R) -> Self {
        Self::new(std::io::BufReader::with_capacity(8192, input))
    }
}

impl<R: Read> Reader<R> {
    /// Start a new continuity interval.
    pub fn new(input: R) -> Self {
        Self {
            input,
            buf: Vec::new(),
            frame: Frame::default(),
            failed: false,
        }
    }
    /// Borrow a complete block until the next call.
    /// # Errors
    /// Any error including EOF means a gap. Subsequent calls fail closed.
    pub fn read(&mut self) -> io::Result<&Frame> {
        if self.failed {
            return Err(invalid());
        }
        self.failed = true;
        let mut len = [0; 4];
        self.input.read_exact(&mut len)?;
        let n = u32::from_le_bytes(len) as usize;
        if !(HEADER..=LIMIT).contains(&n) {
            return Err(invalid());
        }
        self.buf.resize(n, 0);
        self.input.read_exact(&mut self.buf)?;
        self.frame.decode(&self.buf)?;
        self.failed = false;
        Ok(&self.frame)
    }
}

struct Peer<W> {
    socket: W,
    pending: VecDeque<u8>,
}
impl<W: Write> Peer<W> {
    fn send(&mut self, mut bytes: &[u8], limit: usize) -> bool {
        let queued = self.pending.len();
        let result = if queued == 0 {
            if bytes.is_empty() {
                return true;
            }
            self.socket.write(bytes)
        } else {
            // A peer that becomes writable must catch up even if every poll
            // produces a new frame. Include both halves of the ring first.
            let (first, second) = self.pending.as_slices();
            self.socket.write_vectored(&[
                IoSlice::new(first),
                IoSlice::new(second),
                IoSlice::new(bytes),
            ])
        };
        match result {
            Ok(0) => return false,
            Ok(n) => {
                if queued != 0 {
                    self.pending.drain(..queued.min(n));
                }
                bytes = &bytes[n.saturating_sub(queued)..];
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => (),
            Err(_) => return false,
        }
        if bytes.len() > limit - self.pending.len() {
            return false;
        }
        self.pending.extend(bytes);
        true
    }
}

// Only ask the event loop for another turn if a short write made progress.
// A blocked socket must not keep the loop spinning.
fn dispatch<W: Write>(peers: &mut Vec<Peer<W>>, bytes: &[u8], limit: usize) -> bool {
    let mut retry = false;
    peers.retain_mut(|peer| {
        let before = peer.pending.len() + bytes.len();
        let keep = peer.send(bytes, limit);
        retry |= keep && !peer.pending.is_empty() && peer.pending.len() < before;
        keep
    });
    retry
}

/// Nonblocking fan-out. Each peer has a bounded backlog and one write per turn.
pub struct Publisher {
    listener: Option<UnixListener>,
    peers: Vec<Peer<UnixStream>>,
    max_clients: usize,
    limit: usize,
    buf: Vec<u8>,
}
impl Publisher {
    /// Bind in a private directory. Never unlink existing paths.
    /// # Errors
    /// Returns listener setup errors.
    pub fn bind(path: &Path, max_clients: usize, limit: usize) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener: Some(listener),
            ..Self::new(max_clients, limit)
        })
    }

    /// Publish to directly attached streams without a filesystem listener.
    pub fn new(max_clients: usize, limit: usize) -> Self {
        Self {
            listener: None,
            peers: Vec::new(),
            max_clients,
            limit,
            buf: Vec::new(),
        }
    }

    /// Add a connected stream, e.g. a socket pair.
    /// # Errors
    /// Returns an error if full or nonblocking mode is unavailable.
    pub fn attach(&mut self, socket: UnixStream) -> io::Result<()> {
        // A reader can disappear during silence without a write to expose it.
        // Probe only under admission pressure. A half-close of the reader's
        // write side is legal, so require a full hangup or socket error.
        // Ask for OUT: macOS reports no hangup when no event is asked for,
        // and calls a half-close a hangup when IN is.
        if self.peers.len() >= self.max_clients {
            self.peers.retain(|peer| {
                let mut fds = [PollFd::new(&peer.socket, PollFlags::OUT)];
                poll(&mut fds, Some(&Timespec::default())).is_err()
                    || !fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR)
            });
        }
        if self.peers.len() >= self.max_clients {
            return Err(io::Error::other("native client limit"));
        }
        socket.set_nonblocking(true)?;
        self.peers.push(Peer {
            socket,
            pending: VecDeque::new(),
        });
        Ok(())
    }

    /// Close all peers on loss of continuity.
    pub fn reset(&mut self) {
        self.peers.clear();
    }
    /// Capture a live block, closing all readers if capture fails.
    /// # Errors
    /// Returns capture or service errors. A failed block is a gap.
    pub fn publish(
        &mut self,
        block: &LiveBlock<'_>,
        revision: u64,
        scratch: &mut Frame,
    ) -> io::Result<()> {
        if let Err(e) = scratch.capture(block, revision) {
            self.reset();
            return Err(e);
        }
        self.service(Some(scratch))
    }

    /// Accept one peer and flush queued bytes even between blocks.
    /// # Errors
    /// Returns listener errors. Failed or lagging peers are disconnected.
    pub fn service(&mut self, frame: Option<&Frame>) -> io::Result<()> {
        self.turn(frame).map(|_| ())
    }

    /// Service an idle turn. Return true when an incomplete write made
    /// progress, so the caller can poll again before sleeping.
    /// # Errors
    /// Returns listener errors as in [`Self::service`].
    pub fn service_idle(&mut self) -> io::Result<bool> {
        self.turn(None)
    }

    fn turn(&mut self, frame: Option<&Frame>) -> io::Result<bool> {
        if let Some(listener) = &self.listener {
            match listener.accept() {
                Ok((socket, _)) => {
                    // A failed setup affects only this incoming connection.
                    match self.attach(socket) {
                        Err(e) if self.peers.len() < self.max_clients => {
                            eprintln!("native client setup failed: {e}");
                        }
                        _ => (),
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock
                            | ErrorKind::Interrupted
                            | ErrorKind::ConnectionAborted
                    ) => {}
                Err(e) => {
                    self.reset();
                    return Err(e);
                }
            }
        }
        self.buf.clear();
        if let Some(f) = frame {
            // A turn may just have accepted the first client. Without one,
            // still reject invalid blocks but skip building the wire image.
            if self.peers.is_empty() {
                f.size()?;
                return Ok(false);
            }
            if let Err(e) = f.encode(&mut self.buf) {
                self.reset();
                return Err(e);
            }
        }
        Ok(dispatch(&mut self.peers, &self.buf, self.limit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_levels_require_orders_even_when_lots_are_zero() {
        for bid in [true, false] {
            let make = |lots, count| {
                let mut frame = Frame {
                    coin: "SOL".into(),
                    revision: 1,
                    ..Frame::default()
                };
                let side = if bid {
                    &mut frame.bids
                } else {
                    &mut frame.asks
                };
                side.push((1, lots, count));
                frame
            };
            let mut packet = vec![];
            for lots in [0, 2] {
                let valid = make(lots, 1);
                valid.encode(&mut packet).unwrap();
                assert_eq!(InlineReader::default().read(&packet).unwrap(), &valid);
                let n = packet.len();
                packet[n - 4..].fill(0);
                assert!(InlineReader::default().read(&packet).is_err());
                assert!(Reader::new(&packet[..]).read().is_err());
                assert!(make(lots, 0).encode(&mut packet).is_err());
            }
        }
    }

    #[test]
    fn idle_disconnect_frees_slot_before_next_publish() {
        let mut publisher = Publisher::new(1, 4096);
        let (tx, first) = UnixStream::pair().unwrap();
        publisher.attach(tx).unwrap();
        first.shutdown(std::net::Shutdown::Write).unwrap();
        let (extra, _reader) = UnixStream::pair().unwrap();
        assert!(publisher.attach(extra).is_err());
        drop(first);
        let (tx, _replacement) = UnixStream::pair().unwrap();
        publisher.attach(tx).unwrap();
    }

    #[test]
    fn recovered_peer_catches_up_without_an_idle_poll() {
        let (tx, mut rx) = UnixStream::pair().unwrap();
        let mut pending = VecDeque::with_capacity(8);
        pending.extend(b"abcdefgh");
        pending.drain(..6);
        pending.extend(b"ijkl");
        assert_eq!(pending.as_slices().1, b"ijkl");
        let mut peer = Peer {
            socket: tx,
            pending,
        };
        assert!(peer.send(b"mnop", 8));
        assert!(peer.pending.is_empty());
        let mut got = [0; 10];
        rx.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ghijklmnop");
    }

    #[test]
    fn unattached_publisher_validates_without_allocating_a_packet() {
        let mut publisher = Publisher::new(1, LIMIT);
        let mut frame = Frame {
            revision: 1,
            coin: "SOL".into(),
            height: 8,
            fills: vec![(1, true, 100, 1); 1000],
            ..Frame::default()
        };
        publisher.service(Some(&frame)).unwrap();
        assert_eq!(publisher.buf.capacity(), 0);
        frame.fills[999].3 = 0;
        assert!(publisher.service(Some(&frame)).is_err());

        // The first peer starts at the next complete block.
        let (tx, rx) = UnixStream::pair().unwrap();
        publisher.attach(tx).unwrap();
        frame.height = 10;
        frame.fills.clear();
        publisher.service(Some(&frame)).unwrap();
        assert_eq!(Reader::new(rx).read().unwrap(), &frame);
    }

    #[test]
    fn short_writes_wrap_then_overflow() {
        struct Sink(Vec<u8>, usize);
        impl Write for Sink {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                if self.1 == 0 {
                    return Err(ErrorKind::WouldBlock.into());
                }
                let n = self.1.min(b.len());
                self.0.extend(&b[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut peer = Peer {
            socket: Sink(vec![], 0),
            pending: VecDeque::with_capacity(8),
        };
        assert!(peer.send(b"abcdef", 8));
        peer.socket.1 = 4;
        assert!(peer.send(b"ghijkl", 8));
        assert_eq!(peer.pending.as_slices().1, b"ijkl");
        let mut peers = vec![peer];
        peers[0].socket.1 = 0;
        assert!(!dispatch(&mut peers, &[], 8));
        peers[0].socket.1 = 4;
        assert!(dispatch(&mut peers, &[], 8));
        assert!(!dispatch(&mut peers, &[], 8));
        let peer = &mut peers[0];
        assert_eq!(peer.socket.0, b"abcdefghijkl");
        peer.socket.1 = 0;
        assert!(peer.send(&[1; 8], 8));
        assert!(!peer.send(&[2], 8));
    }
}
