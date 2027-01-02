//! Live mode left running for weeks: what a node, an operator's cron jobs
//! and restarts do to it. Each test but `kept_snapshots_stay_kept`
//! failed before the change it came with.

use std::fs::{self, OpenOptions};
use std::io::{BufRead, Read as _, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use hyperghost::Scale;
use hyperghost::live::{Health, Live, LiveConfig, Note};
use hyperghost::node::open;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;
const STREAMS: [&str; 2] = ["raw_book_diffs", "fills"];

fn lines(kind: &str) -> Vec<String> {
    open(format!("{DIR}/sol_{}_{END}_node_{kind}.jsonl.gz", SEED + 1))
        .unwrap()
        .lines()
        .map(Result::unwrap)
        .collect()
}

fn checkpoint_json(h: u64) -> String {
    let mut s = String::new();
    open(format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"))
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    s
}

/// A node data directory being written.
struct Node {
    dir: tempfile::TempDir,
    diffs: Vec<String>,
    fills: Vec<String>,
}

impl Node {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("checkpoints")).unwrap();
        let n = Self {
            dir,
            diffs: lines("raw_book_diffs"),
            fills: lines("fills"),
        };
        for s in STREAMS {
            fs::create_dir_all(n.hour(s, "16").parent().unwrap()).unwrap();
        }
        n
    }

    fn ck(&self) -> PathBuf {
        self.dir.path().join("checkpoints")
    }

    fn hour(&self, stream: &str, name: &str) -> PathBuf {
        self.dir
            .path()
            .join(format!("node_{stream}_by_block/hourly/20260206/{name}"))
    }

    fn text(&self, stream: &str, from: u64, to: u64) -> String {
        let all = if stream == "fills" {
            &self.fills
        } else {
            &self.diffs
        };
        let i = |b: u64| usize::try_from(b - SEED - 1).unwrap();
        all[i(from)..=i(to)]
            .iter()
            .flat_map(|l| [l, "\n"])
            .collect()
    }

    fn write(&self, stream: &str, hour: &str, from: u64, to: u64) {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.hour(stream, hour))
            .unwrap()
            .write_all(self.text(stream, from, to).as_bytes())
            .unwrap();
    }

    fn write_both(&self, hour: &str, from: u64, to: u64) {
        for s in STREAMS {
            self.write(s, hour, from, to);
        }
    }

    fn file_seed(&self) {
        fs::write(
            self.ck().join(format!("{SEED}.json")),
            checkpoint_json(SEED),
        )
        .unwrap();
    }

    fn cfg(&self) -> LiveConfig {
        let mut c = LiveConfig::new(self.dir.path(), self.ck(), &[("SOL", Scale::perp(2))]);
        c.stall = Duration::from_secs(60);
        c
    }
}

fn poll_until(live: &mut Live, notes: &mut Vec<Note>, done: impl Fn(&Live, &[Note]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(40);
    while !done(live, notes) {
        assert!(
            Instant::now() < deadline,
            "timed out at {:?} {:?}: {notes:?}",
            live.head(),
            live.health()
        );
        notes.extend(live.poll().unwrap().notes);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn age(p: &Path, by: Duration) {
    fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(SystemTime::now() - by)
        .unwrap();
}

/// An info server that always answers with the checkpoint at the height
/// `at` holds, and counts the requests.
fn info_server(at: Arc<AtomicU64>, asked: Arc<AtomicU64>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let mut s = s.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.ends_with(b"}") {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0);
                req.extend_from_slice(&buf[..n]);
            }
            let req = String::from_utf8(req).unwrap();
            let body: serde_json::Value =
                serde_json::from_str(&req[req.find("\r\n\r\n").unwrap() + 4..]).unwrap();
            let h = at.load(Ordering::SeqCst);
            fs::write(
                body["outPath"].as_str().unwrap(),
                format!("[{h}, {}]", checkpoint_json(h)),
            )
            .unwrap();
            asked.fetch_add(1, Ordering::SeqCst);
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nnull")
                .unwrap();
        }
    });
    addr
}

/// The node stops writing fills for hours while diffs go on: the diffs
/// wait on disk, not in memory, and the book is right once fills resume.
#[test]
fn a_stream_that_stops_does_not_fill_memory() {
    let n = Node::new();
    n.file_seed();
    n.write_both("16", SEED + 1, SEED + 100);
    let mut cfg = n.cfg();
    cfg.max_read_ahead = 1 << 20;
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    n.write("raw_book_diffs", "16", SEED + 101, END);
    let waiting = fs::metadata(n.hour("raw_book_diffs", "16")).unwrap().len();
    assert!(waiting > 10 << 20, "{waiting}");
    for _ in 0..50 {
        notes.extend(live.poll().unwrap().notes);
        std::thread::sleep(Duration::from_millis(2));
    }
    // At most the limit plus one 4 MB read.
    for (stream, bytes) in live.read_ahead() {
        assert!(bytes <= 5 << 20, "{stream} holds {bytes} bytes");
    }
    n.write("fills", "16", SEED + 101, END);
    fs::write(n.ck().join(format!("{END}.json")), checkpoint_json(END)).unwrap();
    poll_until(&mut live, &mut notes, |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
    assert_eq!(live.counts().stopped, 0, "{notes:?}");
    assert!(live.read_ahead().all(|(_, b)| b == 0));
}

/// `compute-l4-snapshots` takes seconds to write a file: one seen half
/// written is read again when it is whole.
#[test]
fn a_checkpoint_seen_half_written_is_read_again() {
    let n = Node::new();
    n.file_seed();
    n.write_both("16", SEED + 1, END);
    let whole = checkpoint_json(END);
    let p = n.ck().join(format!("{END}.json"));
    let mut live = Live::open(n.cfg()).unwrap();
    let mut notes = Vec::new();
    poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
    fs::write(&p, &whole[..whole.len() / 2]).unwrap();
    poll_until(&mut live, &mut notes, |l, _| {
        l.counts().bad_checkpoints == 1
    });
    fs::write(&p, &whole).unwrap();
    poll_until(&mut live, &mut notes, |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
    assert_eq!(live.counts().bad_checkpoints, 1, "{notes:?}");
}

/// A cron job compresses the hour just finished while live mode is still
/// at its end: the half-written copy is not the next hour.
#[test]
fn a_compressed_copy_of_the_open_hour_is_not_read() {
    let n = Node::new();
    n.file_seed();
    n.write_both("16", SEED + 1, SEED + 100);
    let mut live = Live::open(n.cfg()).unwrap();
    let mut notes = Vec::new();
    poll_until(&mut live, &mut notes, |l, _| {
        l.head().is_some_and(|h| h.0 == SEED + 100) && l.book("SOL").is_some()
    });
    for s in STREAMS {
        fs::write(n.hour(s, "16.gz"), b"\x1f\x8b\x08 not finished").unwrap();
    }
    std::thread::sleep(Duration::from_millis(60));
    notes.extend(live.poll().unwrap().notes);
    n.write_both("17", SEED + 101, SEED + 200);
    poll_until(&mut live, &mut notes, |l, _| {
        l.head().is_some_and(|h| h.0 == SEED + 200)
    });
    // And a restart with both copies there reads the whole one.
    let mut live = Live::open(n.cfg()).unwrap();
    poll_until(&mut live, &mut notes, |l, _| {
        l.head().is_some_and(|h| h.0 == SEED + 200) && l.book("SOL").is_some()
    });
    assert!(
        !notes
            .iter()
            .any(|n| matches!(n, Note::Repeat { .. } | Note::Stopped { .. })),
        "{notes:?}"
    );
}

/// Serving stops on a gap: the info server is asked at once, not when the
/// next snapshot is due (or two minutes after the last).
#[test]
fn a_stop_asks_the_info_server_at_once() {
    let n = Node::new();
    n.write_both("16", SEED + 1, SEED + 100);
    let (at, asked) = (Arc::new(AtomicU64::new(SEED)), Arc::new(AtomicU64::new(0)));
    let mut cfg = n.cfg();
    cfg.info_server = Some(info_server(Arc::clone(&at), Arc::clone(&asked)));
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    at.store(END, Ordering::SeqCst);
    // Blocks 101 to 199 never come.
    n.write_both("16", SEED + 200, END);
    let t = Instant::now();
    poll_until(&mut live, &mut notes, |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    assert_eq!(live.counts().stopped, 1);
}

/// The info server's answer to a stop is a file cut short: it is asked
/// again in seconds, not at the next interval.
#[test]
fn a_snapshot_cut_short_is_asked_for_again() {
    let n = Node::new();
    n.write_both("16", SEED + 1, SEED + 100);
    let (at, asked) = (Arc::new(AtomicU64::new(SEED)), Arc::new(AtomicU64::new(0)));
    let mut cfg = n.cfg();
    // The info server gets the real path; the directory was given by another.
    #[cfg(unix)]
    {
        let link = n.dir.path().join("link");
        std::os::unix::fs::symlink(n.ck(), &link).unwrap();
        cfg.checkpoints = link;
    }
    cfg.info_server = Some(info_server(Arc::clone(&at), Arc::clone(&asked)));
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    // The file is whole when the server answers and cut before it is read.
    let p = n.ck().join(format!("{SEED}.l4_snapshot.json"));
    let whole = fs::read_to_string(&p).unwrap();
    fs::write(&p, &whole[..whole.len() / 2]).unwrap();
    poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
    assert_eq!(live.counts().bad_checkpoints, 1, "{notes:?}");
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

/// A restart soon after a match does not take another snapshot of hundreds
/// of megabytes, so a crash loop can't fill the disk; and what an earlier
/// run left is deleted once a later checkpoint has matched.
#[test]
fn restarts_do_not_leave_snapshots_behind() {
    let n = Node::new();
    n.write_both("16", SEED + 1, SEED + 100);
    let (at, asked) = (Arc::new(AtomicU64::new(SEED)), Arc::new(AtomicU64::new(0)));
    let mut cfg = n.cfg();
    cfg.info_server = Some(info_server(Arc::clone(&at), Arc::clone(&asked)));
    let mut notes = Vec::new();
    for _ in 0..5 {
        // Dropped without warning, as a killed process is.
        let mut live = Live::open(cfg.clone()).unwrap();
        poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
        for _ in 0..20 {
            notes.extend(live.poll().unwrap().notes);
        }
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1, "{notes:?}");
    let left = n.ck().join(format!("{SEED}.l4_snapshot.json"));
    let mine = n.ck().join(format!("{}.l4_snapshot.json", SEED - 1));
    fs::write(&mine, "not listed: the user's own file").unwrap();
    let request = n.ck().join("info_l4_snapshot.1.json.tmp");
    fs::write(&request, "killed while asking").unwrap();
    for p in [&left, &mine, &request] {
        age(p, Duration::from_secs(7_200));
    }
    let mut live = Live::open(cfg).unwrap();
    assert!(!request.exists());
    assert!(left.exists());
    n.write_both("16", SEED + 101, END);
    fs::write(n.ck().join(format!("{END}.json")), checkpoint_json(END)).unwrap();
    poll_until(&mut live, &mut notes, |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
    assert!(!left.exists(), "an abandoned snapshot was kept");
    assert!(mine.exists(), "the user's file was deleted");
}

/// An operator can publish a replacement under a name that once belonged
/// to this view. Even an old replacement must survive abandoned-file cleanup.
#[cfg(unix)]
#[test]
fn pruning_preserves_republished_snapshots() {
    for restart in [false, true] {
        let n = Node::new();
        n.write_both("16", SEED + 1, SEED + 100);
        let mut cfg = n.cfg();
        cfg.info_server = Some(info_server(
            Arc::new(AtomicU64::new(SEED)),
            Arc::new(AtomicU64::new(0)),
        ));
        let mut live = Live::open(cfg).unwrap();
        let mut notes = Vec::new();
        poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
        let seed = n.ck().join(format!("{SEED}.l4_snapshot.json"));
        let replacement = n.ck().join("replacement.tmp");
        fs::copy(&seed, &replacement).unwrap();
        age(&replacement, Duration::from_secs(7_200));
        fs::rename(&replacement, &seed).unwrap();
        if restart {
            drop(live);
            live = Live::open(n.cfg()).unwrap();
            poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
        }
        n.write_both("16", SEED + 101, END);
        fs::write(n.ck().join(format!("{END}.json")), checkpoint_json(END)).unwrap();
        poll_until(&mut live, &mut notes, |l, _| {
            l.health() == &Health::Serving { verified: END }
        });
        assert!(seed.exists(), "deleted replacement, restart={restart}");
    }
}

/// Snapshots a run was told to keep are not abandoned ones.
#[test]
fn kept_snapshots_stay_kept() {
    let n = Node::new();
    n.write_both("16", SEED + 1, SEED + 100);
    let (at, asked) = (Arc::new(AtomicU64::new(SEED)), Arc::new(AtomicU64::new(0)));
    let mut cfg = n.cfg();
    cfg.info_server = Some(info_server(at, asked));
    cfg.prune_snapshots = false;
    drop(Live::open(cfg).unwrap());
    let kept = n.ck().join(format!("{SEED}.l4_snapshot.json"));
    age(&kept, Duration::from_secs(7_200));
    let mut live = Live::open(n.cfg()).unwrap();
    n.write_both("16", SEED + 101, END);
    fs::write(n.ck().join(format!("{END}.json")), checkpoint_json(END)).unwrap();
    poll_until(&mut live, &mut Vec::new(), |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
    assert!(kept.exists());
}

/// After a reboot `hyperghost live` can start before the node has written
/// anything. That exits 1, so a service manager tries again; 2 is kept for
/// a command that can never work.
#[test]
fn a_node_that_has_not_written_yet_is_worth_a_retry() {
    let dir = tempfile::tempdir().unwrap();
    let run = |market: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .arg("live")
            .arg(dir.path())
            .arg("--checkpoints")
            .arg(dir.path().join("l4"))
            .args(market)
            .output()
            .unwrap()
    };
    let o = run(&["--market", "SOL=2"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let said = String::from_utf8(o.stderr).unwrap();
    assert!(
        said.contains("no node_raw_book_diffs_by_block/hourly"),
        "{said}"
    );
    assert_eq!(run(&[]).status.code(), Some(2));
}

/// A server that answers and then keeps the connection open does not hold
/// up the start until the read times out.
#[test]
fn an_info_server_that_does_not_hang_up_is_not_waited_for() {
    let n = Node::new();
    n.write_both("16", SEED + 1, SEED + 100);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut cfg = n.cfg();
    cfg.info_server = Some(listener.local_addr().unwrap().to_string());
    std::thread::spawn(move || {
        let mut open = Vec::new();
        for s in listener.incoming() {
            let mut s = s.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.ends_with(b"}") {
                let n = s.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
            }
            let req = String::from_utf8(req).unwrap();
            let body: serde_json::Value =
                serde_json::from_str(&req[req.find("\r\n\r\n").unwrap() + 4..]).unwrap();
            let text = format!("[{SEED}, {}]", checkpoint_json(SEED));
            fs::write(body["outPath"].as_str().unwrap(), text).unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\nnull")
                .unwrap();
            open.push(s);
        }
    });
    let began = Instant::now();
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
    assert!(began.elapsed() < Duration::from_secs(30), "{notes:?}");
}

/// A liquidation the backstop takes over is two fills and no diff. It
/// stopped `serve` on mainnet (2026-12-26). The same fill with the `dir` of
/// a book trade still stops it, and the note names the order.
#[test]
fn a_fill_away_from_the_book_does_not_stop_serving() {
    for (dir, stops) in [("Liquidated Isolated Long", 0), ("Close Long", 1)] {
        let mut n = Node::new();
        let events: Vec<String> = [("A", false), ("B", true)]
            .iter()
            .map(|(side, crossed)| {
                format!(
                    r#"["0x0",{{"coin":"SOL","px":"50.0","sz":"1.0","side":"{side}","time":1,"dir":"{dir}","oid":77,"crossed":{crossed},"tid":5}}]"#
                )
            })
            .collect();
        let l = &mut n.fills[499];
        let sep = if l.ends_with("[]}") { "" } else { "," };
        let cut = l.len() - 2;
        assert_eq!(&l[cut..], "]}");
        l.insert_str(cut, &format!("{sep}{}", events.join(",")));
        n.file_seed();
        n.write_both("16", SEED + 1, SEED + 100);
        let mut live = Live::open(n.cfg()).unwrap();
        let mut notes = Vec::new();
        poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
        n.write_both("16", SEED + 101, END);
        poll_until(&mut live, &mut notes, |l, _| {
            l.head().is_some_and(|(b, _)| b == END)
        });
        assert_eq!(live.counts().stopped, stops, "{dir}: {notes:?}");
        assert_eq!(format!("{notes:?}").contains("order 77"), stops == 1);
    }
}

/// A node catching up after an outage writes blocks far faster than the
/// chain: checkpoints are asked for by blocks too, not only by the clock.
/// By the clock alone the book went 30,000 blocks unverified and serving
/// stopped, minutes after a mainnet node came back (2026-12-26).
#[test]
fn a_fast_catch_up_is_verified_on_the_way() {
    let n = Node::new();
    n.write_both("16", SEED + 1, SEED + 100);
    let (at, asked) = (Arc::new(AtomicU64::new(SEED)), Arc::new(AtomicU64::new(0)));
    let mut cfg = n.cfg();
    cfg.max_unverified = 12_000;
    cfg.info_server = Some(info_server(Arc::clone(&at), Arc::clone(&asked)));
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
    at.store(END, Ordering::SeqCst);
    n.write_both("16", SEED + 101, SEED + 7_000);
    poll_until(&mut live, &mut notes, |_, _| {
        asked.load(Ordering::SeqCst) == 2
    });
    n.write_both("16", SEED + 7_001, END);
    poll_until(&mut live, &mut notes, |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
    assert_eq!(live.counts().stopped, 0, "{notes:?}");
    // Once: not again for the same blocks.
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

/// A stream that waited for another at the read-ahead limit did not pause:
/// no stall is reported for it once the other resumes.
#[test]
fn a_stream_held_back_by_another_is_not_called_stalled() {
    let n = Node::new();
    n.file_seed();
    n.write_both("16", SEED + 1, SEED + 100);
    let mut cfg = n.cfg();
    cfg.max_read_ahead = 1 << 20;
    cfg.stall = Duration::from_secs(1);
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
    n.write("raw_book_diffs", "16", SEED + 101, SEED + 2_000);
    let began = Instant::now();
    while began.elapsed() < Duration::from_millis(1_500) {
        notes.extend(live.poll().unwrap().notes);
        std::thread::sleep(Duration::from_millis(5));
    }
    n.write("fills", "16", SEED + 101, SEED + 2_000);
    poll_until(&mut live, &mut notes, |l, _| {
        l.head().is_some_and(|h| h.0 == SEED + 2_000)
    });
    let stalled: Vec<_> = notes
        .iter()
        .filter_map(|n| match n {
            Note::Stall { stream, .. } => Some(stream.name()),
            _ => None,
        })
        .collect();
    assert_eq!(stalled, ["fills"], "{notes:?}");
}

/// A snapshot that can never be used (here a market the node does not have)
/// is asked for less and less often: each is hundreds of MB for the node.
#[test]
fn snapshots_that_keep_failing_are_asked_for_less_often() {
    let n = Node::new();
    n.write_both("16", SEED + 1, SEED + 100);
    let (at, asked) = (Arc::new(AtomicU64::new(SEED)), Arc::new(AtomicU64::new(0)));
    let mut cfg = n.cfg();
    cfg.markets = vec![("NOSUCH".into(), Scale::perp(2))];
    cfg.info_server = Some(info_server(at, Arc::clone(&asked)));
    let mut live = Live::open(cfg).unwrap();
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(35) {
        live.poll().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    // At the start, after 10 s and after 20 more; not every 10 s.
    assert_eq!(asked.load(Ordering::SeqCst), 3);
}

/// The blocks after a checkpoint do not fit it: another is asked for at
/// once, as at any stop.
#[test]
fn a_checkpoint_the_blocks_contradict_is_replaced_at_once() {
    let n = Node::new();
    n.write_both("16", SEED + 1, SEED + 100);
    let (at, asked) = (Arc::new(AtomicU64::new(SEED)), Arc::new(AtomicU64::new(0)));
    let mut cfg = n.cfg();
    cfg.info_server = Some(info_server(Arc::clone(&at), Arc::clone(&asked)));
    let mut live = Live::open(cfg).unwrap();
    // Take out an order that a later block removes.
    let p = n.ck().join(format!("{SEED}.l4_snapshot.json"));
    let whole = fs::read_to_string(&p).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&whole).unwrap();
    let diffs = n.text("raw_book_diffs", SEED + 1, SEED + 100);
    let mut cut = 0;
    for side in v[1][0][1].as_array_mut().unwrap() {
        let orders = side.as_array_mut().unwrap();
        let before = orders.len();
        orders.retain(|o| {
            let o = if o.is_array() { &o[1] } else { o };
            !diffs.contains(&format!("\"oid\":{},", o["oid"]))
        });
        cut += before - orders.len();
    }
    assert!(cut > 0);
    fs::write(&p, v.to_string()).unwrap();
    at.store(END, Ordering::SeqCst);
    let mut notes = Vec::new();
    poll_until(&mut live, &mut notes, |l, _| l.counts().stopped == 1);
    n.write_both("16", SEED + 101, END);
    poll_until(&mut live, &mut notes, |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
}
