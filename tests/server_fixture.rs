//! `hyperghost serve` (feature `server`) on the committed node fixture: a
//! websocket client rebuilds the L4 book from one `Snapshot` and the
//! per-block `Updates` alone, and ends equal to the batch replay that
//! matched the closing checkpoint. Also: `l2Book`, `status`,
//! `orderQueue`, errors, unsubscribe.
#![cfg(feature = "server")]

use std::fs::{self, OpenOptions};
use std::io::{BufRead, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hyperghost::book::Book;
use hyperghost::live::{Live, LiveConfig, Note};
use hyperghost::node::{NodeReader, open, read_checkpoint_file, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::server::{Server, ServerConfig};
use hyperghost::{Scale, Side};
use serde_json::{Value, json};
use tungstenite::Message;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn scale() -> Scale {
    Scale::perp(2)
}

fn lines(kind: &str) -> Vec<String> {
    open(format!("{DIR}/sol_{}_{END}_node_{kind}.jsonl.gz", SEED + 1))
        .unwrap()
        .lines()
        .map(Result::unwrap)
        .filter(|l| !l.trim().is_empty())
        .collect()
}

/// A node data directory written a block range at a time.
struct Writer {
    root: PathBuf,
    ck: PathBuf,
    diffs: Vec<String>,
    fills: Vec<String>,
}

impl Writer {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("hyperghost-serve-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let ck = root.join("checkpoints");
        fs::create_dir_all(&ck).unwrap();
        for s in ["raw_book_diffs", "fills"] {
            fs::create_dir_all(root.join(format!("node_{s}_by_block/hourly/20260206"))).unwrap();
        }
        Self {
            root,
            ck,
            diffs: lines("raw_book_diffs"),
            fills: lines("fills"),
        }
    }

    fn checkpoint(&self, h: u64) {
        fs::copy(
            format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
            self.ck.join(format!("sol_{h}_l4_checkpoint.json.gz")),
        )
        .unwrap();
    }

    fn write(&self, from: u64, to: u64) {
        for (stream, all) in [("raw_book_diffs", &self.diffs), ("fills", &self.fills)] {
            let mut f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(
                    self.root
                        .join(format!("node_{stream}_by_block/hourly/20260206/16")),
                )
                .unwrap();
            for b in from..=to {
                let i = usize::try_from(b - SEED - 1).unwrap();
                writeln!(f, "{}", all[i]).unwrap();
            }
        }
    }

    fn cfg(&self) -> LiveConfig {
        let mut c = LiveConfig::new(&self.root, &self.ck, &[("SOL", scale())]);
        c.stall = Duration::from_secs(60);
        c
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn batch_book_at_end() -> hyperghost::book::Snapshot {
    let base = format!("{DIR}/sol_{}_{END}", SEED + 1);
    let d = NodeReader::new("SOL", scale())
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let ck = |h: u64| {
        read_checkpoint_file(
            format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
            "SOL",
            scale(),
            Some(h),
        )
        .unwrap()
    };
    let (r, _) = verified_replay(&d, &[ck(SEED), ck(END)], ReplayConfig::default()).unwrap();
    let mut rp = r.into_replay();
    while let Some(b) = rp.step() {
        b.unwrap();
    }
    rp.book().snapshot()
}

/// What the client saw.
#[derive(Default)]
struct Seen {
    book: Option<Book>,
    snapshots: u32,
    updates: u64,
    last_height: u64,
    l2: Vec<Value>,
    status: Vec<Value>,
    queue: Vec<Value>,
    errors: Vec<String>,
    responses: Vec<Value>,
}

fn side(s: &Value) -> Side {
    if s == "B" { Side::Bid } else { Side::Ask }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

impl Seen {
    fn take(&mut self, msg: &Value) {
        let d = &msg["data"];
        match s(&msg["channel"]) {
            "l4Book" => {
                if let Some(snap) = d.get("Snapshot") {
                    let mut b = Book::default();
                    for o in snap["levels"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|l| l.as_array().unwrap())
                    {
                        b.add(
                            o["oid"].as_u64().unwrap(),
                            side(&o["side"]),
                            scale().parse_px(s(&o["limitPx"])).unwrap(),
                            scale().parse_sz(s(&o["sz"])).unwrap(),
                            None,
                        )
                        .unwrap();
                    }
                    self.book = Some(b);
                    self.snapshots += 1;
                    self.last_height = snap["height"].as_u64().unwrap();
                } else {
                    let up = &d["Updates"];
                    let height = up["height"].as_u64().unwrap();
                    assert!(
                        height > self.last_height,
                        "{height} after {}",
                        self.last_height
                    );
                    assert_eq!(
                        up["blocksSinceVerified"].as_u64().unwrap(),
                        height - up["verified"].as_u64().unwrap()
                    );
                    self.last_height = height;
                    self.updates += 1;
                    let b = self.book.as_mut().expect("Updates before a Snapshot");
                    for x in up["book_diffs"].as_array().unwrap() {
                        let oid = x["oid"].as_u64().unwrap();
                        let diff = &x["raw_book_diff"];
                        if diff == "remove" {
                            b.remove(oid).unwrap();
                        } else if let Some(n) = diff.get("new") {
                            b.add(
                                oid,
                                side(&x["side"]),
                                scale().parse_px(s(&x["px"])).unwrap(),
                                scale().parse_sz(s(&n["sz"])).unwrap(),
                                n.get("insertBefore").and_then(Value::as_u64),
                            )
                            .unwrap();
                        } else {
                            let up = &diff["update"];
                            b.fill(
                                oid,
                                scale().parse_sz(s(&up["origSz"])).unwrap(),
                                scale().parse_sz(s(&up["newSz"])).unwrap(),
                            )
                            .unwrap();
                        }
                    }
                }
            }
            "l2Book" => self.l2.push(d.clone()),
            "status" => self.status.push(d.clone()),
            "orderQueue" => self.queue.push(d.clone()),
            "error" => self.errors.push(s(d).to_owned()),
            "subscriptionResponse" => self.responses.push(d.clone()),
            c => panic!("unknown channel {c}"),
        }
    }
}

/// Connect, subscribe, and read until the status says block `END` matched
/// a checkpoint and the stream reached it.
fn client(addr: SocketAddr, oid: u64) -> Seen {
    let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
    let send = |ws: &mut tungstenite::WebSocket<_>, v: Value| {
        ws.send(Message::text(v.to_string())).unwrap();
    };
    for sub in [
        json!({"type": "status"}),
        json!({"type": "l4Book", "coin": "SOL"}),
        json!({"type": "l2Book", "coin": "SOL", "nLevels": 3}),
        json!({"type": "orderQueue", "coin": "SOL", "oid": oid}),
        json!({"type": "l2Book", "coin": "BTC"}),
        json!({"type": "l2Book", "coin": "SOL", "nSigFigs": 3}),
        json!({"type": "trades", "coin": "SOL"}),
    ] {
        send(&mut ws, json!({"method": "subscribe", "subscription": sub}));
    }
    send(
        &mut ws,
        json!({"method": "subscribe", "subscription": {"type": "l4Book", "coin": "SOL"}}),
    );
    send(&mut ws, json!({"method": "nonsense"}));
    let mut seen = Seen::default();
    let mut unsubscribed = false;
    loop {
        let Message::Text(t) = ws.read().unwrap() else {
            continue;
        };
        let m: Value = serde_json::from_str(t.as_str()).unwrap();
        seen.take(&m);
        if !unsubscribed && seen.l2.len() >= 3 {
            unsubscribed = true;
            send(
                &mut ws,
                json!({"method": "unsubscribe", "subscription": {"type": "l2Book", "coin": "SOL", "nLevels": 3}}),
            );
        }
        let done = seen.status.last().is_some_and(|st| st["verified"] == END);
        if done && seen.last_height == END {
            break;
        }
    }
    seen
}

#[test]
fn a_client_rebuilds_the_book_from_the_stream() {
    let w = Writer::new("rebuild");
    w.checkpoint(SEED);
    w.write(SEED + 1, SEED + 1_000);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        ..ServerConfig::default()
    })
    .unwrap();
    let addr = server.local_addr().unwrap();
    let mut notes: Vec<Note> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    let step = |live: &mut Live, server: &mut Server, notes: &mut Vec<Note>| {
        assert!(Instant::now() < deadline, "timed out: {notes:?}");
        let p = live.poll().unwrap();
        server.service(live, &p.notes);
        notes.extend(p.notes);
        std::thread::sleep(Duration::from_millis(1));
    };
    while live.head().is_none_or(|h| h.0 < SEED + 1_000) || live.book("SOL").is_none() {
        step(&mut live, &mut server, &mut notes);
    }
    // An order to follow: the first in the queue at the best bid.
    let book = live.book("SOL").unwrap();
    let best = book.best_bid().unwrap();
    let oid = book.level_orders(Side::Bid, best)[0].0;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(client(addr, oid)).unwrap());
    while server.clients() == 0 {
        step(&mut live, &mut server, &mut notes);
    }
    for _ in 0..20 {
        step(&mut live, &mut server, &mut notes);
    }
    for to in (SEED + 1_500..=END).step_by(500) {
        w.write(to - 499, to);
        while live.head().is_none_or(|h| h.0 < to) {
            step(&mut live, &mut server, &mut notes);
        }
    }
    w.checkpoint(END);
    let seen = loop {
        step(&mut live, &mut server, &mut notes);
        if let Ok(s) = rx.try_recv() {
            break s;
        }
    };

    // The book rebuilt from the stream is the verified batch book.
    assert_eq!(seen.book.unwrap().snapshot(), batch_book_at_end());
    assert_eq!(seen.snapshots, 1);
    // One message per block with SOL events (not every block has one).
    assert!(seen.updates > 5_000, "{}", seen.updates);
    // Status: serving at SEED on subscribe, then verified at END.
    assert_eq!(seen.status[0]["serving"], true);
    assert_eq!(seen.status[0]["verified"], SEED);
    assert_eq!(seen.status.last().unwrap()["blocksSinceVerified"], 0);
    // l2Book: 3 levels a side, every message tagged, then unsubscribed.
    assert!(seen.l2.len() >= 3);
    for l in &seen.l2 {
        assert_eq!(l["levels"][0].as_array().unwrap().len(), 3);
        assert_eq!(l["levels"][1].as_array().unwrap().len(), 3);
        assert!(l["blocksSinceVerified"].as_u64().is_some());
    }
    assert!(seen.l2.len() < 50, "unsubscribe ignored: {}", seen.l2.len());
    // orderQueue: first in line, nothing ahead, until it left the book.
    assert_eq!(seen.queue[0]["ahead"], "0");
    assert_eq!(seen.queue[0]["resting"], true);
    // Four subscribe responses and one unsubscribe; one error per bad request.
    assert_eq!(seen.responses.len(), 5, "{:?}", seen.responses);
    let errs = seen.errors.join("\n");
    for e in [
        "coin BTC is not served here",
        "nSigFigs and mantissa are not supported",
        "trades are not served",
        "Already subscribed",
        "Error parsing JSON",
    ] {
        assert!(errs.contains(e), "{e} missing from:\n{errs}");
    }
    assert_eq!(seen.errors.len(), 5, "{errs}");
    assert!(!notes.iter().any(|n| matches!(n, Note::Stopped { .. })));
}

/// A checkpoint mismatch stops serving and reseeds inside one poll, with no
/// gap in the log. The client is told, gets no update on top of the book it
/// had, and starts again from a fresh `Snapshot` once a checkpoint matches.
#[test]
fn a_stop_is_announced_and_followed_by_a_fresh_snapshot() {
    let w = Writer::new("stop");
    w.checkpoint(SEED);
    w.write(SEED + 1, SEED + 3_000);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        ..ServerConfig::default()
    })
    .unwrap();
    let addr = server.local_addr().unwrap();
    let mut notes: Vec<Note> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    let step = |live: &mut Live, server: &mut Server, notes: &mut Vec<Note>| {
        assert!(Instant::now() < deadline, "timed out: {notes:?}");
        let p = live.poll().unwrap();
        server.service(live, &p.notes);
        notes.extend(p.notes);
        std::thread::sleep(Duration::from_millis(1));
    };
    while live.head().is_none_or(|h| h.0 < SEED + 3_000) || live.book("SOL").is_none() {
        step(&mut live, &mut server, &mut notes);
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
        for sub in [
            json!({"type": "status"}),
            json!({"type": "l4Book", "coin": "SOL"}),
        ] {
            ws.send(Message::text(
                json!({"method": "subscribe", "subscription": sub}).to_string(),
            ))
            .unwrap();
        }
        let mut seen = Seen::default();
        // Every message in order, by channel, to check what came between.
        let mut order = Vec::new();
        loop {
            let Message::Text(t) = ws.read().unwrap() else {
                continue;
            };
            let m: Value = serde_json::from_str(t.as_str()).unwrap();
            order.push(match m["data"].get("Snapshot") {
                Some(_) => "snapshot".to_owned(),
                None => s(&m["channel"]).to_owned(),
            });
            seen.take(&m);
            if seen.snapshots == 2 {
                break;
            }
        }
        tx.send((seen, order)).unwrap();
    });
    while server.clients() == 0 {
        step(&mut live, &mut server, &mut notes);
    }
    for _ in 0..20 {
        step(&mut live, &mut server, &mut notes);
    }
    // The seed's book, filed as if it were the book after block SEED+2000.
    fs::copy(
        format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"),
        w.ck.join(format!("sol_{}_l4_checkpoint.json.gz", SEED + 2_000)),
    )
    .unwrap();
    while !notes.iter().any(|n| matches!(n, Note::Stopped { .. })) {
        step(&mut live, &mut server, &mut notes);
    }
    w.write(SEED + 3_001, END);
    w.checkpoint(END);
    let (seen, order) = loop {
        step(&mut live, &mut server, &mut notes);
        if let Ok(x) = rx.try_recv() {
            break x;
        }
    };
    let stop_at = order.iter().position(|c| c == "error").expect("no error");
    let second = order.iter().rposition(|c| c == "snapshot").unwrap();
    assert!(stop_at < second, "{order:?}");
    assert!(
        !order[stop_at..second].iter().any(|c| c == "l4Book"),
        "updates sent between the stop and the new snapshot: {order:?}"
    );
    assert!(
        seen.errors[0].contains("STOPPED serving"),
        "{:?}",
        seen.errors
    );
    assert!(seen.status.iter().any(|st| st["serving"] == false));
    // The new snapshot is the book at the next checkpoint that matched.
    assert_eq!(seen.last_height, END);
    assert_eq!(seen.book.unwrap().snapshot(), batch_book_at_end());
}

/// A live view serving the seed's book, with nothing being written.
fn idle_view(w: &Writer) -> Live {
    w.checkpoint(SEED);
    w.write(SEED + 1, SEED + 10);
    let mut live = Live::open(w.cfg()).unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    while live.book("SOL").is_none() {
        assert!(Instant::now() < until);
        live.poll().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    live
}

/// A reconnect ready on the turn that expires an old handshake gets that slot.
#[test]
fn expired_handshake_releases_its_place_before_accept() {
    let w = Writer::new("replace-handshake");
    let live = idle_view(&w);
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        max_clients: 1,
        handshake_timeout: Duration::from_millis(25),
        ..ServerConfig::default()
    })
    .unwrap();
    let addr = server.local_addr().unwrap();
    // A connection can take a moment to reach the listener after `connect`
    // returns, so wait for it: both must be there when `service` looks.
    let _first = std::net::TcpStream::connect(addr).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !server.service(&live, &[]) {
        assert!(Instant::now() < until, "first connection never arrived");
        std::thread::sleep(Duration::from_millis(1));
    }
    let _next = std::net::TcpStream::connect(addr).unwrap();
    std::thread::sleep(Duration::from_millis(250));
    assert!(server.service(&live, &[]));
    assert_eq!(server.counts().refused, 0);
}

/// Connections that never finish the handshake neither keep the loop from
/// sleeping nor hold a client's place for good.
#[test]
fn half_open_connections_are_closed() {
    let w = Writer::new("half-open");
    let live = idle_view(&w);
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        max_clients: 2,
        handshake_timeout: Duration::from_millis(300),
        ..ServerConfig::default()
    })
    .unwrap();
    let addr = server.local_addr().unwrap();
    let _silent = [
        std::net::TcpStream::connect(addr).unwrap(),
        std::net::TcpStream::connect(addr).unwrap(),
    ];
    std::thread::sleep(Duration::from_millis(50));
    assert!(server.service(&live, &[]), "accepting is work");
    assert!(!server.service(&live, &[]), "waiting for them is not");
    std::thread::sleep(Duration::from_millis(350));
    server.service(&live, &[]);
    // The thread hands the connection back, so it stays open until counted.
    let client = std::thread::spawn(move || tungstenite::connect(format!("ws://{addr}")));
    let until = Instant::now() + Duration::from_secs(10);
    while server.clients() == 0 {
        assert!(Instant::now() < until, "both places still taken");
        server.service(&live, &[]);
        std::thread::sleep(Duration::from_millis(1));
    }
    client.join().unwrap().unwrap();
    assert_eq!(server.counts().refused, 0);
}

/// A client whose machine is gone stops answering pings and is dropped;
/// one that reads is kept, and hears `status` though nothing changes.
#[test]
fn silent_clients_are_dropped_and_status_repeats() {
    let w = Writer::new("silent");
    let live = idle_view(&w);
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        ping_every: Duration::from_millis(50),
        client_timeout: Duration::from_millis(600),
        status_every: Duration::from_millis(100),
        max_subscriptions: 1,
        ..ServerConfig::default()
    })
    .unwrap();
    let addr = server.local_addr().unwrap();
    let status = json!({"method": "subscribe", "subscription": {"type": "status"}}).to_string();
    let book = json!({"method": "subscribe", "subscription": {"type": "l4Book", "coin": "SOL"}})
        .to_string();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut gone, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
        let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
        gone.send(Message::text(status.clone())).unwrap();
        ws.send(Message::text(status)).unwrap();
        ws.send(Message::text(book)).unwrap();
        let mut seen = Seen::default();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1_500) {
            if let Message::Text(m) = ws.read().unwrap() {
                seen.take(&serde_json::from_str(m.as_str()).unwrap());
            }
        }
        tx.send(seen).unwrap();
        drop(gone);
    });
    let until = Instant::now() + Duration::from_secs(20);
    let mut most = 0;
    let seen = loop {
        assert!(Instant::now() < until);
        server.service(&live, &[]);
        most = most.max(server.clients());
        if let Ok(s) = rx.try_recv() {
            break s;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(most, 2);
    assert_eq!(server.counts().dropped, 1);
    assert!(seen.status.len() >= 10, "{}", seen.status.len());
    let last = seen.status.last().unwrap();
    assert_eq!(last["serving"], true);
    assert!(last["headAgeMs"].as_u64().is_some(), "{last}");
    assert!(
        last["sinceLastBlockMs"].as_u64().unwrap() >= 1_000,
        "{last}"
    );
    assert!(seen.errors[0].contains("Too many subscriptions"));
    let mut text = String::new();
    server.metrics(&mut text);
    assert!(
        text.contains("\nhyperghost_clients_dropped_total 1\n"),
        "{text}"
    );
}

/// Embedded users can give the server less than tungstenite's default
/// 128 KiB batching threshold. A small status message should still fit.
#[test]
fn small_write_budget_still_serves_status() {
    let w = Writer::new("small-write-budget");
    let live = idle_view(&w);
    let cfg = ServerConfig {
        listen: "127.0.0.1:0".into(),
        max_buffer: 4096,
        ..ServerConfig::default()
    };
    let mut server = Server::bind(cfg).unwrap();
    let addr = server.local_addr().unwrap();
    let reader = std::thread::spawn(move || {
        let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
        let m = json!({"method":"subscribe","subscription":{"type":"status"}});
        ws.send(Message::text(m.to_string())).unwrap();
        for channel in ["subscriptionResponse", "status"] {
            let msg = ws.read().unwrap();
            let reply: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            assert_eq!(reply["channel"], channel);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !reader.is_finished() {
        assert!(Instant::now() < deadline);
        server.service(&live, &[]);
        std::thread::sleep(Duration::from_millis(1));
    }
    reader.join().unwrap();
    assert_eq!(server.counts().dropped, 0);
    assert!(matches!(
        Server::bind(ServerConfig {
            listen: "127.0.0.1:0".into(),
            max_buffer: 0,
            ..ServerConfig::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput
    ));
}

/// A client that stops reading is dropped once it is `max_buffer` behind,
/// long before it would be for silence.
#[test]
fn a_client_that_stops_reading_is_dropped() {
    let w = Writer::new("slow");
    let mut live = idle_view(&w);
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        max_buffer: 1 << 20,
        ..ServerConfig::default()
    })
    .unwrap();
    let addr = server.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    let client = std::thread::spawn(move || {
        let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
        for sub in [
            json!({"type": "l4Book", "coin": "SOL"}),
            json!({"type": "l2Book", "coin": "SOL", "nLevels": 100}),
        ] {
            let m = json!({"method": "subscribe", "subscription": sub}).to_string();
            ws.send(Message::text(m)).unwrap();
        }
        rx.recv().unwrap();
    });
    let until = Instant::now() + Duration::from_secs(20);
    while server.counts().messages < 4 {
        assert!(Instant::now() < until);
        server.service(&live, &[]);
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut at = SEED + 10;
    while server.counts().dropped == 0 {
        assert!(at < END, "still connected after {:?}", server.counts());
        w.write(at + 1, at + 10);
        at += 10;
        while live.head().unwrap().0 < at {
            let p = live.poll().unwrap();
            server.service(&live, &p.notes);
        }
    }
    assert_eq!(server.clients(), 0);
    tx.send(()).unwrap();
    client.join().unwrap();
}

/// The loop is held up for longer than the client timeout (a compressed
/// hour being checked): a client that is there and answers is kept.
#[test]
fn clients_are_not_blamed_for_a_pause_of_the_server() {
    let w = Writer::new("pause");
    let live = idle_view(&w);
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        ping_every: Duration::from_millis(200),
        client_timeout: Duration::from_millis(1_000),
        ..ServerConfig::default()
    })
    .unwrap();
    let addr = server.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
        // Reading answers the pings.
        while ws.read().is_ok() {}
    });
    let until = Instant::now() + Duration::from_secs(10);
    while server.clients() == 0 {
        assert!(Instant::now() < until);
        server.service(&live, &[]);
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(1_500));
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(1_500) {
        server.service(&live, &[]);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!((server.clients(), server.counts().dropped), (1, 0));
}

/// One client that never stops sending, in each of the ways a websocket
/// allows, does not keep the loop from its other work: `service` returns
/// and another client still gets its messages.
#[test]
fn a_client_that_never_stops_sending_does_not_hold_up_the_loop() {
    // Client frames are masked; a zero mask leaves the payload as it is.
    let frame = |head: u8, payload: &[u8]| {
        let mut f = vec![
            head,
            0x80 | u8::try_from(payload.len()).unwrap(),
            0,
            0,
            0,
            0,
        ];
        f.extend_from_slice(payload);
        f
    };
    let subscribe = br#"{"method":"subscribe","subscription":{"type":"status"}}"#;
    for (name, first, again) in [
        ("pongs", Vec::new(), frame(0x8a, b"")),
        ("pings", Vec::new(), frame(0x89, b"")),
        ("bad requests", Vec::new(), frame(0x81, b"x")),
        ("requests", Vec::new(), frame(0x81, subscribe)),
        // One message that never ends, in pieces of no bytes: the
        // websocket library reads on without returning.
        ("empty pieces", frame(0x01, b"x"), frame(0x00, b"")),
    ] {
        // The loop runs on its own thread, so that a loop that hangs fails
        // the test instead of hanging it.
        let (bound, address) = mpsc::channel();
        let (turn, turns) = mpsc::channel();
        std::thread::spawn(move || {
            let w = Writer::new(&format!("flood {name}").replace(' ', "-"));
            let live = idle_view(&w);
            let mut server = Server::bind(ServerConfig {
                listen: "127.0.0.1:0".into(),
                status_every: Duration::from_millis(20),
                ..ServerConfig::default()
            })
            .unwrap();
            bound.send(server.local_addr().unwrap()).unwrap();
            loop {
                server.service(&live, &[]);
                if turn.send(server.clients()).is_err() {
                    break;
                }
            }
        });
        let addr = address.recv().unwrap();
        let (seen, heard) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
            let m = json!({"method": "subscribe", "subscription": {"type": "status"}});
            ws.send(Message::text(m.to_string())).unwrap();
            while ws.read().is_ok() {
                if seen.send(()).is_err() {
                    break;
                }
            }
        });
        for _ in 0..2 {
            let (first, again) = (first.clone(), again.repeat(10_000));
            std::thread::spawn(move || {
                let (ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
                let tungstenite::stream::MaybeTlsStream::Plain(tcp) = ws.get_ref() else {
                    unreachable!()
                };
                let mut tcp = tcp.try_clone().unwrap();
                let mut back = tcp.try_clone().unwrap();
                std::thread::spawn(move || std::io::copy(&mut back, &mut std::io::sink()));
                tcp.write_all(&first).unwrap();
                while tcp.write_all(&again).is_ok() {}
            });
        }
        let patience = Duration::from_secs(5);
        while turns.recv_timeout(patience).expect(name) < 3 {}
        while heard.try_recv().is_ok() {}
        for _ in 0..20 {
            heard.recv_timeout(patience).expect(name);
        }
        while let Ok(n) = turns.try_recv() {
            assert_eq!(n, 3, "{name}: a client is gone");
        }
        turns.recv_timeout(patience).expect(name);
    }
}

#[test]
fn block_end_follows_all_updates_even_for_quiet_blocks() {
    let w = Writer::new("markers");
    w.checkpoint(SEED);
    w.write(SEED + 1, SEED + 10);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        ..ServerConfig::default()
    })
    .unwrap();
    let addr = server.local_addr().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let step = |server: &mut Server, live: &mut Live| {
        assert!(Instant::now() < deadline);
        let polls = live.stats().poll_hist.count();
        let p = server.poll(live).unwrap();
        assert_eq!(live.stats().poll_hist.count(), polls + 1);
        server.service(live, &p.notes);
        std::thread::sleep(Duration::from_millis(1));
    };
    while live.head().map(|h| h.0) != Some(SEED + 10) || live.book("SOL").is_none() {
        step(&mut server, &mut live);
    }
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).unwrap();
        for sub in [
            json!({"type":"l4Book","coin":"SOL"}),
            json!({"type":"blockEnd"}),
            json!({"type":"l2Book","coin":"SOL","nLevels":1}),
        ] {
            ws.send(Message::text(
                json!({"method":"subscribe","subscription":sub}).to_string(),
            ))
            .unwrap();
        }
        let mut markers = Vec::new();
        let mut last_l2 = None;
        let mut last_l4 = 0;
        let mut quiet = 0;
        while markers.len() < 201 {
            let Message::Text(text) = ws.read().unwrap() else {
                continue;
            };
            let msg: Value = serde_json::from_str(&text).unwrap();
            let data = &msg["data"];
            match s(&msg["channel"]) {
                "l4Book" => {
                    last_l4 = data.get("Snapshot").unwrap_or(&data["Updates"])["height"]
                        .as_u64()
                        .unwrap();
                    assert!(last_l4 >= SEED + 10 + markers.len() as u64);
                }
                "l2Book" => {
                    last_l2 = data["height"].as_u64();
                    if markers.len() == 1 && last_l2 == Some(SEED + 10) {
                        tx.send(()).unwrap();
                    }
                }
                "blockEnd" => {
                    let h = SEED + 10 + markers.len() as u64;
                    assert_eq!(data["height"], h);
                    assert_eq!(data["reset"], markers.is_empty());
                    assert!(s(&data["timeNs"]).parse::<u64>().unwrap() > 0);
                    if !markers.is_empty() {
                        assert_eq!(last_l2, Some(h));
                        if last_l4 < h {
                            quiet += 1;
                        }
                    } else if last_l2.is_some() {
                        tx.send(()).unwrap();
                    }
                    markers.push((
                        data["generation"].as_u64().unwrap(),
                        data["sequence"].as_u64().unwrap(),
                    ));
                }
                "subscriptionResponse" => (),
                _ => panic!("{msg}"),
            }
        }
        assert!(quiet > 0 && quiet < 200);
        assert!(markers.windows(2).all(|w| w[1] == (w[0].0, w[0].1 + 1)));
    });
    while rx.try_recv().is_err() && !reader.is_finished() {
        step(&mut server, &mut live);
    }
    w.write(SEED + 11, SEED + 210);
    while !reader.is_finished() {
        step(&mut server, &mut live);
    }
    reader.join().unwrap();
}

#[cfg(unix)]
mod native {
    use super::*;
    use hyperghost::native::{Frame, Publisher, Reader};
    use std::os::unix::net::UnixStream;

    fn sample(height: u64) -> Frame {
        Frame {
            coin: "SOL".into(),
            revision: 9,
            height,
            bids: vec![(100, 2, 1)],
            asks: vec![(101, 4, 2)],
            fills: vec![(u64::MAX, true, 101, 3)],
            ..Frame::default()
        }
    }
    fn wire(f: &Frame) -> Vec<u8> {
        let mut buf = vec![];
        f.encode(&mut buf).unwrap();
        buf
    }

    #[test]
    fn ladders_must_be_best_first_with_one_row_per_price() {
        use hyperghost::native::InlineReader;

        for bid in [true, false] {
            let mut f = sample(1);
            f.bids.push((99, 1, 1));
            f.asks.push((102, 1, 1));
            let good = wire(&f);
            assert_eq!(InlineReader::default().read(&good).unwrap(), &f);
            let start = 56 + f.coin.len() + if bid { 0 } else { 40 };
            for px in if bid { [100_i64, 101] } else { [101_i64, 100] } {
                let mut invalid = good.clone();
                invalid[start + 20..start + 28].copy_from_slice(&px.to_le_bytes());
                assert!(InlineReader::default().read(&invalid).is_err());
                assert!(Reader::new(&invalid[..]).read().is_err());
                let side = if bid { &mut f.bids } else { &mut f.asks };
                side[1].0 = px;
                assert!(f.encode(&mut vec![]).is_err());
            }
        }
    }

    #[test]
    fn inline_reader_requires_one_complete_contiguous_packet() {
        use hyperghost::native::InlineReader;
        let mut reader = InlineReader::default();
        for h in 1..=3 {
            assert_eq!(reader.read(&wire(&sample(h))).unwrap(), &sample(h));
        }
        let next = wire(&sample(4));
        let mut changed = sample(4);
        changed.revision += 1;
        let mut corrupt = next.clone();
        corrupt[4] ^= 1;
        for packet in [wire(&sample(5)), wire(&changed), corrupt, next.repeat(2)] {
            let mut r = InlineReader::default();
            r.read(&wire(&sample(3))).unwrap();
            assert!(r.read(&packet).is_err());
            assert!(r.read(&next).is_err());
        }
        for end in 0..next.len() {
            let mut r = InlineReader::default();
            assert!(r.read(&next[..end]).is_err());
            assert!(r.read(&next).is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn serve_rejects_invalid_cpu_placement_before_binding() {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("feed");
        for (pair, reason) in [("0", "needs writer,reader"), ("0,0", "distinct CPUs")] {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_hyperghost"))
                .arg("serve")
                .arg(root.path())
                .arg("--checkpoints")
                .arg(root.path())
                .args(["--market", "SOL=2", "--native-socket"])
                .arg(&socket)
                .args([
                    "--native-revision",
                    "1",
                    "--native-cpus",
                    pair,
                    "--for",
                    "1",
                ])
                .output()
                .unwrap();
            assert!(!output.status.success());
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(error.contains(reason), "{error}");
            assert!(!socket.exists());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn helpers_inherit_only_background_cpus_and_caller_recovers() {
        use hyperghost::native::linux::with_background_cpus;
        use rustix::thread::{CpuSet, sched_getaffinity};
        let mask = || sched_getaffinity(None).unwrap();
        let original = mask();
        let cpus: Vec<_> = (0..CpuSet::MAX_CPU)
            .filter(|&i| original.is_set(i))
            .collect();
        let writer = cpus[0];
        assert!(with_background_cpus(writer, writer, || panic!()).is_err());
        assert!(with_background_cpus(writer, CpuSet::MAX_CPU, || panic!()).is_err());
        assert_eq!(mask(), original);
        let Some(&reader) = cpus.get(1) else { return };
        let mut pair = CpuSet::new();
        pair.set(writer);
        pair.set(reader);
        std::thread::spawn(move || {
            rustix::thread::sched_setaffinity(None, &pair).unwrap();
            assert!(with_background_cpus(writer, reader, || panic!()).is_err());
            assert_eq!(mask(), pair);
        })
        .join()
        .unwrap();
        if cpus.len() > 2 {
            let worker = with_background_cpus(writer, reader, || std::thread::spawn(mask)).unwrap();
            assert_eq!(mask(), original);
            let mut expected = original;
            expected.unset(writer);
            expected.unset(reader);
            assert_eq!(worker.join().unwrap(), expected);
            let result = std::panic::catch_unwind(|| {
                let _ = with_background_cpus(writer, reader, || panic!("init"));
            });
            assert!(result.is_err());
            assert_eq!(mask(), original);
        }
    }

    #[test]
    fn buffered_reader_reuses_prefetched_frames_and_fails_closed() {
        use std::cell::Cell;
        use std::io::{self, Read};
        struct Counted<'a> {
            data: &'a [u8],
            calls: &'a Cell<usize>,
            chunk: usize,
        }
        impl Read for Counted<'_> {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                self.calls.set(self.calls.get() + 1);
                let n = self.chunk.min(out.len());
                self.data.read(&mut out[..n])
            }
        }
        let calls = Cell::new(0);
        let stream = [wire(&sample(1)), wire(&sample(2)), wire(&sample(4))].concat();
        let mut reader = Reader::buffered(Counted {
            data: &stream,
            calls: &calls,
            chunk: 8192,
        });
        assert_eq!(reader.read().unwrap(), &sample(1));
        assert_eq!(reader.read().unwrap(), &sample(2));
        assert!(reader.read().is_err());
        assert!(reader.read().is_err());
        assert_eq!(calls.get(), 1);
        let mut big = sample(2);
        big.fills.resize(512, (7, false, 98, 42));
        let mut bytes = [wire(&sample(1)), wire(&big), wire(&sample(3))].concat();
        bytes.pop();
        for chunk in [1, 3, 8192] {
            let mut reader = Reader::buffered(Counted {
                data: &bytes,
                calls: &calls,
                chunk,
            });
            assert_eq!(reader.read().unwrap(), &sample(1));
            assert_eq!(reader.read().unwrap(), &big);
            assert_eq!(
                reader.read().unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
            assert!(reader.read().is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn burst_poll_preserves_blocking_mode_timeout_and_terminal_eof() {
        use hyperghost::native::linux::BurstInput;
        use std::io::ErrorKind;
        let (tx, rx) = UnixStream::pair().unwrap();
        assert!(BurstInput::new(rx, Duration::from_millis(2)).is_err());
        drop(tx);
        for budget in [Duration::ZERO, Duration::from_micros(50)] {
            let (mut tx, rx) = UnixStream::pair().unwrap();
            rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let alias = rx.try_clone().unwrap();
            let mut reader = Reader::buffered(BurstInput::new(rx, budget).unwrap());
            tx.write_all(&wire(&sample(1))).unwrap();
            assert_eq!(reader.read().unwrap(), &sample(1));
            // Wait past the polling budget, then finish a split frame.
            let sender = std::thread::spawn(move || {
                let bytes = wire(&sample(2));
                tx.write_all(&bytes[..2]).unwrap();
                std::thread::sleep(Duration::from_millis(5));
                tx.write_all(&bytes[2..]).unwrap();
                tx.write_all(&wire(&sample(3))[..11]).unwrap();
            });
            assert_eq!(reader.read().unwrap(), &sample(2));
            sender.join().unwrap();
            assert_eq!(reader.read().unwrap_err().kind(), ErrorKind::UnexpectedEof);
            assert!(reader.read().is_err());
            assert_eq!(alias.read_timeout().unwrap(), Some(Duration::from_secs(2)));
        }
        let (_tx, rx) = UnixStream::pair().unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        let mut reader = Reader::buffered(BurstInput::new(rx, Duration::from_micros(10)).unwrap());
        assert!(matches!(
            reader.read().unwrap_err().kind(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut
        ));
        assert!(reader.read().is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn placement_only_narrows_the_worker_mask() {
        use hyperghost::native::linux::pin_current_thread;
        use rustix::thread::{CpuSet, sched_getaffinity};
        let original = sched_getaffinity(None).unwrap();
        assert!(pin_current_thread(CpuSet::MAX_CPU).is_err());
        std::thread::spawn(move || {
            let cpu = (0..CpuSet::MAX_CPU).find(|&i| original.is_set(i)).unwrap();
            pin_current_thread(cpu).unwrap();
            let mask = sched_getaffinity(None).unwrap();
            assert_eq!(mask.count(), 1);
            assert!(mask.is_set(cpu));
            assert!(pin_current_thread((cpu + 1) % CpuSet::MAX_CPU).is_err());
        })
        .join()
        .unwrap();
        assert_eq!(sched_getaffinity(None).unwrap(), original);
    }

    #[test]
    fn every_truncation_is_a_terminal_gap() {
        let bytes = wire(&sample(1));
        for i in 0..bytes.len() {
            let mut r = Reader::new(&bytes[..i]);
            assert!(r.read().is_err());
            assert!(r.read().is_err());
        }
        for offset in [3, 7, 51, 55, bytes.len() - 17] {
            let mut bad = bytes.clone();
            bad[offset] = 255;
            bad.extend(&bytes);
            let mut r = Reader::new(bad.as_slice());
            assert!(r.read().is_err());
            assert!(r.read().is_err());
        }
        for next in [
            sample(1),
            sample(3),
            Frame {
                revision: 10,
                ..sample(2)
            },
            Frame {
                coin: "ETH".into(),
                ..sample(2)
            },
            Frame {
                sz_decimals: 3,
                ..sample(2)
            },
        ] {
            let both = [bytes.clone(), wire(&next)].concat();
            let mut r = Reader::new(both.as_slice());
            assert_eq!(r.read().unwrap(), &sample(1));
            assert!(r.read().is_err());
        }
    }

    // CI must actually bind a pathname. Local sandboxes may forbid AF_UNIX
    // creation while still allowing connected pairs.
    fn restricted(e: &std::io::Error) -> bool {
        e.kind() == std::io::ErrorKind::PermissionDenied
            && std::env::var_os("GITHUB_ACTIONS").is_none()
    }

    /// A `serve` process, killed and reaped when dropped.
    struct ServerProcess(std::process::Child);
    impl Drop for ServerProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn filesystem_serve_rebinds_after_crash_and_operator_cleanup() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feed");
        match Publisher::bind(&dir.path().join("probe"), 1, 1024) {
            Err(e) if restricted(&e) => {
                eprintln!("filesystem Unix sockets denied locally");
                return;
            }
            result => drop(result.unwrap()),
        }
        for revision in [1, 2, 3] {
            let writer = Writer::new("native-rebind");
            let extra = if revision == 3 {
                vec!["--native-only", "--listen", "invalid-address"]
            } else {
                vec![]
            };
            writer.checkpoint(SEED);
            let mut process = ServerProcess(
                Command::new(env!("CARGO_BIN_EXE_hyperghost"))
                    .arg("serve")
                    .arg(&writer.root)
                    .arg("--checkpoints")
                    .arg(&writer.ck)
                    .args([
                        "--market",
                        "SOL=2",
                        "--listen",
                        "127.0.0.1:0",
                        "--native-socket",
                    ])
                    .arg(&path)
                    .arg("--native-revision")
                    .arg(revision.to_string())
                    .args(extra)
                    .args(["--for", "60"])
                    .spawn()
                    .unwrap(),
            );
            let deadline = Instant::now() + Duration::from_secs(20);
            let socket = loop {
                assert!(
                    process.0.try_wait().unwrap().is_none(),
                    "serve exited before connect"
                );
                match UnixStream::connect(&path) {
                    Ok(s) => break s,
                    Err(e)
                        if Instant::now() < deadline
                            && matches!(
                                e.kind(),
                                std::io::ErrorKind::NotFound
                                    | std::io::ErrorKind::ConnectionRefused
                            ) =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("connect: {e}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(15)))
                .unwrap();
            assert!(Publisher::bind(&path, 1, 1024).is_err());
            let mut reader = Reader::new(socket);
            writer.write(SEED + 1, SEED + 3);
            for height in SEED + 1..=SEED + 3 {
                let frame = reader.read().unwrap();
                assert_eq!((frame.height, frame.revision), (height, revision));
                assert_eq!(frame.coin, "SOL");
            }
            drop(process);
            assert_eq!(
                reader.read().unwrap_err().kind(),
                std::io::ErrorKind::UnexpectedEof
            );
            // Never replace a stale path on bind. The owner has reaped the
            // old process and can now remove its socket in this private dir.
            assert!(Publisher::bind(&path, 1, 1024).is_err());
            fs::remove_file(&path).unwrap();
        }
    }

    /// A listener that fails between two blocks ends `serve` with exit 1,
    /// a failure a restart may cure, as it does when it fails while a block
    /// is sent. It used to exit 2 with the help, the code of a command
    /// line that can't work, which the documented unit never restarts.
    /// Here clients use up the server's file descriptors, so an accept
    /// fails.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_native_listener_failure_between_blocks_exits_1() {
        use std::io::Read as _;
        use std::process::{Command, Stdio};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feed");
        match Publisher::bind(&dir.path().join("probe"), 1, 1024) {
            Err(e) if restricted(&e) => {
                eprintln!("filesystem Unix sockets denied locally");
                return;
            }
            result => drop(result.unwrap()),
        }
        let writer = Writer::new("native-fds");
        writer.checkpoint(SEED);
        // 64 descriptors: about a dozen for the server itself, the rest
        // for clients, of which it would take 256.
        let mut process = ServerProcess(
            Command::new("sh")
                .args(["-c", r#"ulimit -n 64 && exec "$0" "$@""#])
                .arg(env!("CARGO_BIN_EXE_hyperghost"))
                .arg("serve")
                .arg(&writer.root)
                .arg("--checkpoints")
                .arg(&writer.ck)
                .args([
                    "--market",
                    "SOL=2",
                    "--listen",
                    "127.0.0.1:0",
                    "--native-socket",
                ])
                .arg(&path)
                .args(["--native-revision", "1", "--for", "60"])
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        let socket = loop {
            assert!(
                process.0.try_wait().unwrap().is_none(),
                "serve exited before connect"
            );
            match UnixStream::connect(&path) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("connect: {e}"),
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        // Serving: between blocks it accepts on every turn.
        let mut reader = Reader::new(socket);
        writer.write(SEED + 1, SEED + 3);
        for height in SEED + 1..=SEED + 3 {
            assert_eq!(reader.read().unwrap().height, height);
        }
        let mut clients = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = process.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "serve still runs with {} clients",
                clients.len()
            );
            if clients.len() < 200 {
                clients.extend(UnixStream::connect(&path));
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        let mut said = String::new();
        let mut stderr = process.0.stderr.take().unwrap();
        stderr.read_to_string(&mut said).unwrap();
        assert_eq!(status.code(), Some(1), "{said}");
        assert!(said.contains("Too many open files"), "{said}");
    }

    /// One look at the threads of a `serve` process other than its first,
    /// `main`: whether the checkpoint comparison is among them, allowed the
    /// `background` CPUs only. Panics when a thread has worked while allowed
    /// any other CPU.
    #[cfg(target_os = "linux")]
    fn comparison_in_background(main: i32, background: &rustix::thread::CpuSet) -> bool {
        use rustix::thread::{CpuSet, Pid, sched_getaffinity};
        let mut seen = false;
        for task in fs::read_dir(format!("/proc/{main}/task"))
            .unwrap()
            .flatten()
        {
            let id: i32 = task.file_name().to_str().unwrap().parse().unwrap();
            if id == main {
                continue;
            }
            // Nanoseconds the thread has run, where the kernel keeps
            // count. Read them first: see below. A thread may end between
            // these reads.
            let ns = fs::read_to_string(task.path().join("schedstat"))
                .ok()
                .and_then(|s| s.split(' ').next()?.parse::<u64>().ok())
                .unwrap_or(0);
            let (Ok(name), Some(Ok(allowed))) = (
                fs::read_to_string(task.path().join("comm")),
                Pid::from_raw(id).map(|t| sched_getaffinity(Some(t))),
            ) else {
                continue;
            };
            if allowed == *background {
                seen |= name.starts_with("checkpoint-veri");
                continue;
            }
            // A new thread has its creator's CPUs until it first runs. A
            // millisecond of work is far more than it needs to move.
            let on: Vec<_> = (0..CpuSet::MAX_CPU)
                .filter(|&c| allowed.is_set(c))
                .collect();
            assert!(
                ns < 1_000_000,
                "{} worked {} us allowed on CPUs {on:?}",
                name.trim(),
                ns / 1000
            );
        }
        seen
    }

    /// `serve --native-cpus` keeps its helper threads off the publisher's
    /// and the reader's CPUs for the whole run, not only at the start. The
    /// threads that read a checkpoint and compare the book with it start
    /// later, from the thread already pinned to the publisher's CPU, and
    /// used to inherit that one CPU.
    #[cfg(target_os = "linux")]
    #[test]
    fn helpers_started_later_stay_off_the_feed_cpus() {
        use rustix::thread::{CpuSet, Pid, sched_getaffinity};
        use std::process::Command;
        let original = sched_getaffinity(None).unwrap();
        let cpus: Vec<_> = (0..CpuSet::MAX_CPU)
            .filter(|&i| original.is_set(i))
            .collect();
        let [publisher, reader, _, ..] = cpus[..] else {
            eprintln!("fewer than three CPUs allowed");
            return;
        };
        let mut background = original;
        background.unset(publisher);
        background.unset(reader);
        let mut pinned = CpuSet::new();
        pinned.set(publisher);
        let dir = tempfile::tempdir().unwrap();
        match Publisher::bind(&dir.path().join("probe"), 1, 1024) {
            Err(e) if restricted(&e) => {
                eprintln!("filesystem Unix sockets denied locally");
                return;
            }
            result => drop(result.unwrap()),
        }
        // The comparison lasts some 20 ms. Should no look catch it, run
        // again.
        for attempt in 0..3 {
            let path = dir.path().join(format!("feed{attempt}"));
            let log = dir.path().join(format!("log{attempt}"));
            let writer = Writer::new("native-helpers");
            writer.checkpoint(SEED);
            let mut process = ServerProcess(
                Command::new(env!("CARGO_BIN_EXE_hyperghost"))
                    .arg("serve")
                    .arg(&writer.root)
                    .arg("--checkpoints")
                    .arg(&writer.ck)
                    .args([
                        "--market",
                        "SOL=2",
                        "--listen",
                        "127.0.0.1:0",
                        "--native-socket",
                    ])
                    .arg(&path)
                    .args(["--native-revision", "1", "--native-cpus"])
                    .arg(format!("{publisher},{reader}"))
                    .args(["--for", "120"])
                    .stderr(fs::File::create(&log).unwrap())
                    .spawn()
                    .unwrap(),
            );
            let main = i32::try_from(process.0.id()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut fed = false;
            loop {
                assert!(
                    process.0.try_wait().unwrap().is_none(),
                    "serve exited early"
                );
                assert!(Instant::now() < deadline, "no checkpoint comparison");
                // The socket exists once the caller is pinned. Then the
                // whole recording and its closing checkpoint: one long
                // comparison.
                if !fed && path.exists() {
                    assert_eq!(sched_getaffinity(Pid::from_raw(main)).unwrap(), pinned);
                    writer.write(SEED + 1, END);
                    writer.checkpoint(END);
                    fed = true;
                }
                if comparison_in_background(main, &background) {
                    return;
                }
                if fs::read_to_string(&log)
                    .unwrap()
                    .contains("book matches checkpoint")
                {
                    break;
                }
                std::thread::sleep(Duration::from_micros(200));
            }
        }
        panic!("never caught the comparison off the feed CPUs");
    }

    #[test]
    fn idle_reader_can_reconnect_at_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("idle.sock");
        let mut publisher = match Publisher::bind(&path, 1, 4096) {
            Err(e) if restricted(&e) => return,
            result => result.unwrap(),
        };
        let first = UnixStream::connect(&path).unwrap();
        publisher.service_idle().unwrap();
        drop(first);
        let replacement = UnixStream::connect(&path).unwrap();
        replacement
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        publisher.service_idle().unwrap();
        publisher.service(Some(&sample(1))).unwrap();
        assert_eq!(Reader::new(replacement).read().unwrap(), &sample(1));
    }

    #[test]
    fn stalled_peer_isolated_and_restart_requires_new_reader() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feed");
        let (mut p, bound) = match Publisher::bind(&path, 2, 1024) {
            Ok(p) => {
                assert!(Publisher::bind(&path, 2, 1024).is_err());
                (p, true)
            }
            Err(e) if restricted(&e) => {
                eprintln!("filesystem sockets denied, testing connected Unix streams");
                (Publisher::new(2, 1024), false)
            }
            Err(e) => panic!("{e}"),
        };
        let connect = |p: &mut Publisher| {
            let s = if bound {
                UnixStream::connect(&path).unwrap()
            } else {
                let (tx, rx) = UnixStream::pair().unwrap();
                p.attach(tx).unwrap();
                rx
            };
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            Reader::new(s)
        };
        let mut slow = connect(&mut p);
        p.service(None).unwrap();
        let mut fast = connect(&mut p);
        let mut f = sample(1);
        f.fills.resize(128, (1, false, 10, 1));
        for h in 1..=4096 {
            f.height = h;
            p.service(Some(&f)).unwrap();
            assert_eq!(fast.read().unwrap(), &f);
        }
        let mut count = 0;
        loop {
            match slow.read() {
                Ok(_) => count += 1,
                Err(e) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof);
                    break;
                }
            }
        }
        assert!(count < 4096);
        p.reset();
        assert!(fast.read().is_err());
        let mut fresh = connect(&mut p);
        p.service(Some(&sample(9000))).unwrap();
        assert_eq!(fresh.read().unwrap(), &sample(9000));
        let (mut tx, rx) = UnixStream::pair().unwrap();
        tx.write_all(&wire(&sample(9001))[..60]).unwrap();
        drop(tx);
        assert!(Reader::new(rx).read().is_err());
    }

    #[test]
    fn mismatched_maker_stops_before_the_conflicting_block() {
        let mut writer = Writer::new("maker-conflict");
        let mut live = idle_view(&writer);
        let index = writer
            .fills
            .iter()
            .position(|line| line.contains(r#""crossed":false"#))
            .unwrap();
        let height = SEED + 1 + index as u64;
        assert!(height > SEED + 10);
        let mut raw: Value = serde_json::from_str(&writer.fills[index]).unwrap();
        let maker = raw["events"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row[1]["crossed"] == false)
            .unwrap();
        maker[1]["px"] = json!("1.0");
        writer.fills[index] = raw.to_string();
        writer.write(SEED + 11, height);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            assert!(Instant::now() < deadline);
            let (progress, block) = live.poll_block().unwrap();
            assert!(block.is_none_or(|b| b.height < height));
            if progress
                .notes
                .iter()
                .any(|n| matches!(n,Note::Stopped{reason} if reason.contains("maker fills")))
            {
                assert!(live.book("SOL").is_none());
                break;
            }
        }
    }

    #[test]
    fn oversized_frame_closes_every_peer_and_clears_old_encoded_data() {
        let mut publisher = Publisher::new(2, 1024);
        let (tx, rx) = UnixStream::pair().unwrap();
        publisher.attach(tx).unwrap();
        let (other, second) = UnixStream::pair().unwrap();
        publisher.attach(other).unwrap();
        // Darwin can return EINVAL for SO_RCVTIMEO after peer shutdown.
        for socket in [&rx, &second] {
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
        }
        let mut huge = sample(2);
        huge.fills.resize(42000, (1, true, 99, 1));
        let mut out = wire(&sample(1));
        assert!(huge.encode(&mut out).is_err());
        assert_eq!(out.len(), 0);
        assert!(publisher.service(Some(&huge)).is_err());
        for socket in [rx, second] {
            assert_eq!(
                Reader::new(socket).read().unwrap_err().kind(),
                std::io::ErrorKind::UnexpectedEof
            );
        }
    }

    #[test]
    fn invalid_metadata_or_quantity_poisons_the_interval() {
        let first = Frame {
            verified: 8,
            ts_ns: 90,
            ..sample(10)
        };
        let next = Frame {
            ts_ns: 90,
            verified: 9,
            ..sample(11)
        };
        let mut zero = wire(&next);
        let lots = zero.len() - 8;
        zero[lots..].fill(0);
        let mut future = wire(&next);
        future[32..40].copy_from_slice(&12u64.to_le_bytes());
        for bad in [
            zero,
            future,
            wire(&Frame {
                ts_ns: 89,
                ..next.clone()
            }),
            wire(&Frame {
                verified: 7,
                ..next.clone()
            }),
        ] {
            let input = [wire(&first), bad, wire(&next)].concat();
            let mut reader = Reader::new(input.as_slice());
            assert_eq!(reader.read().unwrap(), &first);
            assert!(reader.read().is_err());
            assert!(reader.read().is_err());
        }
    }

    #[test]
    fn repeated_maker_final_fill_and_recovery_after_bad_block() {
        use hyperghost::{
            Class, Event, EventKind, Px, RemoveReason, Sz,
            live::{BlockMarket, LiveBlock},
        };
        let book = Book::with_capacity(16, 4);
        let event = |seq, kind| Event {
            block: Some(10),
            ts_ns: 123,
            oid: 42,
            seq,
            side: Side::Ask,
            px: Px(99),
            class: Class::Taker,
            kind,
        };
        let events = [
            event(
                1,
                EventKind::Fill {
                    before: Sz(10),
                    after: Sz(7),
                },
            ),
            event(
                2,
                EventKind::Resize {
                    before: Sz(7),
                    after: Sz(5),
                },
            ),
            event(
                3,
                EventKind::Fill {
                    before: Sz(5),
                    after: Sz(0),
                },
            ),
            event(
                4,
                EventKind::Remove {
                    reason: RemoveReason::Fill,
                },
            ),
        ];
        let mut block = LiveBlock {
            height: 10,
            ts_ns: 123,
            verified: 8,
            markets: vec![BlockMarket {
                coin: "SOL",
                scale: scale(),
                book: &book,
                events: &events,
            }],
        };
        let mut publisher = Publisher::new(1, 1024);
        let (tx, rx) = UnixStream::pair().unwrap();
        publisher.attach(tx).unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut reader = Reader::new(rx);
        let mut scratch = Frame::default();
        publisher.publish(&block, 1, &mut scratch).unwrap();
        assert_eq!(
            reader.read().unwrap().fills,
            [(42, true, 99, 3), (42, true, 99, 5)]
        );
        let bad = [event(
            5,
            EventKind::Fill {
                before: Sz(1),
                after: Sz(2),
            },
        )];
        block.markets[0].events = &bad;
        assert!(publisher.publish(&block, 1, &mut scratch).is_err());
        assert_eq!(
            reader.read().unwrap_err().kind(),
            std::io::ErrorKind::UnexpectedEof
        );
        block.height = 12;
        block.markets[0].events = &events;
        assert!(scratch.capture(&block, 1).is_err());
        block.markets[0].events = &[];
        let (tx, rx) = UnixStream::pair().unwrap();
        publisher.attach(tx).unwrap();
        publisher.publish(&block, 1, &mut scratch).unwrap();
        let mut fresh = Reader::new(rx);
        let recovered = fresh.read().unwrap();
        assert_eq!(recovered.height, 12);
        assert_eq!(recovered.fills.len(), 0);
    }

    fn raw_makers(line: &str) -> Vec<(u64, bool, i64, u64)> {
        let data: Value = serde_json::from_str(line).unwrap();
        data["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| &pair[1])
            .filter(|row| row["crossed"] == false && row["coin"] == "SOL")
            .map(|row| {
                (
                    row["oid"].as_u64().unwrap(),
                    row["side"] == "A",
                    scale().parse_px(row["px"].as_str().unwrap()).unwrap().0,
                    scale().parse_sz(row["sz"].as_str().unwrap()).unwrap().0,
                )
            })
            .collect()
    }

    #[test]
    fn live_frames_match_reference_levels_and_maker_order() {
        use tungstenite::{WebSocket, protocol::Role};
        let writer = Writer::new("binary");
        writer.checkpoint(SEED);
        writer.write(SEED + 1, SEED + 1000);
        let mut live = Live::open(writer.cfg()).unwrap();
        let mut frame = Frame::default();
        let (tx, rx) = UnixStream::pair().unwrap();
        let mut publisher = Publisher::new(1, 1 << 20);
        publisher.attach(tx).unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut reader = Reader::new(rx);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let mut ws = WebSocket::from_raw_socket(server, Role::Server, None);
        let mut reference = WebSocket::from_raw_socket(client, Role::Client, None);
        let mut fills = 0;
        let deadline = Instant::now() + Duration::from_secs(30);
        for h in SEED + 1..=SEED + 1000 {
            loop {
                assert!(Instant::now() < deadline);
                let (_, Some(block)) = live.poll_block().unwrap() else {
                    continue;
                };
                publisher.publish(&block, 1, &mut frame).unwrap();
                assert_eq!(frame.height, h);
                ws.send(Message::text(serde_json::to_string(&frame).unwrap()))
                    .unwrap();
                let got = reader.read().unwrap();
                let text = reference.read().unwrap();
                assert_eq!(
                    got,
                    &serde_json::from_str::<Frame>(text.to_text().unwrap()).unwrap()
                );
                let market = &block.markets[0];
                assert!(
                    got.bids
                        .iter()
                        .chain(&got.asks)
                        .copied()
                        .eq(hyperghost::snapshot::l2(market.book, 20)
                            .iter()
                            .map(|l| (l.px.0, l.sz.0, l.orders)))
                );
                let index = usize::try_from(h - SEED - 1).unwrap();
                assert_eq!(got.fills, raw_makers(&writer.fills[index]), "height {h}");
                fills += got.fills.len();
                break;
            }
        }
        assert!(fills > 0);
    }
}
