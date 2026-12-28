//! `/healthz` and `/metrics` of a live view: healthy only while a book is
//! served, the loop runs, and the newest block is recent.

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hyperghost::Scale;
use hyperghost::live::demo::local_time;
use hyperghost::live::{Live, LiveConfig};
use hyperghost::monitor::{Monitor, MonitorConfig};
use hyperghost::node::open;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn get(addr: SocketAddr, path: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut t = String::new();
    s.read_to_string(&mut t).unwrap();
    let code = t.split(' ').nth(1).unwrap().parse().unwrap();
    (code, t.split_once("\r\n\r\n").unwrap().1.to_owned())
}

/// The value of a metric line.
fn value(text: &str, name: &str) -> f64 {
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("no {name} in:\n{text}"))
        .parse()
        .unwrap()
}

/// Blocks `SEED + 1 ..= SEED + n` of one stream, block times moved so the
/// last is `age` ago.
fn text(kind: &str, n: u64, age: Duration) -> String {
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    )
    .unwrap();
    let last = now - u64::try_from(age.as_nanos()).unwrap();
    let mut out = String::new();
    for (i, l) in open(format!("{DIR}/sol_{}_{END}_node_{kind}.jsonl.gz", SEED + 1))
        .unwrap()
        .lines()
        .take(usize::try_from(n).unwrap())
        .enumerate()
    {
        let l = l.unwrap();
        let at = l.find("\"block_time\":\"").unwrap() + 14;
        let end = at + l[at..].find('"').unwrap();
        let t = last - (n - 1 - i as u64) * 80_000_000;
        writeln!(out, "{}{}{}", &l[..at], local_time(t), &l[end..]).unwrap();
    }
    out
}

fn view(dir: &std::path::Path, age: Duration) -> Live {
    for s in ["raw_book_diffs", "fills"] {
        let d = dir.join(format!("node_{s}_by_block/hourly/20260206"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("16"), text(s, 200, age)).unwrap();
    }
    fs::create_dir_all(dir.join("ck")).unwrap();
    Live::open(LiveConfig::new(
        dir,
        dir.join("ck"),
        &[("SOL", Scale::perp(2))],
    ))
    .unwrap()
}

fn serve_seed(dir: &std::path::Path, live: &mut Live) {
    fs::copy(
        format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"),
        dir.join(format!("ck/{SEED}.json.gz")),
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    while live.book("SOL").is_none() {
        assert!(Instant::now() < until);
        live.poll().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn monitor(max_silence: Duration) -> Monitor {
    Monitor::bind(MonitorConfig {
        listen: "127.0.0.1:0".into(),
        max_silence,
        ..MonitorConfig::default()
    })
    .unwrap()
}

#[test]
fn healthy_only_while_serving_a_recent_book() {
    let dir = tempfile::tempdir().unwrap();
    let m = monitor(Duration::from_secs(2));
    let addr = m.local_addr();
    assert_eq!(
        get(addr, "/healthz"),
        (503, "not serving: starting\n".into())
    );
    let mut live = view(dir.path(), Duration::from_secs(1));
    live.poll().unwrap();
    m.update(&live, |_| {});
    let (code, why) = get(addr, "/healthz");
    assert_eq!(code, 503);
    assert!(why.contains("waiting for a checkpoint"), "{why}");
    assert!(get(addr, "/metrics").1.contains("\nhyperghost_serving 0\n"));

    serve_seed(dir.path(), &mut live);
    std::thread::sleep(Duration::from_millis(300)); // text is rebuilt 4 times a second
    m.update(&live, |out| out.push_str("mine 7\n"));
    let (code, body) = get(addr, "/healthz");
    assert_eq!(code, 200, "{body}");
    let (code, t) = get(addr, "/metrics");
    assert_eq!(code, 200);
    for (name, v) in [
        ("hyperghost_healthy", 1.0),
        ("hyperghost_serving", 1.0),
        ("hyperghost_head_block", 1_260_150_200.0),
        ("hyperghost_verified_block", 1_260_150_000.0),
        ("hyperghost_blocks_since_verified", 200.0),
        ("hyperghost_blocks_total", 200.0),
        ("hyperghost_seeds_total", 1.0),
        ("hyperghost_stops_total", 0.0),
        ("hyperghost_stream_blocks_total{stream=\"diffs\"}", 200.0),
        (
            "hyperghost_stream_missing_blocks_total{stream=\"fills\"}",
            0.0,
        ),
        ("hyperghost_apply_seconds_bucket{le=\"+Inf\"}", 200.0),
        ("hyperghost_apply_seconds_count", 200.0),
        ("hyperghost_delivery_seconds_count", 0.0),
        ("hyperghost_write_to_delivery_seconds_count", 0.0),
        (
            "hyperghost_poll_seconds_count",
            f64::from(u32::try_from(live.stats().poll_hist.count()).unwrap()),
        ),
        ("mine", 7.0),
    ] {
        assert!((value(&t, name) - v).abs() < 1e-9, "{name}: {t}");
    }
    for (part, size) in live.memory() {
        let shown = value(&t, &format!("hyperghost_memory_bytes{{part=\"{part}\"}}"));
        let size = u32::try_from(size).unwrap();
        assert!((shown - f64::from(size)).abs() < 1e-9, "{part}: {t}");
        // Nothing that lives between two blocks is empty by now.
        assert!(size > 0, "{part}");
    }
    // Every sample line has a HELP and TYPE before it.
    for l in t.lines().filter(|l| !l.starts_with('#') && *l != "mine 7") {
        let name = l.split(['{', ' ']).next().unwrap();
        let base = ["_bucket", "_sum", "_count"]
            .iter()
            .find_map(|s| name.strip_suffix(s))
            .filter(|b| b.ends_with("_seconds"))
            .unwrap_or(name);
        assert!(t.contains(&format!("# TYPE {base} ")), "{l}");
    }
    assert_eq!(get(addr, "/other").0, 404);

    // The loop hangs: the endpoint still answers, and says so.
    std::thread::sleep(Duration::from_millis(2_200));
    let (code, why) = get(addr, "/healthz");
    assert_eq!(code, 503);
    assert!(why.contains("read loop has not run"), "{why}");
}

/// Exact but old: a node that stopped, or a reader catching up.
#[test]
fn an_old_book_is_not_healthy() {
    let dir = tempfile::tempdir().unwrap();
    let mut live = view(dir.path(), Duration::from_secs(600));
    serve_seed(dir.path(), &mut live);
    let m = monitor(Duration::from_secs(30));
    m.update(&live, |_| {});
    let (code, why) = get(m.local_addr(), "/healthz");
    assert_eq!(code, 503);
    assert!(why.contains("the newest block is 60"), "{why}");
}

/// A connection that sends nothing does not take the endpoint down.
#[test]
fn a_silent_connection_does_not_block_the_next() {
    let m = monitor(Duration::from_secs(30));
    let _silent = TcpStream::connect(m.local_addr()).unwrap();
    let t = Instant::now();
    assert_eq!(get(m.local_addr(), "/healthz").0, 503);
    assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
}
