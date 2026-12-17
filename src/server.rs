//! A websocket server for the books of a [`Live`] view (feature `server`,
//! `hl-replay serve`). Protocol: `docs/server.md`.
//!
//! The wire format follows Hyperliquid's `order_book_server` where the data
//! allows: the same `{"method": "subscribe", "subscription": {...}}`
//! requests, the same `{"channel", "data"}` envelope, and the same `l2Book`
//! and `l4Book` (`Snapshot`, then `Updates` with `book_diffs` per block)
//! shapes. It sends no user addresses and no order statuses, and every
//! book message says how far it is from the last matched checkpoint
//! (`verified`, `blocksSinceVerified`). Two channels are added: `status`
//! (serving or not, and why) and `orderQueue` (size ahead of one order).
//!
//! One thread does everything: [`Server::service`] runs after each
//! [`Live::poll`] on non-blocking sockets, so no lock is ever taken and the
//! book is read only between polls. A client that falls more than
//! [`ServerConfig::max_buffer`] bytes behind is disconnected.

use std::fmt::Write as _;
use std::io::{self, ErrorKind};
use std::net::{SocketAddr, TcpListener, TcpStream};

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::handshake::MidHandshake;
use tungstenite::handshake::server::{NoCallback, ServerHandshake};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{HandshakeError, Message, Utf8Bytes, WebSocket};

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
    /// Bytes queued for one client before it is disconnected.
    pub max_buffer: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8000".into(),
            max_clients: 256,
            max_buffer: 64 << 20,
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
    ws: WebSocket<TcpStream>,
    peer: SocketAddr,
    subs: Vec<Sub>,
    dead: bool,
}

impl Client {
    fn send(&mut self, text: Utf8Bytes) {
        if self.dead {
            return;
        }
        match self.ws.write(Message::Text(text)) {
            Ok(()) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => {
                eprintln!("server: dropping client {}: {e}", self.peer);
                self.dead = true;
            }
        }
    }

    fn send_value(&mut self, v: &Value) {
        self.send(v.to_string().into());
    }
}

type Pending = MidHandshake<ServerHandshake<TcpStream, NoCallback>>;

/// The server. Call [`Self::service`] after every [`Live::poll`].
pub struct Server {
    cfg: ServerConfig,
    listener: TcpListener,
    pending: Vec<(Pending, SocketAddr)>,
    clients: Vec<Client>,
    /// Head and health at the last service, to see what changed.
    last_head: Option<u64>,
    last_serving: Option<bool>,
}

/// Messages built once per service and shared by every client.
#[derive(Default)]
struct Cache {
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

fn status_value(live: &Live) -> Value {
    let (head, ts) = live.head().unwrap_or((0, 0));
    let mut v = json!({
        "head": live.head().map(|_| head),
        "time": live.head().map(|_| ts / 1_000_000),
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
    let (from, events) = live.events_after(coin, upto)?;
    if from > upto + 1 {
        return None;
    }
    let mut out = Vec::new();
    for block in events.chunk_by(|x, y| x.block == y.block) {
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

fn queue_value(live: &Live, coin: &str, oid: u64) -> Option<Value> {
    let book = live.book(coin)?;
    let (head, _) = live.head()?;
    let (verified, since) = verification(live, head);
    let scale = scale_of(live, coin)?;
    let mut d = json!({"coin": coin, "oid": oid, "height": head,
        "verified": verified, "blocksSinceVerified": since});
    if let Some((side, px, sz)) = book.order(oid) {
        d["resting"] = json!(true);
        d["side"] = json!(side_code(side));
        d["px"] = json!(decimal(i128::from(px.0), scale.px_decimals));
        d["sz"] = json!(decimal(i128::from(sz.0), scale.sz_decimals));
        d["ahead"] = json!(
            book.queue_ahead(oid)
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
    /// When the address cannot be bound.
    pub fn bind(cfg: ServerConfig) -> io::Result<Self> {
        let listener = TcpListener::bind(&cfg.listen)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            cfg,
            listener,
            pending: Vec::new(),
            clients: Vec::new(),
            last_head: None,
            last_serving: None,
        })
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

    /// Accept connections, answer requests and send what changed since the
    /// last call. `notes` are those of the [`Live::poll`] just run. Returns
    /// whether any socket had work, so an idle caller can sleep.
    pub fn service(&mut self, live: &Live, notes: &[Note]) -> bool {
        let mut busy = self.accept();
        let mut cache = Cache::default();
        let head = live.head().map(|h| h.0);
        let serving = matches!(live.health(), Health::Serving { .. });
        let reseeded = notes.iter().any(|n| matches!(n, Note::Seeded { .. }));
        let changed = Some(serving) != self.last_serving
            || notes.iter().any(|n| {
                matches!(
                    n,
                    Note::Seeded { .. } | Note::Verified { .. } | Note::Stopped { .. }
                )
            });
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
            for m in out {
                c.send(m);
            }
            // New requests are answered with the state as of now.
            busy |= read_requests(c, live, &mut cache);
            match c.ws.flush() {
                Ok(()) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => busy = true,
                Err(_) => c.dead = true,
            }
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
        busy || self.clients.len() != before
    }

    fn accept(&mut self) -> bool {
        let mut busy = false;
        loop {
            match self.listener.accept() {
                Ok((stream, peer)) => {
                    busy = true;
                    if self.clients.len() + self.pending.len() >= self.cfg.max_clients {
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
                    self.handshake(Ok(stream), peer);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    eprintln!("server: accept: {e}");
                    break;
                }
            }
        }
        for (mid, peer) in std::mem::take(&mut self.pending) {
            busy = true;
            self.handshake(Err(mid), peer);
        }
        busy
    }

    fn handshake(&mut self, start: Result<TcpStream, Pending>, peer: SocketAddr) {
        let config = WebSocketConfig::default().max_write_buffer_size(self.cfg.max_buffer);
        let r = match start {
            Ok(stream) => tungstenite::accept_with_config(stream, Some(config)),
            Err(mid) => mid.handshake(),
        };
        match r {
            Ok(ws) => {
                eprintln!("server: client {peer} connected");
                self.clients.push(Client {
                    ws,
                    peer,
                    subs: Vec::new(),
                    dead: false,
                });
            }
            Err(HandshakeError::Interrupted(mid)) => self.pending.push((mid, peer)),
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

/// Append to `out` what subscription `s` should be sent now.
fn due(s: &mut Sub, live: &Live, cache: &mut Cache, t: &Tick, out: &mut Vec<Utf8Bytes>) {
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
        Topic::Status => {}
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
            if let Some(d) = queue_value(live, coin, *oid) {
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

fn read_requests(c: &mut Client, live: &Live, cache: &mut Cache) -> bool {
    let mut busy = false;
    loop {
        match c.ws.read() {
            Ok(Message::Text(t)) => {
                busy = true;
                request(c, live, cache, t.as_str());
            }
            Ok(Message::Close(_)) => {
                c.dead = true;
                return true;
            }
            Ok(_) => busy = true,
            Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => return busy,
            Err(_) => {
                c.dead = true;
                return true;
            }
        }
    }
}

fn request(c: &mut Client, live: &Live, cache: &mut Cache, text: &str) {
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
