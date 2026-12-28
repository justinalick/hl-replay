//! `hyperghost serve` latency: node write to a websocket client holding the
//! block. Runs `Live` and the server in this process, with one `l4Book`
//! client on loopback in a thread, the way `hyperghost serve` runs them.
//!
//! ```text
//! cargo run --release --features server --example serve_latency -- [--blocks 3000]
//! cargo run --release --features server --example serve_latency -- \
//!     <node data dir> --checkpoints <dir> --market SOL=2 --for 600
//! ```
//!
//! With no data directory it plays the SOL node fixture as a fake node
//! (`live::demo::Demo`) at the recorded pace. Per block with an `Updates`
//! message: node write to book (the line's `local_time` to the book holding
//! it, as `hyperghost live --for` reports), book to client (the book holding
//! it to the client having parsed its message), and their sum. Only blocks
//! read while the node was writing them count, and only polls where every
//! block applied has a write-to-book figure, so each sum pairs the two
//! halves of the same block.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hyperghost::Scale;
use hyperghost::live::demo::Demo;
use hyperghost::live::{Live, LiveConfig, Stats};
use hyperghost::server::{Server, ServerConfig};
use tungstenite::Message;

struct Args {
    trace: bool,
    root: Option<PathBuf>,
    checkpoints: Option<PathBuf>,
    market: (String, Scale),
    blocks: u64,
    secs: u64,
}

fn args() -> Args {
    let mut opts = Args {
        trace: false,
        root: None,
        checkpoints: None,
        market: ("SOL".into(), Scale::perp(2)),
        blocks: 3_000,
        secs: 600,
    };
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut it = argv.iter();
    while let Some(x) = it.next() {
        let mut next = || it.next().expect("option needs a value").clone();
        match x.as_str() {
            "--checkpoints" => opts.checkpoints = Some(next().into()),
            "--market" => {
                let m = next();
                let (c, n) = m.split_once('=').expect("--market COIN=szDecimals");
                opts.market = (c.into(), Scale::perp(n.parse().expect("szDecimals")));
            }
            "--trace" => opts.trace = true,
            "--blocks" => opts.blocks = next().parse().expect("--blocks"),
            "--for" => opts.secs = next().parse().expect("--for"),
            s => opts.root = Some(s.into()),
        }
    }
    opts
}

/// p50 and p99 in microseconds, and the count.
#[allow(clippy::cast_precision_loss)] // durations far below 2^52 ns
fn line(name: &str, v: &[u64]) -> String {
    let q = |p| Stats::quantile(v, p).map_or(f64::NAN, |x| x as f64 / 1e3);
    format!(
        "{name}: p50 {:.0} us, p99 {:.0} us ({} blocks)",
        q(0.5),
        q(0.99),
        v.len()
    )
}

/// Per block, in ns: node write to book, book to client, and the sum.
#[derive(Default)]
struct Samples {
    to_book: Vec<u64>,
    to_client: Vec<u64>,
    total: Vec<u64>,
}

/// Pair each message the client parsed with when its block was applied.
fn drain(
    rx: &mpsc::Receiver<(u64, Instant)>,
    pending: &mut HashMap<u64, (u64, Instant)>,
    out: &mut Samples,
) {
    for (h, got) in rx.try_iter() {
        if let Some((ns, applied)) = pending.remove(&h) {
            let hop = u64::try_from(got.saturating_duration_since(applied).as_nanos())
                .unwrap_or(u64::MAX);
            out.to_book.push(ns);
            out.to_client.push(hop);
            out.total.push(ns + hop);
        }
    }
}

fn config(a: &Args, coin: &str) -> (LiveConfig, Option<Demo>) {
    if let Some(root) = &a.root {
        let ck = a.checkpoints.as_ref().expect("--checkpoints");
        (LiveConfig::new(root, ck, &[(coin, a.market.1)]), None)
    } else {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/node");
        let d = Demo::start(&fixture, 1.0).expect("demo");
        (d.config(&[(coin, a.market.1)]), Some(d))
    }
}

fn main() {
    let a = args();
    let coin = a.market.0.clone();
    let (mut cfg, demo) = config(&a, &coin);
    cfg.info_server = None;
    let mut live = Live::open(cfg).expect("open");
    let mut server = Server::bind(ServerConfig {
        listen: "127.0.0.1:0".into(),
        ..ServerConfig::default()
    })
    .expect("bind");
    let addr = server.local_addr().expect("addr");

    if a.trace {
        assert!(demo.is_none(), "trace expects a driven node directory");
        trace(&mut live, &mut server, &coin, a.secs);
        return;
    }

    // The client: the height of each Updates message and when it was parsed.
    let (tx, rx) = mpsc::channel::<(u64, Instant)>();
    let sub_coin = coin.clone();
    std::thread::spawn(move || {
        let (mut ws, _) = tungstenite::connect(format!("ws://{addr}")).expect("connect");
        let sub = serde_json::json!({"method": "subscribe",
            "subscription": {"type": "l4Book", "coin": sub_coin}});
        ws.send(Message::text(sub.to_string())).expect("send");
        while let Ok(m) = ws.read() {
            let Message::Text(t) = m else { continue };
            let v: serde_json::Value = serde_json::from_str(t.as_str()).expect("json");
            if let Some(h) = v["data"]["Updates"]["height"].as_u64() {
                if tx.send((h, Instant::now())).is_err() {
                    return;
                }
            }
        }
    });

    let until = Instant::now()
        + match &demo {
            Some(_) => Duration::from_secs(a.blocks / 5 + 60),
            None => Duration::from_secs(a.secs),
        };
    let stop_at = demo.as_ref().map(|d| d.blocks().0 + a.blocks);
    // Per block: write to book (ns) and when the book pending it.
    let mut pending: HashMap<u64, (u64, Instant)> = HashMap::new();
    let mut samples = Samples::default();
    let mut last = live.head().map_or(0, |h| h.0);
    while Instant::now() < until && stop_at.is_none_or(|s| last < s) {
        let before = live.stats().latency_ns.len();
        let p = live.poll().expect("poll");
        let applied = Instant::now();
        for n in &p.notes {
            eprintln!("{n}");
        }
        let tip = live.head().map_or(0, |h| h.0);
        let fresh = &live.stats().latency_ns[before..];
        if tip > last && fresh.len() as u64 == tip - last {
            for (i, &ns) in fresh.iter().enumerate() {
                pending.insert(last + 1 + i as u64, (ns, applied));
            }
        }
        last = tip;
        let busy = server.service(&live, &p.notes);
        drain(&rx, &mut pending, &mut samples);
        pending.retain(|&h, _| h + 1_000 > tip);
        if p.blocks == 0 && p.notes.is_empty() && !busy {
            live.wait(Duration::from_millis(2));
        }
    }
    // Let the last messages arrive.
    std::thread::sleep(Duration::from_millis(50));
    drain(&rx, &mut pending, &mut samples);
    println!(
        "{coin}, {}, {}",
        if demo.is_some() {
            "fake node (SOL fixture at the recorded pace)"
        } else {
            "node"
        },
        if live.watching() {
            "watching the files"
        } else {
            "polling"
        }
    );
    println!("{}", line("node write to book", &samples.to_book));
    println!("{}", line("book to client", &samples.to_client));
    println!("{}", line("node write to client", &samples.total));
    if let Some(mut d) = demo {
        let _ = d.stop();
    }
}

/// Single-host benchmark driver for `scripts/decision_trace.py`. Map one
/// monotonic origin to UTC, preserving the width of the calibration bracket.
fn trace(live: &mut Live, server: &mut Server, coin: &str, seconds: u64) {
    use std::time::{SystemTime, UNIX_EPOCH};
    let origin = Instant::now();
    let utc = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let uncertainty = origin.elapsed().as_nanos();
    println!(
        "{} {utc} {uncertainty}",
        server.local_addr().unwrap().port()
    );
    while origin.elapsed() < Duration::from_secs(seconds) {
        let (p, block) = live.poll_block().expect("trace poll");
        let delivered = block.map(|b| b.height);
        if let Some(h) = delivered {
            let (height, receipt, applied) = live.last_apply_span().unwrap();
            assert_eq!(height, h, "trace cannot attribute a buffered reset");
            let book = live.book(coin).expect("serving");
            let decoded = origin.elapsed().as_nanos();
            let valid = matches!((book.best_bid(),book.best_ask()), (Some(b),Some(a)) if b < a);
            let decision = origin.elapsed().as_nanos();
            println!(
                "{h} {} {} {decoded} {decision} {valid}",
                (receipt - origin).as_nanos(),
                (applied - origin).as_nanos()
            );
        }
        let busy = server.service(live, &p.notes);
        if !busy && p.blocks == 0 && p.notes.is_empty() {
            live.wait(Duration::from_millis(1));
        }
    }
}
