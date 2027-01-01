//! A websocket server for the books of a [`Live`] view (feature `server`,
//! `hyperghost serve`). Protocol: `docs/server.md`.
//!
//! The wire format follows Hyperliquid's `order_book_server` where the data
//! allows: the same `{"method": "subscribe", "subscription": {...}}`
//! requests, the same `{"channel", "data"}` envelope, and the same `l2Book`
//! and `l4Book` (`Snapshot`, then `Updates` with `book_diffs` per block)
//! shapes. It sends no user addresses and no order statuses, and every
//! book message says how far it is from the last matched checkpoint
//! (`verified`, `blocksSinceVerified`). Additional channels include `blockEnd`, `status`
//! (serving or not, and why) and `orderQueue` (size ahead of one order).
//!
//! One thread does everything: [`Server::service`] runs after each
//! [`Live::poll`] on non-blocking sockets, so no lock is ever taken and the
//! book is read only between polls. A client that falls more than
//! [`ServerConfig::max_buffer`] bytes behind is disconnected.
//! Each call reads a bounded amount from each client.

use std::fmt::Write as _;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::handshake::MidHandshake;
use tungstenite::handshake::server::{NoCallback, ServerHandshake};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Bytes, HandshakeError, Message, Utf8Bytes, WebSocket};

use crate::event::{EventKind, Side};
use crate::live::{Health, Live, Note};
use crate::num::Scale;
use crate::snapshot::{decimal, l2};

/// Most `l2Book` levels per side a client may ask for.
pub const MAX_LEVELS: usize = 100;
/// `l2Book` levels per side when `nLevels` is not given.
pub const DEFAULT_LEVELS: usize = 20;

/// Where to listen and how much to allow.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// Address to listen on, such as `127.0.0.1:8000`.
    pub listen: String,
    /// Connections beyond this are closed at once.
    pub max_clients: usize,
    /// Bytes queued for one client before it is disconnected. All clients
    /// together can hold `max_clients` times this.
    pub max_buffer: usize,
    /// Subscriptions one client may hold.
    pub max_subscriptions: usize,
    /// How long a connection may take to finish its websocket handshake.
    pub handshake_timeout: Duration,
    /// How often each client is sent a websocket ping.
    pub ping_every: Duration,
    /// A client heard from (a request or a pong) longer ago than this is
    /// disconnected: its machine or network is gone.
    pub client_timeout: Duration,
    /// How often `status` is sent when nothing changed.
    pub status_every: Duration,
}

/// Longest request a client may send.
const MAX_REQUEST: usize = 64 << 10;

/// Bytes read from one connection before the others and the node's files get
/// their turn; the rest waits for the next [`Server::service`].
const READ_PER_TURN: usize = 16 << 10;
/// Requests answered for one client in one [`Server::service`].
const REQUESTS_PER_TURN: usize = 64;
/// Connections accepted in one [`Server::service`].
const ACCEPTS_PER_TURN: usize = 64;

/// A client's connection. After [`READ_PER_TURN`] bytes it says once that
/// there is nothing to read, whether there is or not. The websocket library
/// reads on by itself inside a message sent in pieces, so a client that
/// never stops sending can only be interrupted here.
struct Stream {
    tcp: TcpStream,
    left: usize,
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let most = buf.len().min(self.left);
        let r = if self.left == 0 {
            Err(ErrorKind::WouldBlock.into())
        } else {
            self.tcp.read(&mut buf[..most])
        };
        match &r {
            Ok(n) => self.left -= n,
            Err(_) => self.left = READ_PER_TURN,
        }
        r
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// What a [`Server`] has done since it was bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerCounts {
    /// Clients that finished the handshake.
    pub accepted: u64,
    /// Connections closed because [`ServerConfig::max_clients`] were open.
    pub refused: u64,
    /// Clients disconnected for not answering pings or falling behind.
    pub dropped: u64,
    /// Messages queued for clients.
    pub messages: u64,
    /// Their bytes.
    pub bytes: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8000".into(),
            max_clients: 256,
            max_buffer: 64 << 20,
            max_subscriptions: 1_000,
            handshake_timeout: Duration::from_secs(10),
            ping_every: Duration::from_secs(15),
            client_timeout: Duration::from_secs(60),
            status_every: Duration::from_secs(10),
        }
    }
}

/// A request from a client.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
enum Request {
    Subscribe { subscription: Value },
    Unsubscribe { subscription: Value },
}

/// What a subscription asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Topic {
    L2 { coin: String, levels: usize },
    L4 { coin: String },
    Status,
    BlockEnd,
    Queue { coin: String, oid: u64 },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTopic {
    #[serde(rename = "type")]
    kind: String,
    coin: Option<String>,
    n_levels: Option<usize>,
    n_sig_figs: Option<u32>,
    mantissa: Option<u64>,
    oid: Option<u64>,
}

impl Topic {
    /// Parse and check a subscription against the markets served.
    fn parse(v: &Value, live: &Live) -> Result<Self, String> {
        let r: RawTopic = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        let coin = || -> Result<String, String> {
            let c = r.coin.clone().ok_or("no coin")?;
            if live.market(&c).is_none() {
                return Err(format!("coin {c} is not served here"));
            }
            Ok(c)
        };
        match r.kind.as_str() {
            "l2Book" => {
                if r.n_sig_figs.is_some() || r.mantissa.is_some() {
                    return Err(
                        "nSigFigs and mantissa are not supported: levels are exact prices".into(),
                    );
                }
                let levels = r.n_levels.unwrap_or(DEFAULT_LEVELS);
                if levels == 0 || levels > MAX_LEVELS {
                    return Err(format!("nLevels must be 1 to {MAX_LEVELS}"));
                }
                Ok(Self::L2 {
                    coin: coin()?,
                    levels,
                })
            }
            "l4Book" => Ok(Self::L4 { coin: coin()? }),
            "status" => Ok(Self::Status),
            "blockEnd" => Ok(Self::BlockEnd),
            "orderQueue" => Ok(Self::Queue {
                coin: coin()?,
                oid: r.oid.ok_or("no oid")?,
            }),
            "trades" => Err("trades are not served (no user addresses leave this server)".into()),
            k => Err(format!("unknown type {k}")),
        }
    }
}

/// One subscription and what was last sent for it.
struct Sub {
    topic: Topic,
    /// `l4Book`: the last block streamed, or `None` when a snapshot is due.
    upto: Option<u64>,
    /// `orderQueue`: the last state sent.
    last: Option<String>,
}

struct Client {
    ws: WebSocket<Stream>,
    peer: SocketAddr,
    subs: Vec<Sub>,
    dead: bool,
    /// Disconnected by the server, not by the client.
    dropped: bool,
    /// Last request, pong or connection.
    heard: Instant,
    pinged: Instant,
    /// The first ping sent since the client was last heard from.
    unanswered: Option<Instant>,
    messages: u64,
    bytes: u64,
}

impl Client {
    fn send(&mut self, text: Utf8Bytes) {
        if self.dead {
            return;
        }
        self.messages += 1;
        self.bytes += text.len() as u64;
        match self.ws.write(Message::Text(text)) {
            Ok(()) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => {
                eprintln!("server: dropping client {}: {e}", self.peer);
                self.dead = true;
                self.dropped = matches!(e, tungstenite::Error::WriteBufferFull(_));
            }
        }
    }

    /// Ping when due; drop a client not heard from. A client is silent only
    /// if it was asked: after the loop itself was held up for longer than the
    /// timeout, by a compressed hour being checked, say, everyone gets a
    /// ping and the time to answer it.
    fn keep_alive(&mut self, now: Instant, cfg: &ServerConfig) {
        if self.dead {
            return;
        }
        let quiet = now.duration_since(self.heard);
        let asked = self.unanswered.filter(|&t| t > self.heard);
        let time_to_answer = cfg.client_timeout.saturating_sub(cfg.ping_every);
        if quiet > cfg.client_timeout
            && asked.is_some_and(|t| now.duration_since(t) >= time_to_answer)
        {
            eprintln!(
                "server: dropping client {}: no answer for {:.0} s",
                self.peer,
                quiet.as_secs_f64()
            );
            self.dead = true;
            self.dropped = true;
        } else if now.duration_since(self.pinged) >= cfg.ping_every {
            self.pinged = now;
            self.unanswered = asked.or(Some(now));
            match self.ws.write(Message::Ping(Bytes::new())) {
                Ok(()) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => self.dead = true,
            }
        }
    }

    fn send_value(&mut self, v: &Value) {
        self.send(v.to_string().into());
    }
}

type Pending = MidHandshake<ServerHandshake<Stream, NoCallback>>;

/// The server. Call [`Self::service`] after every [`Live::poll`].
pub struct Server {
    cfg: ServerConfig,
    listener: TcpListener,
    pending: Vec<(Pending, SocketAddr, Instant)>,
    clients: Vec<Client>,
    /// Head and health at the last service, to see what changed.
    last_head: Option<u64>,
    last_serving: Option<bool>,
    last_status: Instant,
    generation: u64,
    sequence: u64,
    /// When a failing accept was last reported.
    last_complaint: Option<Instant>,
    counts: ServerCounts,
}

/// Messages built once per service and shared by every client.
#[derive(Default)]
struct Cache<'a> {
    queues: FxHashMap<usize, crate::book::QueueIndex<'a>>,
    l2: FxHashMap<(String, usize), Option<Utf8Bytes>>,
    snapshot: FxHashMap<String, Option<Utf8Bytes>>,
    updates: FxHashMap<(String, u64), Option<Vec<Utf8Bytes>>>,
}

fn scale_of(live: &Live, coin: &str) -> Option<Scale> {
    Some(live.markets()[live.market(coin)?].1)
}

fn side_code(s: Side) -> &'static str {
    match s {
        Side::Bid => "B",
        Side::Ask => "A",
    }
}

/// `verified` and `blocksSinceVerified` at block `height`.
fn verification(live: &Live, height: u64) -> (Option<u64>, Option<u64>) {
    match live.health() {
        Health::Serving { verified } => (Some(*verified), Some(height.saturating_sub(*verified))),
        Health::Resyncing { .. } => (None, None),
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Milliseconds from block time `ts_ns` to now, 0 if it is ahead.
fn age_ms(ts_ns: u64) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    millis(now.saturating_sub(Duration::from_nanos(ts_ns)))
}

fn status_value(live: &Live) -> Value {
    let (head, ts) = live.head().unwrap_or((0, 0));
    let mut v = json!({
        "head": live.head().map(|_| head),
        "time": live.head().map(|_| ts / 1_000_000),
        "headAgeMs": live.head().map(|_| age_ms(ts)),
        "sinceLastBlockMs": live.since_last_block().map(millis),
        "markets": live.markets().iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>(),
    });
    match live.health() {
        Health::Serving { verified } => {
            v["serving"] = json!(true);
            v["verified"] = json!(verified);
            v["blocksSinceVerified"] = json!(head.saturating_sub(*verified));
        }
        Health::Resyncing { reason, need } => {
            v["serving"] = json!(false);
            v["reason"] = json!(reason);
            v["needCheckpointAtOrAfter"] = json!(need);
        }
    }
    json!({"channel": "status", "data": v})
}

fn l2_message(live: &Live, coin: &str, levels: usize) -> Option<Utf8Bytes> {
    let scale = scale_of(live, coin)?;
    let book = live.book(coin)?;
    let (head, ts) = live.head()?;
    let (verified, since) = verification(live, head);
    let mut sides = [Vec::new(), Vec::new()];
    for x in l2(book, levels) {
        sides[usize::from(x.side == Side::Ask)].push(json!({
            "px": decimal(i128::from(x.px.0), scale.px_decimals),
            "sz": decimal(i128::from(x.sz.0), scale.sz_decimals),
            "n": x.orders,
        }));
    }
    let v = json!({"channel": "l2Book", "data": {
        "coin": coin, "time": ts / 1_000_000, "levels": sides,
        "height": head, "verified": verified, "blocksSinceVerified": since,
    }});
    Some(v.to_string().into())
}

fn snapshot_message(live: &Live, coin: &str) -> Option<Utf8Bytes> {
    let scale = scale_of(live, coin)?;
    let book = live.book(coin)?;
    let (head, ts) = live.head()?;
    let (verified, since) = verification(live, head);
    // Written by hand: a large book is tens of thousands of orders.
    let mut s = String::with_capacity(64 + book.len() * 72);
    let _ = write!(
        s,
        r#"{{"channel":"l4Book","data":{{"Snapshot":{{"coin":{},"time":{},"height":{head},"verified":{},"blocksSinceVerified":{},"levels":["#,
        json!(coin),
        ts / 1_000_000,
        json!(verified),
        json!(since),
    );
    for (i, side) in [Side::Bid, Side::Ask].into_iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push('[');
        let mut first = true;
        for (px, _) in book.levels_best_first(side) {
            let p = decimal(i128::from(px.0), scale.px_decimals);
            for (oid, sz) in book.level_orders(side, px) {
                if !first {
                    s.push(',');
                }
                first = false;
                let _ = write!(
                    s,
                    r#"{{"coin":{},"side":"{}","limitPx":"{p}","sz":"{}","oid":{oid}}}"#,
                    json!(coin),
                    side_code(side),
                    decimal(i128::from(sz.0), scale.sz_decimals),
                );
            }
        }
        s.push(']');
    }
    s.push_str("]}}}");
    Some(s.into())
}

/// One `Updates` message per block after `upto` that changed `coin`'s
/// book, or `None` when the log no longer reaches back to `upto + 1`
/// (a snapshot is due).
fn update_messages(live: &Live, coin: &str, upto: u64) -> Option<Vec<Utf8Bytes>> {
    let scale = scale_of(live, coin)?;
    let (from, segments) = live.event_segments_after(coin, upto)?;
    if from > upto + 1 {
        return None;
    }
    let mut out = Vec::new();
    for block in segments
        .into_iter()
        .flat_map(|events| events.chunk_by(|x, y| x.block == y.block))
    {
        let height = block[0].block.unwrap_or(0);
        let (verified, since) = verification(live, height);
        let diffs: Vec<Value> = block
            .iter()
            .map(|e| {
                let sz = |size: crate::num::Sz| decimal(i128::from(size.0), scale.sz_decimals);
                let diff = match e.kind {
                    EventKind::Add {
                        sz: size,
                        insert_before,
                    } => match insert_before {
                        Some(o) => json!({"new": {"sz": sz(size), "insertBefore": o}}),
                        None => json!({"new": {"sz": sz(size)}}),
                    },
                    EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
                        json!({"update": {"origSz": sz(before), "newSz": sz(after)}})
                    }
                    EventKind::Remove { .. } => json!("remove"),
                };
                json!({
                    "coin": coin, "oid": e.oid, "side": side_code(e.side),
                    "px": decimal(i128::from(e.px.0), scale.px_decimals),
                    "raw_book_diff": diff,
                })
            })
            .collect();
        let v = json!({"channel": "l4Book", "data": {"Updates": {
            "coin": coin, "time": block[0].ts_ns / 1_000_000, "height": height,
            "verified": verified, "blocksSinceVerified": since,
            "order_statuses": [], "book_diffs": diffs,
        }}});
        out.push(v.to_string().into());
    }
    Some(out)
}

fn queue_value<'a>(live: &'a Live, coin: &str, oid: u64, cache: &mut Cache<'a>) -> Option<Value> {
    let book = live.book(coin)?;
    let (head, _) = live.head()?;
    let (verified, since) = verification(live, head);
    let market = live.market(coin)?;
    let scale = live.markets()[market].1;
    let mut d = json!({"coin": coin, "oid": oid, "height": head,
        "verified": verified, "blocksSinceVerified": since});
    if let Some((side, px, sz)) = book.order(oid) {
        d["resting"] = json!(true);
        d["side"] = json!(side_code(side));
        d["px"] = json!(decimal(i128::from(px.0), scale.px_decimals));
        d["sz"] = json!(decimal(i128::from(sz.0), scale.sz_decimals));
        d["ahead"] = json!(
            cache
                .queues
                .entry(market)
                .or_insert_with(|| book.queue_index())
                .ahead(oid)
                .map(|a| decimal(i128::from(a.0), scale.sz_decimals))
        );
    } else {
        d["resting"] = json!(false);
    }
    Some(d)
}

/// The part of a queue message that, when it changes, is sent again.
fn queue_key(d: &Value) -> String {
    format!("{}|{}|{}|{}", d["resting"], d["px"], d["sz"], d["ahead"])
}

fn error_value(text: &str) -> Value {
    json!({"channel": "error", "data": text})
}

impl Server {
    /// Listen on [`ServerConfig::listen`].
    ///
    /// # Errors
    ///
    /// When the address cannot be bound or the write budget is zero.
    pub fn bind(cfg: ServerConfig) -> io::Result<Self> {
        if cfg.max_buffer == 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "websocket max_buffer must be positive",
            ));
        }
        let listener = TcpListener::bind(&cfg.listen)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            cfg,
            listener,
            pending: Vec::new(),
            clients: Vec::new(),
            last_head: None,
            last_serving: None,
            last_status: Instant::now(),
            generation: 0,
            sequence: 0,
            last_complaint: None,
            counts: ServerCounts::default(),
        })
    }

    /// Poll one block at a time while any client requests block boundaries.
    /// Call [`Self::service`] after each poll, including control-only polls.
    ///
    /// # Errors
    ///
    /// Propagates [`Live::poll`] input errors.
    pub fn poll(&self, live: &mut Live) -> Result<crate::live::Progress, crate::live::LiveError> {
        if self
            .clients
            .iter()
            .any(|c| c.subs.iter().any(|s| s.topic == Topic::BlockEnd))
        {
            live.poll_single()
        } else {
            live.poll()
        }
    }

    /// The address listened on (useful with port 0).
    ///
    /// # Errors
    ///
    /// As [`TcpListener::local_addr`].
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Clients connected.
    #[must_use]
    pub fn clients(&self) -> usize {
        self.clients.len()
    }

    /// What was done so far.
    #[must_use]
    pub fn counts(&self) -> ServerCounts {
        self.counts
    }

    /// Append the server's metrics in Prometheus text form, for
    /// [`crate::monitor::Monitor::update`].
    #[allow(clippy::cast_precision_loss)] // counts shown as Prometheus floats
    pub fn metrics(&self, out: &mut String) {
        let c = self.counts;
        for (name, kind, help, v) in [
            (
                "hyperghost_clients",
                "gauge",
                "Websocket clients connected.",
                self.clients.len() as u64,
            ),
            (
                "hyperghost_clients_accepted_total",
                "counter",
                "Clients that finished the handshake.",
                c.accepted,
            ),
            (
                "hyperghost_clients_refused_total",
                "counter",
                "Connections closed at --max-clients.",
                c.refused,
            ),
            (
                "hyperghost_clients_dropped_total",
                "counter",
                "Clients disconnected for not answering or falling behind.",
                c.dropped,
            ),
            (
                "hyperghost_messages_total",
                "counter",
                "Messages queued for clients.",
                c.messages,
            ),
            (
                "hyperghost_message_bytes_total",
                "counter",
                "Bytes of those messages.",
                c.bytes,
            ),
        ] {
            crate::monitor::metric(out, name, kind, help, [(String::new(), v as f64)]);
        }
    }

    /// Accept connections, answer requests and send what changed since the
    /// last call. `notes` are those of the [`Live::poll`] just run. Returns
    /// whether any socket had work, so an idle caller can sleep.
    pub fn service(&mut self, live: &Live, notes: &[Note]) -> bool {
        let now = Instant::now();
        let mut busy = false;
        let mut cache = Cache::default();
        let head = live.head().map(|h| h.0);
        let serving = matches!(live.health(), Health::Serving { .. });
        let reseeded = notes.iter().any(|n| matches!(n, Note::Seeded { .. }));
        if serving && (reseeded || self.last_serving != Some(true)) {
            self.generation += 1;
            self.sequence = 0;
        } else if serving && head != self.last_head {
            self.sequence += 1;
        }
        let changed = Some(serving) != self.last_serving
            || notes.iter().any(|n| {
                matches!(
                    n,
                    Note::Seeded { .. }
                        | Note::Verified { .. }
                        | Note::Stopped { .. }
                        | Note::Stall { .. }
                )
            })
            || now.duration_since(self.last_status) >= self.cfg.status_every;
        if changed {
            self.last_status = now;
        }
        let status = changed.then(|| Utf8Bytes::from(status_value(live).to_string()));
        let stopped: Vec<Utf8Bytes> = notes
            .iter()
            .filter_map(|n| match n {
                Note::Stopped { reason } => Some(
                    error_value(&format!(
                        "STOPPED serving: {reason}. No book is sent until a later checkpoint \
                         matches; l4Book then starts again with a Snapshot"
                    ))
                    .to_string()
                    .into(),
                ),
                _ => None,
            })
            .collect();
        let tick = Tick {
            moved: head != self.last_head,
            serving,
            reseeded,
            status,
        };
        for c in &mut self.clients {
            // What changed, for the subscriptions held before this call.
            if c.subs.iter().any(|s| s.topic != Topic::Status) {
                for m in &stopped {
                    c.send(m.clone());
                }
            }
            let mut out = Vec::new();
            for s in &mut c.subs {
                due(s, live, &mut cache, &tick, &mut out);
            }
            // The marker is last even when subscribed before the books.
            out.extend(block_end(
                &mut c.subs,
                live,
                &tick,
                self.generation,
                self.sequence,
            ));
            for m in out {
                c.send(m);
            }
            // New requests are answered with the state as of now.
            busy |= read_requests(c, live, &mut cache, self.cfg.max_subscriptions);
            c.keep_alive(now, &self.cfg);
            match c.ws.flush() {
                Ok(()) => {}
                // The rest goes out on the next calls: a client that reads
                // slowly must not keep this loop from sleeping.
                Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => c.dead = true,
            }
            self.counts.messages += std::mem::take(&mut c.messages);
            self.counts.bytes += std::mem::take(&mut c.bytes);
            self.counts.dropped += u64::from(c.dead && c.dropped);
        }
        self.last_head = head;
        self.last_serving = Some(serving);
        let before = self.clients.len();
        self.clients.retain(|c| {
            if c.dead {
                eprintln!("server: client {} left", c.peer);
            }
            !c.dead
        });
        // Reclaim disconnected clients before testing the connection cap.
        // A new handshake gets its first request turn on the next service.
        let removed = self.clients.len() != before;
        self.accept(Instant::now()) || busy || removed
    }

    fn accept(&mut self, now: Instant) -> bool {
        // Finish or retire the previous turn's handshakes first. Only
        // still-pending connections should count against a reconnect.
        let connected = self.clients.len();
        for (mid, peer, since) in std::mem::take(&mut self.pending) {
            if now.duration_since(since) < self.cfg.handshake_timeout {
                self.handshake(Err(mid), peer, since);
            }
        }
        let mut busy = self.clients.len() != connected;
        for _ in 0..ACCEPTS_PER_TURN {
            match self.listener.accept() {
                Ok((stream, peer)) => {
                    busy = true;
                    if self.clients.len() + self.pending.len() >= self.cfg.max_clients {
                        self.counts.refused += 1;
                        eprintln!(
                            "server: refusing {peer}: {} clients already",
                            self.cfg.max_clients
                        );
                        continue;
                    }
                    if stream.set_nonblocking(true).is_err() {
                        continue;
                    }
                    let _ = stream.set_nodelay(true);
                    let stream = Stream {
                        tcp: stream,
                        left: READ_PER_TURN,
                    };
                    self.handshake(Ok(stream), peer, now);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    // Out of file descriptors, say: said once a minute.
                    if self
                        .last_complaint
                        .is_none_or(|t| now.duration_since(t) > Duration::from_secs(60))
                    {
                        self.last_complaint = Some(now);
                        eprintln!("server: accept: {e}");
                    }
                    break;
                }
            }
        }
        busy
    }

    fn handshake(&mut self, start: Result<Stream, Pending>, peer: SocketAddr, since: Instant) {
        // Tungstenite requires its batching threshold to be strictly below
        // the hard limit, including for budgets smaller than its default.
        let config = WebSocketConfig::default();
        let batch = config.write_buffer_size.min(self.cfg.max_buffer / 2);
        let config = config
            .write_buffer_size(batch)
            .max_write_buffer_size(self.cfg.max_buffer)
            .max_message_size(Some(MAX_REQUEST))
            .max_frame_size(Some(MAX_REQUEST));
        let r = match start {
            Ok(stream) => tungstenite::accept_with_config(stream, Some(config)),
            Err(mid) => mid.handshake(),
        };
        match r {
            Ok(ws) => {
                eprintln!("server: client {peer} connected");
                self.counts.accepted += 1;
                let now = Instant::now();
                self.clients.push(Client {
                    ws,
                    peer,
                    subs: Vec::new(),
                    dead: false,
                    dropped: false,
                    heard: now,
                    pinged: now,
                    unanswered: None,
                    messages: 0,
                    bytes: 0,
                });
            }
            Err(HandshakeError::Interrupted(mid)) => self.pending.push((mid, peer, since)),
            Err(HandshakeError::Failure(e)) => eprintln!("server: handshake with {peer}: {e}"),
        }
    }
}

/// What changed in one service.
struct Tick {
    moved: bool,
    serving: bool,
    reseeded: bool,
    status: Option<Utf8Bytes>,
}

fn block_end(
    subs: &mut [Sub],
    live: &Live,
    tick: &Tick,
    generation: u64,
    sequence: u64,
) -> Option<Utf8Bytes> {
    if !tick.serving {
        return None;
    }
    let sub = subs.iter_mut().find(|s| s.topic == Topic::BlockEnd)?;
    let (height, stamp) = live.head()?;
    if sub.upto == Some(height) && !tick.reseeded {
        return None;
    }
    let (_, distance) = verification(live, height);
    let reset = sub.upto.replace(height).is_none() || tick.reseeded;
    Some(
        json!({"channel":"blockEnd","data":{
            "generation":generation, "sequence":sequence,
            "height":height, "timeNs":stamp.to_string(),
            "blocksSinceVerified":distance, "reset":reset
        }})
        .to_string()
        .into(),
    )
}

/// Append to `out` what subscription `s` should be sent now.
fn due<'a>(s: &mut Sub, live: &'a Live, cache: &mut Cache<'a>, t: &Tick, out: &mut Vec<Utf8Bytes>) {
    if let Topic::Status = s.topic {
        out.extend(t.status.clone());
        return;
    }
    if !t.serving || t.reseeded {
        s.upto = None;
        s.last = None;
    }
    if !t.serving {
        return;
    }
    match &s.topic {
        Topic::Status | Topic::BlockEnd => {}
        Topic::L2 { coin, levels } => {
            if t.moved || s.last.is_none() {
                s.last = Some(String::new());
                let m = cache
                    .l2
                    .entry((coin.clone(), *levels))
                    .or_insert_with(|| l2_message(live, coin, *levels));
                out.extend(m.clone());
            }
        }
        Topic::L4 { coin } => {
            let ups = s.upto.and_then(|u| {
                cache
                    .updates
                    .entry((coin.clone(), u))
                    .or_insert_with(|| update_messages(live, coin, u))
                    .clone()
            });
            match ups {
                Some(ups) => out.extend(ups),
                None => out.extend(
                    cache
                        .snapshot
                        .entry(coin.clone())
                        .or_insert_with(|| snapshot_message(live, coin))
                        .clone(),
                ),
            }
            s.upto = live.head().map(|h| h.0);
        }
        Topic::Queue { coin, oid } => {
            // The book only changes on a new head or a reseed. A new
            // subscription or a reset above still needs its first value.
            if !t.moved && s.last.is_some() {
                return;
            }
            if let Some(d) = queue_value(live, coin, *oid, cache) {
                let key = queue_key(&d);
                if s.last.as_ref() != Some(&key) {
                    s.last = Some(key);
                    out.push(
                        json!({"channel": "orderQueue", "data": d})
                            .to_string()
                            .into(),
                    );
                }
            }
        }
    }
}

/// Answer what `c` has sent, up to its share of this turn. Returns whether
/// there was anything, so that the rest is read soon.
fn read_requests<'a>(
    c: &mut Client,
    live: &'a Live,
    cache: &mut Cache<'a>,
    max_subs: usize,
) -> bool {
    let mut busy = false;
    for _ in 0..REQUESTS_PER_TURN {
        match c.ws.read() {
            Ok(Message::Text(t)) => {
                busy = true;
                c.heard = Instant::now();
                request(c, live, cache, t.as_str(), max_subs);
            }
            Ok(Message::Close(_)) => {
                c.dead = true;
                return true;
            }
            Ok(_) => {
                busy = true;
                c.heard = Instant::now();
            }
            Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => return busy,
            Err(_) => {
                c.dead = true;
                return true;
            }
        }
    }
    busy
}

fn request<'a>(c: &mut Client, live: &'a Live, cache: &mut Cache<'a>, text: &str, max_subs: usize) {
    let Ok(req) = serde_json::from_str::<Request>(text) else {
        c.send_value(&error_value(&format!(
            "Error parsing JSON into valid websocket request: {text}"
        )));
        return;
    };
    let (Request::Subscribe { subscription: raw } | Request::Unsubscribe { subscription: raw }) =
        &req;
    let topic = match Topic::parse(raw, live) {
        Ok(t) => t,
        Err(e) => {
            c.send_value(&error_value(&format!("Invalid subscription: {raw}: {e}")));
            return;
        }
    };
    let at = c.subs.iter().position(|s| s.topic == topic);
    match (&req, at) {
        (Request::Subscribe { .. }, Some(_)) => {
            c.send_value(&error_value(&format!("Already subscribed: {raw}")));
        }
        (Request::Unsubscribe { .. }, None) => {
            c.send_value(&error_value(&format!("Already unsubscribed: {raw}")));
        }
        (Request::Unsubscribe { .. }, Some(i)) => {
            c.subs.remove(i);
            c.send_value(&json!({"channel": "subscriptionResponse",
                "data": {"method": "unsubscribe", "subscription": raw}}));
        }
        (Request::Subscribe { .. }, None) if c.subs.len() >= max_subs => {
            c.send_value(&error_value(&format!(
                "Too many subscriptions: {max_subs} is the most one connection may hold"
            )));
        }
        (Request::Subscribe { .. }, None) => {
            c.send_value(&json!({"channel": "subscriptionResponse",
                "data": {"method": "subscribe", "subscription": raw}}));
            let mut sub = Sub {
                topic,
                upto: None,
                last: None,
            };
            let serving = matches!(live.health(), Health::Serving { .. });
            let mut out = Vec::new();
            if let Health::Resyncing { reason, .. } = live.health() {
                if sub.topic != Topic::Status {
                    out.push(
                        error_value(&format!("Order book not served yet: {reason}"))
                            .to_string()
                            .into(),
                    );
                }
            }
            let tick = Tick {
                moved: false,
                serving,
                reseeded: false,
                status: Some(status_value(live).to_string().into()),
            };
            due(&mut sub, live, cache, &tick, &mut out);
            for m in out {
                c.send(m);
            }
            c.subs.push(sub);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::LiveConfig;
    use std::fs;

    #[test]
    fn idle_queue_skips_lookup_but_initial_and_reset_send() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let ck = root.join("ck");
        fs::create_dir(&ck).unwrap();
        fs::write(
            ck.join("123456.json"),
            r#"[["SOL",[[{"coin":"SOL","side":"B","limitPx":"10","sz":"1","oid":1}],[]]]]"#,
        )
        .unwrap();
        for stream in ["fills", "raw_book_diffs"] {
            let dir = root.join(format!("node_{stream}_by_block/hourly/20261216"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("19"),
                b"{\"block_time\":\"2026-12-16T19:16:31.000\",\"block_number\":123457,\"events\":[]}\n",
            )
            .unwrap();
        }
        let mut cfg = LiveConfig::new(root, &ck, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        let mut live = Live::open(cfg).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while live.book("SOL").is_none() {
            let p = live.poll().unwrap();
            assert!(
                Instant::now() < deadline,
                "{:?} {:?}",
                live.health(),
                p.notes
            );
            std::thread::yield_now();
        }

        let mut sub = Sub {
            topic: Topic::Queue {
                coin: "SOL".into(),
                oid: 1,
            },
            upto: None,
            last: None,
        };
        let mut tick = Tick {
            moved: false,
            serving: true,
            reseeded: false,
            status: None,
        };
        let mut turn = |tick: &Tick| {
            let mut cache = Cache::default();
            let mut out = vec![];
            due(&mut sub, &live, &mut cache, tick, &mut out);
            (cache.queues.len(), out.len())
        };
        assert_eq!(turn(&tick), (1, 1)); // initial request
        assert_eq!(turn(&tick), (0, 0)); // no index on an idle turn
        tick.moved = true;
        assert_eq!(turn(&tick), (1, 0)); // checked, position unchanged
        tick.moved = false;
        tick.reseeded = true;
        assert_eq!(turn(&tick), (1, 1)); // same-height reseed
        tick.reseeded = false;
        tick.serving = false;
        assert_eq!(turn(&tick), (0, 0));
        tick.serving = true;
        assert_eq!(turn(&tick), (1, 1)); // resumed without a new head
    }
}
