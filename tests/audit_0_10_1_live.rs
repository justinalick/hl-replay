//! Audit of main after 0.10.1, live mode: each test failed before the fix
//! in the same commit and states what a correct implementation must do.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use hyperghost::book::Book;
use hyperghost::live::{Health, Live, LiveConfig, Note, VirtualState};
use hyperghost::node::{NodeReader, open, read_checkpoint_file};
use hyperghost::snapshot::decimal;
use hyperghost::{Scale, Side, Sz};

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

/// A node data directory being written (as in `tests/live_fixture.rs`).
struct Writer {
    root: PathBuf,
    ck: PathBuf,
    diffs: Vec<String>,
    fills: Vec<String>,
}

impl Writer {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "hyperghost-audit-live-{name}-{}",
            std::process::id()
        ));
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

    fn append(&self, stream: &str, bytes: &[u8]) {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(
                self.root
                    .join(format!("node_{stream}_by_block/hourly/20260206/16")),
            )
            .unwrap();
        f.write_all(bytes).unwrap();
    }

    fn line(&self, stream: &str, b: u64) -> &str {
        let i = usize::try_from(b - SEED - 1).unwrap();
        if stream == "fills" {
            &self.fills[i]
        } else {
            &self.diffs[i]
        }
    }

    /// Append blocks `from..=to` whole to both streams.
    fn blocks(&self, from: u64, to: u64) {
        for stream in ["raw_book_diffs", "fills"] {
            let mut text = String::new();
            for b in from..=to {
                text.push_str(self.line(stream, b));
                text.push('\n');
            }
            self.append(stream, text.as_bytes());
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

/// The book after block `h`, by plain offline replay of the fixture: the
/// checkpoint at `SEED` plus every event of blocks `..=h`.
fn offline_book(h: u64) -> Book {
    let base = format!("{DIR}/sol_{}_{END}", SEED + 1);
    let data = NodeReader::new("SOL", scale())
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let mut book = read_checkpoint_file(
        format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"),
        "SOL",
        scale(),
        Some(SEED),
    )
    .unwrap()
    .book(32_000, 4_096)
    .unwrap();
    for e in data.events.iter().take_while(|e| e.block <= Some(h)) {
        book.apply(e).unwrap();
    }
    book
}

/// File `book` as the L4 checkpoint at height `h` (the
/// `compute-l4-snapshots` shape the fixture checkpoints have).
fn file_checkpoint(w: &Writer, h: u64, book: &Book) {
    let sc = scale();
    let mut s = String::from("[[\"SOL\",[");
    for (i, (side, code)) in [(Side::Bid, "B"), (Side::Ask, "A")].into_iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push('[');
        let mut first = true;
        for (px, _) in book.levels_best_first(side) {
            for (oid, sz) in book.level_orders(side, px) {
                if !first {
                    s.push(',');
                }
                first = false;
                let _ = write!(
                    s,
                    "{{\"coin\":\"SOL\",\"side\":\"{code}\",\"limitPx\":\"{}\",\"sz\":\"{}\",\"oid\":{oid}}}",
                    decimal(i128::from(px.0), sc.px_decimals),
                    decimal(i128::from(sz.0), sc.sz_decimals),
                );
            }
        }
        s.push(']');
    }
    s.push_str("]]]");
    let tmp = w.ck.join(format!("sol_{h}_l4_checkpoint.json.tmp"));
    fs::write(&tmp, s).unwrap();
    fs::rename(&tmp, w.ck.join(format!("sol_{h}_l4_checkpoint.json"))).unwrap();
}

fn poll_until(live: &mut Live, notes: &mut Vec<Note>, done: impl Fn(&Live, &[Note]) -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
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

/// `poll_block` after a stop whose reseeding checkpoint is BELOW blocks
/// that were already published.
///
/// The node rewrites block SEED+200 with other content (node #136) when
/// the head is SEED+300: serving stops, and by the module's rule any
/// checkpoint at or after SEED+200 may reseed. Blocks SEED+301..=SEED+320
/// arrive, then the checkpoint at SEED+250 (a correct one: the offline
/// book after that block). `Live` reseeds from it and replays
/// SEED+251..=SEED+320, so `Live::book` is right. But `poll_block`'s
/// catch-up starts a second set of books at the checkpoint and applies to
/// them only the events of the blocks it still has to publish
/// (SEED+301..), never those of SEED+251..=SEED+300, which were published
/// before the stop.
///
/// Right answer (`LiveBlock::markets[..].book`: "Queue order after all
/// events at this height"; equivalence with offline replay): the book
/// published for block h equals checkpoint(SEED) + every event of blocks
/// ..=h, and `poll_block` does not fail on a log `seed` just validated.
#[test]
fn poll_block_catch_up_after_a_reseed_below_published_blocks_serves_the_labeled_book() {
    let w = Writer::new("catchup");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    w.blocks(SEED + 1, SEED + 300);
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut published = Vec::new();
    // 1. Serve and publish every block to SEED+300.
    while published.last() != Some(&(SEED + 300)) {
        assert!(Instant::now() < deadline, "stuck at {:?}", live.head());
        let (p, frame) = live.poll_block().unwrap();
        if let Some(f) = frame {
            published.push(f.height);
        } else if p.blocks == 0 {
            live.wait(Duration::from_millis(2));
        }
    }
    assert_eq!(published, (SEED + 1..=SEED + 300).collect::<Vec<_>>());
    // 2. A conflicting copy of block SEED+200 stops serving.
    let bad = w.line("raw_book_diffs", SEED + 200).replacen(
        "\"block_time\":\"2026",
        "\"block_time\":\"2027",
        1,
    );
    w.append("raw_book_diffs", format!("{bad}\n").as_bytes());
    let mut notes = Vec::new();
    while !notes.iter().any(|n| matches!(n, Note::Stopped { .. })) {
        assert!(Instant::now() < deadline, "no stop: {notes:?}");
        let (p, frame) = live.poll_block().unwrap();
        assert!(frame.is_none());
        notes.extend(p.notes);
    }
    assert!(
        matches!(live.health(), Health::Resyncing { need, .. } if *need == SEED + 200),
        "{:?}",
        live.health()
    );
    // 3. Twenty more blocks arrive while not serving.
    w.blocks(SEED + 301, SEED + 320);
    while live.head().map(|h| h.0) != Some(SEED + 320) {
        assert!(Instant::now() < deadline, "stuck at {:?}", live.head());
        let (p, frame) = live.poll_block().unwrap();
        assert!(frame.is_none());
        if p.blocks == 0 {
            live.wait(Duration::from_millis(2));
        }
    }
    // 4. A correct checkpoint at SEED+250 (at or after the bad block).
    file_checkpoint(&w, SEED + 250, &offline_book(SEED + 250));
    let mut frames: Vec<(u64, hyperghost::book::Snapshot)> = Vec::new();
    let mut failure = None;
    while frames.last().map(|f| f.0) != Some(SEED + 320) {
        assert!(
            Instant::now() < deadline,
            "stuck: {:?} {notes:?}",
            live.health()
        );
        match live.poll_block() {
            Ok((p, frame)) => {
                notes.extend(p.notes);
                if let Some(f) = frame {
                    frames.push((f.height, f.markets[0].book.snapshot()));
                } else if p.blocks == 0 {
                    live.wait(Duration::from_millis(2));
                }
            }
            Err(e) => {
                failure = Some(e.to_string());
                break;
            }
        }
    }
    assert!(
        notes
            .iter()
            .any(|n| matches!(n, Note::Seeded { height, .. } if *height == SEED + 250)),
        "{notes:?}"
    );
    // The view's own book is right (seed replayed SEED+251..=SEED+320).
    assert_eq!(
        live.book("SOL")
            .unwrap()
            .snapshot()
            .diff(&offline_book(SEED + 320).snapshot()),
        None
    );
    for (h, got) in &frames {
        assert_eq!(
            got.diff(&offline_book(*h).snapshot()),
            None,
            "the book published for block {h} is not the book after block {h}"
        );
    }
    assert_eq!(
        failure,
        None,
        "poll_block failed replaying a log that seed() had just validated \
         (published so far: {:?})",
        frames.iter().map(|f| f.0).collect::<Vec<_>>()
    );
}

/// A checkpoint mismatch reseeds the book but keeps hypothetical orders
/// resting with the queue they had on the book that was just found wrong.
///
/// Every other way serving stops goes through `Live::stop`, which drops
/// resting and pending hypothetical orders ("book stopped: ..."), because
/// the book their queue was counted on is no longer the served book.
/// `verify` sets `Health::Resyncing` by hand on a mismatch and calls
/// `seed`, so the orders stay `Resting` (with `ahead()` from the refuted
/// book) across the reseed, and even when the reseed fails and no book is
/// served at all.
///
/// Right answer: `Dropped`, as after any other stop (module doc: a
/// mismatch is a stop; a resting order's queue is "tracked on every later
/// event" of the served book, which it no longer is).
#[test]
fn a_checkpoint_mismatch_drops_hypothetical_orders_like_any_other_stop() {
    let w = Writer::new("mismatch-virtual");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    w.blocks(SEED + 1, SEED + 500);
    poll_until(&mut live, &mut notes, |l, _| {
        l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == SEED + 500)
    });
    // A bid well below the market: it rests and nothing fills it.
    let best = live.book("SOL").unwrap().best_bid().unwrap();
    let px = hyperghost::Px(best.0 - 1_000);
    let id = live.place("SOL", Side::Bid, px, Sz(1_000), 1).unwrap();
    w.blocks(SEED + 501, SEED + 510);
    poll_until(&mut live, &mut notes, |l, _| {
        l.head().is_some_and(|h| h.0 == SEED + 510)
    });
    assert_eq!(live.virtual_order(id).unwrap().state, VirtualState::Resting);
    // The seed's book, filed as if it were the book after block SEED+400:
    // the served book is refuted.
    fs::copy(
        format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"),
        w.ck.join(format!("sol_{}_l4_checkpoint.json.gz", SEED + 400)),
    )
    .unwrap();
    poll_until(&mut live, &mut notes, |_, n| {
        n.iter()
            .any(|x| matches!(x, Note::Stopped { reason } if reason.contains("differs")))
    });
    let v = live.virtual_order(id).unwrap();
    assert!(
        matches!(v.state, VirtualState::Dropped(_)),
        "after the mismatch (health {:?}, book served: {}) the order is still {:?} with ahead {:?}",
        live.health(),
        live.book("SOL").is_some(),
        v.state,
        v.ahead()
    );
}

/// An order placed while the book is not served is neither refused nor
/// dropped: it stays `Pending { at }` through the reseed (which replays
/// the log without it) and arrives in whatever block is applied first
/// after serving resumes, hundreds of blocks after `at`.
///
/// Right answer: `VirtualState::Pending::at` is "rests at block `at`" and
/// `place_order` says the order "arrives in the block `latency` blocks
/// after the current head". Orders pending when serving stops are dropped
/// by `Live::stop`; one placed during the outage must be refused or
/// dropped the same way, not applied to a later block.
#[test]
fn an_order_placed_while_not_serving_does_not_arrive_blocks_late() {
    let w = Writer::new("placed-resyncing");
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    w.blocks(SEED + 1, SEED + 100);
    poll_until(&mut live, &mut notes, |l, _| {
        l.head().is_some_and(|h| h.0 == SEED + 100)
    });
    assert!(live.book("SOL").is_none());
    let placed = live.place_order(
        "SOL",
        Side::Bid,
        hyperghost::Px(600_000),
        Sz(100),
        hyperghost::sim::Tif::Ioc,
        1,
    );
    let id = match placed {
        Ok(id) => id,
        Err(e) => {
            // Refused because the book is not served: fine.
            assert!(e.to_string().contains("serv"), "{e}");
            return;
        }
    };
    w.blocks(SEED + 101, SEED + 300);
    poll_until(&mut live, &mut notes, |l, _| {
        l.head().is_some_and(|h| h.0 == SEED + 300)
    });
    w.checkpoint(SEED);
    poll_until(&mut live, &mut notes, |l, _| l.book("SOL").is_some());
    w.blocks(SEED + 301, SEED + 301);
    poll_until(&mut live, &mut notes, |l, _| {
        l.head().is_some_and(|h| h.0 == SEED + 301)
    });
    let v = live.virtual_order(id).unwrap();
    let late: Vec<u64> = v
        .taker_fills
        .iter()
        .map(|f| f.0)
        .filter(|&b| b != SEED + 101)
        .collect();
    assert!(
        late.is_empty() && !matches!(v.state, VirtualState::Pending { at } if at <= SEED + 301),
        "order due at block {} ended {:?} with taker fills in blocks {late:?}",
        SEED + 101,
        v.state
    );
}

/// A line whose `block_number` is `u64::MAX` reaches `b + 1` in
/// `Tail::line` (and `head + 1` after it): a panic in a debug build, a
/// wrap to block 0 in release. Without the fix this test fails only in a
/// debug build (`cargo test`); a release build wraps and still passes.
///
/// Right answer (module doc and `LiveError`: "bad data only stops
/// serving"): `Health::Resyncing`, no panic.
#[test]
fn a_block_number_at_the_u64_limit_stops_serving_without_a_panic() {
    let w = Writer::new("max-block");
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    w.blocks(SEED + 1, SEED + 50);
    poll_until(&mut live, &mut notes, |l, _| {
        l.book("SOL").is_some() && l.head().is_some_and(|h| h.0 == SEED + 50)
    });
    let t = "2026-12-16T19:20:00.000000000";
    let last = format!(
        "{{\"local_time\":\"{t}\",\"block_time\":\"{t}\",\"block_number\":{},\"events\":[]}}\n",
        u64::MAX
    );
    for stream in ["raw_book_diffs", "fills"] {
        w.append(stream, last.as_bytes());
    }
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for _ in 0..200 {
            live.poll().unwrap();
            if matches!(live.health(), Health::Resyncing { .. }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }));
    assert!(r.is_ok(), "Live::poll panicked on a line of input data");
    assert!(matches!(live.health(), Health::Resyncing { .. }));
}

/// A checkpoint file named with height `u64::MAX` reaches `h + 1` in
/// `Live::open`. As above, only a debug build fails without the fix.
///
/// Right answer: the file is ignored or reported (`Note::BadCheckpoint`),
/// and `open` returns.
#[test]
fn a_checkpoint_named_at_the_u64_limit_does_not_panic_open() {
    let w = Writer::new("max-checkpoint");
    w.blocks(SEED + 1, SEED + 5);
    fs::write(w.ck.join(format!("{}.json", u64::MAX)), "[]").unwrap();
    let cfg = w.cfg();
    let r = std::panic::catch_unwind(move || Live::open(cfg).map(|_| ()));
    assert!(r.is_ok(), "Live::open panicked on a checkpoint file name");
}
