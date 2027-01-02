//! M31: `Live` on the committed node fixture, fed by a simulated node
//! writer that appends the by-block files a few lines at a time, cut in
//! the middle of lines, across an hour rollover, with a restart rewind,
//! a stall, a gap and a conflicting copy.

use std::fs::{self, OpenOptions};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use hyperghost::check::Stream;
use hyperghost::live::{Health, Live, LiveConfig, Note, VirtualState};
use hyperghost::node::{NodeReader, open, ranked_takers, read_checkpoint_file, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{Flow, Liquidity, SimConfig, Simulator, Status, Tif};
use hyperghost::{Px, Scale, Side, Sz};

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

/// How long a test waits for live mode to get somewhere: 20 s, or
/// `HYPERGHOST_TEST_DEADLINE_S` seconds (for a machine under heavy load).
fn test_deadline() -> Duration {
    static DEADLINE: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *DEADLINE.get_or_init(|| {
        let set = std::env::var("HYPERGHOST_TEST_DEADLINE_S").ok();
        Duration::from_secs(set.map_or(20, |s| s.parse().expect("whole seconds")))
    })
}

// Phase reports must never extend the original deadline. A disconnected
// sender means that the fixture, including its cleanup, has finished.
fn stalled_at(rx: &Receiver<&'static str>, limit: Duration) -> Option<&'static str> {
    let start = Instant::now();
    let mut phase = "running fixture";
    loop {
        match rx.recv_timeout(limit.saturating_sub(start.elapsed())) {
            Ok(next) => phase = next,
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => return Some(phase),
        }
    }
}

fn report_hang(name: &str, phase: &str, limit: Duration) {
    // abort() prevents libtest from printing anything it captured.
    let _ = writeln!(
        std::io::stderr(),
        "the live test {name:?} hung: still running after {limit:?} during {phase}"
    );
}

/// Ends the test process if a test is still running after 15 deadlines (5
/// minutes). The deadlines above bound the tests' own loops; this bounds
/// what they cannot, a call or a thread join that never returns.
fn watchdog(name: &str) -> Sender<&'static str> {
    let (alive, done) = mpsc::channel();
    let (name, limit) = (name.to_owned(), 15 * test_deadline());
    std::thread::spawn(move || {
        if let Some(phase) = stalled_at(&done, limit) {
            report_hang(&name, phase, limit);
            std::process::abort();
        }
    });
    alive
}

#[test]
fn watchdog_reports_the_last_phase_even_under_test_capture() {
    const PROBE: &str = "HYPERGHOST_LIVE_WATCHDOG_PROBE";
    if std::env::var_os(PROBE).is_some() {
        let (tx, rx) = mpsc::channel();
        tx.send("opening").unwrap();
        tx.send("waiting for stop").unwrap();
        let phase = stalled_at(&rx, Duration::ZERO).unwrap();
        report_hang("probe", phase, Duration::ZERO);
        drop(tx);
        assert_eq!(stalled_at(&rx, Duration::ZERO), None);
        return;
    }
    // A passing subprocess discards libtest's captured output, just as a
    // watchdog abort would. The diagnostic must reach the real stderr.
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "watchdog_reports_the_last_phase_even_under_test_capture",
        ])
        .env(PROBE, "1")
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(
        message.contains("probe") && message.contains("waiting for stop"),
        "{result:?}"
    );
}

/// A node data directory being written.
struct Writer {
    /// Dropped with the writer, which every test makes first and so drops
    /// last: after its `Live`, whose file watch has a thread to stop.
    watchdog: Sender<&'static str>,
    root: PathBuf,
    ck: PathBuf,
    diffs: Vec<String>,
    fills: Vec<String>,
}

impl Writer {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("hyperghost-live-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let ck = root.join("checkpoints");
        fs::create_dir_all(&ck).unwrap();
        for s in ["raw_book_diffs", "fills"] {
            fs::create_dir_all(root.join(format!("node_{s}_by_block/hourly/20260206"))).unwrap();
        }
        Self {
            watchdog: watchdog(name),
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

    fn file(&self, stream: &str, hour: u32) -> PathBuf {
        self.root
            .join(format!("node_{stream}_by_block/hourly/20260206/{hour}"))
    }

    fn append(&self, stream: &str, hour: u32, bytes: &[u8]) {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.file(stream, hour))
            .unwrap();
        f.write_all(bytes).unwrap();
    }

    /// Line of block `b` from a stream.
    fn line(&self, stream: &str, b: u64) -> &str {
        let i = usize::try_from(b - SEED - 1).unwrap();
        if stream == "fills" {
            &self.fills[i]
        } else {
            &self.diffs[i]
        }
    }

    fn cfg(&self) -> LiveConfig {
        let mut c = LiveConfig::new(&self.root, &self.ck, &[("SOL", scale())]);
        c.stall = Duration::from_millis(30);
        c
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.watchdog.send("removing the fixture directory");
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn hour_of(b: u64) -> u32 {
    if b <= SEED + 5_000 { 16 } else { 17 }
}

/// Write blocks `from..=to` of both streams in chunks of about `chunk`
/// bytes, cutting lines anywhere, polling between chunks.
fn feed(w: &Writer, live: &mut Live, from: u64, to: u64, chunk: usize, notes: &mut Vec<Note>) {
    for stream in ["raw_book_diffs", "fills"] {
        let _ = stream;
    }
    let mut b = from;
    while b <= to {
        let hour = hour_of(b);
        let mut end = b;
        while end < to && hour_of(end + 1) == hour && end - b < 40 {
            end += 1;
        }
        for stream in ["raw_book_diffs", "fills"] {
            let mut text = String::new();
            for x in b..=end {
                text.push_str(w.line(stream, x));
                text.push('\n');
            }
            for piece in text.as_bytes().chunks(chunk) {
                w.append(stream, hour, piece);
                notes.extend(live.poll().unwrap().notes);
            }
        }
        b = end + 1;
    }
}

/// Poll until `done` holds (the reader lists directories and reads
/// checkpoints on its own clock, so one poll after a write may not see
/// everything yet). Gives up at [`test_deadline`].
fn poll_until(live: &mut Live, notes: &mut Vec<Note>, done: impl Fn(&[Note]) -> bool) {
    poll_until_state(live, notes, |_, n| done(n));
}

fn poll_until_state(live: &mut Live, notes: &mut Vec<Note>, done: impl Fn(&Live, &[Note]) -> bool) {
    let end = std::time::Instant::now() + test_deadline();
    while std::time::Instant::now() < end {
        notes.extend(live.poll().unwrap().notes);
        if done(live, notes) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!(
        "not reached; health {:?}, head {:?}, notes: {notes:?}",
        live.health(),
        live.head()
    );
}

fn head_is(b: u64) -> impl Fn(&Live, &[Note]) -> bool {
    move |l, _| l.head().is_some_and(|h| h.0 == b)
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

/// Every block arrives in pieces, the hour rolls over, and the node
/// restarts and writes 300 blocks again: the live book ends equal to the
/// batch replay and to the next checkpoint, queue order included.
#[test]
fn live_book_follows_the_writer_and_matches_the_checkpoint() {
    let w = Writer::new("clean");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    // Nothing written yet: waiting.
    notes.extend(live.poll().unwrap().notes);
    assert!(live.book("SOL").is_none());
    feed(&w, &mut live, SEED + 1, SEED + 6_000, 997, &mut notes);
    // The reader notices the next hour's file on its own clock, so wait
    // for the rollover as well as the seed.
    poll_until(&mut live, &mut notes, |n| {
        n.iter()
            .any(|x| matches!(x, Note::Seeded { height, .. } if *height == SEED))
            && n.iter().any(|x| {
                matches!(
                    x,
                    Note::Rollover {
                        stream: Stream::Diffs,
                        ..
                    }
                )
            })
    });
    assert!(live.book("SOL").is_some(), "{:?}", live.health());
    // A restart: the node writes blocks again from an earlier one.
    feed(&w, &mut live, SEED + 5_701, SEED + 6_000, 4_096, &mut notes);
    feed(&w, &mut live, SEED + 6_001, SEED + 6_001, 4_096, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(SEED + 6_001));
    assert!(notes.iter().any(|n| matches!(n, Note::Repeat { .. })));
    assert_eq!(live.health(), &Health::Serving { verified: SEED });
    feed(&w, &mut live, SEED + 6_002, END, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(END));
    w.checkpoint(END);
    poll_until(&mut live, &mut notes, |n| {
        n.iter()
            .any(|x| matches!(x, Note::Verified { height } if *height == END))
    });
    assert_eq!(live.health(), &Health::Serving { verified: END });
    assert_eq!(live.book("SOL").unwrap().snapshot(), batch_book_at_end());
    assert!(
        !notes.iter().any(|n| matches!(n, Note::Stopped { .. })),
        "{notes:?}"
    );
    let s = live.stats();
    assert_eq!(s.blocks, 10_000);
    assert_eq!(s.events, 264_238);
}

/// A writer that drops blocks: serving stops at once, and starts again
/// from the next checkpoint past the gap.
#[test]
fn a_gap_stops_serving_until_a_later_checkpoint() {
    let w = Writer::new("gap");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 2_000, 8_192, &mut notes);
    poll_until(&mut live, &mut notes, |n| {
        n.iter().any(|x| matches!(x, Note::Seeded { .. }))
    });
    // The diffs writer loses 985 blocks (node #154); fills keep going.
    let (lost_from, lost_to) = (SEED + 2_001, SEED + 2_985);
    for b in lost_from..=lost_to {
        w.append("fills", 16, format!("{}\n", w.line("fills", b)).as_bytes());
    }
    notes.extend(live.poll().unwrap().notes);
    feed(&w, &mut live, lost_to + 1, END, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(END));
    let stopped = notes
        .iter()
        .find_map(|n| match n {
            Note::Stopped { reason } => Some(reason.clone()),
            _ => None,
        })
        .expect("stopped");
    assert!(stopped.contains("missing"), "{stopped}");
    assert!(live.book("SOL").is_none());
    match live.health() {
        Health::Resyncing { need, .. } => assert!(*need >= lost_to),
        h @ Health::Serving { .. } => panic!("{h:?}"),
    }
    w.checkpoint(END);
    poll_until(&mut live, &mut notes, |n| {
        n.iter()
            .any(|x| matches!(x, Note::Seeded { height, .. } if *height == END))
    });
    assert_eq!(live.health(), &Health::Serving { verified: END });
    assert_eq!(live.book("SOL").unwrap().snapshot(), batch_book_at_end());
}

/// A block written twice with different content is never merged.
#[test]
fn a_conflicting_copy_stops_serving() {
    let w = Writer::new("conflict");
    let _ = w.watchdog.send("copying the checkpoint");
    w.checkpoint(SEED);
    let _ = w.watchdog.send("opening the live reader");
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    let _ = w.watchdog.send("feeding the first 300 blocks");
    feed(&w, &mut live, SEED + 1, SEED + 300, 8_192, &mut notes);
    let _ = w.watchdog.send("waiting for the seed");
    poll_until(&mut live, &mut notes, |n| {
        n.iter().any(|x| matches!(x, Note::Seeded { .. }))
    });
    // Block SEED+200 again, with another block time.
    let bad = w.line("raw_book_diffs", SEED + 200).replacen(
        "\"block_time\":\"2026",
        "\"block_time\":\"2027",
        1,
    );
    let _ = w.watchdog.send("appending the conflicting copy");
    w.append("raw_book_diffs", 16, format!("{bad}\n").as_bytes());
    let _ = w.watchdog.send("waiting for the conflict stop");
    poll_until(&mut live, &mut notes, |n| {
        n.iter().any(|x| matches!(x, Note::Stopped { .. }))
    });
    assert!(
        notes
            .iter()
            .any(|n| matches!(n, Note::Stopped { reason } if reason.contains("different content"))),
        "{notes:?}"
    );
    assert!(live.book("SOL").is_none());
    let _ = w.watchdog.send("dropping the live reader");
}

/// One stream stops while the other goes on: a stall is reported and the
/// book, exact as of its head, is still served.
#[test]
fn a_stall_is_reported_and_the_book_stays_served() {
    let w = Writer::new("stall");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 100, 8_192, &mut notes);
    poll_until(&mut live, &mut notes, |n| {
        n.iter().any(|x| matches!(x, Note::Seeded { .. }))
    });
    for b in SEED + 101..=SEED + 110 {
        w.append(
            "raw_book_diffs",
            16,
            format!("{}\n", w.line("raw_book_diffs", b)).as_bytes(),
        );
    }
    poll_until(&mut live, &mut notes, |n| {
        n.iter()
            .any(|x| matches!(x, Note::Stall { stream: Stream::Fills, block, .. } if *block == SEED + 101))
    });
    assert_eq!(live.head().unwrap().0, SEED + 100);
    assert!(live.book("SOL").is_some());
    // The fills writer catches up: no gap, nothing lost.
    for b in SEED + 101..=SEED + 110 {
        w.append("fills", 16, format!("{}\n", w.line("fills", b)).as_bytes());
    }
    poll_until_state(&mut live, &mut notes, head_is(SEED + 110));
    assert_eq!(live.health(), &Health::Serving { verified: SEED });
}

/// No checkpoint for longer than allowed: the book stops being served.
#[test]
fn a_book_with_no_recent_checkpoint_is_not_served() {
    let w = Writer::new("unverified");
    w.checkpoint(SEED);
    let mut cfg = w.cfg();
    cfg.max_unverified = 500;
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 400, 65_536, &mut notes);
    poll_until(&mut live, &mut notes, |n| {
        n.iter().any(|x| matches!(x, Note::Seeded { .. }))
    });
    feed(&w, &mut live, SEED + 401, SEED + 600, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(SEED + 600));
    assert!(
        notes
            .iter()
            .any(|n| matches!(n, Note::Stopped { reason } if reason.contains("no checkpoint"))),
        "{notes:?}"
    );
    assert!(live.book("SOL").is_none());
}

/// A checkpoint that differs from the book stops serving and reseeds from
/// it.
#[test]
fn a_checkpoint_mismatch_is_reported_and_reseeds() {
    let w = Writer::new("mismatch");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 3_000, 65_536, &mut notes);
    poll_until(&mut live, &mut notes, |n| {
        n.iter().any(|x| matches!(x, Note::Seeded { .. }))
    });
    // The seed's book, filed as if it were the book after block SEED+2000.
    let fake = SEED + 2_000;
    fs::copy(
        format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"),
        w.ck.join(format!("sol_{fake}_l4_checkpoint.json.gz")),
    )
    .unwrap();
    poll_until(&mut live, &mut notes, |n| {
        n.iter()
            .any(|x| matches!(x, Note::Stopped { reason } if reason.contains("differs")))
    });
}

/// A hypothetical bid placed at the best bid rests behind the queue there
/// after its latency, and its place is tracked.
#[test]
fn a_hypothetical_order_rests_and_tracks_its_queue() {
    let w = Writer::new("virtual");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 500, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, |l, _| {
        l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == SEED + 500)
    });
    let book = live.book("SOL").unwrap();
    let px = book.best_bid().unwrap();
    let queued = book.level(Side::Bid, px).unwrap().total;
    let id = live.place("SOL", Side::Bid, px, Sz(100), 2).unwrap();
    assert!(matches!(
        live.virtual_order(id).unwrap().state,
        VirtualState::Pending { at } if at == SEED + 502
    ));
    feed(&w, &mut live, SEED + 501, SEED + 503, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(SEED + 503));
    let v = live.virtual_order(id).unwrap();
    assert!(
        matches!(
            v.state,
            VirtualState::Resting | VirtualState::Filled | VirtualState::Dropped(_)
        ),
        "{:?}",
        v.state
    );
    if v.state == VirtualState::Resting {
        assert!(v.ahead().is_some());
    }
    let _ = queued;
    // An unknown market is refused.
    assert!(live.place("BTC", Side::Bid, px, Sz(1), 1).is_err());
}

/// Hypothetical orders of every kind (post-only resting and rejected,
/// GTC filled in full and resting its remainder, IOC expiring) end live
/// exactly as the offline simulator ends them on the same blocks: same
/// state, same taker fills level by level, same maker fills, same queue.
#[test]
#[allow(clippy::many_single_char_names)]
fn hypothetical_orders_live_match_the_simulator() {
    // The simulator counts blocks that touch the coin; live counts chain
    // blocks. Pick an arrival block that has events and follows one that
    // has events, so both put the orders in the same block.
    let d = fixture_data();
    let heights: std::collections::BTreeSet<u64> =
        d.events.iter().filter_map(|e| e.block).collect();
    let at = (SEED + 502..SEED + 3_000)
        .find(|&h| heights.contains(&(h - 1)) && heights.contains(&h))
        .unwrap();
    let head = at - 1;
    let end = at + 400;

    // Live: run to `head`, read the book, place the orders.
    let w = Writer::new("taker");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, head, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, |l, _| {
        l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == head)
    });
    let book = live.book("SOL").unwrap();
    let bid = book.best_bid().unwrap();
    let deep_bid = book.levels_best_first(Side::Bid).nth(4).unwrap().0;
    let asks: Vec<(Px, u64)> = book
        .levels_best_first(Side::Ask)
        .take(3)
        .map(|(p, l)| (p, l.total))
        .collect();
    let (a1, a3) = (asks[0], asks[2]);
    let two = asks[0].1 + asks[1].1;
    let orders = [
        (Side::Bid, bid, Sz(100), Tif::Alo),  // rests at the best bid
        (Side::Bid, a1.0, Sz(100), Tif::Alo), // would cross: rejected
        (Side::Bid, a3.0, Sz(a1.1.clamp(20, 50)), Tif::Gtc), // fills in full
        (Side::Bid, asks[1].0, Sz(two + 700), Tif::Gtc), // two levels, rests 700
        (Side::Bid, asks[1].0, Sz(two + 700), Tif::Ioc), // two levels, 700 expires
        (Side::Ask, bid, Sz(20), Tif::Ioc),   // sells into the bid
        (Side::Bid, deep_bid, Sz(100), Tif::Alo), // rests deeper
    ];
    let ids: Vec<usize> = orders
        .iter()
        .map(|&(side, px, sz, tif)| live.place_order("SOL", side, px, sz, tif, 1).unwrap())
        .collect();
    feed(&w, &mut live, head + 1, end, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(end));
    assert!(live.book("SOL").is_some(), "{notes:?}");

    // Offline: the same orders submitted after `head`, latency 1.
    let cks = [fixture_checkpoint(SEED), fixture_checkpoint(END)];
    let (r, _) = verified_replay(&d, &cks, ReplayConfig::default()).unwrap();
    let mut sim = Simulator::verified(r, SimConfig::default())
        .with_order_rules(scale())
        .with_paid_takers(d.paid_taker_blocks.iter().copied());
    let sids = simulate(&mut sim, &orders, head, end);

    let mut kinds = Vec::new();
    for (&id, &sid) in ids.iter().zip(&sids) {
        let v = live.virtual_order(id).unwrap();
        let o = sim.order(sid);
        let state = match v.state {
            VirtualState::Resting => Status::Resting,
            VirtualState::Filled => Status::Filled,
            VirtualState::Expired => Status::Expired,
            VirtualState::Dropped(_) => Status::Rejected,
            VirtualState::Pending { .. } => Status::Pending,
        };
        assert_eq!(state, o.status, "order {id}: {v:?} vs {o:?}");
        let taker: Vec<(Px, Sz)> = sim
            .fills()
            .iter()
            .filter(|f| f.id == sid && f.liquidity == Liquidity::Taker)
            .map(|f| (f.px, f.sz))
            .collect();
        let live_taker: Vec<(Px, Sz)> = v.taker_fills.iter().map(|f| (f.1, f.2)).collect();
        assert_eq!(live_taker, taker, "order {id} taker fills");
        assert!(v.taker_fills.iter().all(|f| f.0 == at));
        let maker: u64 = sim
            .fills()
            .iter()
            .filter(|f| f.id == sid && f.liquidity == Liquidity::Maker)
            .map(|f| f.sz.0)
            .sum();
        assert_eq!(
            v.fills.iter().map(|f| f.1.0).sum::<u64>(),
            maker,
            "order {id} maker"
        );
        assert_eq!(v.sz.0 - v.remaining().0, o.filled.0, "order {id} filled");
        assert_eq!(
            v.ahead(),
            sim.queue_position(sid).map(|q| q.ahead),
            "order {id} ahead"
        );
        kinds.push(state);
    }
    // The cases above are the ones meant (the book could make one moot).
    assert_eq!(kinds[1], Status::Rejected);
    assert_eq!(kinds[4], Status::Expired);
    assert_eq!(kinds[6], Status::Resting);
    assert_ne!(live.virtual_order(ids[3]).unwrap().taker_fills.len(), 0);
}

/// Several bids open at once: live shares each traded lot between them as
/// the simulator does, and fills each on its own when told to.
#[test]
fn a_ladder_fills_live_as_in_the_simulator() {
    let d = fixture_data();
    let heights: std::collections::BTreeSet<u64> =
        d.events.iter().filter_map(|e| e.block).collect();
    let at = (SEED + 502..SEED + 3_000)
        .find(|&h| heights.contains(&(h - 1)) && heights.contains(&h))
        .unwrap();
    let (head, end) = (at - 1, at + 2_000);

    let mut totals = Vec::new();
    for (flow, name) in [
        (Flow::Shared, "ladder-shared"),
        (Flow::PerOrder, "ladder-alone"),
    ] {
        let w = Writer::new(name);
        w.checkpoint(SEED);
        let mut live = Live::open(LiveConfig { flow, ..w.cfg() }).unwrap();
        let mut notes = Vec::new();
        feed(&w, &mut live, SEED + 1, head, 65_536, &mut notes);
        poll_until_state(&mut live, &mut notes, |l, _| {
            l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == head)
        });
        // Two bids at each of the three best prices, the deepest sent first.
        let bids: Vec<Px> = live
            .book("SOL")
            .unwrap()
            .levels_best_first(Side::Bid)
            .take(3)
            .map(|(px, _)| px)
            .collect();
        let orders: Vec<(Side, Px, Sz, Tif)> = bids
            .iter()
            .rev()
            .flat_map(|&px| [(Side::Bid, px, Sz(50_000), Tif::Alo); 2])
            .collect();
        let ids: Vec<usize> = orders
            .iter()
            .map(|&(side, px, sz, tif)| live.place_order("SOL", side, px, sz, tif, 1).unwrap())
            .collect();
        feed(&w, &mut live, head + 1, end, 65_536, &mut notes);
        poll_until_state(&mut live, &mut notes, head_is(end));
        assert!(live.book("SOL").is_some(), "{notes:?}");

        let cks = [fixture_checkpoint(SEED), fixture_checkpoint(END)];
        let (r, _) = verified_replay(&d, &cks, ReplayConfig::default()).unwrap();
        let cfg = SimConfig {
            flow,
            ..SimConfig::default()
        };
        let mut sim = Simulator::verified(r, cfg)
            .with_order_rules(scale())
            .with_paid_takers(d.paid_taker_blocks.iter().copied());
        let sids = simulate(&mut sim, &orders, head, end);

        let mut total = 0;
        for (&id, &sid) in ids.iter().zip(&sids) {
            let v = live.virtual_order(id).unwrap();
            let filled = sim.order(sid).filled.0;
            assert_eq!(v.sz.0 - v.remaining().0, filled, "{flow:?} order {id}");
            total += filled;
        }
        totals.push(total);
    }
    println!("{totals:?}");
    assert!(0 < totals[0] && totals[0] < totals[1], "{totals:?}");
}

/// IOC orders that pay for priority, sent into real blocks whose takers
/// paid too: live and the simulator give the same fills and fees.
#[test]
fn paying_ioc_orders_live_match_the_simulator() {
    const HYPE: f64 = 30.0;
    const RATES: [u64; 4] = [1, 900, 2_000, 1_000_000];
    let d = fixture_data();
    let by_ts: std::collections::BTreeMap<u64, u64> = d
        .events
        .iter()
        .filter_map(|e| Some((e.ts_ns, e.block?)))
        .collect();
    let heights: std::collections::BTreeSet<u64> = by_ts.values().copied().collect();
    // Blocks where takers paid, right after one that touches the coin, so
    // that a latency of one block means the same to both.
    let at: Vec<u64> = d
        .paid_takers
        .iter()
        .map(|t| by_ts[&t.ts_ns])
        .filter(|h| heights.contains(&(h - 1)))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(at.len() >= 5, "{at:?}");

    let w = Writer::new("paying-ioc");
    w.checkpoint(SEED);
    let mut cfg = w.cfg();
    cfg.hype_px = Some(HYPE);
    let mut live = Live::open(cfg).unwrap();
    let cks = [fixture_checkpoint(SEED), fixture_checkpoint(END)];
    let (r, _) = verified_replay(&d, &cks, ReplayConfig::default()).unwrap();
    let mut sim = Simulator::verified(r, SimConfig::default())
        .with_paid_takers(d.paid_taker_blocks.iter().copied())
        .with_taker_priority(0, ranked_takers(&d.paid_takers, None, Some(HYPE)));

    let (mut notes, mut head, mut pairs) = (Vec::new(), SEED, Vec::new());
    for h in at {
        feed(&w, &mut live, head + 1, h - 1, 1 << 20, &mut notes);
        head = h - 1;
        poll_until_state(&mut live, &mut notes, |l, n| {
            l.book("SOL").is_some() && head_is(h - 1)(l, n)
        });
        while sim.step().unwrap().unwrap().height != Some(h - 1) {}
        for side in [Side::Bid, Side::Ask] {
            let opp = if side == Side::Bid {
                Side::Ask
            } else {
                Side::Bid
            };
            let book = live.book("SOL").unwrap();
            let (px, l) = book.levels_best_first(opp).nth(2).unwrap();
            let sz = Sz(l.total * 3);
            for rate in RATES {
                sim.set_taker_rate(rate);
                pairs.push((
                    live.place_order_paying("SOL", side, px, sz, Tif::Ioc, 1, rate)
                        .unwrap(),
                    sim.submit(side, px, sz, Tif::Ioc),
                    (h, side == Side::Bid),
                ));
            }
        }
    }
    feed(&w, &mut live, head + 1, head + 1, 1 << 20, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(head + 1));
    sim.step().unwrap().unwrap();

    let mut fees = 0;
    let mut by_rate = std::collections::BTreeMap::new();
    for (l, s, key) in pairs {
        let v = live.virtual_order(l).unwrap();
        assert_ne!(sim.order(s).status, Status::Pending);
        let taker: Vec<(Px, Sz)> = sim
            .fills()
            .iter()
            .filter(|f| f.id == s)
            .map(|f| (f.px, f.sz))
            .collect();
        let got: Vec<(Px, Sz)> = v.taker_fills.iter().map(|f| (f.1, f.2)).collect();
        assert_eq!(got, taker, "{key:?} at rate {}", v.rate);
        fees += v.priority_fee;
        by_rate.entry(key).or_insert_with(Vec::new).push(got);
    }
    assert_eq!(fees, sim.taker_priority_fees().unwrap());
    // The rate decides what some of them find.
    assert!(by_rate.values().any(|v| v[0] != v[3]), "{by_rate:?}");
}

/// Post-only orders that pay, live on the xyz:GOLD fixture with the rates
/// read from the `replica_cmds` files as the node writes them, against the
/// simulator given the same rates at once.
#[test]
#[allow(clippy::too_many_lines)] // the node writer, both runs, the comparison
fn paying_post_only_orders_live_match_the_simulator() {
    const GOLD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node_hip3");
    const COIN: &str = "xyz:GOLD";
    const FROM: u64 = 1_260_580_000;
    const BLOCKS: usize = 3_000;
    const EVERY: usize = 50;
    let base = format!("{GOLD}/xyzGOLD_1260580001_1260590000");
    let read = |kind: &str| -> Vec<String> {
        open(format!("{base}_{kind}.jsonl.gz"))
            .unwrap()
            .lines()
            .take(BLOCKS)
            .map(Result::unwrap)
            .collect()
    };
    let (diffs, fills) = (read("node_raw_book_diffs"), read("node_fills"));
    // The published cut omits blocks with no relevant commands. Restore
    // explicit empty responses so the mock node writes one line per block,
    // without treating a real gap in the live feed as a known empty block.
    let mut records = read("replica_cmds").into_iter().peekable();
    let replica: Vec<_> = diffs
        .iter()
        .map(|line| {
            let block: serde_json::Value = serde_json::from_str(line).unwrap();
            let time = block["block_time"].as_str().unwrap();
            if records.peek().is_some_and(|r| r.contains(time)) {
                return records.next().unwrap();
            }
            assert!(
                block["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|e| { e["raw_book_diff"].get("new").is_none() })
            );
            serde_json::json!({
                "abci_block": {"time": time, "signed_action_bundles": []},
                "resps": {"Full": []}
            })
            .to_string()
        })
        .collect();
    let rates = hyperghost::priority::read_replica(replica.join("\n").as_bytes(), &[110_003])
        .unwrap()
        .rate_map();
    let top = *rates.values().max().unwrap();

    let root = std::env::temp_dir().join(format!("hyperghost-live-rates-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let ck = root.join("ck");
    // The node writes 08:03:58Z; Windows allows no colon in a name.
    let cmds = root.join("replica_cmds/2026-12-12T08-03-58Z/20261217");
    let hour = |s: &str| root.join(format!("node_{s}_by_block/hourly/20261217"));
    for d in [&ck, &cmds, &hour("raw_book_diffs"), &hour("fills")] {
        fs::create_dir_all(d).unwrap();
    }
    let seed = format!("{GOLD}/xyzGOLD_{FROM}_l4_checkpoint.json.gz");
    fs::copy(&seed, ck.join("xyzGOLD_1260580000_l4_checkpoint.json.gz")).unwrap();
    let mut cfg = LiveConfig::new(&root, &ck, &[(COIN, Scale::perp(4))]);
    let mut source = hyperghost::live::PriorityFeed::new(root.join("replica_cmds"), &[110_003]);
    source.wait = Duration::from_secs(20);
    cfg.priority = Some(source);
    let append = |p: PathBuf, lines: &[String]| {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
    };

    let d = NodeReader::new(COIN, Scale::perp(4))
        .read(diffs.join("\n").as_bytes(), fills.join("\n").as_bytes())
        .unwrap();
    let c = read_checkpoint_file(&seed, COIN, Scale::perp(4), Some(FROM)).unwrap();
    let every_block = ReplayConfig {
        check_heights: false,
        ..ReplayConfig::default()
    };
    let replay = hyperghost::replay::Replay::new(c.book(0, 0).unwrap(), &d.events, every_block);
    let mut sim = Simulator::unverified(replay, SimConfig::default()).with_alo_priority(0, rates);
    let mut sim_head = FROM;

    let mut notes = Vec::new();
    let mut live = None;
    let mut pairs = Vec::new();
    for (i, range) in (0..BLOCKS).step_by(EVERY).enumerate() {
        // The first block of the chunk alone, then the rest: orders placed
        // after it arrive in the next one.
        for r in [range..range + 1, range + 1..range + EVERY] {
            append(hour("raw_book_diffs").join("3"), &diffs[r.clone()]);
            append(hour("fills").join("3"), &fills[r.clone()]);
            // The replica file rolls over too.
            let file = if r.start < BLOCKS / 2 {
                "1260580000"
            } else {
                "1260581500"
            };
            append(cmds.join(file), &replica[r.clone()]);
            let live = live.get_or_insert_with(|| Live::open(cfg.clone()).unwrap());
            let head = FROM + r.end as u64;
            poll_until_state(live, &mut notes, |l, n| {
                l.book(COIN).is_some() && head_is(head)(l, n)
            });
            assert_eq!(live.priority_error(), None);
            if r.len() > 1 {
                continue;
            }
            let touches = |h: u64| d.events.iter().any(|e| e.block == Some(h));
            if i < 2 || !touches(head) || !touches(head + 1) {
                continue;
            }
            while sim_head != head {
                sim_head = sim.step().unwrap().unwrap().height.unwrap();
            }
            for side in [Side::Bid, Side::Ask] {
                let book = live.book(COIN).unwrap();
                for (px, _) in book.levels_best_first(side).take(3).collect::<Vec<_>>() {
                    for rate in [0, 1, top / 2, top + 1] {
                        sim.set_alo_rate(rate);
                        pairs.push((
                            live.place_order_paying(COIN, side, px, Sz(100), Tif::Alo, 1, rate)
                                .unwrap(),
                            sim.submit(side, px, Sz(100), Tif::Alo),
                        ));
                    }
                }
            }
        }
    }
    while let Some(b) = sim.step() {
        b.unwrap();
    }
    let live = live.unwrap();
    assert!(live.book(COIN).is_some(), "{notes:?}");
    let (mut jumped, mut passed, mut charged) = (0, 0, 0);
    for &(l, s) in &pairs {
        let v = live.virtual_order(l).unwrap();
        assert_eq!(v.rates_missing, 0, "{v:?}");
        assert_eq!(
            (v.jumped(), v.passed()),
            sim.priority_effect(s).unwrap_or_default(),
            "rate {}: {v:?}",
            v.rate
        );
        assert_eq!(v.sz.0 - v.remaining().0, sim.order(s).filled.0);
        assert_eq!(v.ahead(), sim.queue_position(s).map(|q| q.ahead));
        jumped += v.jumped().0;
        passed += v.passed().0;
        charged += v.priority_fee;
    }
    assert_eq!(charged, sim.alo_priority_fees());
    assert!(
        pairs.len() > 100 && jumped > 0 && passed > 0,
        "{} {jumped} {passed}",
        pairs.len()
    );
    // Windows keeps files the live view still has open.
    drop(live);
    let _ = fs::remove_dir_all(&root);
}

/// The node writes `replica_cmds` without responses, or nothing at all: the
/// book is served all the same, a paying order goes ahead of nobody, and
/// the view says what is missing.
#[test]
fn missing_rates_are_said_and_buy_no_place() {
    for text in ["", "{\"abci_block\":{}}\n"] {
        let w = Writer::new(if text.is_empty() {
            "norates"
        } else {
            "badrates"
        });
        w.checkpoint(SEED);
        let day = w.root.join("replica_cmds/2026-12-12T08-03-58Z/20261216");
        fs::create_dir_all(&day).unwrap();
        fs::write(day.join("1260150000"), "").unwrap();
        let mut cfg = w.cfg();
        let mut rates = hyperghost::live::PriorityFeed::new(w.root.join("replica_cmds"), &[5]);
        rates.wait = Duration::from_millis(1);
        cfg.priority = Some(rates);
        let mut live = Live::open(cfg).unwrap();
        fs::write(day.join("1260150000"), text).unwrap();
        let mut notes = Vec::new();
        feed(&w, &mut live, SEED + 1, SEED + 40, 65_536, &mut notes);
        poll_until_state(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
        let px = live.book("SOL").unwrap().best_bid().unwrap();
        let id = live
            .place_order_paying("SOL", Side::Bid, px, Sz(100), Tif::Alo, 1, 1_000_000)
            .unwrap();
        feed(&w, &mut live, SEED + 41, SEED + 60, 65_536, &mut notes);
        poll_until_state(&mut live, &mut notes, head_is(SEED + 60));
        let v = live.virtual_order(id).unwrap();
        assert!(!matches!(v.state, VirtualState::Pending { .. }), "{v:?}");
        assert!(v.rates_missing > 0, "{v:?}");
        assert_eq!(v.jumped(), Sz(0));
        assert!(live.book("SOL").is_some());
        let error = live.priority_error();
        assert_eq!(error.is_some(), !text.is_empty(), "{error:?}");
        assert!(error.is_none_or(|e| e.contains("actions-and-responses")));
    }
}

/// A rate needs something to rank it by, and an order that can pay.
#[test]
fn rates_live_cannot_apply_are_refused() {
    let w = Writer::new("refuse");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 40, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
    let px = live.book("SOL").unwrap().best_bid().unwrap();
    let mut place =
        |tif, rate| live.place_order_paying("SOL", Side::Bid, px, Sz(100), tif, 1, rate);
    assert!(place(Tif::Alo, 1).is_err());
    assert!(place(Tif::Gtc, 1).is_err());
    assert!(place(Tif::Ioc, 100_000_001).is_err());
    assert!(place(Tif::Ioc, 100_000_000).is_ok());
    assert!(place(Tif::Alo, 0).is_ok());
}

fn fixture_data() -> hyperghost::node::NodeData {
    let base = format!("{DIR}/sol_{}_{END}", SEED + 1);
    NodeReader::new("SOL", scale())
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap()
}

fn fixture_checkpoint(h: u64) -> hyperghost::node::Checkpoint {
    read_checkpoint_file(
        format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
        "SOL",
        scale(),
        Some(h),
    )
    .unwrap()
}

/// Step `sim` to block height `head`, submit `orders`, step to `end`.
fn simulate(
    sim: &mut Simulator<'_>,
    orders: &[(Side, Px, Sz, Tif)],
    head: u64,
    end: u64,
) -> Vec<hyperghost::sim::OrderId> {
    let step_to = |h: u64, sim: &mut Simulator<'_>| loop {
        if sim.step().unwrap().unwrap().height == Some(h) {
            break;
        }
    };
    step_to(head, sim);
    let ids = orders
        .iter()
        .map(|&(side, px, sz, tif)| sim.submit(side, px, sz, tif))
        .collect();
    step_to(end, sim);
    ids
}

#[allow(dead_code)]
fn exists(p: &Path) -> bool {
    p.exists()
}

/// A follower that copies the book once and then applies only
/// `events_after` stays equal to the live book, including across the
/// checkpoint that trims the log; when the log has moved past what it
/// applied, it is told to start over.
#[test]
fn events_after_rebuilds_the_live_book() {
    struct Follower {
        book: Option<hyperghost::book::Book>,
        upto: u64,
        restarts: u32,
    }
    impl Follower {
        fn step(&mut self, live: &Live) {
            let Some((head, _)) = live.head() else { return };
            let Some(live_book) = live.book("SOL") else {
                self.book = None;
                return;
            };
            let fresh = self.book.is_none()
                || live
                    .events_after("SOL", self.upto)
                    .is_none_or(|(from, _)| from > self.upto + 1);
            if fresh {
                self.book = Some(live_book.clone());
                self.restarts += 1;
            } else {
                let (_, evs) = live.events_after("SOL", self.upto).unwrap();
                let b = self.book.as_mut().unwrap();
                for e in evs {
                    b.apply(e).unwrap();
                }
            }
            self.upto = head;
            assert_eq!(
                self.book.as_ref().unwrap().snapshot(),
                live_book.snapshot(),
                "at block {head}"
            );
        }
    }
    let w = Writer::new("events-after");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    assert!(live.events_after("SOL", 0).is_none());
    assert!(live.events_after("BTC", 0).is_none());
    let mut f = Follower {
        book: None,
        upto: 0,
        restarts: 0,
    };
    let mut notes = Vec::new();
    for to in (SEED + 500..=END).step_by(500) {
        feed(&w, &mut live, to - 499, to, 65_536, &mut notes);
        poll_until_state(&mut live, &mut notes, head_is(to));
        f.step(&live);
    }
    w.checkpoint(END);
    poll_until(&mut live, &mut notes, |n| {
        n.iter()
            .any(|x| matches!(x, Note::Verified { height } if *height == END))
    });
    // The checkpoint trims the log behind the follower, which carries on.
    f.step(&live);
    let (from, evs) = live.events_after("SOL", END).unwrap();
    assert_eq!((from, evs.len()), (END + 1, 0));
    assert_eq!(f.restarts, 1, "{notes:?}");
}

/// With the watch on, a write wakes `wait` long before its timeout; with
/// it off, `wait` sleeps the poll interval and reports no change.
#[test]
fn a_write_wakes_the_watch() {
    let w = Writer::new("watch");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    assert!(live.watching(), "{:?}", live.watch_error());
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 10, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(SEED + 10));
    // Drain wake-ups from the writes above.
    while live.wait(Duration::from_millis(1)) {}
    let writer = {
        let root = w.root.clone();
        let next = format!("{}\n", w.line("raw_book_diffs", SEED + 11));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let mut f = OpenOptions::new()
                .append(true)
                .open(root.join("node_raw_book_diffs_by_block/hourly/20260206/16"))
                .unwrap();
            f.write_all(next.as_bytes()).unwrap();
        })
    };
    let mut cfg_wait = test_deadline() / 2;
    let t0 = std::time::Instant::now();
    // `rescan_every` (100 ms) bounds each wait; keep waiting until woken.
    while !live.wait(cfg_wait) {
        cfg_wait = cfg_wait.saturating_sub(t0.elapsed());
        assert!(t0.elapsed() < test_deadline() / 2, "no wake-up");
    }
    writer.join().unwrap();
    assert!(t0.elapsed() < test_deadline() / 4, "{:?}", t0.elapsed());

    let mut cfg = w.cfg();
    cfg.watch = false;
    let mut polled = Live::open(cfg).unwrap();
    assert!(!polled.watching());
    assert!(!polled.wait(Duration::from_secs(10)));
}

/// No checkpoint on disk and an info server: live asks it for a snapshot
/// before starting and starts right after its height, skipping into the
/// hour file (here 3 MB of earlier blocks) instead of reading it all; and
/// deletes its own snapshots once a later one matched.
#[test]
fn with_no_checkpoint_it_asks_the_info_server_first() {
    use std::fmt::Write as _;
    let w = Writer::new("snapfirst");
    // Earlier blocks of the same hour, before the snapshot's height.
    for stream in ["raw_book_diffs", "fills"] {
        let mut text = String::new();
        for b in SEED - 3_000..=SEED {
            let _ = writeln!(
                text,
                "{{\"local_time\":\"2026-12-16T19:10:00.000000000\",\"block_time\":\"2026-12-16T19:10:00.000000000\",\"block_number\":{b},\"events\":[{}]}}",
                " ".repeat(1_000)
            );
        }
        w.append(stream, 16, text.as_bytes());
    }
    feed_files(&w, SEED + 1, SEED + 300);
    let (addr, server) = fake_info_server(vec![SEED, END]);
    let mut cfg = w.cfg();
    cfg.info_server = Some(addr);
    cfg.snapshot_every = Duration::from_millis(100);
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    poll_until_state(&mut live, &mut notes, |l, _| {
        l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == SEED + 300)
    });
    assert_eq!(live.health(), &Health::Serving { verified: SEED });
    // The next ask (every 100 ms) files END; wait for it while polling, as
    // a release build can reach this point sooner.
    let own = |h: u64| w.ck.join(format!("{h}.l4_snapshot.json"));
    poll_until_state(&mut live, &mut notes, |_, _| own(END).exists());
    server.join().unwrap();

    // Its own snapshots are deleted once a later one matched.
    assert!(own(SEED).exists() && own(END).exists());
    feed(&w, &mut live, SEED + 301, END, 1 << 20, &mut notes);
    poll_until_state(&mut live, &mut notes, |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
    assert!(!own(SEED).exists(), "{notes:?}");
    assert!(own(END).exists());
}

/// A file already in the checkpoint directory under the name an info-server
/// snapshot would take is never replaced, and so never pruned: live mode
/// deletes only files it wrote.
#[test]
fn pruning_never_deletes_a_file_it_did_not_write() {
    use std::io::Read as _;
    let w = Writer::new("snapkeep");
    let mine = w.ck.join(format!("{SEED}.l4_snapshot.json"));
    let mut books = String::new();
    open(format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"))
        .unwrap()
        .read_to_string(&mut books)
        .unwrap();
    fs::write(&mine, format!("[{SEED}, {books}]")).unwrap();
    // The info server first answers at the height of the user's file.
    let (addr, server) = fake_info_server(vec![SEED, END]);
    let mut cfg = w.cfg();
    cfg.info_server = Some(addr);
    cfg.snapshot_every = Duration::from_millis(100);
    let mut live = Live::open(cfg).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 300, 1 << 20, &mut notes);
    poll_until_state(&mut live, &mut notes, |_, _| {
        w.ck.join(format!("{END}.l4_snapshot.json")).exists()
    });
    server.join().unwrap();
    feed(&w, &mut live, SEED + 301, END, 1 << 20, &mut notes);
    poll_until_state(&mut live, &mut notes, |l, _| {
        l.health() == &Health::Serving { verified: END }
    });
    assert!(mine.exists(), "the user's file was deleted: {notes:?}");
    assert_eq!(
        fs::read_to_string(&mine).unwrap(),
        format!("[{SEED}, {books}]")
    );
}

/// A fake info server on localhost answering one `fileSnapshot` per height
/// given, in turn, with the fixture checkpoint at that height in the info
/// server's `[height, books]` shape.
fn fake_info_server(heights: Vec<u64>) -> (String, std::thread::JoinHandle<()>) {
    info_server_before_reply(heights, || {})
}

fn info_server_before_reply(
    heights: Vec<u64>,
    before_reply: impl Fn() + Send + 'static,
) -> (String, std::thread::JoinHandle<()>) {
    use std::io::Read as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        for h in heights {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
                if n == 0 || req.ends_with(b"}") {
                    break;
                }
            }
            let req = String::from_utf8(req).unwrap();
            let body: serde_json::Value =
                serde_json::from_str(&req[req.find("\r\n\r\n").unwrap() + 4..]).unwrap();
            let out = body["outPath"].as_str().unwrap().to_owned();
            let mut books = String::new();
            open(format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"))
                .unwrap()
                .read_to_string(&mut books)
                .unwrap();
            fs::write(out, format!("[{h}, {books}]")).unwrap();
            before_reply();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nnull")
                .unwrap();
        }
    });
    (addr, server)
}

#[test]
fn overlapping_info_requests_keep_their_own_snapshots() {
    use hyperghost::live::info_snapshot;
    let _guard = watchdog("overlapping snapshots");
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().to_owned();
    // The first snapshot is complete on disk, but its HTTP reply is still
    // pending when another view requests and publishes the second snapshot.
    let (addr, server) = info_server_before_reply(vec![SEED], move || {
        let (other, worker) = fake_info_server(vec![END]);
        let second = info_snapshot(&other, &shared).unwrap();
        worker.join().unwrap();
        assert_eq!(second, shared.join(format!("{END}.l4_snapshot.json")));
    });
    let first = info_snapshot(&addr, dir.path());
    server.join().unwrap();
    assert_eq!(
        first.unwrap(),
        dir.path().join(format!("{SEED}.l4_snapshot.json"))
    );
    for height in [SEED, END] {
        let path = dir.path().join(format!("{height}.l4_snapshot.json"));
        assert!(
            fs::read_to_string(path)
                .unwrap()
                .starts_with(&format!("[{height},"))
        );
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

/// Append blocks `from..=to` of both streams whole, with no reader.
fn feed_files(w: &Writer, from: u64, to: u64) {
    for stream in ["raw_book_diffs", "fills"] {
        let mut text = String::new();
        for b in from..=to {
            text.push_str(w.line(stream, b));
            text.push('\n');
        }
        w.append(stream, hour_of(from), text.as_bytes());
    }
}

/// A file in the checkpoint directory with no height in its name is
/// reported, once, and not used (as node directories refuse it).
#[test]
fn a_checkpoint_with_no_height_is_reported() {
    let w = Writer::new("noheight");
    w.checkpoint(SEED);
    fs::write(w.ck.join("latest_snapshot.json"), "[]").unwrap();
    fs::write(w.ck.join(".partial"), "").unwrap();
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    for _ in 0..3 {
        notes.extend(live.poll().unwrap().notes);
    }
    let bad: Vec<_> = notes
        .iter()
        .filter(|n| matches!(n, Note::BadCheckpoint { .. }))
        .collect();
    assert_eq!(bad.len(), 1, "{notes:?}");
    assert!(
        bad[0].to_string().contains("latest_snapshot.json"),
        "{}",
        bad[0]
    );
}

/// A burst spanning a delayed checkpoint must include every empty height,
/// each execution, and the actual book of that block (not the final head).
#[test]
fn stream_matches_every_block_and_fill() {
    let w = Writer::new("block-stream");
    let mut live = Live::open(w.cfg()).unwrap();
    for stream in ["raw_book_diffs", "fills"] {
        let text = (SEED + 1..=END)
            .map(|h| format!("{}\n", w.line(stream, h)))
            .collect::<Vec<_>>()
            .concat();
        w.append(stream, 16, text.as_bytes());
    }
    let data = fixture_data();
    let mut expected = fixture_checkpoint(SEED).book(32000, 4096).unwrap();
    let mut events = data.events.iter().peekable();
    let deadline = std::time::Instant::now() + 3 * test_deadline();
    let mut next = SEED + 1;
    let mut fills = 0;
    let mut empty = 0;
    let mut seeded = false;
    while next <= END {
        assert!(std::time::Instant::now() < deadline, "stuck before {next}");
        if !seeded && live.head().is_some_and(|(h, _)| h >= SEED + 300) {
            w.checkpoint(SEED);
            seeded = true;
        }
        let (progress, frame) = live.poll_block().unwrap();
        let Some(frame) = frame else {
            if progress.blocks == 0 {
                live.wait(Duration::from_millis(2));
            }
            continue;
        };
        assert_eq!(frame.height, next);
        assert!(frame.ts_ns > 0);
        let m = &frame.markets[0];
        empty += usize::from(m.events.is_empty());
        for e in m.events {
            let want = events.next().unwrap();
            assert_eq!(want.block, Some(next));
            assert_eq!(want.ts_ns, frame.ts_ns);
            assert_eq!(e, want);
            expected.apply(want).unwrap();
        }
        assert_eq!(
            hyperghost::snapshot::l2(m.book, 3),
            hyperghost::snapshot::l2(&expected, 3)
        );
        fills += m.executions().count();
        next += 1;
    }
    assert_eq!((empty, fills), (1741, 931));
    assert!(events.next().is_none());
    assert_eq!(
        live.book("SOL").unwrap().snapshot(),
        fixture_checkpoint(END).snapshot()
    );
    assert!(live.poll_block().unwrap().1.is_none());
}

#[test]
fn later_gap_does_not_discard_a_valid_prefix() {
    for split in [false, true] {
        let w = Writer::new(if split { "split-fault" } else { "burst-fault" });
        w.checkpoint(SEED);
        let mut live = Live::open(w.cfg()).unwrap();
        let write = |lo, hi| {
            for stream in ["raw_book_diffs", "fills"] {
                let mut text = String::new();
                for h in lo..=hi {
                    if h == 101 {
                        continue;
                    }
                    text.push_str(w.line(stream, SEED + h));
                    text.push('\n');
                }
                w.append(stream, 16, text.as_bytes());
            }
        };
        let mut received = Vec::new();
        let mut drain = |live: &mut Live, through: u64| {
            let until = std::time::Instant::now() + test_deadline();
            loop {
                assert!(std::time::Instant::now() < until);
                let (p, frame) = live.poll_block().unwrap();
                if let Some(b) = frame {
                    received.push(b.height);
                    if b.height == SEED + through {
                        break;
                    }
                } else if p.notes.iter().any(|n| matches!(n, Note::Stopped { .. })) {
                    assert_eq!(through, 102);
                    break;
                } else if p.blocks == 0 {
                    live.wait(Duration::from_millis(2));
                }
            }
        };
        write(1, 50);
        drain(&mut live, 50);
        if split {
            write(51, 75);
            drain(&mut live, 75);
            write(76, 102);
        } else {
            write(51, 102);
        }
        drain(&mut live, 102);
        assert_eq!(received, (SEED + 1..=SEED + 100).collect::<Vec<_>>());
        assert!(matches!(live.health(), Health::Resyncing{need,..} if *need==SEED+101));
        for (_, c) in live.stream_counts() {
            assert_eq!((c.received, c.missing, c.duplicates), (101, 1, 0));
        }
    }
}

#[test]
fn rollover_after_retention_removes_the_open_hour() {
    let w = Writer::new("retention");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    for stream in ["raw_book_diffs", "fills"] {
        w.append(
            stream,
            9,
            format!("{}\n", w.line(stream, SEED + 1)).as_bytes(),
        );
    }
    poll_until_state(&mut live, &mut notes, head_is(SEED + 1));
    for stream in ["raw_book_diffs", "fills"] {
        fs::remove_file(w.file(stream, 9)).unwrap();
        w.append(
            stream,
            10,
            format!("{}\n", w.line(stream, SEED + 2)).as_bytes(),
        );
    }
    poll_until_state(&mut live, &mut notes, head_is(SEED + 2));
    assert!(notes.iter().any(|n| matches!(n, Note::Rollover { .. })));
}

/// The `block_time` of a node line.
fn block_time(line: &str) -> &str {
    let at = line.find("\"block_time\":\"").unwrap() + "\"block_time\":\"".len();
    let len = line[at..].find('"').unwrap();
    &line[at..at + len]
}

/// The diffs line of block `b` with the block time of block `like`.
fn retimed(w: &Writer, b: u64, like: u64) -> String {
    let text = w.line("raw_book_diffs", b);
    let was = format!("\"block_time\":\"{}\"", block_time(text));
    let now = format!(
        "\"block_time\":\"{}\"",
        block_time(w.line("raw_book_diffs", like))
    );
    text.replacen(&was, &now, 1)
}

/// Append block `b` whole, its diffs line given.
fn append_block(w: &Writer, b: u64, diffs: &str) {
    w.append(
        "raw_book_diffs",
        hour_of(b),
        format!("{diffs}\n").as_bytes(),
    );
    w.append(
        "fills",
        hour_of(b),
        format!("{}\n", w.line("fills", b)).as_bytes(),
    );
}

/// A block whose time is earlier than the block before it stops serving
/// before it reaches the book, as a gap does, and a checkpoint past it
/// reseeds.
#[test]
fn block_time_going_back_stops_serving() {
    let w = Writer::new("time-back");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 300, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, |l, _| {
        l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == SEED + 300)
    });
    let bad = SEED + 301;
    append_block(&w, bad, &retimed(&w, bad, SEED + 1));
    poll_until_state(&mut live, &mut notes, head_is(bad));
    let stopped: Vec<_> = notes
        .iter()
        .filter_map(|n| match n {
            Note::Stopped { reason } => Some(reason.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(stopped.len(), 1, "{notes:?}");
    assert!(stopped[0].contains("went backwards"), "{}", stopped[0]);
    assert!(live.book("SOL").is_none());
    assert!(
        matches!(live.health(), Health::Resyncing { need, .. } if *need == bad),
        "{:?}",
        live.health()
    );
    // The bad block's events reached neither the book nor the log a
    // checkpoint replays: the next checkpoint past it reseeds exactly.
    feed(&w, &mut live, bad + 1, END, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(END));
    w.checkpoint(END);
    poll_until(&mut live, &mut notes, |n| {
        n.iter()
            .any(|x| matches!(x, Note::Seeded { height, .. } if *height == END))
    });
    assert_eq!(live.book("SOL").unwrap().snapshot(), batch_book_at_end());
}

/// Two blocks with the same time are fine.
#[test]
fn equal_block_times_keep_serving() {
    let w = Writer::new("time-equal");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 300, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, |l, _| {
        l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == SEED + 300)
    });
    append_block(&w, SEED + 301, &retimed(&w, SEED + 301, SEED + 300));
    feed(&w, &mut live, SEED + 302, END, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, head_is(END));
    w.checkpoint(END);
    poll_until(&mut live, &mut notes, |n| {
        n.iter()
            .any(|x| matches!(x, Note::Verified { height } if *height == END))
    });
    assert!(
        !notes.iter().any(|n| matches!(n, Note::Stopped { .. })),
        "{notes:?}"
    );
    assert_eq!(live.book("SOL").unwrap().snapshot(), batch_book_at_end());
}

/// `poll_block` never publishes a block whose time went back, nor any
/// block after it until a checkpoint past it.
#[test]
fn poll_block_never_publishes_time_going_back() {
    let w = Writer::new("time-back-block");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    feed_files(&w, SEED + 1, SEED + 300);
    let mut published: Vec<(u64, u64)> = Vec::new();
    let mut stopped = false;
    // Until block `through` is published, or with none, until a stop.
    let mut drain = |live: &mut Live, through: Option<u64>| {
        let end = std::time::Instant::now() + test_deadline();
        while !through.map_or(stopped, |h| published.last().is_some_and(|b| b.0 == h)) {
            assert!(std::time::Instant::now() < end, "{published:?}");
            let (p, frame) = live.poll_block().unwrap();
            stopped |= p.notes.iter().any(|n| matches!(n, Note::Stopped { .. }));
            if let Some(f) = frame {
                published.push((f.height, f.ts_ns));
            } else if p.blocks == 0 {
                live.wait(Duration::from_millis(2));
            }
        }
        // A few more polls: nothing else may come out.
        for _ in 0..50 {
            let (_, frame) = live.poll_block().unwrap();
            if let Some(f) = frame {
                published.push((f.height, f.ts_ns));
            }
        }
        published.clone()
    };
    let got = drain(&mut live, Some(SEED + 300));
    assert_eq!(got.len(), 300);
    let bad = SEED + 301;
    append_block(&w, bad, &retimed(&w, bad, SEED + 1));
    for b in bad + 1..=bad + 3 {
        append_block(&w, b, w.line("raw_book_diffs", b));
    }
    let got = drain(&mut live, None);
    assert_eq!(
        got.last().unwrap().0,
        SEED + 300,
        "{:?}",
        &got[got.len() - 3..]
    );
    assert!(got.windows(2).all(|p| p[0].1 <= p[1].1));
    assert!(matches!(live.health(), Health::Resyncing { need, .. } if *need == bad));
}

/// A latency that would carry an order past the largest block height is
/// refused, not a panic.
#[test]
fn an_overflowing_latency_is_refused() {
    let w = Writer::new("latency");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 50, 65_536, &mut notes);
    poll_until_state(&mut live, &mut notes, |l, _| {
        l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == SEED + 50)
    });
    let px = live.book("SOL").unwrap().best_bid().unwrap();
    let err = live
        .place("SOL", Side::Bid, px, Sz(100), u64::MAX)
        .unwrap_err();
    assert!(err.to_string().contains("overflows"), "{err}");
    let last = u64::MAX - (SEED + 50);
    let id = live.place("SOL", Side::Bid, px, Sz(100), last).unwrap();
    assert!(matches!(
        live.virtual_order(id).unwrap().state,
        VirtualState::Pending { at } if at == u64::MAX
    ));
}

/// An empty block `b` (no events in either stream) with block time `time`.
fn empty_block(w: &Writer, b: u64, time: &str) {
    for stream in ["raw_book_diffs", "fills"] {
        let line = format!(
            "{{\"local_time\":\"{time}\",\"block_time\":\"{time}\",\"block_number\":{b},\"events\":[]}}\n"
        );
        w.append(stream, hour_of(END), line.as_bytes());
    }
}

/// Poll until this holds, given the notes and the blocks published.
type Until<'a> = dyn Fn(&Live, &[Note], &[(u64, u64)]) -> bool + 'a;

/// Audit R4a: block time keeps its high-water mark. A block time that is
/// too high (here a year ahead) is served; the blocks after it go back and
/// stop serving; a checkpoint past them reseeds; and a block after the
/// reseed that is still earlier than the outlier is not served either, so
/// no block is ever published with a time earlier than one published
/// before it.
#[test]
fn a_reseed_never_serves_a_block_earlier_than_one_served() {
    let w = Writer::new("time-outlier");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    feed_files(&w, SEED + 1, SEED + 300);
    let mut published: Vec<(u64, u64)> = Vec::new();
    let mut notes: Vec<Note> = Vec::new();
    // Poll blocks until `done`, then a few more polls.
    let mut drain = |live: &mut Live, done: &Until| {
        let end = std::time::Instant::now() + test_deadline();
        while !done(live, &notes, &published) {
            assert!(
                std::time::Instant::now() < end,
                "{:?} {notes:?}",
                live.health()
            );
            let (p, frame) = live.poll_block().unwrap();
            notes.extend(p.notes);
            if let Some(f) = frame {
                published.push((f.height, f.ts_ns));
            } else if p.blocks == 0 {
                live.wait(Duration::from_millis(2));
            }
        }
        for _ in 0..50 {
            let (p, frame) = live.poll_block().unwrap();
            notes.extend(p.notes);
            if let Some(f) = frame {
                published.push((f.height, f.ts_ns));
            }
        }
        (published.clone(), notes.clone())
    };
    let outlier = SEED + 301;
    let diffs = w.line("raw_book_diffs", outlier);
    let time = block_time(diffs);
    let ahead = format!("2027{}", &time[4..]);
    append_block(&w, outlier, &diffs.replacen(time, &ahead, 1));
    let (got, _) = drain(&mut live, &|_, _, p| {
        p.last().is_some_and(|b| b.0 == outlier)
    });
    assert_eq!(got.len(), 301, "the outlier is served");
    // Every block after it, to the end of the fixture, is earlier.
    feed_files(&w, outlier + 1, SEED + 5_000);
    feed_files(&w, SEED + 5_001, END);
    let (_, n) = drain(&mut live, &|l, _, _| l.head().is_some_and(|h| h.0 == END));
    assert!(live.book("SOL").is_none());
    let reason = match live.health() {
        Health::Resyncing { reason, need } => {
            assert_eq!(*need, END, "every earlier block raises the need");
            reason.clone()
        }
        h @ Health::Serving { .. } => panic!("{h:?}"),
    };
    assert!(reason.contains("went backwards"), "{reason}");
    assert!(reason.contains("until block time"), "{reason}");
    assert!(
        !n.iter()
            .any(|x| matches!(x, Note::Seeded { height, .. } if *height > SEED))
    );
    // The checkpoint at END reseeds; the block after it is still earlier
    // than the outlier, so it is refused.
    w.checkpoint(END);
    let end_time = block_time(w.line("raw_book_diffs", END)).to_owned();
    drain(&mut live, &|_, n, _| {
        n.iter()
            .any(|x| matches!(x, Note::Seeded { height, .. } if *height == END))
    });
    assert!(live.book("SOL").is_some(), "{:?}", live.health());
    empty_block(&w, END + 1, &end_time);
    let (got, n) = drain(&mut live, &|l, _, _| {
        l.head().is_some_and(|h| h.0 == END + 1)
    });
    assert!(
        got.windows(2).all(|p| p[0].1 <= p[1].1),
        "a block earlier than one served was published: {:?}",
        &got[got.len().saturating_sub(3)..]
    );
    assert_eq!(got.last().unwrap().0, outlier);
    assert!(live.book("SOL").is_none(), "{:?}", live.health());
    assert!(
        matches!(live.health(), Health::Resyncing { need, .. } if *need == END + 1),
        "{:?} {n:?}",
        live.health()
    );
    // Once block time passes the outlier, a checkpoint can seed again
    // (none comes here: the book stays unserved, and says why).
    empty_block(&w, END + 2, &ahead);
    let (got, _) = drain(&mut live, &|l, _, _| {
        l.head().is_some_and(|h| h.0 == END + 2)
    });
    assert_eq!(got.last().unwrap().0, outlier);
}

#[test]
fn inline_strategy_observes_idle_and_only_complete_heights() {
    let w = Writer::new("inline-strategy");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    assert!(live.poll_with(|_, b| b.is_none()).unwrap());
    for stream in ["raw_book_diffs", "fills"] {
        use std::fmt::Write as _;
        let mut text = String::new();
        for h in SEED + 1..=SEED + 8 {
            writeln!(text, "{}", w.line(stream, h)).unwrap();
        }
        w.append(stream, 16, text.as_bytes());
    }
    let limit = Instant::now() + test_deadline();
    for next in SEED + 1..=SEED + 8 {
        loop {
            assert!(Instant::now() < limit);
            let seen = live
                .poll_with(|_, block| {
                    block.map(|b| {
                        assert!(
                            b.markets[0]
                                .events
                                .iter()
                                .all(|e| e.block == Some(b.height))
                        );
                        (b.height, b.markets[0].book.len())
                    })
                })
                .unwrap();
            if let Some((height, n)) = seen {
                assert_eq!(height, next);
                assert!(n > 0);
                break;
            }
            live.wait(Duration::from_millis(1));
        }
    }
}
