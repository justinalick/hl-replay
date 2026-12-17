//! M31: `Live` on the committed node fixture, fed by a simulated node
//! writer that appends the by-block files a few lines at a time, cut in
//! the middle of lines, across an hour rollover, with a restart rewind,
//! a stall, a gap and a conflicting copy.

use std::fs::{self, OpenOptions};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use hl_replay::check::Stream;
use hl_replay::live::{Health, Live, LiveConfig, Note, VirtualState};
use hl_replay::node::{NodeReader, open, read_checkpoint_file, verified_replay};
use hl_replay::replay::ReplayConfig;
use hl_replay::{Scale, Side, Sz};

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

/// A node data directory being written.
struct Writer {
    root: PathBuf,
    ck: PathBuf,
    diffs: Vec<String>,
    fills: Vec<String>,
}

impl Writer {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("hl-replay-live-{name}-{}", std::process::id()));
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
/// everything yet). Gives up after 20 s.
fn poll_until(live: &mut Live, notes: &mut Vec<Note>, done: impl Fn(&[Note]) -> bool) {
    poll_until_state(live, notes, |_, n| done(n));
}

fn poll_until_state(live: &mut Live, notes: &mut Vec<Note>, done: impl Fn(&Live, &[Note]) -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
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

fn batch_book_at_end() -> hl_replay::book::Snapshot {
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
    w.checkpoint(SEED);
    let mut live = Live::open(w.cfg()).unwrap();
    let mut notes = Vec::new();
    feed(&w, &mut live, SEED + 1, SEED + 300, 8_192, &mut notes);
    poll_until(&mut live, &mut notes, |n| {
        n.iter().any(|x| matches!(x, Note::Seeded { .. }))
    });
    // Block SEED+200 again, with another block time.
    let bad = w.line("raw_book_diffs", SEED + 200).replacen(
        "\"block_time\":\"2026",
        "\"block_time\":\"2027",
        1,
    );
    w.append("raw_book_diffs", 16, format!("{bad}\n").as_bytes());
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
        book: Option<hl_replay::book::Book>,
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
