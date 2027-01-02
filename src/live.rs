//! A live L4 book from a running node (ROADMAP M31, `hyperghost live`).
//!
//! [`Live`] tails the hourly `--batch-by-block` files a non-validator node
//! is writing (raw book diffs, fills, and order statuses when present),
//! decodes each block as [`crate::node::NodeReader`] would, applies it to
//! one [`Book`] per market, and checks the book against every L4
//! checkpoint that appears. It is a library with a polling loop, not a
//! server: call [`Live::poll`] (or [`Live::run`]) and read the books
//! between calls.
//!
//! # What is served, and when
//!
//! The book is served ([`Health::Serving`]) only after it was seeded from a
//! checkpoint and every block since then was read from all streams with no
//! gap, no conflicting copy, and no book error. Between two checkpoints
//! the book has passed the book's own checks on every event (an unknown
//! order, a size that does not match or an `insertBefore` that names an
//! order not at that level is an error); equality with the exchange's own
//! state, queue order included, is confirmed at each checkpoint, as in
//! [`crate::node::verified_replay`]. [`Health::Serving::verified`] says at
//! which block it was last confirmed. One background comparison at a time
//! replays a frozen log through the next checkpoint. Its result takes
//! effect on a subsequent poll. New blocks still count against the same
//! unverified limit until an exact match is published.
//!
//! Anything else stops serving ([`Health::Resyncing`], and
//! [`Live::book`] returns `None`), with the reason, until a checkpoint at
//! or after the bad block arrives; the book is then seeded from it and the
//! blocks read since are applied. The rules are those of
//! [`crate::check`]:
//!
//! - a block missing from a stream (a writer that stalled and dropped
//!   blocks, [node #154](https://github.com/hyperliquid-dex/node/issues/154))
//!   is a gap;
//! - a block written again (a restart rewinds the by-block output,
//!   [node #136](https://github.com/hyperliquid-dex/node/issues/136)) is
//!   compared on its `block_time` and `events`: the same copy is dropped,
//!   a different one is a conflict, never merged;
//! - a line cut off at the end of an hour file the node has moved on from
//!   is dropped (its block then shows up as a gap if no copy follows);
//! - a block whose block time is earlier than the latest block time read
//!   (equal is fine) stops serving before it reaches the book; that time
//!   is a high-water mark, never lowered, so after a time that is too
//!   high, blocks stay refused (each raises the checkpoint needed) until
//!   block time passes it: no block is served earlier than one served
//!   before;
//! - a checkpoint that differs from the book is a mismatch: the book is
//!   seeded again from that checkpoint, and said so;
//! - no checkpoint for [`LiveConfig::max_unverified`] blocks stops serving:
//!   a book that cannot be checked is not served.
//!
//! A finished compressed hour (`.gz` or `.zst`) is decoded to its end
//! (every gzip CRC, every zstd frame and its checksum) before any of its
//! blocks is used, so a damaged hour is an
//! error ([`LiveError::Io`]) with none of its blocks applied. The check
//! and the read use one open file, rewound between them, so the bytes
//! served are the bytes checked (audit R4b). The check runs on a thread of
//! its own, one per stream: [`Live::poll`] returns without new blocks until
//! it is done. A damaged hour is an error from `poll` once every block
//! before it is served, and is checked again by later polls. The hour is
//! normally decoded twice, the second time as it is read. Startup also
//! checks the preceding nonempty hour for overlapping blocks. When
//! seeking into the latest growing hour, the validator can retain a
//! predecessor suffix under 1 MiB to avoid a second pass over that file.
//! For an existing checkpoint, plain startup hours are scanned in file
//! order because restart rewinds can hide earlier overlapping blocks.
//! Only a fresh info-server snapshot uses the fast jump into a plain
//! hour, assuming ascending heights in the skipped prefix.
//! A reseed reads no file again.
//!
//! A stall (one stream behind the others, or no new block, for
//! [`LiveConfig::stall`]) is reported ([`Note::Stall`]) and the book
//! stays served: it is still exact as of [`Live::head`], only older.
//!
//! # Checkpoints
//!
//! Checkpoint files are read from [`LiveConfig::checkpoints`], named by
//! height, as [`crate::source::NodeDir`] reads them: the output of
//! `hl-node compute-l4-snapshots` on the node's periodic state, or an info
//! server `fileSnapshot` with `l4Snapshots`. With
//! [`LiveConfig::info_server`] set, [`Live`] asks the node's info server
//! for one every [`LiveConfig::snapshot_every`] and files it there itself.
//! Checkpoints are read on a background thread, so a large one does not
//! hold up the book.
//!
//! # Hypothetical orders
//!
//! [`Live::place_order`] places a hypothetical order (it pays no priority
//! fee) after a latency in blocks, sorted into its block as the offline
//! simulator sorts it: a post-only order rests at the back of its level
//! or is rejected if it would cross; a GTC or IOC order takes what
//! crosses, level by level, from the book as it stands there (no impact:
//! the real book is not changed), and a GTC remainder rests. A resting one
//! is tracked with [`crate::sim::Queue`], the simulator's own queue model,
//! on every later event. Those that rest in one market share its flow, each
//! lot filling at most one of them, unless [`LiveConfig::flow`] says
//! otherwise. On the node fixture they end exactly as the
//! simulator ends the same orders (`tests/live_fixture.rs`). [`Live::queue_ahead`] gives the size
//! ahead of a real resting order by oid, or by cloid with
//! [`Live::watch_cloid`] when the node writes order statuses.

#[cfg(test)]
mod active_tests;
pub mod demo;
mod placement;
mod rates;
mod verification;

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::hash::Hasher as _;

use crate::book::Book;
use crate::check::Stream;
use crate::event::{Class, Event, EventKind, Side};
use crate::node::{self, Checkpoint, LiveDecoder, NodeReader, PaidTaker};
use crate::num::{Px, Scale, Sz};
use crate::sim::{
    Flow, PRIORITY_FEES_LIVE_NS, Queue, RankedTaker, Tif, alo_window_open, event_sizes,
    ioc_lead_blocks, lots_offered, note_block_time, outbid_tail, outranked_until, priority_key,
};
use crate::source::height_in_name;
use rates::Rates;

/// Settings for [`Live::open`].
#[derive(Clone, Debug)]
pub struct LiveConfig {
    /// The node's data directory (`~/hl/data`).
    pub root: PathBuf,
    /// Directory of L4 checkpoint files named by height.
    pub checkpoints: PathBuf,
    /// Markets: coin and the scale of its prices and sizes.
    pub markets: Vec<(String, Scale)>,
    /// Use the order statuses stream: `None` uses it when the node writes
    /// it.
    pub statuses: Option<bool>,
    /// How long a stream may stay behind the others, or the node write
    /// nothing, before [`Note::Stall`].
    pub stall: Duration,
    /// Blocks the book may run past its last checkpoint before it stops
    /// being served. A node saves its state every 10,000 blocks.
    pub max_unverified: u64,
    /// The node's info server (`127.0.0.1:3001`), to ask for checkpoints.
    pub info_server: Option<String>,
    /// How often to ask the info server for a checkpoint. It is asked
    /// sooner when the book is half of [`Self::max_unverified`] past the
    /// last one, as when a node catches up.
    pub snapshot_every: Duration,
    /// Delete the info-server snapshots this view took itself once a
    /// later checkpoint has matched (each is hundreds of MB on mainnet:
    /// kept, they fill about 2 GB an hour at the default interval). Files
    /// it did not write are never deleted.
    pub prune_snapshots: bool,
    /// Watch the stream and checkpoint directories for changes (inotify
    /// on Linux, through the `notify` crate), so [`Live::wait`] and
    /// [`Live::run`] wake as soon as the node writes. If the watch can't be
    /// set up, live mode polls instead ([`Live::watch_error`]).
    pub watch: bool,
    /// While watching: the longest [`Live::wait`] waits with no change
    /// seen before it returns anyway, so a missed notification costs at
    /// most this.
    pub rescan_every: Duration,
    /// When not watching: how long [`Live::run`] sleeps when there is
    /// nothing new.
    pub poll_every: Duration,
    /// Bytes of lines held per stream while another stream is behind.
    /// Past it the stream is left on disk until the others catch up, so a
    /// node that stops writing one stream can't fill memory with the rest.
    pub max_read_ahead: usize,
    /// Read what other post-only orders pay for priority from the node's
    /// `replica_cmds`, so that a hypothetical one can pay too
    /// ([`Live::place_order_paying`]). `None` reads nothing.
    pub priority: Option<PriorityFeed>,
    /// The price of HYPE in USDC, to turn the fees historical takers paid
    /// (in HYPE) into rates ([`Live::set_hype_px`]). Not needed with
    /// [`Self::priority`], which gives the rates themselves.
    pub hype_px: Option<f64>,
    /// Whether the hypothetical orders resting in one market share its
    /// flow, as in the simulator ([`crate::sim::SimConfig::flow`]). They do
    /// by default; use [`Flow::PerOrder`] for unrelated what-ifs.
    pub flow: Flow,
}

/// Where [`Live`] reads priority rates from.
#[derive(Clone, Debug)]
pub struct PriorityFeed {
    /// The node's `replica_cmds` directory (`~/hl/data/replica_cmds`). The
    /// node must run with `--replica-cmds-style actions-and-responses`:
    /// the default style leaves out the responses, which name the orders.
    pub replica_cmds: PathBuf,
    /// Asset ids of the view's markets (BTC 0, ETH 1, SOL 5; see
    /// `docs/multi-market.md` for HIP-3).
    pub assets: Vec<u32>,
    /// The longest a block waits for its rates. It waits only while a
    /// hypothetical order's place depends on them, and, once the feed was
    /// late, not again until the feed's newest block is no more than this
    /// older than the block before the one being read.
    pub wait: Duration,
}

impl PriorityFeed {
    /// A feed from `replica_cmds` for `assets`, waiting up to 200 ms.
    pub fn new(replica_cmds: impl Into<PathBuf>, assets: &[u32]) -> Self {
        Self {
            replica_cmds: replica_cmds.into(),
            assets: assets.to_vec(),
            wait: Duration::from_millis(200),
        }
    }
}

impl LiveConfig {
    /// Settings for `root`, checkpoints in `checkpoints`, and the markets
    /// given; the rest default (stall 5 s, 30,000 unverified blocks, no
    /// info server, watch for changes and look anyway every 100 ms; with no
    /// watch, poll every 2 ms).
    pub fn new(
        root: impl Into<PathBuf>,
        checkpoints: impl Into<PathBuf>,
        markets: &[(&str, Scale)],
    ) -> Self {
        Self {
            root: root.into(),
            checkpoints: checkpoints.into(),
            markets: markets.iter().map(|&(c, s)| (c.to_owned(), s)).collect(),
            statuses: None,
            stall: Duration::from_secs(5),
            max_unverified: 30_000,
            info_server: None,
            snapshot_every: Duration::from_secs(600),
            prune_snapshots: true,
            watch: true,
            rescan_every: Duration::from_millis(100),
            poll_every: Duration::from_millis(2),
            max_read_ahead: 64 << 20,
            priority: None,
            hype_px: None,
            flow: Flow::default(),
        }
    }
}

/// Errors that stop [`Live`] itself (bad data only stops serving).
#[derive(Debug)]
pub enum LiveError {
    /// The configuration cannot work.
    Config(String),
    /// Filesystem failure.
    Io(io::Error),
}

impl std::fmt::Display for LiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config(m) => write!(f, "{m}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LiveError {}

impl From<io::Error> for LiveError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Whether the book is served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    /// Serving: seeded from a checkpoint and matched at `verified`, the
    /// last checkpoint, with every block since read cleanly.
    Serving {
        /// Height of the last checkpoint the book matched.
        verified: u64,
    },
    /// Not serving until a checkpoint at or after block `need` arrives.
    Resyncing {
        /// Why.
        reason: String,
        /// The lowest checkpoint height that can seed the book again.
        need: u64,
    },
}

/// Something [`Live::poll`] saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The book was seeded from the checkpoint at `height` and the blocks
    /// read since were applied: serving.
    Seeded {
        /// Checkpoint height.
        height: u64,
        /// Blocks applied after it.
        caught_up: u64,
    },
    /// The book matched the checkpoint at `height`, queue order included.
    Verified {
        /// Checkpoint height.
        height: u64,
    },
    /// Serving stopped ([`Health::Resyncing`]).
    Stopped {
        /// Why.
        reason: String,
    },
    /// A stream started repeating blocks the node had already written,
    /// with the same content (a restart): dropped. One note per run.
    Repeat {
        /// Stream.
        stream: Stream,
        /// Block.
        block: u64,
    },
    /// A stream moved to its next hourly file.
    Rollover {
        /// Stream.
        stream: Stream,
        /// The new file.
        file: PathBuf,
    },
    /// A line cut off at the end of an hourly file was dropped.
    Truncated {
        /// Stream.
        stream: Stream,
        /// Bytes dropped.
        bytes: usize,
    },
    /// Nothing new for block `block` from `stream` for `waited`.
    Stall {
        /// Stream waited for.
        stream: Stream,
        /// The block waited for.
        block: u64,
        /// How long so far.
        waited: Duration,
    },
    /// A checkpoint file could not be used.
    BadCheckpoint {
        /// File.
        file: PathBuf,
        /// Why.
        reason: String,
    },
}

impl std::fmt::Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Note::Seeded { height, caught_up } => {
                format!("seeded from checkpoint {height}, caught up {caught_up} blocks: serving")
            }
            Note::Verified { height } => format!("book matches checkpoint {height}"),
            Note::Stopped { reason } => format!("STOPPED serving: {reason}"),
            Note::Repeat { stream, block } => format!(
                "{} repeats blocks from {block} (same content, dropped)",
                stream.name()
            ),
            Note::Rollover { stream, file } => {
                format!("{} moved to {}", stream.name(), file.display())
            }
            Note::Truncated { stream, bytes } => {
                format!("{}: dropped a cut-off line of {bytes} bytes", stream.name())
            }
            Note::Stall {
                stream,
                block,
                waited,
            } => format!(
                "stall: waited {:.1} s for block {block} from {}",
                waited.as_secs_f64(),
                stream.name()
            ),
            Note::BadCheckpoint { file, reason } => {
                format!("checkpoint {} unusable: {reason}", file.display())
            }
        };
        f.write_str(&s)
    }
}

/// What one [`Live::poll`] did.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// Blocks decoded (applied to the book when serving).
    pub blocks: u64,
    /// Notes, in order.
    pub notes: Vec<Note>,
}

/// Timings since [`Live::open`], in nanoseconds.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Blocks decoded.
    pub blocks: u64,
    /// Events applied.
    pub events: u64,
    /// Worker time replaying and comparing a checkpoint, excluding file IO
    /// and time waiting for the next poll to publish a completed result.
    pub verification_hist: Histogram,
    /// Per block: from the node writing the block's last line
    /// (`local_time`) to the book holding it. Only blocks read while the
    /// node was writing them (not catch-up), the last 100,000, in no
    /// particular order.
    pub latency_ns: Vec<u64>,
    /// Blocks `latency_ns` was measured on since [`Live::open`].
    pub latency_seen: u64,
    /// Per block: time to decode and apply it, once its lines were read;
    /// the last 100,000 blocks, in no particular order.
    pub cost_ns: Vec<u64>,
    /// Total time reading, splitting and hashing new lines, over polls that
    /// found some (divide by `blocks` for a per-block figure).
    pub read_ns: u64,
    /// Every block's latency (as `latency_ns`) since [`Live::open`].
    pub latency_hist: Histogram,
    /// Every block's cost (as `cost_ns`) since [`Live::open`].
    pub cost_hist: Histogram,
    /// Entire polling calls including idle and error calls.
    pub poll_hist: Histogram,
    /// Entire single-block calls that produced a frame, including catch-up.
    pub delivery_hist: Histogram,
    /// Last node write to delivery of a fresh frame. Excludes catch-up,
    /// missing write times and ordinary poll calls.
    pub write_to_delivery_hist: Histogram,
}

/// Upper bounds of the [`Histogram`] buckets, ns: 50 us to 60 s.
const BUCKETS: [u64; 16] = [
    50_000,
    100_000,
    250_000,
    500_000,
    1_000_000,
    2_500_000,
    5_000_000,
    10_000_000,
    25_000_000,
    50_000_000,
    100_000_000,
    250_000_000,
    1_000_000_000,
    2_500_000_000,
    10_000_000_000,
    60_000_000_000,
];

/// Durations counted by size, in constant memory.
#[derive(Clone, Debug, Default)]
pub struct Histogram {
    /// One count per bucket, and one for anything longer.
    counts: [u64; BUCKETS.len() + 1],
    sum_ns: u64,
    max_ns: Option<u64>,
}

impl Histogram {
    /// Record one duration in nanoseconds.
    pub fn add(&mut self, ns: u64) {
        self.max_ns = Some(self.max_ns.unwrap_or_default().max(ns));
        self.counts[BUCKETS.partition_point(|&b| b < ns)] += 1;
        self.sum_ns = self.sum_ns.saturating_add(ns);
    }

    /// Longest duration in ns, or None before the first sample.
    #[must_use]
    pub fn max_ns(&self) -> Option<u64> {
        self.max_ns
    }

    /// Durations counted.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.counts.iter().sum()
    }

    /// Their sum, ns.
    #[must_use]
    pub fn sum_ns(&self) -> u64 {
        self.sum_ns
    }

    /// For each bucket, its upper bound in ns (`None`: no bound) and how
    /// many durations were at most that.
    pub fn cumulative(&self) -> impl Iterator<Item = (Option<u64>, u64)> + '_ {
        let mut n = 0;
        self.counts.iter().enumerate().map(move |(i, c)| {
            n += c;
            (BUCKETS.get(i).copied(), n)
        })
    }
}

impl Stats {
    /// The `q` quantile (0 to 1) of `v`, or `None` if empty.
    #[must_use]
    pub fn quantile(v: &[u64], q: f64) -> Option<u64> {
        if v.is_empty() {
            return None;
        }
        let mut s = v.to_vec();
        s.sort_unstable();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let i = ((s.len() - 1) as f64 * q.clamp(0.0, 1.0)).round() as usize;
        Some(s[i])
    }
}

const MAX_SAMPLES: usize = 100_000;

/// Keep the last `cap` samples: `seen` counts those before this one.
fn keep_last(v: &mut Vec<u64>, seen: u64, x: u64, cap: usize) {
    if v.len() < cap {
        v.push(x);
    } else {
        let i = usize::try_from(seen % cap as u64).expect("below cap");
        v[i] = x;
    }
}

/// A hypothetical order's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VirtualState {
    /// Waiting out its latency: rests at block `at`.
    Pending {
        /// First block it rests in.
        at: u64,
    },
    /// Resting.
    Resting,
    /// Filled in full.
    Filled,
    /// An IOC order whose unfilled part expired when it arrived (its
    /// taker fills, if any, are in [`VirtualOrder::taker_fills`]).
    Expired,
    /// Refused or dropped, and why.
    Dropped(String),
}

/// A hypothetical order placed with [`Live::place`].
#[derive(Clone, Debug)]
pub struct VirtualOrder {
    /// Market index ([`Live::markets`]).
    pub market: usize,
    /// Side.
    pub side: Side,
    /// Price.
    pub px: Px,
    /// Size.
    pub sz: Sz,
    /// Time in force.
    pub tif: Tif,
    /// State.
    pub state: VirtualState,
    /// Fills while resting (maker), at its price: block and size.
    pub fills: Vec<(u64, Sz)>,
    /// Fills on arrival (taker): block, price of the level taken, size.
    pub taker_fills: Vec<(u64, Px, Sz)>,
    /// The priority rate it pays, in units of 10^-8 of notional (10,000 is
    /// 1 bp).
    pub rate: u64,
    /// Priority fee charged so far, in the raw units of
    /// [`crate::sim::Simulator::try_alo_priority_fees`]: on the size it
    /// rested with for a post-only order, on what it took for an IOC one.
    pub priority_fee: u128,
    /// Blocks whose priority rates were not read in time while they
    /// mattered to its place ([`LiveConfig::priority`]). In those, the
    /// adds the data shows jumping (`insertBefore`) went ahead of a
    /// post-only order and no others did, and takers were ranked as
    /// without the feed.
    pub rates_missing: u64,
    queue: Option<Queue>,
    /// Its place in time among the hypothetical orders, once it rests.
    rested_at: u64,
}

impl VirtualOrder {
    /// Size ahead of it in the queue, while resting.
    #[must_use]
    pub fn ahead(&self) -> Option<Sz> {
        if self.state != VirtualState::Resting {
            return None;
        }
        self.queue.as_ref().map(Queue::ahead)
    }

    /// Size not yet filled (for an expired IOC order, the part that
    /// expired).
    #[must_use]
    pub fn remaining(&self) -> Sz {
        let taken: u64 = self.taker_fills.iter().map(|f| f.2.0).sum();
        self.queue
            .as_ref()
            .map_or(Sz(self.sz.0 - taken), Queue::remaining)
    }

    /// Size it went ahead of when it was placed, by its priority rate.
    #[must_use]
    pub fn jumped(&self) -> Sz {
        self.queue.as_ref().map_or(Sz(0), Queue::jumped)
    }

    /// Size that went ahead of it by priority while it rested.
    #[must_use]
    pub fn passed(&self) -> Sz {
        self.queue.as_ref().map_or(Sz(0), Queue::passed)
    }

    fn charge(&mut self, px: Px, sz: u64) {
        let raw = u128::from(px.0.unsigned_abs())
            .saturating_mul(u128::from(sz))
            .saturating_mul(u128::from(self.rate));
        self.priority_fee = self.priority_fee.saturating_add(raw);
    }
}

/// One line read from a stream.
struct Got {
    block: u64,
    line: Vec<u8>,
    written_ns: u64,
    /// Read while the node was writing (not catch-up of older lines).
    fresh: bool,
}

#[derive(Deserialize)]
struct Head<'a> {
    #[serde(default, borrow)]
    local_time: Option<&'a str>,
    #[serde(borrow)]
    block_time: &'a str,
    block_number: u64,
    #[serde(borrow)]
    events: &'a RawValue,
}

fn head(line: &[u8]) -> Result<(u64, u64, u64), String> {
    let h: Head<'_> = serde_json::from_slice(line).map_err(|e| e.to_string())?;
    let mut hasher = FxHasher::default();
    hasher.write(h.block_time.as_bytes());
    hasher.write_u8(0);
    hasher.write(h.events.get().as_bytes());
    let written = h
        .local_time
        .and_then(|t| node::parse_time_ns(t).ok())
        .unwrap_or(0);
    Ok((h.block_number, hasher.finish(), written))
}

/// What a stream's tail found besides lines.
enum Trouble {
    Gap { from: u64, to: u64 },
    Conflict(u64),
    Malformed(u64, String),
}

/// Cumulative line counts since opening a node stream. Counts include read-ahead.
#[derive(Debug, Default, Clone, Copy)]
pub struct StreamCounts {
    /// Distinct advancing heights read.
    pub received: u64,
    /// Heights skipped between consecutive advancing lines.
    pub missing: u64,
    /// Repeated heights including conflicting copies.
    pub duplicates: u64,
}

/// Follows one stream's hourly files.
struct Tail {
    counts: StreamCounts,
    stream: Stream,
    dir: PathBuf,
    path: Option<PathBuf>,
    src: Option<Box<dyn Read>>,
    archive: Option<Receiver<io::Result<CheckedHour>>>,
    /// A damaged hour, reported once every line before it was taken.
    archive_error: Option<io::Error>,
    /// The hour to check again after that report: it may be repaired.
    retry: Option<PathBuf>,
    archive_wake: Option<SyncSender<()>>,
    cpus: placement::Cpus,
    /// Plain files grow; compressed ones are finished hours.
    growing: bool,
    buf: Vec<u8>,
    partial: Vec<u8>,
    // One buffer per stream is enough when the writer appends one line.
    spare: Vec<u8>,
    /// Jump past historical output at a freshly requested snapshot.
    jump_to: Option<u64>,
    /// Blocks before this are skipped.
    start: u64,
    /// Next block expected, once the first is read.
    next: Option<u64>,
    /// Copy hashes in arrival order. Each contiguous run stores just its
    /// first height and the zero-based position of that hash before eviction.
    hashes: VecDeque<u64>,
    runs: VecDeque<(u64, u64)>,
    out: VecDeque<Got>,
    /// Bytes of the lines in `out`.
    queued: usize,
    last_line: Instant,
    last_list: Option<Instant>,
    read_state: ReadState,
    caught_up: bool,
    /// Inside a run of repeated blocks (one note per run).
    repeating: bool,
}

// Single-block delivery should not scan megabytes of future JSON before
// handing the next block to the strategy. Bulk polling keeps the large reads.
const DELIVERY_CHUNK: usize = 64 << 10;
const READ_CHUNK: usize = 4 << 20;

impl Tail {
    fn new(stream: Stream, dir: PathBuf) -> Self {
        Self {
            stream,
            dir,
            counts: StreamCounts::default(),
            path: None,
            src: None,
            archive: None,
            archive_error: None,
            retry: None,
            archive_wake: None,
            cpus: placement::asked(),
            growing: false,
            buf: vec![0; READ_CHUNK],
            partial: Vec::new(),
            spare: Vec::new(),
            jump_to: None,
            start: 0,
            next: None,
            hashes: VecDeque::new(),
            runs: VecDeque::new(),
            out: VecDeque::new(),
            queued: 0,
            last_line: Instant::now(),
            last_list: None,
            read_state: ReadState::Probe,
            caught_up: false,
            repeating: false,
        }
    }

    /// Start reading at the hourly file holding block `from`.
    fn seek(&mut self, from: u64) -> io::Result<()> {
        let files = hourly(&self.dir)?;
        // A restart can repeat a window block across the hour boundary.
        // Keep one nonempty neighbour as NodeDir does, so the first copy
        // participates in duplicate and conflict checks. For a compressed
        // neighbour check for overlap during validation.
        let mut pick = None;
        let mut previous = None;
        for (i, f) in files.iter().enumerate() {
            match first_block(f)? {
                Some(b) if b <= from => previous = pick.replace(i),
                Some(_) => break,
                None => {}
            }
        }
        // A compressed latest hour can require the highest skipped block
        // for checkpoint recovery. Only discard a predecessor's prefix
        // when the selected hour is the last file and is already growing.
        let plain_latest = pick.is_some_and(|i| i + 1 == files.len() && growing(&files[i]));
        // A restart can leave the last complete height below an earlier
        // copy of the first required block. Keep the neighbour.
        let pick = previous.or(pick).unwrap_or(0);
        self.start = from;
        self.next = None;
        self.hashes.clear();
        self.runs.clear();
        self.out.clear();
        self.queued = 0;
        self.partial.clear();
        self.caught_up = false;
        self.archive = None;
        self.archive_error = None;
        self.retry = None;
        if let Some(p) = files.get(pick) {
            self.open_hour(
                p.clone(),
                (plain_latest && previous == Some(pick)).then_some(from),
            )?;
        } else {
            self.path = None;
            self.src = None;
        }
        Ok(())
    }

    fn open(&mut self, p: PathBuf) -> io::Result<()> {
        self.open_hour(p, None)
    }

    fn open_hour(&mut self, p: PathBuf, predecessor_from: Option<u64>) -> io::Result<()> {
        let growing = growing(&p);
        let mut file = File::open(&p)?;
        if growing {
            // A lower height at a bisection midpoint cannot rule out a
            // previous copy of the requested block before a deep rewind.
            // Only jump for a snapshot just requested from this node.
            if let Some(from) = self.jump_to.filter(|_| self.next.is_none()) {
                let at = line_before(&mut file, from)?;
                file.seek(io::SeekFrom::Start(at))?;
            }
            self.src = Some(Box::new(file));
        } else {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let name = p.clone();
            let cpus = self.cpus;
            let wake = self.archive_wake.clone();
            std::thread::Builder::new()
                .name("validate-hour".into())
                .spawn(move || {
                    placement::keep_to(cpus);
                    let result = check_hour(file, &name, predecessor_from, || {});
                    let _ = tx.send(result);
                    if let Some(w) = wake {
                        let _ = w.try_send(());
                    }
                })?;
            self.src = None;
            self.archive = Some(rx);
        }
        self.growing = growing;
        self.path = Some(p);
        Ok(())
    }

    /// The hourly file after the current one, if the node has started it.
    fn next_file(&mut self, now: Instant) -> io::Result<Option<PathBuf>> {
        if self
            .last_list
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(50))
        {
            return Ok(None);
        }
        self.last_list = Some(now);
        // At the live edge this runs at EOF on almost every block. Seeking
        // needs the archive, but rollover needs only the first later hour.
        next_hour(&self.dir, self.path.as_deref())
    }

    /// Take the oldest line read.
    fn pop(&mut self) -> Option<Got> {
        let g = self.out.pop_front()?;
        self.queued -= g.line.len();
        Some(g)
    }

    /// Read what is new, up to `cap` bytes of lines waiting; returns
    /// problems found.
    fn poll(
        &mut self,
        cap: usize,
        single: bool,
        notes: &mut Vec<Note>,
        trouble: &mut Vec<Trouble>,
    ) -> io::Result<()> {
        let limit = if single { DELIVERY_CHUNK } else { READ_CHUNK };
        let cap = if single { cap.min(limit) } else { cap };
        self.read_state = ReadState::Probe;
        let now = Instant::now();
        for _ in 0..64 {
            if self.queued >= cap && !self.out.is_empty() {
                // The rest stays on disk until the other streams catch up. The
                // node did not pause here, so this is no stall.
                self.last_line = now;
                return Ok(());
            }
            if let Some(rx) = &self.archive {
                match rx.try_recv() {
                    Err(TryRecvError::Empty) => {
                        self.last_line = now;
                        return Ok(());
                    }
                    Ok(Ok(CheckedHour::Suffix(bytes))) => {
                        // The worker consumed the skipped records on our behalf.
                        self.last_line = now;
                        self.src = Some(Box::new(io::Cursor::new(bytes)));
                    }
                    Ok(Ok(CheckedHour::Replay(file))) => {
                        let path = self.path.as_deref().expect("the hour checked");
                        self.src = Some(decode_hour(file, path)?);
                    }
                    Ok(Err(e)) => self.archive_error = Some(e),
                    Err(TryRecvError::Disconnected) => {
                        self.archive_error = Some(io::Error::other("hour check stopped"));
                    }
                }
                self.archive = None;
            }
            if self.archive_error.is_some() {
                if !self.out.is_empty() {
                    // Serve the good hours before this one first.
                    self.last_line = now;
                    return Ok(());
                }
                self.retry.clone_from(&self.path);
                return Err(self.archive_error.take().expect("checked"));
            }
            let Some(src) = self.src.as_mut() else {
                if let Some(p) = self.retry.clone() {
                    self.open(p)?;
                    self.retry = None;
                    continue;
                }
                if let Some(p) = self.next_file(now)? {
                    self.open(p)?;
                    continue;
                }
                return Ok(());
            };
            let n = match src.read(&mut self.buf[..limit]) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if n > 0 {
                if self.read_chunk(n, notes, trouble) {
                    return Ok(());
                }
                continue;
            }
            // End of what is there now.
            self.caught_up = true;
            if self.growing {
                let Some(next) = self.next_file(now)? else {
                    self.read_state = ReadState::Drained;
                    return Ok(());
                };
                // Read once more: the node may have finished the line.
                let src = self.src.as_mut().expect("open");
                let n = src.read(&mut self.buf[..limit])?;
                if n > 0 {
                    let mut chunk = std::mem::take(&mut self.buf);
                    self.split(&chunk[..n], notes, trouble);
                    std::mem::swap(&mut self.buf, &mut chunk);
                    continue;
                }
                self.finish_file(notes, trouble);
                self.open(next.clone())?;
                notes.push(Note::Rollover {
                    stream: self.stream,
                    file: next,
                });
            } else {
                self.finish_file(notes, trouble);
                self.last_list = None;
                if let Some(next) = self.next_file(Instant::now())? {
                    self.open(next)?;
                } else {
                    self.src = None;
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    // Return true when a full chunk of startup history used this poll's budget.
    fn read_chunk(&mut self, n: usize, notes: &mut [Note], trouble: &mut Vec<Trouble>) -> bool {
        let mut chunk = std::mem::take(&mut self.buf);
        self.split(&chunk[..n], notes, trouble);
        std::mem::swap(&mut self.buf, &mut chunk);
        if self.growing && self.next.is_none() && n == READ_CHUNK {
            // The next chunk may already be on disk. Wake a watcher
            // without waiting for a new append.
            if let Some(wake) = &self.archive_wake {
                let _ = wake.try_send(());
            }
            self.read_state = ReadState::Budget;
            return true;
        }
        false
    }

    fn finish_file(&mut self, notes: &mut Vec<Note>, trouble: &mut Vec<Trouble>) {
        if self.partial.is_empty() {
            return;
        }
        let line = std::mem::take(&mut self.partial);
        if line.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        // A last line without a newline: whole if it parses, else cut off.
        if head(&line).is_ok() {
            self.line(line, trouble);
        } else {
            notes.push(Note::Truncated {
                stream: self.stream,
                bytes: line.len(),
            });
        }
    }

    fn split(&mut self, chunk: &[u8], _notes: &mut [Note], trouble: &mut Vec<Trouble>) {
        let mut rest = chunk;
        while let Some(i) = memchr::memchr(b'\n', rest) {
            // Validate skipped plain records directly from the read
            // buffer. They need neither a copy nor a duplicate hash.
            if self.next.is_none()
                && self.growing
                && self.start > 0
                && self.partial.is_empty()
                && serde_json::from_slice::<Head<'_>>(&rest[..i])
                    .is_ok_and(|h| h.block_number < self.start)
            {
                self.last_line = Instant::now();
                rest = &rest[i + 1..];
                continue;
            }
            let mut line = if self.partial.is_empty() {
                std::mem::take(&mut self.spare)
            } else {
                std::mem::take(&mut self.partial)
            };
            line.extend_from_slice(&rest[..i]);
            rest = &rest[i + 1..];
            if !line.iter().all(u8::is_ascii_whitespace) {
                self.line(line, trouble);
            }
        }
        self.partial.extend_from_slice(rest);
    }

    fn copy_hash(&self, block: u64) -> Option<u64> {
        let run = self.runs.partition_point(|&(first, _)| first <= block);
        let (first, start) = self.runs[run.checked_sub(1)?];
        let slot = start.checked_add(block - first)?;
        // A height inside a gap has no hash, even if the first block
        // following that gap carries exactly the same events.
        if self.runs.get(run).is_some_and(|&(_, next)| slot >= next) {
            return None;
        }
        let oldest = self.counts.received - self.hashes.len() as u64;
        let index = usize::try_from(slot.checked_sub(oldest)?).ok()?;
        self.hashes.get(index).copied()
    }

    fn line(&mut self, line: Vec<u8>, trouble: &mut Vec<Trouble>) {
        let (b, h, written) = match head(&line) {
            Ok(x) => x,
            Err(e) => {
                trouble.push(Trouble::Malformed(
                    self.next.unwrap_or(self.start),
                    format!("{}: {e}", self.stream.name()),
                ));
                return;
            }
        };
        self.last_line = Instant::now();
        if b < self.start {
            return;
        }
        let next = *self.next.get_or_insert(b);
        if b < next {
            self.counts.duplicates += 1;
            // A repeat: compare with the copy kept.
            let same = self.copy_hash(b) == Some(h);
            if same {
                // Only the first repeat in a run produces a note. Empty
                // markers cost no queued bytes, so a stalled join must
                // never retain more than one per run.
                if self.out.back().is_some_and(|g| g.line.is_empty()) {
                    return;
                }
                self.out.push_back(Got {
                    block: b,
                    line: Vec::new(),
                    written_ns: 0,
                    fresh: false,
                });
            } else {
                trouble.push(Trouble::Conflict(b));
            }
            return;
        }
        self.counts.received += 1;
        if b > next {
            self.counts.missing += b - next;
            trouble.push(Trouble::Gap {
                from: next,
                to: b - 1,
            });
        }
        if self.hashes.is_empty() || b > next {
            self.runs.push_back((b, self.counts.received - 1));
        }
        self.hashes.push_back(h);
        if self.hashes.len() > crate::check::HASH_MEMORY {
            self.hashes.pop_front();
            let oldest = self.counts.received - self.hashes.len() as u64;
            if self.runs.get(1).is_some_and(|&(_, start)| start <= oldest) {
                self.runs.pop_front();
            }
        }
        self.next = Some(b.saturating_add(1));
        self.queued += line.len();
        self.out.push_back(Got {
            block: b,
            line,
            written_ns: written,
            fresh: self.caught_up && self.growing,
        });
    }
}

enum CheckedHour {
    Replay(File),
    /// Highest skipped record, then all bytes we cannot discard.
    Suffix(Vec<u8>),
}

/// Decode a finished compressed hour to its end ([`node::open`] checks every
/// gzip CRC and every zstd frame and its checksum), then hand it back
/// rewound or return the relevant bytes directly for a predecessor.
/// Nothing is unpacked to disk.
///
/// The check and the read use one open file (audit R4b), so the bytes served
/// are the bytes checked even if the path is replaced meanwhile. A file
/// changed in place under us is not guarded. `between` runs after the check
/// (tests).
fn check_hour(
    mut f: File,
    p: &Path,
    predecessor_from: Option<u64>,
    between: impl FnOnce(),
) -> io::Result<CheckedHour> {
    let context = |e: io::Error| {
        let msg = e.to_string();
        let shown = p.display().to_string();
        let msg = if msg.contains(&shown) {
            msg
        } else {
            format!("{shown}: {msg}")
        };
        io::Error::new(
            e.kind(),
            format!("{msg} (found checking the hour before serving any of its blocks)"),
        )
    };
    {
        // A clone shares the file offset: finish with it before rewinding.
        let mut r = decode_hour(f.try_clone()?, p).map_err(context)?;
        if let Some(from) = predecessor_from {
            if let Some(bytes) = predecessor_suffix(&mut r, from).map_err(context)? {
                return Ok(CheckedHour::Suffix(bytes));
            }
        }
        // A possible overlap still needs the rest of every frame checked.
        io::copy(&mut r, &mut io::sink()).map_err(context)?;
    }
    between();
    f.seek(io::SeekFrom::Start(0))?;
    Ok(CheckedHour::Replay(f))
}

/// Discard only records `Tail::line` would ignore, using the same Head
/// schema. Preserve malformed and unterminated records for normal handling.
/// A long line or suffix falls back to replay. Only return bytes after
/// reaching EOF, including all frame and checksum checks.
fn predecessor_suffix(mut r: impl io::BufRead, from: u64) -> io::Result<Option<Vec<u8>>> {
    const LIMIT: usize = 1 << 20;
    // Keep the highest skipped record for startup recovery. The newest
    // hour may have changed since the checkpoint was selected, and can
    // start with a rewind that would hide the true end of this hour.
    let mut peak = Vec::new();
    let mut highest = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = r.by_ref().take(LIMIT as u64).read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(Some(peak));
        }
        if n == LIMIT {
            return Ok(None);
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if let Ok(h) = serde_json::from_slice::<Head<'_>>(&line) {
            if h.block_number < from {
                if highest.is_none_or(|old| h.block_number > old) {
                    highest = Some(h.block_number);
                    std::mem::swap(&mut peak, &mut line);
                }
                continue;
            }
        }
        if peak.len() + n >= LIMIT {
            return Ok(None);
        }
        peak.extend_from_slice(&line);
        r.take((LIMIT - peak.len()) as u64).read_to_end(&mut peak)?;
        return Ok((peak.len() < LIMIT).then_some(peak));
    }
}

fn decode_hour(f: File, p: &Path) -> io::Result<Box<dyn io::BufRead>> {
    match node::open_file(f, p) {
        Ok(r) => Ok(r),
        Err(node::NodeError::Io(e)) => Err(e),
        Err(e @ node::NodeError::Record { .. }) => Err(io::Error::other(e.to_string())),
    }
}

/// The other side.
fn opposite(side: Side) -> Side {
    match side {
        Side::Bid => Side::Ask,
        Side::Ask => Side::Bid,
    }
}

/// Whether an order on `side` at `px` trades with the level at `opp`.
fn crosses(side: Side, px: Px, opp: Px) -> bool {
    match side {
        Side::Bid => opp <= px,
        Side::Ask => opp >= px,
    }
}

/// Where hypothetical orders arrive in one block's events of one market,
/// as indexes to insert before: post-only orders after the post-only adds
/// of the block's last batch, GTC and IOC orders after its cancels, or
/// after its takers too when `takers_last` (a taker of the block paid a
/// priority fee, and hypothetical orders pay none). The data cannot say
/// which batch an order would have been in, so it joins the last one,
/// never ahead of an event it could have been behind.
fn arrival_points(events: &[Event], takers_last: bool) -> (usize, usize) {
    let last = events
        .windows(2)
        .rposition(|w| w[1].class < w[0].class)
        .map_or(0, |i| i + 1);
    let tail = &events[last..];
    let after = |c: Class| last + tail.iter().position(|e| e.class > c).unwrap_or(tail.len());
    let alo = after(Class::Maker);
    let taker = if takers_last {
        events.len()
    } else {
        after(Class::Cancel)
    };
    (alo, taker)
}

/// Day directory and hour. A compressed copy of an hour has its key, so it
/// is never read as the hour after it.
fn hour_key(path: &Path) -> Option<(&Path, u32)> {
    let name = path.file_name()?.to_string_lossy();
    // A staging file is not a rollover. Advancing to it would skip the
    // published copy, since both names have the same numeric hour.
    if name.ends_with(".tmp") {
        return None;
    }
    let hour = name.split('.').next()?.parse().ok()?;
    Some((path.parent()?, hour))
}

/// An empty list when `r` failed because the directory is gone: retention
/// may delete a day between listing it and reading it.
fn list(r: io::Result<std::fs::ReadDir>) -> io::Result<Vec<PathBuf>> {
    match r {
        Ok(d) => Ok(d.filter_map(Result::ok).map(|e| e.path()).collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Find the successor even when retention unlinks the open file. Use the
/// same day, numeric hour and path tie-break as `hourly()`, without opening
/// older directories or enumerating any day after a successor is found.
fn next_hour(dir: &Path, current: Option<&Path>) -> io::Result<Option<PathBuf>> {
    let key = current.and_then(hour_key);
    let mut days = list(std::fs::read_dir(dir))?;
    days.retain(|day| key.is_none_or(|(d, _)| day.as_path() >= d) && day.is_dir());
    days.sort();
    for day in days {
        let next = list(std::fs::read_dir(day))?
            .into_iter()
            .filter_map(|path| {
                let (date, hour) = hour_key(&path)?;
                (Some((date, hour)) > key).then_some((hour, path))
            })
            .min();
        if let Some((_, path)) = next {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// `hourly/{date}/{hour}[.ext]` under `dir`, in time order, one file per
/// hour: the plain one while an operator's compressed copy sits (or is
/// still being written) next to it.
fn hourly(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut days = list(std::fs::read_dir(dir))?;
    days.retain(|p| p.is_dir());
    days.sort();
    for day in days {
        let mut hours: Vec<(u32, PathBuf)> = list(std::fs::read_dir(&day))?
            .into_iter()
            .filter_map(|p| {
                let (_, hour) = hour_key(&p)?;
                Some((hour, p))
            })
            .collect();
        // "9" sorts before "9.gz".
        hours.sort();
        hours.dedup_by_key(|h| h.0);
        out.extend(hours.into_iter().map(|(_, p)| p));
    }
    Ok(out)
}

/// Read the `block_number` of the line starting at `at`, if it is there.
fn block_at(f: &mut File, at: u64) -> io::Result<Option<u64>> {
    let mut head = [0u8; 256];
    f.seek(io::SeekFrom::Start(at))?;
    let n = f.read(&mut head)?;
    let head = &head[..n];
    let key = b"\"block_number\":";
    let Some(i) = head.windows(key.len()).position(|w| w == key) else {
        return Ok(None);
    };
    let digits: Vec<u8> = head[i + key.len()..]
        .iter()
        .copied()
        .skip_while(u8::is_ascii_whitespace)
        .take_while(u8::is_ascii_digit)
        .collect();
    if i + key.len() + digits.len() >= n {
        return Ok(None); // cut off
    }
    Ok(std::str::from_utf8(&digits)
        .ok()
        .and_then(|d| d.parse().ok()))
}

/// The start of the first line at or after `from_byte`, before `end`.
fn next_line_start(f: &mut File, from_byte: u64, end: u64) -> io::Result<Option<u64>> {
    if from_byte == 0 {
        return Ok(Some(0));
    }
    f.seek(io::SeekFrom::Start(from_byte - 1))?;
    let mut buf = vec![0u8; 1 << 16];
    let mut pos = from_byte - 1;
    while pos < end {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        if let Some(i) = memchr::memchr(b'\n', &buf[..n]) {
            let s = pos + i as u64 + 1;
            return Ok((s < end).then_some(s));
        }
        pos += n as u64;
    }
    Ok(None)
}

/// A line start in a by-block file at or before the first line of block
/// `from` (within about 1 MB of it), found by bisection on the file's
/// ascending block numbers; 0 when none can be read.
fn line_before(f: &mut File, from: u64) -> io::Result<u64> {
    let (mut lo, mut hi) = (0u64, f.metadata()?.len());
    while hi - lo > 1 << 20 {
        let mid = lo + (hi - lo) / 2;
        match next_line_start(f, mid, hi)? {
            Some(s) => match block_at(f, s)? {
                Some(b) if b < from => lo = s,
                _ => hi = mid,
            },
            None => hi = mid,
        }
    }
    Ok(lo)
}

/// The last newline-terminated block in a growing file. Walk backward
/// past the partial tail and the last record without buffering either.
fn last_complete_block(p: &Path) -> io::Result<Option<u64>> {
    let mut f = match File::open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut end = f.metadata()?.len();
    let mut buf = vec![0; 1 << 16];
    let mut complete = false;
    while end > 0 {
        let n = usize::try_from(end).unwrap_or(usize::MAX).min(buf.len());
        end -= n as u64;
        f.seek(io::SeekFrom::Start(end))?;
        f.read_exact(&mut buf[..n])?;
        for i in memchr::memrchr_iter(b'\n', &buf[..n]) {
            if complete {
                return block_at(&mut f, end + i as u64 + 1);
            }
            complete = true;
        }
    }
    if complete {
        block_at(&mut f, 0)
    } else {
        Ok(None)
    }
}

/// About the last block of a node file: the last line start found within
/// 1 MB of its end (its first block, for a compressed one).
fn near_last_block(p: &Path) -> io::Result<Option<u64>> {
    if !growing(p) {
        return first_block(p);
    }
    let mut f = File::open(p)?;
    let at = line_before(&mut f, u64::MAX)?;
    block_at(&mut f, at)
}

/// Whether the node may still append to this file (it is not compressed).
fn growing(p: &Path) -> bool {
    let name = p.to_string_lossy();
    !(name.ends_with(".gz") || name.ends_with(".zst"))
}

/// The first block number in a node file, if it has a whole first line.
fn first_block(p: &Path) -> io::Result<Option<u64>> {
    let mut r = node::open(p).map_err(|e| io::Error::other(e.to_string()))?;
    let mut line = Vec::new();
    loop {
        line.clear();
        if r.read_until(b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        return Ok(head(&line).ok().map(|h| h.0));
    }
}

use std::io::BufRead as _;

/// The stream's directory under the node's data directory.
fn stream_dir(root: &Path, stream: &str) -> Option<PathBuf> {
    [format!("node_{stream}_by_block"), format!("node_{stream}")]
        .into_iter()
        .map(|n| root.join(n).join("hourly"))
        .find(|d| d.is_dir())
}

/// Height, file, the file as it was when read, and what it held.
type Loaded = (
    u64,
    PathBuf,
    Option<FileStamp>,
    Result<Vec<Checkpoint>, String>,
);

/// Waits as [`Live::wait`] does; from [`Live::waiter`].
#[derive(Clone, Debug)]
pub struct Waiter {
    woken: Option<Arc<Mutex<Receiver<()>>>>,
    rescan_every: Duration,
    poll_every: Duration,
}

impl Waiter {
    /// As [`Live::wait`]. Clones share one receiver. If another call is
    /// already waiting, fall back to polling for this turn.
    #[must_use]
    pub fn wait(&self, timeout: Duration) -> bool {
        let Some(rx) = &self.woken else {
            std::thread::sleep(self.poll_every.min(timeout));
            return false;
        };
        let timeout = self.rescan_every.min(timeout);
        // Blocking on the receiver lock could spend another waiter's
        // entire timeout before even starting our own.
        let Ok(rx) = rx.try_lock() else {
            std::thread::sleep(self.poll_every.min(timeout));
            return false;
        };
        rx.recv_timeout(timeout).is_ok()
    }
}

// Bound both the queue and work per poll. A full channel or a missing event
// leaves discovery to the periodic directory scan.
const CHECKPOINT_HINTS: usize = 16;

fn published_checkpoint<'a>(dir: &Path, event: &'a notify::Event) -> Option<&'a Path> {
    use notify::EventKind::{Access, Modify};
    use notify::event::{AccessKind, AccessMode, ModifyKind, RenameMode};
    if !matches!(
        event.kind,
        Modify(ModifyKind::Name(RenameMode::To | RenameMode::Both))
            | Access(AccessKind::Close(AccessMode::Write))
    ) {
        return None;
    }
    // For a paired rename, only the destination was published.
    let path = event.paths.last()?;
    (path.parent() == Some(dir)
        && !path.to_string_lossy().ends_with(".tmp")
        && height_in_name(path).is_some())
    .then_some(path)
}

fn stream_mask(roots: &[PathBuf], path: &Path) -> usize {
    let mut mask = 0;
    for (i, root) in roots.iter().enumerate() {
        if path.starts_with(root) {
            mask |= 1 << i;
        }
    }
    if mask == 0 { usize::MAX } else { mask }
}

/// A watch on the directories live mode reads: every change, and every
/// finished background job, sends a wake-up.
struct Watch {
    dirty: Arc<std::sync::atomic::AtomicUsize>,
    checkpoints: Receiver<PathBuf>,
    _watcher: notify::RecommendedWatcher,
    wake: SyncSender<()>,
    woken: Arc<Mutex<Receiver<()>>>,
}

impl Watch {
    fn new(streams: &[&Path], checkpoints: &Path) -> notify::Result<Self> {
        use notify::{EventKind, RecursiveMode, Watcher as _};
        // Poll-only readers may never wait. A wake carries no data, so
        // a single pending signal covers every change before the next
        // wait. Publish the actual hints and job results separately.
        let (wake, woken) = std::sync::mpsc::sync_channel(1);
        let tx = wake.clone();
        let (publish, published) = std::sync::mpsc::sync_channel(CHECKPOINT_HINTS);
        let dir = std::path::absolute(checkpoints)?;
        let roots = streams
            .iter()
            .map(std::path::absolute)
            .collect::<io::Result<Vec<_>>>()?;
        let dirty = Arc::new(std::sync::atomic::AtomicUsize::new(usize::MAX));
        let changed = Arc::clone(&dirty);
        let mut watcher = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
            if let Ok(e) = &r {
                if let Some(path) = published_checkpoint(&dir, e) {
                    let _ = publish.try_send(path.to_owned());
                } else if matches!(e.kind, EventKind::Access(_)) {
                    return;
                }
            }
            let mask = r.as_ref().map_or(usize::MAX, |e| {
                if e.need_rescan() || e.paths.is_empty() {
                    return usize::MAX;
                }
                e.paths
                    .iter()
                    .fold(0, |mask, p| mask | stream_mask(&roots, p))
            });
            changed.fetch_or(mask, std::sync::atomic::Ordering::Release);
            let _ = tx.try_send(());
        })?;
        for d in streams {
            watcher.watch(d, RecursiveMode::Recursive)?;
        }
        watcher.watch(checkpoints, RecursiveMode::NonRecursive)?;
        Ok(Self {
            checkpoints: published,
            dirty,
            _watcher: watcher,
            wake,
            woken: Arc::new(Mutex::new(woken)),
        })
    }
}

/// One fully applied chain block, including blocks without market events.
/// Borrowed until the next poll. Market order is the configured order.
pub struct LiveBlock<'a> {
    /// Chain height.
    pub height: u64,
    /// Exchange timestamp in nanoseconds.
    pub ts_ns: u64,
    /// Latest checkpoint confirmed when the block was delivered.
    pub verified: u64,
    /// Books and events at this height only.
    pub markets: Vec<BlockMarket<'a>>,
}

/// One market at a block close.
pub struct BlockMarket<'a> {
    /// Market symbol, including any DEX prefix.
    pub coin: &'a str,
    /// Integer unit conversion.
    pub scale: Scale,
    /// Queue order after all events at this height.
    pub book: &'a Book,
    /// Joined events in native order. Only Fill events are executions.
    pub events: &'a [Event],
}

impl BlockMarket<'_> {
    /// Each execution as (maker event, quantity), including final fills.
    pub fn executions(&self) -> impl Iterator<Item = (&Event, Sz)> {
        self.events.iter().filter_map(|e| match e.kind {
            crate::EventKind::Fill { before, after } => Some((e, Sz(before.0 - after.0))),
            _ => None,
        })
    }
}

fn elapsed_ns(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

// Only borrow stats while building the frame from the live books.
// Drop records idle polls and every error exit as well as deliveries.
struct PollTimer<'a> {
    start: Instant,
    stats: &'a mut Stats,
    delivered: bool,
    written: Option<u64>,
}

impl Drop for PollTimer<'_> {
    fn drop(&mut self) {
        let ns = elapsed_ns(self.start);
        self.stats.poll_hist.add(ns);
        if self.delivered {
            self.stats.delivery_hist.add(ns);
            if let Some(written) = self.written {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
                self.stats
                    .write_to_delivery_hist
                    .add(now.saturating_sub(written));
            }
        }
    }
}

/// Stamps include empty blocks, which the event log alone cannot represent.
/// Only checkpoint catch-up needs a second set of books.
#[derive(Default)]
struct Delivery {
    waiting: VecDeque<(u64, u64)>,
    catchup: Vec<Book>,
    /// Height the catch-up books stand at.
    catchup_at: u64,
    /// Only the fresh block decoded in the current call can supply this.
    written: Option<u64>,
}

/// Start from a fresh info-server snapshot rather than a checkpoint more
/// than this many blocks behind the node's files.
const MAX_START_BEHIND: u64 = 10_000;

/// Shortest time between two requests to the info server that its schedule
/// did not ask for: a snapshot is hundreds of MB on mainnet.
const MIN_SNAPSHOT_GAP: Duration = Duration::from_secs(10);

/// Longest time between two requests while waiting for a checkpoint.
const MAX_SNAPSHOT_GAP: Duration = Duration::from_secs(120);

/// Length and modification time of a file.
type FileStamp = (u64, Option<SystemTime>);

fn stamp(p: &Path) -> Option<FileStamp> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.len(), m.modified().ok()))
}

/// What [`Live`] has reported since it was opened, by kind of [`Note`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveCounts {
    /// [`Note::Seeded`].
    pub seeded: u64,
    /// [`Note::Verified`].
    pub verified: u64,
    /// [`Note::Stopped`].
    pub stopped: u64,
    /// Checkpoints the book differed from (each is a stop too).
    pub mismatches: u64,
    /// [`Note::Stall`].
    pub stalls: u64,
    /// [`Note::BadCheckpoint`], failed info-server requests included.
    pub bad_checkpoints: u64,
}

impl LiveCounts {
    fn add(&mut self, notes: &[Note]) {
        for n in notes {
            match n {
                Note::Seeded { .. } => self.seeded += 1,
                Note::Verified { .. } => self.verified += 1,
                Note::Stopped { .. } => self.stopped += 1,
                Note::Stall { .. } => self.stalls += 1,
                Note::BadCheckpoint { .. } => self.bad_checkpoints += 1,
                Note::Repeat { .. } | Note::Rollover { .. } | Note::Truncated { .. } => {}
            }
        }
    }
}

// The crossover depends on event mix. Keep small quoting ladders linear.
const LINEAR_ORDERS: usize = 16;

#[derive(Default)]
struct PollHints {
    selective: bool,
    last_full: Option<Instant>,
}

#[derive(PartialEq, Eq)]
enum ReadState {
    Probe,
    Budget,
    Drained,
}

/// A live view of a running node's books.
pub struct Live {
    cfg: LiveConfig,
    delivery: Delivery,
    decoder: LiveDecoder,
    tails: Vec<Tail>,
    faults: BTreeMap<u64, Vec<Trouble>>,
    has_statuses: bool,
    books: Vec<Book>,
    /// Books at the last checkpoint, and the events since, per market.
    base: Vec<Book>,
    log: Vec<Vec<Event>>,
    /// First block in the log.
    log_from: Option<u64>,
    base_height: Option<u64>,
    head: Option<u64>,
    head_ts: u64,
    health: Health,
    /// Checkpoint files by height, not yet used.
    pending: BTreeMap<u64, PathBuf>,
    tried: FxHashSet<PathBuf>,
    loading: Option<Receiver<Loaded>>,
    verifying: Option<verification::Verification>,
    watch: Option<Watch>,
    hints: PollHints,
    watch_error: Option<String>,
    /// Notes found outside a poll, handed out by the next one.
    queued: Vec<Note>,
    /// Info-server snapshots this view wrote, by height.
    own_snapshots: BTreeMap<u64, PathBuf>,
    /// Checkpoint files that could not be read, as they were then: read
    /// again if they change (one still being written when first seen).
    unreadable: FxHashMap<PathBuf, FileStamp>,
    last_scan: Option<Instant>,
    last_snapshot: Option<Instant>,
    /// The last request to the info server failed: ask again sooner.
    snapshot_failed: bool,
    /// Failed requests and unusable snapshots since a checkpoint last
    /// matched or seeded: each doubles the time to the next try.
    snapshot_fails: u32,
    /// Serving stopped since the last request: ask now.
    snapshot_now: bool,
    /// The newest block read when the info server was last asked.
    asked_at_block: u64,
    counts: LiveCounts,
    last_block: Option<Instant>,
    apply_span: Option<(u64, Instant, Instant)>,
    snapshot_job: Option<Receiver<Result<(PathBuf, bool), String>>>,
    stall_noted: Option<(Stream, u64)>,
    scratch: Vec<Event>,
    stats: Stats,
    virtuals: Vec<VirtualOrder>,
    /// Stable IDs into virtuals, in placement order, pending or resting only.
    active: Vec<Vec<usize>>,
    /// Only resting IDs. Re-sort reached queues by price and time before
    /// sharing a trade because index removal does not preserve FIFO.
    by_price: Vec<crate::price_index::PriceIndex<usize>>,
    reached: Vec<usize>,
    /// Hypothetical orders that came to rest so far.
    next_rest: u64,
    cloids: FxHashMap<String, Option<u64>>,
    /// The market's takers of the block being applied that paid.
    paid_takers: Vec<PaidTaker>,
    rates: Option<Rates>,
    /// With [`LiveConfig::priority`]: the adds of the last priority window
    /// per market, as (block time, oid).
    young: Vec<VecDeque<(u64, u64)>>,
    /// The last block times.
    times: VecDeque<u64>,
    /// Where helper threads started later must run, if it was asked.
    helper_cpus: placement::Cpus,
}

impl Live {
    /// Open a node's data directory and start from the newest checkpoint
    /// whose next block the files hold (or wait for one).
    ///
    /// Opened inside `native::linux::with_background_cpus`, the session
    /// keeps the helper threads it starts later on those CPUs, even if the
    /// caller pins itself afterwards.
    ///
    /// # Errors
    ///
    /// [`LiveError::Config`] when a needed stream is missing or no market
    /// is given; [`LiveError::Io`] when a directory cannot be read.
    #[allow(clippy::too_many_lines)] // mostly the initial field values
    pub fn open(cfg: LiveConfig) -> Result<Self, LiveError> {
        if cfg.markets.is_empty() {
            return Err(LiveError::Config("give at least one market".into()));
        }
        let dirs = [
            (Stream::Diffs, "raw_book_diffs"),
            (Stream::Fills, "fills"),
            (Stream::Statuses, "order_statuses"),
        ]
        .map(|(s, name)| (s, stream_dir(&cfg.root, name)));
        let has_statuses = match cfg.statuses {
            Some(false) => false,
            Some(true) => {
                if dirs[2].1.is_none() {
                    return Err(LiveError::Config(format!(
                        "{}: no node_order_statuses_by_block/hourly",
                        cfg.root.display()
                    )));
                }
                true
            }
            None => dirs[2].1.is_some(),
        };
        let mut tails = Vec::new();
        for (s, d) in dirs.into_iter().take(if has_statuses { 3 } else { 2 }) {
            let d = d.ok_or_else(|| {
                LiveError::Config(format!(
                    "{}: no node_{}_by_block/hourly (run the node with \
                     --write-raw-book-diffs --write-fills --batch-by-block)",
                    cfg.root.display(),
                    match s {
                        Stream::Diffs => "raw_book_diffs",
                        Stream::Fills => "fills",
                        Stream::Statuses => "order_statuses",
                    }
                ))
            })?;
            tails.push(Tail::new(s, d));
        }
        std::fs::create_dir_all(&cfg.checkpoints)?;
        let coins: Vec<(&str, Scale)> = cfg.markets.iter().map(|(c, s)| (c.as_str(), *s)).collect();
        let reader = NodeReader::many(&coins);
        let n = cfg.markets.len();
        if cfg.hype_px.is_some_and(|p| !p.is_finite() || p <= 0.0) {
            return Err(LiveError::Config("hype_px must be a positive price".into()));
        }
        let rates = cfg.priority.as_ref().map(Rates::open).transpose()?;
        let mut live = Self {
            delivery: Delivery::default(),
            decoder: LiveDecoder::new(&reader, has_statuses),
            tails,
            faults: BTreeMap::new(),
            has_statuses,
            books: vec![Book::default(); n],
            base: vec![Book::default(); n],
            log: vec![Vec::new(); n],
            log_from: None,
            base_height: None,
            head: None,
            head_ts: 0,
            health: Health::Resyncing {
                reason: "starting: waiting for a checkpoint".into(),
                need: 0,
            },
            pending: BTreeMap::new(),
            tried: FxHashSet::default(),
            loading: None,
            verifying: None,
            last_scan: None,
            last_snapshot: None,
            snapshot_failed: false,
            snapshot_fails: 0,
            snapshot_now: false,
            asked_at_block: 0,
            unreadable: FxHashMap::default(),
            counts: LiveCounts::default(),
            last_block: None,
            apply_span: None,
            snapshot_job: None,
            stall_noted: None,
            scratch: Vec::new(),
            stats: Stats::default(),
            virtuals: Vec::new(),
            active: vec![Vec::new(); n],
            by_price: vec![crate::price_index::PriceIndex::default(); n],
            reached: Vec::new(),
            next_rest: 0,
            cloids: FxHashMap::default(),
            paid_takers: Vec::new(),
            rates,
            young: vec![VecDeque::new(); n],
            times: VecDeque::new(),
            helper_cpus: placement::asked(),
            watch: None,
            hints: PollHints::default(),
            watch_error: None,
            queued: Vec::new(),
            own_snapshots: BTreeMap::new(),
            cfg,
        };
        remove_abandoned_requests(&live.cfg.checkpoints);
        live.start_watch();
        live.scan_checkpoints(true)?;
        live.snapshot_first()?;
        // Start at the newest checkpoint the files reach; with none, at the
        // newest hour (a checkpoint taken from now on can seed it).
        let files = hourly(&live.tails[0].dir)?;
        let first_diff = files
            .iter()
            .find_map(|p| first_block(p).transpose())
            .transpose()?;
        let mut newest = None;
        let mut tip = None;
        for p in files.iter().rev() {
            if let Some(b) = first_block(p)? {
                newest = Some(b);
                if live.pending.len() > 1 && growing(p) {
                    tip = last_complete_block(p)?;
                }
                break;
            }
        }
        let mut candidates = live
            .pending
            .keys()
            .rev()
            .copied()
            .filter(|&h| first_diff.is_some_and(|f| f <= h + 1));
        let mut seed = candidates.next();
        // An operator may copy checkpoints before their hourly files.
        // Prefer a reachable seed, leaving future files for verification.
        // Keep the jump to a fresh snapshot requested at startup.
        if let (Some(h), Some(last)) = (seed, tip) {
            if h >= last && !live.own_snapshots.contains_key(&h) {
                seed = candidates.find(|&k| k < last).or(seed);
            }
        }
        let from = seed.map_or_else(|| newest.unwrap_or(0), |h| h + 1);
        // Older checkpoints can't seed: the log starts after them.
        live.pending.retain(|&h, _| h + 1 >= from);
        let wake = live.waker();
        for t in &mut live.tails {
            t.archive_wake.clone_from(&wake);
            t.cpus = live.helper_cpus;
            t.jump_to = seed
                .filter(|h| live.own_snapshots.contains_key(h))
                .map(|_| from);
            t.seek(from)?;
        }
        Ok(live)
    }

    /// With an info server and no recent checkpoint the files reach, ask it
    /// for one now and start right after it, instead of at the top of the
    /// newest hour, or hours back at the last checkpoint of a run that
    /// ended then (each hour behind is minutes of catch-up on mainnet, and
    /// the books served meanwhile are that old). On failure, start as
    /// without; [`Self::poll`] asks again on its schedule and says why.
    fn snapshot_first(&mut self) -> io::Result<()> {
        let Some(addr) = self.cfg.info_server.clone() else {
            return Ok(());
        };
        let files = hourly(&self.tails[0].dir)?;
        let first_diff = files
            .iter()
            .find_map(|p| first_block(p).transpose())
            .transpose()?;
        let usable = self
            .pending
            .keys()
            .rev()
            .copied()
            .find(|&h| first_diff.is_some_and(|f| f <= h + 1));
        if let Some(h) = usable {
            let tip = files.last().map(|p| near_last_block(p)).transpose()?;
            if tip
                .flatten()
                .is_none_or(|t| t.saturating_sub(h) <= MAX_START_BEHIND)
            {
                // A restart soon after a match: no need for another file of
                // hundreds of MB until the next one is due.
                self.last_snapshot = Some(Instant::now());
                return Ok(());
            }
        }
        self.last_snapshot = Some(Instant::now());
        match take_info_snapshot(&addr, &self.cfg.checkpoints) {
            Ok((p, created)) => {
                if created {
                    self.note_own_snapshot(p);
                }
                self.scan_checkpoints(true)?;
            }
            Err(reason) => {
                self.snapshot_unusable();
                self.queued.push(Note::BadCheckpoint {
                    file: PathBuf::from(&addr),
                    reason,
                });
            }
        }
        Ok(())
    }

    /// Opt into concurrent parsing of diff and fill records when both reach
    /// this many bytes. None (default) keeps all work on the calling thread.
    /// One lazy fill parser is reused until disabled. Use only for large
    /// bursts with spare CPUs. Both parses finish before book mutation.
    pub fn set_parallel_decode_threshold(&mut self, bytes: Option<usize>) {
        self.decoder.set_parallel(bytes);
    }

    /// Notes counted since [`Self::open`].
    #[must_use]
    pub fn counts(&self) -> LiveCounts {
        self.counts
    }

    /// Time since a block was last read, if one was.
    #[must_use]
    pub fn since_last_block(&self) -> Option<Duration> {
        self.last_block.map(|t| t.elapsed())
    }

    /// Bytes of lines read and waiting for another stream, by stream.
    pub fn read_ahead(&self) -> impl Iterator<Item = (&'static str, usize)> + '_ {
        self.tails.iter().map(|t| (t.stream.name(), t.queued))
    }

    /// Bytes this view has reserved, by what they hold. A process uses more:
    /// its code, its threads, a snapshot while it is read, and what the
    /// allocator keeps after a free. If the process grows and these don't,
    /// the growth is there.
    pub fn memory(&self) -> impl Iterator<Item = (&'static str, usize)> + '_ {
        let vec = |v: &Vec<u64>| v.capacity() * size_of::<u64>();
        let books = |b: &[Book]| b.iter().map(Book::heap_bytes).sum();
        let lines = |t: &Tail| {
            t.buf.capacity()
                + t.partial.capacity()
                + t.spare.capacity()
                + t.out.capacity() * size_of::<Got>()
                + t.out.iter().map(|g| g.line.capacity()).sum::<usize>()
        };
        [
            ("books", books(&self.books)),
            (
                "books_at_checkpoint",
                books(&self.base)
                    + self
                        .verifying
                        .as_ref()
                        .map_or(0, verification::Verification::base_bytes),
            ),
            (
                "events_since_checkpoint",
                self.log
                    .iter()
                    .map(|l| l.capacity() * size_of::<Event>())
                    .sum::<usize>()
                    + self
                        .verifying
                        .as_ref()
                        .map_or(0, verification::Verification::log_bytes),
            ),
            ("lines", self.tails.iter().map(lines).sum()),
            (
                "copy_hashes",
                self.tails
                    .iter()
                    .map(|t| {
                        t.hashes.capacity() * size_of::<u64>()
                            + t.runs.capacity() * size_of::<(u64, u64)>()
                    })
                    .sum(),
            ),
            (
                "timings",
                vec(&self.stats.latency_ns) + vec(&self.stats.cost_ns),
            ),
        ]
        .into_iter()
        .chain(
            [
                (
                    "virtual_order_slots",
                    self.virtuals.capacity() * size_of::<VirtualOrder>(),
                ),
                (
                    "active_order_ids",
                    (self.active.iter().map(Vec::capacity).sum::<usize>()
                        + self.reached.capacity())
                        * size_of::<usize>(),
                ),
                ("order_statuses", self.decoder.status_bytes()),
            ]
            .into_iter()
            .filter(|&(_, bytes)| bytes != 0),
        )
    }

    /// The markets, in the order given.
    #[must_use]
    pub fn markets(&self) -> &[(String, Scale)] {
        &self.cfg.markets
    }

    /// Whether the books are served, and why not.
    #[must_use]
    pub fn health(&self) -> &Health {
        &self.health
    }

    /// Whether the node's order statuses are read.
    #[must_use]
    pub fn has_statuses(&self) -> bool {
        self.has_statuses
    }

    /// The last block read, and the latest block time read so far (ns):
    /// the head's own time, unless it went back (then it is refused).
    #[must_use]
    pub fn head(&self) -> Option<(u64, u64)> {
        self.head.map(|h| (h, self.head_ts))
    }

    /// Blocks applied since the book last matched a checkpoint, when
    /// serving. These blocks passed the book's own checks on every event
    /// but are not yet confirmed against the exchange's state: treat them
    /// as unverified until the next checkpoint matches ([`Note::Verified`]).
    #[must_use]
    pub fn blocks_since_verified(&self) -> Option<u64> {
        match self.health {
            Health::Serving { verified } => {
                Some(self.head.unwrap_or(verified).saturating_sub(verified))
            }
            Health::Resyncing { .. } => None,
        }
    }

    /// The book of market `coin` as of [`Self::head`], or `None` when not
    /// serving ([`Health::Resyncing`]) or the coin is not a market.
    #[must_use]
    pub fn book(&self, coin: &str) -> Option<&Book> {
        let k = self.market(coin)?;
        matches!(self.health, Health::Serving { .. }).then(|| &self.books[k])
    }

    /// Index of market `coin`.
    #[must_use]
    pub fn market(&self, coin: &str) -> Option<usize> {
        self.cfg.markets.iter().position(|(c, _)| c == coin)
    }

    /// Reading counts so far for market `coin` (inferred time in force,
    /// priority fills, size cuts), as [`crate::node::NodeReport`].
    #[must_use]
    pub fn report(&self, coin: &str) -> Option<&node::NodeReport> {
        Some(self.decoder.report(self.market(coin)?))
    }

    /// Timings so far.
    #[must_use]
    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Size resting ahead of the real order `oid` in its level's queue,
    /// when serving and the order rests.
    #[must_use]
    pub fn queue_ahead(&self, coin: &str, oid: u64) -> Option<Sz> {
        self.book(coin)?.queue_ahead(oid)
    }

    /// Follow a client order id: once the node's order statuses show it
    /// open, [`Self::cloid_oid`] gives its oid. Needs order statuses.
    pub fn watch_cloid(&mut self, cloid: &str) {
        self.cloids
            .entry(cloid.to_ascii_lowercase())
            .or_insert(None);
    }

    /// The oid of a followed client order id, once seen.
    #[must_use]
    pub fn cloid_oid(&self, cloid: &str) -> Option<u64> {
        self.cloids
            .get(&cloid.to_ascii_lowercase())
            .copied()
            .flatten()
    }

    /// Place a hypothetical post-only order on market `coin`:
    /// [`Self::place_order`] with [`Tif::Alo`]. A price that would cross
    /// when it arrives is rejected there ([`VirtualState::Dropped`]), as
    /// Hyperliquid rejects it.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`].
    pub fn place(
        &mut self,
        coin: &str,
        side: Side,
        px: Px,
        sz: Sz,
        latency: u64,
    ) -> Result<usize, LiveError> {
        self.place_order(coin, side, px, sz, Tif::Alo, latency)
    }

    /// Place a hypothetical order on market `coin`. It arrives in the
    /// block `latency` blocks after the current head (at least one), pays
    /// no priority fee, and is sorted into that block as the simulator
    /// sorts it ([`crate::sim`]): into the block's last batch, a post-only
    /// ([`Tif::Alo`]) order after the batch's post-only adds, a GTC or IOC
    /// order after its cancels and before its takers, or after its takers
    /// when one of them paid a priority fee. A post-only order that would
    /// cross is rejected. A GTC or IOC order takes what crosses, level by
    /// level, from the book as it stands there ([`VirtualOrder::taker_fills`];
    /// the real book is not changed, so later events still trade the size
    /// it took: no impact). A GTC remainder rests at the back of its level
    /// and is tracked as a post-only one is; an IOC remainder expires.
    /// Returns its index for [`Self::virtual_order`].
    ///
    /// # Errors
    ///
    /// [`LiveError::Config`] for an unknown market, or for a price or size
    /// Hyperliquid rejects ([`Scale::check_order`]: positive, at most 5
    /// significant figures for a fractional price, an order value of at
    /// least $10), as [`crate::sim::Simulator::with_order_rules`] rejects
    /// it offline; also when `latency` blocks after the head would pass
    /// the largest block height, and while no book is being served
    /// ([`Health::Serving`]): every stop drops the open orders, so one
    /// placed during a stop would have no block to arrive in.
    pub fn place_order(
        &mut self,
        coin: &str,
        side: Side,
        px: Px,
        sz: Sz,
        tif: Tif,
        latency: u64,
    ) -> Result<usize, LiveError> {
        self.place_order_paying(coin, side, px, sz, tif, latency, 0)
    }

    /// [`Self::place_order`] for an order that pays `rate` for priority, in
    /// units of 10^-8 of its notional (10,000 is 1 bp), as Hyperliquid's
    /// [priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees)
    /// have it and as the simulator applies them:
    ///
    /// - A **post-only** order goes ahead of the orders at the back of its
    ///   level that are less than 400 ms old and paid less, and later ones
    ///   go ahead of it only if they pay more
    ///   ([`crate::sim::Simulator::with_alo_priority`]). It needs
    ///   [`LiveConfig::priority`]. The fee is on the size it rests with.
    /// - An **IOC** order arrives sooner, by about 45 ms per 1 bp up to 8
    ///   bps, in whole blocks and never before the next one, and in its
    ///   block runs right after the last taker that paid at least as much
    ///   ([`crate::sim::Simulator::with_taker_priority`]). The takers' rates
    ///   come from [`LiveConfig::priority`], or from their fees at
    ///   [`LiveConfig::hype_px`]; with neither it runs after every taker
    ///   that paid. The fee is on what it takes.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`]; also [`LiveError::Config`] for a rate
    /// above 10^8 (100%), a rate on a GTC order (Hyperliquid takes none),
    /// or one on a post-only order without [`LiveConfig::priority`].
    #[allow(clippy::too_many_arguments)] // an order and how it is sent
    pub fn place_order_paying(
        &mut self,
        coin: &str,
        side: Side,
        px: Px,
        sz: Sz,
        tif: Tif,
        latency: u64,
        rate: u64,
    ) -> Result<usize, LiveError> {
        let refuse = |why: &str| Err(LiveError::Config(format!("{coin}: {why}")));
        if rate > 100_000_000 {
            return refuse("a priority rate is at most 100%");
        }
        if rate > 0 && tif == Tif::Gtc {
            return refuse("a GTC order can't pay for priority: only post-only and IOC orders can");
        }
        if rate > 0 && tif == Tif::Alo && self.rates.is_none() {
            return refuse(
                "a post-only order that pays for priority needs the rates others pay: \
                 give the node's replica_cmds",
            );
        }
        let market = self
            .market(coin)
            .ok_or_else(|| LiveError::Config(format!("{coin} is not a market of this view")))?;
        let scale = self.cfg.markets[market].1;
        scale.check_order(px, sz).map_err(|e| {
            LiveError::Config(format!("{coin}: Hyperliquid rejects this order: {e}"))
        })?;
        if !matches!(self.health, Health::Serving { .. }) {
            // A reseed replays the log without it, so it would arrive in
            // whatever block comes first afterwards, not `latency` blocks
            // after the head.
            return Err(LiveError::Config(format!(
                "{coin}: no book is being served, so the order has no head to arrive after"
            )));
        }
        let head = self.head.unwrap_or(0);
        let at = head.checked_add(latency.max(1)).ok_or_else(|| {
            LiveError::Config(format!(
                "latency {latency} blocks after the head overflows a block height"
            ))
        })?;
        let lead = if tif == Tif::Ioc {
            ioc_lead_blocks(rate, &self.times)
        } else {
            0
        };
        let at = at.saturating_sub(lead).max(head.saturating_add(1));
        self.active[market].push(self.virtuals.len());
        self.virtuals.push(VirtualOrder {
            market,
            side,
            px,
            sz,
            tif,
            state: VirtualState::Pending { at },
            fills: Vec::new(),
            taker_fills: Vec::new(),
            rate,
            priority_fee: 0,
            rates_missing: 0,
            queue: None,
            rested_at: 0,
        });
        Ok(self.virtuals.len() - 1)
    }

    /// Set the price of HYPE used to rank takers by the fee they paid
    /// ([`LiveConfig::hype_px`]). `None`, or a price that is not positive,
    /// makes their rates unknown.
    pub fn set_hype_px(&mut self, px: Option<f64>) {
        self.cfg.hype_px = px.filter(|p| p.is_finite() && *p > 0.0);
    }

    /// Why the priority rates can no longer be read, if they can't
    /// ([`LiveConfig::priority`]).
    #[must_use]
    pub fn priority_error(&self) -> Option<&str> {
        self.rates.as_ref().and_then(Rates::error)
    }

    /// A hypothetical order by index. Completed orders retain their ID,
    /// fills and counters for the lifetime of this reader. Their queue
    /// membership and priority-rate data are released when they retire.
    #[must_use]
    pub fn virtual_order(&self, id: usize) -> Option<&VirtualOrder> {
        self.virtuals.get(id)
    }

    /// Read what the node wrote since the last call, apply every complete
    /// block, and check any new checkpoint. Never waits for the node, but
    /// a finished compressed hour is served only once a background check has
    /// decoded it to its end (see the module doc).
    ///
    /// # Errors
    ///
    /// [`LiveError::Io`] when a file cannot be read, or a finished
    /// compressed hour is damaged.
    pub fn poll(&mut self) -> Result<Progress, LiveError> {
        self.poll_progress(false)
    }

    fn poll_progress(&mut self, single: bool) -> Result<Progress, LiveError> {
        let start = Instant::now();
        self.delivery = Delivery::default();
        let result = self.poll_inner(single);
        self.stats.poll_hist.add(elapsed_ns(start));
        result
    }

    #[cfg(feature = "server")]
    pub(crate) fn poll_single(&mut self) -> Result<Progress, LiveError> {
        self.poll_progress(true)
    }

    /// Per-input block integrity counters, including buffered lines.
    pub fn stream_counts(&self) -> impl Iterator<Item = (&'static str, StreamCounts)> + '_ {
        self.tails.iter().map(|t| (t.stream.name(), t.counts))
    }

    /// Advance by at most one joined block. Call repeatedly until both the
    /// returned block is absent and Progress.blocks is zero, then wait.
    /// Use a dedicated reader: ordinary poll/run discard pending delivery.
    /// During startup the validated checkpoint log drains before new input.
    /// On a stop or reseed, reset downstream state using the progress notes.
    /// No block is published for the checkpoint itself or an invalid book.
    ///
    /// # Errors
    /// As for [`Self::poll`], or if a validated log cannot be replayed.
    pub fn poll_block(&mut self) -> Result<(Progress, Option<LiveBlock<'_>>), LiveError> {
        let start = Instant::now();
        self.delivery.written = None;
        let result = if self.delivery.catchup.is_empty() {
            self.poll_inner(true)
        } else {
            Ok(Progress::default())
        };
        let mut timer = PollTimer {
            start,
            stats: &mut self.stats,
            delivered: false,
            written: self.delivery.written,
        };
        let p = result?;
        let Health::Serving { verified } = self.health else {
            if p.blocks > 0 {
                let h = self.head.expect("decoded block");
                self.delivery.waiting.push_back((h, self.head_ts));
                let from = self.log_from.unwrap_or(h);
                while self
                    .delivery
                    .waiting
                    .front()
                    .is_some_and(|&(b, _)| b < from)
                {
                    self.delivery.waiting.pop_front();
                }
            }
            return Ok((p, None));
        };
        if p.notes.iter().any(|n| matches!(n, Note::Seeded { .. })) {
            self.delivery.waiting.retain(|&(b, _)| b > verified);
            if !self.delivery.waiting.is_empty() {
                self.delivery.catchup.clone_from(&self.base);
                self.delivery.catchup_at = verified;
            }
        }
        let (height, ts_ns) = if let Some(stamp) = self.delivery.waiting.pop_front() {
            stamp
        } else if p.blocks > 0 {
            (self.head.expect("decoded block"), self.head_ts)
        } else {
            return Ok((p, None));
        };
        let catching = !self.delivery.catchup.is_empty();
        if catching && self.delivery.waiting.is_empty() {
            // The final state is already validated and applied by seed().
            self.delivery.catchup.clear();
        }
        let mut markets = Vec::with_capacity(self.books.len());
        let caught_to = self.delivery.catchup_at;
        if catching {
            self.delivery.catchup_at = height;
        }
        let books = if self.delivery.catchup.is_empty() {
            &mut self.books
        } else {
            &mut self.delivery.catchup
        };
        for ((book, log), (coin, scale)) in books.iter_mut().zip(&self.log).zip(&self.cfg.markets) {
            let start = log.partition_point(|e| e.block < Some(height));
            let events = &log[start..];
            let events = &events[..events.partition_point(|e| e.block == Some(height))];
            if catching && !self.delivery.waiting.is_empty() {
                // The checkpoint can be below blocks published before the
                // stop: those are not waiting, and their events still
                // stand between the checkpoint and this block.
                let skipped = log.partition_point(|e| e.block <= Some(caught_to));
                for e in log[skipped..start].iter().chain(events) {
                    book.apply(e)
                        .map_err(|err| LiveError::Config(err.to_string()))?;
                }
            }
            markets.push(BlockMarket {
                coin,
                scale: *scale,
                book,
                events,
            });
        }

        timer.delivered = true;
        Ok((
            p,
            Some(LiveBlock {
                height,
                ts_ns,
                verified,
                markets,
            }),
        ))
    }

    /// Poll once and run a local strategy synchronously with a borrowed block.
    /// The callback also receives idle polls and any stop/reseed notes. Process
    /// these before trading on the block. A slow callback delays future polls.
    /// No transport, serialization, or additional book copy is involved.
    ///
    /// # Errors
    /// Propagates [`Self::poll_block`] errors before invoking the callback.
    pub fn poll_with<R>(
        &mut self,
        strategy: impl FnOnce(&Progress, Option<&LiveBlock<'_>>) -> R,
    ) -> Result<R, LiveError> {
        let (progress, block) = self.poll_block()?;
        Ok(strategy(&progress, block.as_ref()))
    }

    fn poll_inner(&mut self, single: bool) -> Result<Progress, LiveError> {
        let p = self.poll_once(single)?;
        self.counts.add(&p.notes);
        Ok(p)
    }

    fn poll_once(&mut self, single: bool) -> Result<Progress, LiveError> {
        let mut p = Progress::default();
        self.scan_checkpoints(false)?;
        p.notes.append(&mut self.queued);
        self.ask_info_server(&mut p.notes);
        self.receive_checkpoint(&mut p.notes);
        if single && p.notes.iter().any(|n| matches!(n, Note::Seeded { .. })) {
            return Ok(p);
        }
        // Drain buffered complete lines before reading more from disk.
        if single && self.tails.iter().all(|t| !t.out.is_empty()) {
            self.join(&mut p, true)?;
            if p.blocks > 0 {
                self.try_checkpoint(&mut p.notes);
                return Ok(p);
            }
        }
        let mut trouble = Vec::new();
        let t0 = Instant::now();
        let before: usize = self.tails.iter().map(|t| t.out.len()).sum();
        // A direct poll always probes everything. Only a notification-driven
        // turn can omit a growing file already drained to EOF. A timeout,
        // missed hint, or a due rollover still forces a full probe.
        let selective = std::mem::take(&mut self.hints.selective);
        let dirty = self.watch.as_ref().map_or(usize::MAX, |w| {
            w.dirty.swap(0, std::sync::atomic::Ordering::AcqRel)
        });
        let all = !selective
            || dirty == 0
            || dirty == usize::MAX
            || self
                .hints
                .last_full
                .is_none_or(|last| t0.duration_since(last) >= self.cfg.rescan_every);
        if all {
            self.hints.last_full = Some(t0);
        }
        let mut read_result = Ok(());
        for (i, t) in self.tails.iter_mut().enumerate() {
            if !all
                && dirty & (1 << i) == 0
                && t.read_state == ReadState::Drained
                && t.growing
                && t.last_list
                    .is_some_and(|last| t0.duration_since(last) < Duration::from_millis(50))
            {
                continue;
            }
            read_result = t.poll(
                self.cfg.max_read_ahead,
                single && matches!(self.health, Health::Serving { .. }),
                &mut p.notes,
                &mut trouble,
            );
            if read_result.is_err() {
                break;
            }
        }
        // Count reading time only for polls that found lines.
        if self.tails.iter().map(|t| t.out.len()).sum::<usize>() > before {
            self.stats.read_ns += u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        }
        // Read-ahead may discover faults many blocks beyond the next join.
        for fault in trouble {
            let at = match &fault {
                Trouble::Gap { from, .. } => *from,
                Trouble::Conflict(h) | Trouble::Malformed(h, _) => *h,
            };
            self.faults.entry(at).or_default().push(fault);
        }
        // Reads already consumed the offending records. Persist their
        // barriers before returning an I/O error, even on the same tail.
        read_result?;
        self.join(&mut p, single)?;
        self.check_stall(&mut p.notes);
        self.try_checkpoint(&mut p.notes);
        Ok(p)
    }

    /// Call [`Self::poll`] until `until` (or forever), waiting
    /// ([`Self::wait`]) when there is nothing new, and hand each non-empty
    /// result to `f`; stop when `f` returns false.
    ///
    /// # Errors
    ///
    /// As [`Self::poll`].
    pub fn run(
        &mut self,
        until: Option<Instant>,
        mut f: impl FnMut(&Self, &Progress) -> bool,
    ) -> Result<(), LiveError> {
        loop {
            if until.is_some_and(|u| Instant::now() >= u) {
                return Ok(());
            }
            let p = self.poll()?;
            if p.blocks == 0 && p.notes.is_empty() {
                // Without a watcher there is no wake between full chunks
                // of startup history. Check the next chunk before sleeping.
                if self.watch.is_none()
                    && self
                        .tails
                        .iter()
                        .any(|t| t.growing && t.next.is_none() && t.read_state == ReadState::Budget)
                {
                    continue;
                }
                let left = until.map_or(Duration::MAX, |u| {
                    u.saturating_duration_since(Instant::now())
                });
                self.wait(left);
                continue;
            }
            if !f(self, &p) {
                return Ok(());
            }
        }
    }

    /// The events applied to market `coin`'s book in blocks after `after`,
    /// in the order applied, with the first block the log still holds.
    /// `None` when not serving or `coin` is not a market.
    ///
    /// The log runs from the last matched checkpoint to [`Self::head`], and
    /// while serving the book equals that checkpoint plus the log. A caller
    /// that streams these events must start over from the whole book when
    /// the first block is above `after + 1` (a checkpoint dropped blocks it
    /// has not seen yet) and after every [`Note::Seeded`]: a checkpoint
    /// mismatch reseeds the book within one poll, with no gap in the log.
    #[must_use]
    pub fn events_after(&self, coin: &str, after: u64) -> Option<(u64, &[Event])> {
        let k = self.market(coin)?;
        if !matches!(self.health, Health::Serving { .. }) {
            return None;
        }
        let from = self.log_from?;
        let log = self
            .verifying
            .as_ref()
            .map_or(self.log[k].as_slice(), |job| {
                job.events(k, after, &self.log[k])
            });
        let i = log.partition_point(|e| e.block.is_some_and(|b| b <= after));
        Some((from, &log[i..]))
    }

    /// Like [`Self::events_after`], yielding the frozen prefix and the live
    /// tail separately. A block never straddles segments. Either may be empty.
    /// Check the returned log floor and reset on reseeds as for the slice API.
    #[must_use]
    pub fn event_segments_after(&self, coin: &str, after: u64) -> Option<(u64, [&[Event]; 2])> {
        let k = self.market(coin)?;
        if !matches!(self.health, Health::Serving { .. }) {
            return None;
        }
        let prefix = self.verifying.as_ref().map_or(&[][..], |v| v.frozen(k));
        let segments = [prefix, self.log[k].as_slice()].map(|part| {
            let i = part.partition_point(|e| e.block.is_some_and(|b| b <= after));
            &part[i..]
        });
        Some((self.log_from?, segments))
    }

    /// Wait until something may be new: while watching, until a watched
    /// directory changes or a background checkpoint job finishes, at most
    /// `timeout` and [`LiveConfig::rescan_every`]; otherwise sleep
    /// [`LiveConfig::poll_every`] (at most `timeout`). Returns true if woken
    /// by a change. Changes seen during a [`Self::poll`] are kept, so a
    /// write between a poll and this call is never slept through.
    pub fn wait(&mut self, timeout: Duration) -> bool {
        let woke = self.waiter().wait(timeout);
        self.hints.selective = woke;
        woke
    }

    /// A handle that does what [`Self::wait`] does and can be sent to
    /// another thread (to wait without holding a lock on the [`Live`]).
    #[must_use]
    pub fn waiter(&self) -> Waiter {
        Waiter {
            woken: self.watch.as_ref().map(|w| Arc::clone(&w.woken)),
            rescan_every: self.cfg.rescan_every,
            poll_every: self.cfg.poll_every,
        }
    }

    /// True when watching the directories for changes
    /// ([`LiveConfig::watch`]).
    #[must_use]
    pub fn watching(&self) -> bool {
        self.watch.is_some()
    }

    /// Why the watch asked for could not be set up (live mode then polls).
    #[must_use]
    pub fn watch_error(&self) -> Option<&str> {
        self.watch_error.as_deref()
    }

    fn start_watch(&mut self) {
        if !self.cfg.watch {
            return;
        }
        let streams: Vec<&Path> = self.tails.iter().map(|t| t.dir.as_path()).collect();
        match Watch::new(&streams, &self.cfg.checkpoints) {
            Ok(w) => self.watch = Some(w),
            Err(e) => self.watch_error = Some(e.to_string()),
        }
    }

    fn waker(&self) -> Option<SyncSender<()>> {
        self.watch.as_ref().map(|w| w.wake.clone())
    }

    fn stop(&mut self, reason: String, need: u64, notes: &mut Vec<Note>) {
        if let Health::Resyncing { need: n, .. } = &mut self.health {
            // A checkpoint asked for before this one came is too old now.
            self.snapshot_now |= need > *n;
            *n = (*n).max(need);
            return;
        }
        self.by_price
            .fill(crate::price_index::PriceIndex::default());
        for id in self.active.iter_mut().flat_map(|a| a.drain(..)) {
            let v = &mut self.virtuals[id];
            if matches!(
                v.state,
                VirtualState::Resting | VirtualState::Pending { .. }
            ) {
                v.state = VirtualState::Dropped(format!("book stopped: {reason}"));
                if let Some(q) = &mut v.queue {
                    q.retire();
                }
            }
        }
        notes.push(Note::Stopped {
            reason: reason.clone(),
        });
        self.cancel_verification(need);
        self.health = Health::Resyncing { reason, need };
        self.snapshot_now = true;
    }

    fn troubles(&mut self, trouble: Vec<Trouble>, notes: &mut Vec<Note>) {
        for t in trouble {
            match t {
                Trouble::Gap { from, to } => self.stop(
                    format!("blocks {from}..={to} missing from a stream (node writer gap)"),
                    to,
                    notes,
                ),
                Trouble::Conflict(b) => self.stop(
                    format!("block {b} written twice with different content; not merged"),
                    b,
                    notes,
                ),
                Trouble::Malformed(at, m) => {
                    let need = at.max(self.head.unwrap_or(0).saturating_add(1));
                    self.stop(format!("malformed line in {m}"), need, notes);
                }
            }
        }
    }

    /// Decode every block all streams have.
    fn join(&mut self, p: &mut Progress, single: bool) -> Result<(), LiveError> {
        loop {
            // Drop repeats (empty lines) at the fronts.
            for t in &mut self.tails {
                while let Some(g) = t.out.front() {
                    if g.line.is_empty() {
                        let b = g.block;
                        t.pop();
                        if !t.repeating {
                            t.repeating = true;
                            p.notes.push(Note::Repeat {
                                stream: t.stream,
                                block: b,
                            });
                        }
                    } else {
                        break;
                    }
                }
            }
            // A missing stream may still supply earlier blocks. Only cross
            // the fault barrier once the common prefix has drained.
            let boundary = self.head.map_or(0, |h| h.saturating_add(1));
            let ready = self.tails.iter().all(|t| !t.out.is_empty());
            let through = if ready {
                self.tails
                    .iter()
                    .filter_map(|t| t.out.front().map(|g| g.block))
                    .max()
                    .unwrap_or(boundary)
            } else {
                boundary
            };
            while self
                .faults
                .first_key_value()
                .is_some_and(|(&h, _)| h <= through)
            {
                let (_, faults) = self.faults.pop_first().expect("pending fault");
                self.troubles(faults, &mut p.notes);
            }
            if !ready {
                return Ok(());
            }
            let hi = through;
            if self
                .tails
                .iter()
                .any(|t| t.out.front().is_none_or(|g| g.block != hi))
            {
                // A gap in one stream: the others' lines before it cannot
                // be decoded.
                for t in &mut self.tails {
                    while t.out.front().is_some_and(|g| g.block < hi) {
                        t.pop();
                    }
                }
                self.stop(
                    format!("streams disagree: block {hi} is the first all of them hold"),
                    hi - 1,
                    &mut p.notes,
                );
                continue;
            }
            let mut take = |i: usize| {
                let t = &mut self.tails[i];
                t.repeating = false;
                t.pop().expect("front")
            };
            let a = take(0);
            let b = take(1);
            if self.has_statuses {
                let c = take(2);
                self.apply_lines([a, b, c], &mut p.notes);
            } else {
                self.apply_lines([a, b], &mut p.notes);
            }
            p.blocks += 1;
            if single {
                return Ok(());
            }
        }
    }

    fn apply_lines<const N: usize>(&mut self, got: [Got; N], notes: &mut Vec<Note>) {
        self.block(&got, notes);
        for (t, mut g) in self.tails.iter_mut().zip(got) {
            if g.line.capacity() <= READ_CHUNK && g.line.capacity() > t.spare.capacity() {
                g.line.clear();
                t.spare = g.line;
            }
        }
    }

    fn block(&mut self, got: &[Got], notes: &mut Vec<Note>) {
        let t0 = Instant::now();
        let b = got[0].block;
        if self.has_statuses {
            if let Err(e) = self
                .decoder
                .statuses_tracking(&got[2].line, &mut self.cloids)
            {
                self.stop(format!("block {b}: {e}"), b, notes);
            }
        }
        let (ts, backwards, decoded) = match self.decoder.block(&got[0].line, &got[1].line) {
            // Zero is a valid decoded Unix timestamp.
            Ok(d) => (d.ts_ns, d.ts_ns < self.head_ts, true),
            Err(e) => {
                self.stop(format!("block {b}: {e}"), b, notes);
                (0, false, false)
            }
        };
        // Block time never goes back (equal is fine). A block that is
        // earlier than the latest block time read is an integrity fault,
        // as a gap or a conflicting copy is: stop before it reaches a book
        // or the log a catch-up or checkpoint replays. `head_ts` is a
        // high-water mark (audit R4a): it is never lowered, by a block
        // that goes back, a block that fails to decode or a reseed, so
        // after a time that is too high the blocks stay refused until
        // block time passes it, and no block is ever served earlier than
        // one served before.
        if backwards {
            self.stop(
                format!(
                    "block {b}: block time {} ns is earlier than {} ns, the latest block \
                     time read (block time went backwards); blocks stay refused until \
                     block time reaches it again and a checkpoint at or after the last \
                     refused block reseeds",
                    ts, self.head_ts
                ),
                b,
                notes,
            );
        }
        // The paid IOC estimator counts adjacent samples as one block.
        // Never charge a missing stretch to a single interval.
        if !decoded || backwards || self.head.and_then(|h| h.checked_add(1)) != Some(b) {
            self.times.clear();
        }
        self.head = Some(b);
        self.head_ts = self.head_ts.max(ts);
        self.log_from.get_or_insert(b);
        if decoded && !backwards {
            note_block_time(&mut self.times, ts);
        }
        self.read_rates(b);
        let serving = matches!(self.health, Health::Serving { .. });
        for k in 0..self.books.len() {
            let (unmatched, paid) = self
                .decoder
                .take(k, &mut self.scratch, &mut self.paid_takers);
            if backwards {
                // Seeding needs a checkpoint at or past `b`, which drops
                // this block's events from the log anyway.
                self.scratch.clear();
                continue;
            }
            self.note_young(k);
            if let Some((n, oid)) = unmatched {
                self.stop(
                    format!(
                        "block {b}: {n} maker fills have no update diff, the first of order {oid}"
                    ),
                    b,
                    notes,
                );
            }
            self.stats.events += self.scratch.len() as u64;
            if serving && matches!(self.health, Health::Serving { .. }) {
                if let Err(e) = self.apply(k, b, paid) {
                    self.stop(format!("block {b}: {e}"), b, notes);
                }
            }
            if !self.scratch.is_empty() {
                if let Some(job) = &mut self.verifying {
                    job.invalidate_join(k);
                }
                self.log[k].append(&mut self.scratch);
            }
        }
        // A book that cannot be checked is not served.
        if let (Health::Serving { verified }, Some(_)) = (&self.health, self.base_height) {
            let verified = *verified;
            if b.saturating_sub(verified) > self.cfg.max_unverified {
                self.stop(
                    format!(
                        "no checkpoint since block {verified}, {} blocks back: the book can't \
                         be verified (give checkpoints, or --info-server)",
                        b - verified
                    ),
                    b,
                    notes,
                );
            }
        }
        // Keep the log bounded while waiting for a checkpoint.
        if !matches!(self.health, Health::Serving { .. }) {
            self.trim_waiting_log(b);
        }
        self.time_block(t0, got);
    }

    /// Height, instant all streams entered decoding and instant apply finished.
    /// Pair only with the same delivered height. Catch-up frames may be older.
    #[must_use]
    pub fn last_apply_span(&self) -> Option<(u64, Instant, Instant)> {
        self.apply_span
    }

    /// Record how long a block took, started at `t0`.
    fn time_block(&mut self, t0: Instant, got: &[Got]) {
        let done = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        let applied = Instant::now();
        self.apply_span = Some((got[0].block, t0, applied));
        let cost = u64::try_from(applied.duration_since(t0).as_nanos()).unwrap_or(u64::MAX);
        keep_last(
            &mut self.stats.cost_ns,
            self.stats.blocks,
            cost,
            MAX_SAMPLES,
        );
        self.stats.cost_hist.add(cost);
        self.stats.blocks += 1;
        self.last_block = Some(Instant::now());
        if got.iter().all(|g| g.fresh) {
            let written = got.iter().map(|g| g.written_ns).max().unwrap_or(0);
            if written > 0 {
                self.delivery.written = Some(written);
                let late = done.saturating_sub(written);
                keep_last(
                    &mut self.stats.latency_ns,
                    self.stats.latency_seen,
                    late,
                    MAX_SAMPLES,
                );
                self.stats.latency_hist.add(late);
                self.stats.latency_seen += 1;
            }
        }
    }

    /// Take in the priority rates up to the current block, and wait for
    /// them if a hypothetical order's place in block `b` depends on them.
    fn read_rates(&mut self, b: u64) {
        let ts = self.head_ts;
        let Some(rates) = &mut self.rates else {
            return;
        };
        let depends = |v: &VirtualOrder| match v.state {
            VirtualState::Pending { at } => at <= b && (v.tif != Tif::Ioc || v.rate > 0),
            VirtualState::Resting => v.queue.as_ref().is_some_and(|q| q.window_open(ts)),
            _ => false,
        };
        rates.advance(
            ts,
            self.active
                .iter()
                .flatten()
                .any(|&id| depends(&self.virtuals[id])),
        );
        let known = rates.alo(ts);
        for &id in self.active.iter().flatten() {
            let v = &mut self.virtuals[id];
            if !depends(v) {
                continue;
            }
            v.rates_missing += u64::from(known.is_none());
            // A GTC order's rate is 0.
            let own = v.rate;
            if let Some(q) = v.queue.as_mut() {
                q.set_rates(known.as_ref().map(|r| (own, Arc::clone(r))));
            }
        }
    }

    /// Remember the adds of the scratch block of market `k`.
    fn note_young(&mut self, k: usize) {
        if self.rates.is_none() {
            return;
        }
        let (ts, young) = (self.head_ts, &mut self.young[k]);
        while young.front().is_some_and(|&(t, _)| !alo_window_open(t, ts)) {
            young.pop_front();
        }
        young.extend(
            self.scratch
                .iter()
                .filter(|e| matches!(e.kind, EventKind::Add { .. }))
                .map(|e| (ts, e.oid)),
        );
    }

    /// Apply the scratch events of market `k` (one block) to its book,
    /// feeding the hypothetical orders first, and bring in those that
    /// arrive in this block at their place in its sort.
    fn apply(&mut self, k: usize, b: u64, paid: bool) -> Result<(), String> {
        if self.active[k].is_empty() {
            for e in &self.scratch {
                self.books[k].apply(e).map_err(|err| err.to_string())?;
            }
            return Ok(());
        }
        let ts = self.head_ts;
        let (alo_at, taker_at) = arrival_points(&self.scratch, paid && ts >= PRIORITY_FEES_LIVE_NS);
        let paying = self.paying_arrivals(k, b, paid);
        let mut paying = paying.into_iter().peekable();
        let len = self.scratch.len();
        // Small sets can scan a short sorted slice instead of looking up
        // each event in the tree. Rebuild only if an order actually rests.
        let indexed = self.active[k].len() > LINEAR_ORDERS;
        let mut linear = if indexed {
            Vec::new()
        } else {
            self.resting_in(k)
        };
        for i in 0..=len {
            let before = self.next_rest;
            if i == alo_at {
                self.arrive(k, b, |v| v.tif == Tif::Alo);
            }
            while let Some((_, _, id)) = paying.next_if(|p| p.0 == i) {
                self.take(id, b);
            }
            if i == taker_at {
                self.arrive(k, b, |v| v.tif != Tif::Alo && v.rate == 0);
            }
            if i == len {
                break;
            }
            if !indexed && before != self.next_rest {
                linear = self.resting_in(k);
            }
            let e = self.scratch[i];
            let book = &mut self.books[k];
            if indexed || !linear.is_empty() {
                let (traded, left) = event_sizes(book, &e);
                let mut pool = lots_offered(&e, traded);
                let reached = if indexed {
                    self.reached.clear();
                    self.by_price[k].reached(&e, traded, |id| self.reached.push(id));
                    self.reached.sort_unstable_by_key(|&id| {
                        let v = &self.virtuals[id];
                        priority_key(v.side, v.px, v.rested_at)
                    });
                    &self.reached
                } else {
                    &linear
                };
                for &id in reached {
                    let v = &mut self.virtuals[id];
                    let Some(queue) = v.queue.as_mut() else {
                        continue;
                    };
                    let pool = (self.cfg.flow == Flow::Shared).then_some(&mut pool);
                    let filled = queue.on_flow(&e, traded, left, pool);
                    if filled > 0 {
                        v.fills.push((b, Sz(filled)));
                        if queue.remaining().0 == 0 {
                            v.state = VirtualState::Filled;
                            self.by_price[k].remove(v.side, v.px, id);
                        }
                    }
                }
            }
            book.apply(&e).map_err(|err| err.to_string())?;
        }
        self.active[k].retain(|&id| {
            let v = &mut self.virtuals[id];
            if let Some(queue) = v.queue.as_mut() {
                queue.end_block();
                if v.state != VirtualState::Resting {
                    queue.retire();
                }
            }
            matches!(
                v.state,
                VirtualState::Resting | VirtualState::Pending { .. }
            )
        });
        Ok(())
    }

    /// The hypothetical orders resting in market `k`, in price then time
    /// priority.
    fn resting_in(&self, k: usize) -> Vec<usize> {
        let mut ids: Vec<usize> = self.active[k]
            .iter()
            .copied()
            .filter(|&id| {
                let v = &self.virtuals[id];
                v.state == VirtualState::Resting
            })
            .collect();
        ids.sort_unstable_by_key(|&id| {
            let v = &self.virtuals[id];
            priority_key(v.side, v.px, v.rested_at)
        });
        ids
    }

    /// Give `id`, about to rest with the queue `q`, its place in time among
    /// the hypothetical orders: last, or ahead of those at its price that it
    /// outbid, as the simulator does.
    fn take_place(&mut self, id: usize, q: &mut Queue, ts: u64) {
        let (market, side, px, rate) = {
            let v = &self.virtuals[id];
            (v.market, v.side, v.px, v.rate)
        };
        self.virtuals[id].rested_at = self.next_rest;
        self.next_rest += 1;
        if rate == 0 {
            return;
        }
        let shared = self.cfg.flow == Flow::Shared;
        for other in self.resting_in(market).into_iter().rev() {
            let o = &mut self.virtuals[other];
            if (o.side, o.px) != (side, px) {
                continue;
            }
            let Some(older) = o.queue.as_mut() else {
                return;
            };
            if !q.outbids(rate, older, o.rate, ts) {
                if shared {
                    q.stay_behind(older);
                }
                return;
            }
            if shared {
                q.went_ahead_of(older);
            }
            let place = o.rested_at;
            self.virtuals[other].rested_at = self.virtuals[id].rested_at;
            self.virtuals[id].rested_at = place;
        }
    }

    /// The pending IOC orders of market `k` due by block `b` that pay for
    /// priority, in the order they run: the index of the scratch event each
    /// runs before, its rate (highest first) and the order.
    fn paying_arrivals(
        &self,
        k: usize,
        b: u64,
        paid: bool,
    ) -> Vec<(usize, std::cmp::Reverse<u64>, usize)> {
        let due = |v: &VirtualOrder| {
            v.market == k
                && v.rate > 0
                && v.tif == Tif::Ioc
                && matches!(v.state, VirtualState::Pending { at } if at <= b)
        };
        if !self.active[k].iter().any(|&id| due(&self.virtuals[id])) {
            return Vec::new();
        }
        let first = arrival_points(&self.scratch, false).1;
        let known = self.rates.as_ref().map(|r| r.ioc(self.head_ts));
        let takers: Vec<RankedTaker> =
            node::ranked_takers(&self.paid_takers, known.as_ref(), self.cfg.hype_px);
        // Someone paid, but whose events are not known: after all.
        let unknown = paid && takers.is_empty() && self.head_ts >= PRIORITY_FEES_LIVE_NS;
        let mut out: Vec<_> = self.active[k]
            .iter()
            .map(|&id| (id, &self.virtuals[id]))
            .filter(|(_, v)| due(v))
            .map(|(id, v)| {
                let after = outranked_until(takers.iter().map(|t| (t.last_seq, t.rate)), v.rate);
                let at = if unknown {
                    self.scratch.len()
                } else {
                    after.map_or(first, |seq| {
                        first.max(self.scratch.partition_point(|e| e.seq <= seq))
                    })
                };
                (at, std::cmp::Reverse(v.rate), id)
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// Bring in the pending hypothetical orders of market `k` due by block
    /// `b` that `which` picks, in the order they were placed.
    fn arrive(&mut self, k: usize, b: u64, which: impl Fn(&VirtualOrder) -> bool) {
        for i in 0..self.active[k].len() {
            let id = self.active[k][i];
            let v = &self.virtuals[id];
            let due = matches!(v.state, VirtualState::Pending { at } if at <= b);
            if !due || !which(v) {
                continue;
            }
            if v.tif != Tif::Alo {
                self.take(id, b);
                continue;
            }
            let (opp, side, px) = (opposite(v.side), v.side, v.px);
            let best = self.books[k].levels_best_first(opp).next();
            if best.is_some_and(|(p, _)| crosses(side, px, p)) {
                self.virtuals[id].state = VirtualState::Dropped(
                    "post-only order would cross on arrival: Hyperliquid rejects it".into(),
                );
                continue;
            }
            let sz = v.sz;
            self.rest(id, sz);
        }
    }

    /// The hypothetical order `id` takes what crosses from the book as it
    /// stands. A GTC remainder rests, an IOC one expires.
    fn take(&mut self, id: usize, b: u64) {
        let v = &mut self.virtuals[id];
        let mut left = v.sz.0;
        for (px, l) in self.books[v.market].levels_best_first(opposite(v.side)) {
            if left == 0 || !crosses(v.side, v.px, px) {
                break;
            }
            let f = left.min(l.total);
            if f == 0 {
                continue;
            }
            left -= f;
            v.taker_fills.push((b, px, Sz(f)));
            v.charge(px, f);
        }
        if left == 0 {
            v.state = VirtualState::Filled;
        } else if v.tif == Tif::Gtc {
            self.rest(id, Sz(left));
        } else {
            v.state = VirtualState::Expired;
        }
    }

    /// Rest `sz` of the hypothetical order `id`: at the back of its level,
    /// or ahead of the young orders there that paid less.
    fn rest(&mut self, id: usize, sz: Sz) {
        let ts = self.head_ts;
        let v = &mut self.virtuals[id];
        let book = &self.books[v.market];
        let mut q = Queue::join_back(book, v.side, v.px, sz).placed_without_fee(ts);
        if let Some(rates) = &self.rates {
            q.set_rates(rates.alo(ts).map(|r| (v.rate, r)));
            if v.rate > 0 {
                let young: FxHashMap<u64, u64> = self.young[v.market]
                    .iter()
                    .filter(|&&(t, _)| alo_window_open(t, ts))
                    .map(|&(t, o)| (o, t))
                    .collect();
                // An order whose block's rates were not read may have paid
                // anything: it stays ahead.
                let paid: FxHashMap<u64, u64> = young
                    .iter()
                    .map(|(&o, &t)| (o, rates.alo_rate(t, o).unwrap_or(u64::MAX)))
                    .collect();
                let level = book.level_orders(v.side, v.px);
                let keep = level.len()
                    - outbid_tail(
                        level.iter().rev().map(|&(o, _)| o),
                        v.rate,
                        |o| young.contains_key(&o),
                        &paid,
                    );
                let moved: Vec<_> = level[keep..]
                    .iter()
                    .map(|&(o, s)| (o, s.0, young[&o]))
                    .collect();
                q.jump(&moved);
            }
        }
        v.charge(v.px, sz.0);
        self.take_place(id, &mut q, ts);
        let v = &mut self.virtuals[id];
        v.queue = Some(q);
        v.state = VirtualState::Resting;
        self.by_price[v.market].insert(v.side, v.px, id);
    }

    fn trim_waiting_log(&mut self, b: u64) {
        let keep = self.cfg.max_unverified;
        let Some(from) = self.log_from else { return };
        if b.saturating_sub(from) <= keep {
            return;
        }
        let cut = b - keep;
        for l in &mut self.log {
            let i = l.partition_point(|e| e.block.is_some_and(|x| x < cut));
            // The logical cutoff advances every block. While resyncing the
            // log is private, and seed() trims through the chosen checkpoint
            // before replay. Move the suffix only when at least 1/32 of the
            // buffer has expired, so each removed event pays for <=31 moves.
            if i > 0 && i >= l.len().div_ceil(32) {
                drop_front(l, i);
            }
        }
        self.log_from = Some(cut);
        self.pending.retain(|&h, _| h + 1 >= cut);
    }

    fn check_stall(&mut self, notes: &mut Vec<Note>) {
        let now = Instant::now();
        let waiting = self.tails.iter().find(|t| t.out.is_empty());
        let Some(w) = waiting else {
            self.stall_noted = None;
            return;
        };
        let others_ahead = self.tails.iter().any(|t| !t.out.is_empty());
        let block = self.head.map_or(0, |h| h.saturating_add(1));
        let waited = now.duration_since(w.last_line);
        if waited >= self.cfg.stall && self.stall_noted != Some((w.stream, block)) {
            let _ = others_ahead;
            self.stall_noted = Some((w.stream, block));
            notes.push(Note::Stall {
                stream: w.stream,
                block,
                waited,
            });
        }
    }

    /// List the checkpoint directory (at most once a second unless `now`).
    fn scan_checkpoints(&mut self, now: bool) -> io::Result<()> {
        let t = Instant::now();
        if !now
            && self
                .last_scan
                .is_some_and(|s| t.duration_since(s) < Duration::from_secs(1))
        {
            for _ in 0..CHECKPOINT_HINTS {
                let Some(path) = self
                    .watch
                    .as_ref()
                    .and_then(|w| w.checkpoints.try_recv().ok())
                else {
                    break;
                };
                // Use the same path spelling as read_dir, including relative roots.
                if let Some(name) = path.file_name() {
                    self.consider_checkpoint(self.cfg.checkpoints.join(name));
                }
            }
            return Ok(());
        }
        self.last_scan = Some(t);
        for e in std::fs::read_dir(&self.cfg.checkpoints)?.filter_map(Result::ok) {
            self.consider_checkpoint(e.path());
        }
        Ok(())
    }

    // Notifications can only schedule a candidate. The ordinary reader and
    // comparison still have to succeed before the verified height advances.
    fn consider_checkpoint(&mut self, p: PathBuf) {
        self.consider_checkpoint_with(p, Path::is_file);
    }

    fn consider_checkpoint_with(&mut self, p: PathBuf, is_file: impl FnOnce(&Path) -> bool) {
        if self
            .unreadable
            .get(&p)
            .is_some_and(|was| stamp(&p).is_some_and(|now| now != *was))
        {
            self.unreadable.remove(&p);
            self.tried.remove(&p);
        }
        // Retry changed unreadable files above, but avoid a filesystem
        // metadata lookup for each checkpoint already considered.
        if self.tried.contains(&p)
            || p.to_string_lossy().ends_with(".tmp")
            || crate::priority::is_replica_cmds(&p)
            || !is_file(&p)
        {
            return;
        }
        // No block follows the largest height, so no checkpoint named
        // with it can seed (and `h + 1` below never overflows).
        if let Some(h) = height_in_name(&p).filter(|&h| h < u64::MAX) {
            let floor = self.base_height.unwrap_or(0);
            if self.base_height.is_none() || h > floor {
                // A different path lost this turn, but may be the only
                // readable copy. Leave it eligible for the next scan.
                let std::collections::btree_map::Entry::Vacant(slot) = self.pending.entry(h) else {
                    return;
                };
                slot.insert(p.clone());
            }
            self.tried.insert(p);
        } else if p
            .file_name()
            .is_some_and(|n| !n.to_string_lossy().starts_with('.'))
        {
            // As node directories treat it: never guess a height.
            self.queued.push(Note::BadCheckpoint {
                file: p.clone(),
                reason: "no block height in its name (name checkpoints by height, \
                             e.g. 1260150000.json): not used"
                    .into(),
            });
            self.tried.insert(p);
        }
    }

    // The reader can advance and trim its log while a checkpoint loads.
    // Check both limits at dispatch and again before publishing a seed.
    fn covers_head(&self, height: u64) -> bool {
        self.head
            .is_some_and(|head| head.saturating_sub(height) <= self.cfg.max_unverified)
            && self
                .log_from
                .is_some_and(|from| height.saturating_add(1) >= from)
    }

    /// Start reading the next usable checkpoint, if any.
    fn try_checkpoint(&mut self, notes: &mut Vec<Note>) {
        if self.loading.is_some() || self.verifying.is_some() {
            return;
        }
        let Some(head) = self.head else { return };
        let need = match &self.health {
            Health::Serving { verified } => verified.saturating_add(1),
            Health::Resyncing { need, .. } => *need,
        };
        if need > head {
            return;
        }
        // The lowest checkpoint that is due: at or past `need`, reached by
        // the head, and whose next block is in the log.
        let pick = self
            .pending
            .range(need..=head)
            .find(|&(&h, _)| self.covers_head(h))
            .map(|(&h, p)| (h, p.clone()));
        // Checkpoints that can never be used again.
        let stale: Vec<u64> = self.pending.range(..need).map(|(&h, _)| h).collect();
        for h in stale {
            self.pending.remove(&h);
        }
        if self.cfg.prune_snapshots && matches!(self.health, Health::Resyncing { .. }) {
            // Too old to seed from, for this run or the next.
            for (_, p) in split_below(&mut self.own_snapshots, need) {
                let _ = std::fs::remove_file(p);
            }
        }
        let Some((h, path)) = pick else { return };
        self.pending.remove(&h);
        let markets = self.cfg.markets.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = self.waker();
        let cpus = self.helper_cpus;
        std::thread::spawn(move || {
            placement::keep_to(cpus);
            let was = stamp(&path);
            let r = node::read_checkpoint_markets(
                &path,
                markets.iter().map(|(coin, scale)| (coin.as_str(), *scale)),
                Some(h),
            )
            .map_err(|e| e.to_string());
            let _ = tx.send((h, path, was, r));
            if let Some(w) = wake {
                let _ = w.try_send(());
            }
        });
        self.loading = Some(rx);
        let _ = notes;
    }

    fn receive_checkpoint(&mut self, notes: &mut Vec<Note>) {
        self.finish_verification(notes);
        let Some(rx) = &self.loading else { return };
        let (h, path, was, r) = match rx.try_recv() {
            Ok(x) => x,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.loading = None;
                return;
            }
        };
        self.loading = None;
        let cks = match r {
            Ok(c) => c,
            Err(reason) => {
                if self.own_snapshots.get(&h) == Some(&path) {
                    // Cut short by the info server: worth nothing, and in
                    // the way of a whole one at the same height.
                    self.own_snapshots.remove(&h);
                    let _ = std::fs::remove_file(&path);
                    self.tried.remove(&path);
                    self.snapshot_unusable();
                } else if let Some(was) = was {
                    self.unreadable.insert(path.clone(), was);
                } else {
                    // Retention can unlink the candidate after discovery but
                    // before the worker stats it. No stamp can change to
                    // release this path when the publisher restores it.
                    self.tried.remove(&path);
                }
                notes.push(Note::BadCheckpoint { file: path, reason });
                return;
            }
        };
        match self.health.clone() {
            Health::Serving { .. } => self.start_verification(h, path, cks, notes),
            Health::Resyncing { need, .. } => {
                if h >= need && self.covers_head(h) {
                    self.seed(h, &cks, notes);
                }
            }
        }
    }

    fn note_own_snapshot(&mut self, p: PathBuf) {
        if let Some(h) = height_in_name(&p) {
            self.own_snapshots.insert(h, p);
            // Files asked to be kept are never listed, so no later run
            // takes them for abandoned ones.
            if self.cfg.prune_snapshots {
                self.write_manifest(|_| true);
            }
        }
    }

    /// Rewrite the list of info-server snapshots in the checkpoint
    /// directory: this view's, and those listed by others that `keep`.
    /// It is how a later run knows which files an earlier one left.
    fn write_manifest(&self, keep: impl Fn(&str) -> bool) {
        let path = self.cfg.checkpoints.join(MANIFEST);
        let mut names: std::collections::BTreeSet<String> = self
            .own_snapshots
            .values()
            .filter_map(|p| Some(p.file_name()?.to_str()?.to_owned()))
            .collect();
        names.extend(manifest(&path).into_iter().filter(|n| keep(n)));
        let mut text = names.into_iter().collect::<Vec<_>>().join("\n");
        text.push('\n');
        // Losing the list only means files are kept.
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    /// Delete this view's own snapshots below `h`, the checkpoint just
    /// matched: the book never goes back before its base.
    fn prune_own_snapshots(&mut self, h: u64) {
        if !self.cfg.prune_snapshots {
            return;
        }
        for (_, p) in split_below(&mut self.own_snapshots, h) {
            let _ = std::fs::remove_file(p);
        }
        // Those an earlier run listed and left when it ended. A view still
        // running prunes its own within about one interval, so only old
        // files are abandoned.
        let abandoned = (self.cfg.snapshot_every * 3).max(ABANDONED);
        let dir = &self.cfg.checkpoints;
        for n in manifest(&dir.join(MANIFEST)) {
            let p = dir.join(&n);
            if height_in_name(&p).is_some_and(|k| k < h) && older_than(&p, abandoned) {
                let _ = std::fs::remove_file(p);
            }
        }
        self.write_manifest(|n| dir.join(n).exists());
    }

    fn trim_log(&mut self, h: u64) {
        for l in &mut self.log {
            let i = l.partition_point(|e| e.block.is_some_and(|b| b <= h));
            drop_front(l, i);
        }
        self.log_from = Some(h + 1);
    }

    /// Seed every book from the checkpoints at `h` and apply the log after
    /// it.
    fn seed(&mut self, h: u64, cks: &[Checkpoint], notes: &mut Vec<Note>) {
        let mut books = Vec::with_capacity(cks.len());
        for ck in cks {
            match ck.book(ck.len() * 2 + 1024, 4096) {
                Ok(b) => books.push(b),
                Err(e) => {
                    notes.push(Note::BadCheckpoint {
                        file: PathBuf::new(),
                        reason: e,
                    });
                    return;
                }
            }
        }
        self.cancel_verification(h);
        self.trim_log(h);
        self.base = books.clone();
        self.base_height = Some(h);
        let head = self.head.unwrap_or(h);
        for (k, book) in books.iter_mut().enumerate() {
            for e in &self.log[k] {
                if let Err(err) = book.apply(e) {
                    self.health = Health::Resyncing {
                        reason: format!(
                            "after seeding at {h}: block {}: {err}",
                            e.block.unwrap_or(0)
                        ),
                        // Only the failing block must be covered. A newer
                        // checkpoint below the head can replay the rest.
                        need: e.block.unwrap_or(head),
                    };
                    self.snapshot_now = true;
                    notes.push(Note::Stopped {
                        reason: format!(
                            "seeded at {h}, then block {}: {err}",
                            e.block.unwrap_or(0)
                        ),
                    });
                    return;
                }
            }
        }
        self.books = books;
        self.health = Health::Serving { verified: h };
        self.snapshot_fails = 0;
        notes.push(Note::Seeded {
            height: h,
            caught_up: head.saturating_sub(h),
        });
    }

    /// A request to the info server failed, or what it wrote can't be used.
    fn snapshot_unusable(&mut self) {
        self.snapshot_failed = true;
        self.snapshot_fails = self.snapshot_fails.saturating_add(1);
    }

    fn ask_info_server(&mut self, notes: &mut Vec<Note>) {
        let Some(addr) = self.cfg.info_server.clone() else {
            return;
        };
        if let Some(rx) = &self.snapshot_job {
            match rx.try_recv() {
                Ok(Ok((p, created))) => {
                    self.snapshot_job = None;
                    self.snapshot_failed = false;
                    self.last_scan = None;
                    if created {
                        self.note_own_snapshot(p);
                    }
                }
                Ok(Err(reason)) => {
                    self.snapshot_job = None;
                    self.snapshot_unusable();
                    notes.push(Note::BadCheckpoint {
                        file: PathBuf::from(&addr),
                        reason,
                    });
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.snapshot_job = None,
            }
            return;
        }
        let due = self
            .last_snapshot
            .is_none_or(|t| t.elapsed() >= self.cfg.snapshot_every);
        // Ask at once when serving stops (but not within 10 s of the last
        // request), then every 2 minutes until a seed comes. After a failure
        // (a node restarting, a file cut short) again in 10 s, then 20, 40,
        // 80 and every 2 minutes: one that never succeeds, such as a market
        // the node does not have, must not cost the node a file of hundreds
        // of MB every 10 s.
        let waiting = matches!(self.health, Health::Resyncing { .. }) && self.head.is_some();
        let again = if self.snapshot_failed {
            let doubled = self.snapshot_fails.saturating_sub(1).min(4);
            (MIN_SNAPSHOT_GAP * 2u32.pow(doubled)).min(MAX_SNAPSHOT_GAP)
        } else {
            MAX_SNAPSHOT_GAP
        };
        let retry = (waiting || self.snapshot_failed)
            && self.last_snapshot.is_some_and(|t| t.elapsed() > again);
        let soon = self
            .last_snapshot
            .is_none_or(|t| t.elapsed() > MIN_SNAPSHOT_GAP);
        // A node catching up writes hours of blocks in minutes: ask by
        // blocks too, or the book goes unverified for longer than allowed.
        let far = match (&self.health, self.head) {
            (Health::Serving { verified }, Some(b)) => {
                b.saturating_sub(self.asked_at_block.max(*verified)) > self.cfg.max_unverified / 2
            }
            _ => false,
        };
        let ask = due || retry || (soon && (far || (waiting && self.snapshot_now)));
        if !ask {
            return;
        }
        self.snapshot_now = false;
        self.last_snapshot = Some(Instant::now());
        self.asked_at_block = self.head.unwrap_or(0);
        let dir = self.cfg.checkpoints.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = self.waker();
        let cpus = self.helper_cpus;
        std::thread::spawn(move || {
            placement::keep_to(cpus);
            let _ = tx.send(take_info_snapshot(&addr, &dir));
            if let Some(w) = wake {
                let _ = w.try_send(());
            }
        });
        self.snapshot_job = Some(rx);
    }
}

/// Drop the first `n` events. A log grows to hundreds of MB while a node
/// catches up; give that back once it has held far less.
fn drop_front(log: &mut Vec<Event>, n: usize) {
    let used = log.len();
    log.drain(..n);
    if log.capacity() / 2 > used.max(4096) {
        log.shrink_to(used);
    }
}

/// Take the entries below `h` out of `m`.
fn split_below(m: &mut BTreeMap<u64, PathBuf>, h: u64) -> BTreeMap<u64, PathBuf> {
    let keep = m.split_off(&h);
    std::mem::replace(m, keep)
}

/// List, in the checkpoint directory, of the info-server snapshots live
/// mode wrote there: one file name a line.
const MANIFEST: &str = ".hyperghost-snapshots";
/// The same list as versions up to 0.12.0 named it.
const OLD_MANIFEST: &str = ".hl-replay-snapshots";

/// Files of an earlier run older than this (or three snapshot intervals)
/// are abandoned.
const ABANDONED: Duration = Duration::from_secs(3_600);

/// Names in a snapshot list that live mode could have written: never a
/// path, or another kind of file. Reads the list of an older version if
/// there is no newer one.
fn manifest(p: &Path) -> Vec<String> {
    std::fs::read_to_string(p)
        .or_else(|_| std::fs::read_to_string(p.with_file_name(OLD_MANIFEST)))
        .unwrap_or_default()
        .lines()
        .filter(|n| {
            n.strip_suffix(SNAPSHOT_SUFFIX)
                .is_some_and(|h| !h.is_empty() && h.bytes().all(|c| c.is_ascii_digit()))
        })
        .map(str::to_owned)
        .collect()
}

fn older_than(p: &Path, age: Duration) -> bool {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|a| a > age)
}

/// Delete unfinished info-server files (hundreds of MB each) that a run
/// killed while asking left behind.
fn remove_abandoned_requests(dir: &Path) {
    for p in list(std::fs::read_dir(dir)).unwrap_or_default() {
        let ours = p.file_name().is_some_and(|n| {
            let n = n.to_string_lossy();
            n.starts_with(REQUEST_PREFIX) && n.ends_with(".json.tmp")
        });
        if ours && older_than(&p, ABANDONED) {
            let _ = std::fs::remove_file(p);
        }
    }
}

const SNAPSHOT_SUFFIX: &str = ".l4_snapshot.json";
const REQUEST_PREFIX: &str = "info_l4_snapshot.";

/// Connect to `addr`, giving each address it resolves to 5 s.
fn connect(addr: &str) -> io::Result<std::net::TcpStream> {
    use std::net::ToSocketAddrs as _;
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
    for a in addr.to_socket_addrs()? {
        match std::net::TcpStream::connect_timeout(&a, Duration::from_secs(5)) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Ask the node's info server for an L4 snapshot with its height, wait
/// for the file, and name it by height in `dir`.
///
/// # Errors
///
/// A description of what failed.
pub fn info_snapshot(addr: &str, dir: &Path) -> Result<PathBuf, String> {
    take_info_snapshot(addr, dir).map(|(p, _)| p)
}

/// [`info_snapshot`], and whether this call created the file: `false` when
/// a file of that name was already there, which is kept as it is (so
/// pruning never deletes a file live mode did not write).
fn take_info_snapshot(addr: &str, dir: &Path) -> Result<(PathBuf, bool), String> {
    // The node may run in another directory, so it gets the real path. The
    // caller gets the path under the directory as given, which is how the
    // directory scan names the file; behind a symlink the two differ.
    let given = dir;
    let dir = std::fs::canonicalize(dir).map_err(|e| e.to_string())?;
    // Per process, so two views sharing a directory don't write one file.
    let tmp = dir.join(format!("{REQUEST_PREFIX}{}.json.tmp", std::process::id()));
    let body = serde_json::json!({
        "type": "fileSnapshot",
        "request": {"type": "l4Snapshots", "includeUsers": true, "includeTriggerOrders": false},
        "outPath": tmp,
        "includeHeightInOutput": true,
    })
    .to_string();
    let mut s = connect(addr).map_err(|e| format!("{addr}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(120)))
        .and_then(|()| s.set_write_timeout(Some(Duration::from_secs(10))))
        .map_err(|e| e.to_string())?;
    write!(
        s,
        "POST /info HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .map_err(|e| e.to_string())?;
    let resp = read_response(&mut s).map_err(|e| e.to_string())?;
    if !resp.starts_with("HTTP/1.1 200") && !resp.starts_with("HTTP/1.0 200") {
        return Err(format!(
            "info server answered: {}",
            resp.lines().next().unwrap_or("")
        ));
    }
    let height = match snapshot_height(&tmp) {
        Ok(h) => h,
        Err(e) => {
            // Don't leave a large unusable file behind.
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    let name = format!("{height}{SNAPSHOT_SUFFIX}");
    let out = dir.join(&name);
    // A hard link fails if `out` exists, so a file already there (another
    // view's, or one the user filed under this name) is never replaced.
    // Where links are not supported, fall back to checking first.
    let created = match std::fs::hard_link(&tmp, &out) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(_) if out.exists() => false,
        Err(_) => {
            std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
            return Ok((given.join(name), true));
        }
    };
    let _ = std::fs::remove_file(&tmp);
    Ok((given.join(name), created))
}

/// Longest answer taken from the info server. The snapshot goes to a file, so
/// the answer itself is short.
const MAX_RESPONSE: usize = 1 << 20;

/// An HTTP response: up to its `Content-Length`, or else up to the end of
/// the stream. Asking for `Connection: close` does not make every server or
/// proxy close it.
fn read_response(s: &mut impl Read) -> io::Result<String> {
    let mut resp = Vec::new();
    let mut buf = [0; 4096];
    loop {
        if let Some(i) = resp.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&resp[..i]);
            let length = head.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())?
            });
            if length.is_some_and(|n| resp.len() - (i + 4) >= n) {
                break;
            }
        }
        if resp.len() > MAX_RESPONSE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the info server's answer is over 1 MiB: not a node's info server?",
            ));
        }
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => resp.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(String::from_utf8_lossy(&resp).into_owned())
}

/// The height of an info-server snapshot file: `[height, books]` (what
/// `includeHeightInOutput` writes) or `{"height": ..}`. Reads only the
/// first bytes.
fn snapshot_height(p: &Path) -> Result<u64, String> {
    let mut head = vec![0; 4096];
    let n = File::open(p)
        .and_then(|mut f| f.read(&mut head))
        .map_err(|e| format!("{}: {e}", p.display()))?;
    let text = String::from_utf8_lossy(&head[..n]);
    let t = text.trim_start();
    let digits = if let Some(rest) = t.strip_prefix('[') {
        rest.trim_start()
    } else if let Some(i) = t.find("\"height\"") {
        t[i + 8..].trim_start().trim_start_matches(':').trim_start()
    } else {
        ""
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end]
        .parse()
        .map_err(|_| format!("{}: no height at the start of the snapshot", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_masks_handle_nested_paths_and_unknown_notifications() {
        let roots = [PathBuf::from("a"), PathBuf::from("aa"), PathBuf::from("b")];
        assert_eq!(stream_mask(&roots, Path::new("aa/date/1")), 2);
        assert_eq!(
            stream_mask(&roots, Path::new("a/9")) | stream_mask(&roots, Path::new("b/10")),
            5
        );
        assert_eq!(stream_mask(&roots, Path::new("checkpoint")), usize::MAX);
    }

    #[test]
    fn cloned_waiter_does_not_queue_behind_another_wait() {
        let (wake, rx) = std::sync::mpsc::sync_channel(1);
        let woken = Arc::new(Mutex::new(rx));
        let waiter = Waiter {
            woken: Some(Arc::clone(&woken)),
            rescan_every: Duration::from_secs(30),
            poll_every: Duration::from_secs(30),
        };
        let other = waiter.clone();
        let held = woken.lock().unwrap();
        wake.try_send(()).unwrap();
        let (done, result) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let zero = other.wait(Duration::ZERO);
            let short = other.wait(Duration::from_millis(1));
            done.send((zero, short)).unwrap();
        });
        // Both calls must finish while the first waiter still owns the lock.
        let calls = result.recv_timeout(Duration::from_secs(5));
        drop(held);
        thread.join().unwrap();
        assert_eq!(calls.unwrap(), (false, false));
        assert!(waiter.wait(Duration::ZERO));
    }

    #[test]
    fn polling_without_waiting_keeps_only_one_wakeup() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = Watch::new(&[], tmp.path()).unwrap();
        for _ in 0..4096 {
            let _ = watch.wake.try_send(());
        }
        let pending = watch.woken.lock().unwrap().try_iter().count();
        assert_eq!(pending, 1);
        let waiter = Waiter {
            woken: Some(Arc::clone(&watch.woken)),
            rescan_every: Duration::from_secs(1),
            poll_every: Duration::ZERO,
        };
        assert!(!waiter.wait(Duration::ZERO));
        watch.wake.try_send(()).unwrap();
        assert!(waiter.wait(Duration::ZERO));
        assert!(!waiter.wait(Duration::ZERO));
    }

    #[test]
    fn checkpoint_notifications_filter_streams_reads_and_partial_files() {
        use notify::EventKind::{Access, Modify};
        use notify::event::{AccessKind, AccessMode, ModifyKind, RenameMode};
        let dir = Path::new("checkpoints");
        let target = dir.join("123456.json");
        let moved =
            |file| notify::Event::new(Modify(ModifyKind::Name(RenameMode::To))).add_path(file);
        assert!(published_checkpoint(dir, &moved(dir.join("123456.json.tmp"))).is_none());
        assert!(published_checkpoint(dir, &moved(PathBuf::from("streams/123456.json"))).is_none());
        assert!(published_checkpoint(dir, &moved(dir.join("manifest"))).is_none());
        let pair = notify::Event::new(Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(dir.join("123456.json.tmp"))
            .add_path(target.clone());
        assert_eq!(published_checkpoint(dir, &pair), Some(target.as_path()));
        let close =
            |mode| notify::Event::new(Access(AccessKind::Close(mode))).add_path(target.clone());
        assert!(published_checkpoint(dir, &close(AccessMode::Read)).is_none());
        assert_eq!(
            published_checkpoint(dir, &close(AccessMode::Write)),
            Some(target.as_path())
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn atomic_publish_can_schedule_before_the_next_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for stream in ["fills", "raw_book_diffs"] {
            std::fs::create_dir_all(root.join(format!("node_{stream}_by_block/hourly"))).unwrap();
        }
        let dir = root.join("ck");
        let cfg = LiveConfig::new(root, &dir, &[("SOL", Scale::perp(2))]);
        let mut live = Live::open(cfg).unwrap();
        assert!(live.watching(), "{:?}", live.watch_error());
        let partial = root.join("pending.tmp");
        let target = dir.join("123456.json");
        std::fs::write(&partial, "not verified").unwrap();
        std::fs::rename(&partial, &target).unwrap();
        let start = Instant::now();
        while live.pending.is_empty() && start.elapsed() < Duration::from_secs(5) {
            live.wait(Duration::from_millis(20));
            // Disable periodic discovery without imposing a subsecond timing assertion.
            live.last_scan = Some(Instant::now());
            live.scan_checkpoints(false).unwrap();
        }
        assert_eq!(live.pending.get(&123_456), Some(&target));
        assert!(live.base_height.is_none());
    }

    #[test]
    fn a_checkpoint_republished_after_a_missing_load_is_retried() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for stream in ["fills", "raw_book_diffs"] {
            std::fs::create_dir_all(root.join(format!("node_{stream}_by_block/hourly"))).unwrap();
        }
        let dir = root.join("ck");
        let mut cfg = LiveConfig::new(root, &dir, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        let mut live = Live::open(cfg).unwrap();
        let file = dir.join("123456.json");
        std::fs::write(&file, "old").unwrap();
        live.consider_checkpoint(file.clone());
        std::fs::remove_file(&file).unwrap();
        live.head = Some(123_457);
        live.log_from = Some(123_457);
        let mut notes = vec![];
        for _ in 0..2 {
            live.try_checkpoint(&mut notes);
            let start = Instant::now();
            while live.loading.is_some() {
                assert!(start.elapsed() < Duration::from_secs(10));
                live.receive_checkpoint(&mut notes);
                std::thread::yield_now();
            }
            std::fs::write(&file, r#"[["SOL",[[],[]]]]"#).unwrap();
            live.scan_checkpoints(true).unwrap();
        }
        assert!(matches!(&notes[0], Note::BadCheckpoint { file: p, .. } if *p == file));
        assert_eq!(live.health(), &Health::Serving { verified: 123_456 });
    }

    #[test]
    fn a_failed_checkpoint_does_not_hide_an_alternate_at_the_same_height() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for stream in ["fills", "raw_book_diffs"] {
            std::fs::create_dir_all(root.join(format!("node_{stream}_by_block/hourly"))).unwrap();
        }
        let dir = root.join("ck");
        let mut cfg = LiveConfig::new(root, &dir, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        let mut live = Live::open(cfg).unwrap();
        let bad = dir.join("123456.json");
        let good = dir.join("backup-123456.json");
        std::fs::write(&bad, "incomplete").unwrap();
        std::fs::write(&good, r#"[["SOL",[[],[]]]]"#).unwrap();
        live.consider_checkpoint(bad.clone());
        live.consider_checkpoint(good.clone());
        live.head = Some(123_457);
        live.log_from = Some(123_457);
        let mut notes = vec![];
        for _ in 0..2 {
            live.try_checkpoint(&mut notes);
            let start = Instant::now();
            while live.loading.is_some() {
                assert!(start.elapsed() < Duration::from_secs(10));
                live.receive_checkpoint(&mut notes);
                std::thread::yield_now();
            }
            live.scan_checkpoints(true).unwrap();
        }
        assert!(matches!(&notes[0], Note::BadCheckpoint { file, .. } if file == &bad));
        assert_eq!(live.health(), &Health::Serving { verified: 123_456 });
    }

    #[test]
    fn retry_checkpoint_after_it_vanishes_between_scan_and_load() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for stream in ["fills", "raw_book_diffs"] {
            std::fs::create_dir_all(root.join(format!("node_{stream}_by_block/hourly"))).unwrap();
        }
        let dir = root.join("ck");
        let mut cfg = LiveConfig::new(root, &dir, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        let mut live = Live::open(cfg).unwrap();
        let file = dir.join("123456.json");
        let snapshot = r#"[["SOL",[[],[]]]]"#;
        std::fs::write(&file, snapshot).unwrap();
        live.scan_checkpoints(true).unwrap();
        assert_eq!(live.pending.get(&123_456), Some(&file));
        std::fs::remove_file(&file).unwrap();
        live.head = Some(123_457);
        live.log_from = Some(123_457);
        let mut notes = vec![];
        for attempt in 0..2 {
            live.try_checkpoint(&mut notes);
            let start = Instant::now();
            while live.loading.is_some() {
                assert!(start.elapsed() < Duration::from_secs(10));
                live.receive_checkpoint(&mut notes);
                std::thread::yield_now();
            }
            if attempt == 0 {
                assert!(matches!(&notes[..], [Note::BadCheckpoint { .. }]));
                live.scan_checkpoints(true).unwrap();
                assert!(live.pending.is_empty());
                std::fs::write(&file, snapshot).unwrap();
                live.scan_checkpoints(true).unwrap();
            }
        }
        assert_eq!(live.health(), &Health::Serving { verified: 123_456 });
    }

    #[test]
    fn checkpoint_rescans_skip_known_paths_and_retry_changed_failures() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for stream in ["fills", "raw_book_diffs"] {
            std::fs::create_dir_all(root.join(format!("node_{stream}_by_block/hourly"))).unwrap();
        }
        let dir = root.join("ck");
        let mut cfg = LiveConfig::new(root, &dir, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        let mut live = Live::open(cfg).unwrap();
        let file = dir.join("123456.json");
        // An early hint can arrive before publication. A missing file must
        // remain eligible for the next scan.
        live.consider_checkpoint(file.clone());
        assert!(!live.tried.contains(&file));
        std::fs::write(&file, "partial").unwrap();
        live.consider_checkpoint(file.clone());
        assert_eq!(live.pending.remove(&123_456), Some(file.clone()));
        let unexpected = |p: &Path| panic!("unnecessary metadata probe for {}", p.display());
        live.consider_checkpoint_with(file.clone(), unexpected);
        live.consider_checkpoint_with(dir.join("123457.tmp"), unexpected);
        live.consider_checkpoint_with(dir.join("replica_cmds.123458"), unexpected);
        live.unreadable.insert(file.clone(), stamp(&file).unwrap());
        live.consider_checkpoint_with(file.clone(), unexpected);
        assert!(live.pending.is_empty());
        std::fs::write(&file, "replacement").unwrap();
        live.consider_checkpoint(file.clone());
        assert_eq!(live.pending.get(&123_456), Some(&file));
        assert!(!live.unreadable.contains_key(&file));
        assert!(live.base_height.is_none());
    }

    #[test]
    fn checkpoint_hint_and_fallback_only_schedule_unverified_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for stream in ["fills", "raw_book_diffs"] {
            std::fs::create_dir_all(root.join(format!("node_{stream}_by_block/hourly"))).unwrap();
        }
        let dir = root.join("ck");
        let mut cfg = LiveConfig::new(root, &dir, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        let mut live = Live::open(cfg).unwrap();
        let first = dir.join("123456.json");
        std::fs::write(&first, "incomplete").unwrap();
        live.consider_checkpoint(first.clone());
        assert_eq!(live.pending.remove(&123_456), Some(first.clone()));
        live.unreadable
            .insert(first.clone(), stamp(&first).unwrap());
        live.consider_checkpoint(first.clone());
        assert!(live.pending.is_empty());
        std::fs::write(&first, "changed length").unwrap();
        live.consider_checkpoint(first.clone());
        assert_eq!(live.pending.get(&123_456), Some(&first));
        let missed = dir.join("123457.json");
        std::fs::write(&missed, "missed event").unwrap();
        live.scan_checkpoints(true).unwrap();
        assert_eq!(live.pending.get(&123_457), Some(&missed));
        assert!(live.base_height.is_none());
        assert!(matches!(live.health(), Health::Resyncing { .. }));
    }

    #[test]
    fn replacement_cannot_supply_the_second_market_of_a_checkpoint() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("123456.json");
        let next = tmp.path().join("other.json");
        std::fs::write(&file, r#"[["SOL",[[],[]]]]"#).unwrap();
        std::fs::write(&next, r#"[["BTC",[[],[]]]]"#).unwrap();
        // Neither generation has both books. Replace the path between
        // market lookups without relying on thread or disk timings.
        let markets = [("SOL", Scale::perp(2)), ("BTC", Scale::perp(5))];
        let changing = markets.into_iter().inspect(|(coin, _)| {
            if *coin == "BTC" {
                std::fs::rename(&next, &file).unwrap();
            }
        });
        assert!(node::read_checkpoint_markets(&file, changing, Some(123_456)).is_err());
        std::fs::write(&file, r#"[123456,[["BTC",[[],[]]],["SOL",[[],[]]]]]"#).unwrap();
        let both =
            node::read_checkpoint_markets(&file, markets.into_iter(), Some(123_456)).unwrap();
        assert_eq!(both.len(), 2);
        assert!(node::read_checkpoint_markets(&file, markets.into_iter(), Some(123_457)).is_err());
    }

    #[test]
    fn an_empty_first_hour_does_not_hide_a_reachable_seed() {
        for empty in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            for stream in ["fills", "raw_book_diffs"] {
                let dir = root.join(format!("node_{stream}_by_block/hourly/20261201"));
                std::fs::create_dir_all(&dir).unwrap();
                if empty {
                    std::fs::write(dir.join("0"), b"\n").unwrap();
                }
                for hour in [1, 2] {
                    let line = format!(
                        "{{\"block_number\":{},\"block_time\":\"2026-12-01T00:00:00\",\"events\":[]}}\n",
                        123_456 + hour
                    );
                    std::fs::write(dir.join(hour.to_string()), line).unwrap();
                }
            }
            let dir = root.join("ck");
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("123456.json"), r#"[["SOL",[[],[]]]]"#).unwrap();
            let mut cfg = LiveConfig::new(root, dir, &[("SOL", Scale::perp(2))]);
            cfg.watch = false;
            let live = Live::open(cfg).unwrap();
            assert_eq!(live.tails[0].start, 123_457);
            assert!(live.pending.contains_key(&123_456));
        }
    }

    #[test]
    fn snapshot_height_reads_both_shapes() {
        let dir = std::env::temp_dir().join(format!("hl-live-h-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.json");
        for (text, h) in [
            (
                "[\n  1260150000,\n  [\n    [\"SOL\", {}]]]",
                Some(1_260_150_000),
            ),
            ("{\"height\": 42, \"books\": []}", Some(42)),
            ("[[\"SOL\", {}]]", None),
        ] {
            std::fs::write(&p, text).unwrap();
            assert_eq!(snapshot_height(&p).ok(), h, "{text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The log of a catch-up is given back once the pace is normal again,
    /// and a log at a steady size is left alone.
    #[test]
    fn a_log_that_was_large_once_gives_the_memory_back() {
        let e = Event {
            ts_ns: 0,
            block: Some(1),
            seq: 0,
            oid: 1,
            side: crate::Side::Bid,
            px: crate::Px(1),
            kind: crate::EventKind::Add {
                sz: crate::Sz(1),
                insert_before: None,
            },
            class: crate::event::Class::Maker,
        };
        let mut log = vec![e; 1_000_000];
        drop_front(&mut log, 1_000_000);
        assert!(log.capacity() >= 1_000_000);
        let mut steady = 0;
        for _ in 0..3 {
            log.extend(std::iter::repeat_n(e, 50_000));
            drop_front(&mut log, 50_000);
            assert!((50_000..=100_000).contains(&log.capacity()));
            steady += log.capacity();
        }
        assert_eq!(steady, 3 * log.capacity());
    }

    #[test]
    fn poll_counts_idle_errors_and_fresh_delivery_separately() {
        let mut stats = Stats::default();
        for (delivered, written) in [
            (false, None),
            (false, Some(10)),
            (true, None),
            (true, Some(11)),
        ] {
            let _timer = PollTimer {
                start: Instant::now()
                    .checked_sub(Duration::from_millis(5))
                    .unwrap(),
                stats: &mut stats,
                delivered,
                written,
            };
        }
        assert_eq!(stats.poll_hist.count(), 4);
        assert_eq!(stats.delivery_hist.count(), 2);
        assert_eq!(stats.write_to_delivery_hist.count(), 1);
        assert!(stats.poll_hist.max_ns().unwrap() >= 5_000_000);
        assert_eq!(stats.cost_hist.max_ns(), None);
        let mut hist = Histogram::default();
        for t in [0, 75_000_000, 1] {
            hist.add(t);
        }
        assert_eq!(hist.max_ns(), Some(75_000_000));
        assert_eq!(
            hist.cumulative()
                .find(|(b, _)| *b == Some(50_000_000))
                .unwrap()
                .1,
            2
        );
    }

    #[test]
    fn stalled_join_keeps_one_marker_per_repeat_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = Tail::new(Stream::Fills, dir.path().to_owned());
        let first = b"{\"block_time\":\"t\",\"block_number\":1,\"events\":[]}\n";
        let second = b"{\"block_time\":\"t\",\"block_number\":2,\"events\":[]}\n";
        let mut data = first.repeat(4097);
        data.extend_from_slice(second);
        data.extend_from_slice(first);
        data.extend_from_slice(second);
        t.src = Some(Box::new(io::Cursor::new(data)));
        t.growing = true;
        let mut trouble = vec![];
        // The first block stays buffered while another stream is behind.
        t.poll(1024, true, &mut vec![], &mut trouble).unwrap();
        assert!(trouble.is_empty());
        assert_eq!(t.counts.received, 2);
        assert_eq!(t.counts.duplicates, 4098);
        assert_eq!(t.queued, first.len() + second.len() - 2);
        assert_eq!(t.out.len(), 4);
        assert_eq!(t.pop().unwrap().line, first[..first.len() - 1]);
        assert_eq!(t.pop().unwrap().line, b"");
        assert_eq!(t.pop().unwrap().line, second[..second.len() - 1]);
        let marker = t.pop().unwrap();
        assert_eq!(marker.line, b"");
        assert_eq!(marker.block, 1);
        assert_eq!(t.queued, 0);
    }

    #[test]
    fn delivery_bounds_read_ahead_without_losing_split_lines() {
        let mut t = Tail::new(Stream::Fills, PathBuf::new());
        let mut data = Vec::new();
        for i in 1..=3000 {
            writeln!(
                data,
                r#"{{"block_time":"2026-12-10T12:12:12","block_number":{i},"events":[]}}"#
            )
            .unwrap();
        }
        t.src = Some(Box::new(io::Cursor::new(data)));
        t.growing = true;
        let mut trouble = vec![];
        t.poll(usize::MAX, true, &mut vec![], &mut trouble).unwrap();
        assert!(t.queued < 2 * DELIVERY_CHUNK && !t.out.is_empty());
        for height in 1..=3000 {
            if t.out.is_empty() {
                t.poll(usize::MAX, true, &mut vec![], &mut trouble).unwrap();
            }
            assert_eq!(t.pop().unwrap().block, height);
        }
        assert!(trouble.is_empty() && t.partial.is_empty());
    }

    #[test]
    fn an_identical_rewind_across_a_gap_preserves_the_valid_prefix() {
        let mut tail = Tail::new(Stream::Diffs, PathBuf::new());
        let mut faults = Vec::new();
        let line = |height: u64, events: &str| {
            format!(
                r#"{{"block_number":{height},"block_time":"2026-01-01T00:00:00","events":{events}}}"#
            )
            .into_bytes()
        };
        for h in [101, 102, 104, 101, 102, 104] {
            tail.line(line(h, "[]"), &mut faults);
        }
        assert!(matches!(
            faults.as_slice(),
            [Trouble::Gap { from: 103, to: 103 }]
        ));
        assert_eq!(tail.counts.duplicates, 3);
        // The copy hash excludes height. A delayed first copy of the
        // missing block must never alias an identical quiet neighbor.
        tail.line(line(103, "[]"), &mut faults);
        tail.line(line(101, "[1]"), &mut faults);
        assert!(matches!(
            &faults[1..],
            [Trouble::Conflict(103), Trouble::Conflict(101)]
        ));
    }

    #[test]
    fn a_run_expires_when_its_last_copy_leaves_the_history() {
        let mut tail = Tail::new(Stream::Diffs, PathBuf::new());
        let mut faults = Vec::new();
        let history = crate::check::HASH_MEMORY as u64;
        for h in [10, 11].into_iter().chain(20..20 + history - 1) {
            let record = format!(r#"{{"block_number":{h},"block_time":"t","events":[]}}"#);
            tail.line(record.into_bytes(), &mut faults);
            tail.pop();
        }
        assert_eq!(tail.copy_hash(10), None);
        assert!(tail.copy_hash(11).is_some());
        assert_eq!(tail.copy_hash(19), None);
        assert!(tail.copy_hash(20).is_some());
        let last = 20 + history - 1;
        let line = format!(r#"{{"block_number":{last},"block_time":"t","events":[]}}"#);
        tail.line(line.into_bytes(), &mut faults);
        assert_eq!(tail.runs.len(), 1);
        assert_eq!(tail.copy_hash(11), None);
        assert!(tail.copy_hash(20).is_some());
    }

    #[test]
    fn reused_record_buffer_keeps_partial_lines_separate() {
        let mut t = Tail::new(Stream::Fills, PathBuf::new());
        t.spare = Vec::with_capacity(2048);
        let ptr = t.spare.as_ptr();
        let line = br#"{"block_time":"2026-12-10T12:12:12","block_number":1,"events":[]}"#;
        let mut faults = vec![];
        t.split(&[line.as_slice(), b"\n{\""].concat(), &mut [], &mut faults);
        assert!(faults.is_empty());
        assert_eq!(t.partial, b"{\"");
        let got = t.pop().unwrap();
        assert_eq!(got.line.as_ptr(), ptr);
        assert_eq!(got.line.as_slice(), line);
    }

    /// A long run reports its recent blocks, not its first million.
    #[test]
    fn samples_keep_the_last_ones() {
        let mut v = Vec::new();
        for x in 0..25 {
            keep_last(&mut v, x, x, 10);
        }
        v.sort_unstable();
        assert_eq!(v, (15..25).collect::<Vec<_>>());
    }

    /// The answer is a short acknowledgement (the snapshot goes to a file),
    /// so a long one is refused, not kept.
    #[test]
    fn a_long_info_server_answer_is_refused() {
        let head = b"HTTP/1.1 200 OK\r\n\r\n";
        let body = |n| io::repeat(b' ').take(n);
        assert!(read_response(&mut head.chain(body(1000))).is_ok());
        let e = read_response(&mut head.chain(body(MAX_RESPONSE as u64))).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{e}");
    }

    #[test]
    fn a_recent_checkpoint_near_the_height_limit_does_not_wrap() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let last = u64::MAX - 1;
        for stream in ["fills", "raw_book_diffs"] {
            let dir = root.join(format!("node_{stream}_by_block/hourly/20261201"));
            std::fs::create_dir_all(&dir).unwrap();
            let line = format!(
                "{{\"block_number\":{last},\"block_time\":\"2026-12-01T00:00:00\",\"events\":[]}}\n"
            );
            std::fs::write(dir.join("1"), line).unwrap();
        }
        let dir = root.join("ck");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{}.json", last - 1)),
            r#"[["SOL",[[],[]]]]"#,
        )
        .unwrap();
        let mut cfg = LiveConfig::new(root, dir, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        cfg.info_server = Some("invalid".into());
        let live = Live::open(cfg).unwrap();
        assert!(!live.snapshot_failed);
        assert_eq!(live.tails[0].start, last);
    }

    #[test]
    fn a_snapshot_list_names_only_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(MANIFEST);
        std::fs::write(
            &p,
            "12.l4_snapshot.json\n../13.l4_snapshot.json\nmine.json\n.l4_snapshot.json\n",
        )
        .unwrap();
        assert_eq!(manifest(&p), ["12.l4_snapshot.json"]);
        std::fs::rename(&p, dir.path().join(OLD_MANIFEST)).unwrap();
        assert_eq!(manifest(&p), ["12.l4_snapshot.json"]);
    }

    fn gz(text: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(text).unwrap();
        e.finish().unwrap()
    }

    /// Audit R4b: the bytes served are the bytes checked. A damaged file
    /// renamed over the hour after its check is not what is read.
    #[test]
    fn archive_worker_never_publishes_corrupt_bytes() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("broken.gz");
        let mut bytes = gz(b"{}\n");
        bytes.pop();
        std::fs::write(&file, bytes).unwrap();
        let mut t = Tail::new(Stream::Fills, d.path().to_owned());
        t.open(file.clone()).unwrap();
        assert!(t.archive.is_some() && t.src.is_none());
        let end = Instant::now() + Duration::from_secs(10);
        while t.poll(1024, false, &mut vec![], &mut vec![]).is_ok() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        assert!(t.out.is_empty() && t.src.is_none());
        // Checked again by later polls: repair the hour and it is read.
        let line = br#"{"block_time":"2026-12-10T12:12:12","block_number":1,"events":[]}"#;
        std::fs::write(&file, gz(&[line.as_slice(), b"\n"].concat())).unwrap();
        while t.out.is_empty() {
            assert!(Instant::now() < end);
            let _ = t.poll(1024, false, &mut vec![], &mut vec![]);
            std::thread::yield_now();
        }
        assert_eq!(t.pop().unwrap().line, line);
    }

    #[test]
    fn predecessor_keeps_the_first_relevant_line_and_all_later_bytes() {
        let low = br#"{"events":[{"block_number":101}],"block_number":99,"block_time":"t"}"#;
        let high = br#"{"events":[{"block_number":1}],"block_number":100,"block_time":"t"}"#;
        let prefix = [low.as_slice(), b"\r\n \n"].concat();
        for tail in [
            vec![],
            low.to_vec(),
            high.to_vec(),
            [high.as_slice(), b"\n", low].concat(),
            b"broken\n".to_vec(),
            b"partial".to_vec(),
            br#"{"block_number":1,"events":[]}"#.to_vec(),
        ] {
            let bytes = [prefix.as_slice(), &tail].concat();
            let rest = if tail == low { &[][..] } else { &tail };
            let expected = [low.as_slice(), b"\r\n", rest].concat();
            let reader = io::BufReader::with_capacity(7, bytes.as_slice());
            assert_eq!(predecessor_suffix(reader, 100).unwrap().unwrap(), expected);
        }
        // A plain successor can arrive between startup discovery and
        // seek. A rewind must not erase the greatest skipped height.
        let rewind = [low.as_slice(), b"\n", high, b"\n", low].concat();
        assert_eq!(
            predecessor_suffix(rewind.as_slice(), 101).unwrap().unwrap(),
            [high.as_slice(), b"\n"].concat()
        );
        for start in [b"".as_slice(), b"broken\n"] {
            let mut long = start.to_vec();
            long.resize(1 << 20, b' ');
            assert!(predecessor_suffix(long.as_slice(), 100).unwrap().is_none());
        }
    }

    #[test]
    fn only_a_growing_latest_hour_allows_discarding_the_predecessor_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("20270101");
        std::fs::create_dir(&day).unwrap();
        let row = b"{\"block_number\":1,\"block_time\":\"t\",\"events\":[]}\n";
        std::fs::write(day.join("9.gz"), gz(row)).unwrap();
        let checked = || {
            let mut tail = Tail::new(Stream::Fills, dir.path().to_owned());
            tail.seek(2).unwrap();
            assert_eq!(tail.path.unwrap(), day.join("9.gz"));
            tail.archive
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap()
        };
        std::fs::write(day.join("10"), row).unwrap();
        assert!(matches!(checked(), CheckedHour::Suffix(bytes) if bytes == row));
        std::fs::remove_file(day.join("10")).unwrap();
        std::fs::write(day.join("10.gz"), gz(row)).unwrap();
        assert!(matches!(checked(), CheckedHour::Replay(_)));
    }

    #[test]
    fn predecessor_checks_every_gzip_member_even_when_skipping_or_buffering() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("16.gz");
        let row = b"{\"block_number\":1,\"block_time\":\"t\",\"events\":[]}\n";
        let mut broken = gz(row);
        let crc = broken.len() - 8;
        broken[crc] ^= 1;
        std::fs::write(&p, [gz(row), broken].concat()).unwrap();
        for from in [1, 2] {
            assert!(check_hour(File::open(&p).unwrap(), &p, Some(from), || {}).is_err());
        }
    }

    #[test]
    fn a_checked_hour_serves_the_bytes_it_checked() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("16.gz");
        let good = b"{\"block_number\":1}\n{\"block_number\":2}\n";
        std::fs::write(&p, gz(good)).unwrap();
        let mut bad = gz(b"{\"block_number\":1}\n{\"block_number\":9}\n");
        let n = bad.len();
        bad[n - 8] ^= 0xff; // the CRC
        let swap = dir.path().join("swap.gz");
        std::fs::write(&swap, &bad).unwrap();
        let CheckedHour::Replay(f) = check_hour(File::open(&p).unwrap(), &p, None, || {
            std::fs::rename(&swap, &p).unwrap();
        })
        .unwrap() else {
            panic!("expected replay")
        };
        let mut r = decode_hour(f, &p).unwrap();
        let mut got = Vec::new();
        r.read_to_end(&mut got).unwrap();
        assert_eq!(got, good);
        // And a damaged hour is refused before any of it is read.
        assert!(check_hour(File::open(&p).unwrap(), &p, None, || {}).is_err());
    }
}

#[cfg(test)]
mod arrival_tests {
    use super::*;
    use crate::event::EventKind;

    fn ev(class: Class) -> Event {
        Event {
            ts_ns: 1,
            block: Some(1),
            seq: 0,
            oid: 1,
            side: Side::Bid,
            px: Px(1),
            kind: EventKind::Remove {
                reason: crate::event::RemoveReason::Cancel,
            },
            class,
        }
    }

    #[test]
    fn arrivals_join_the_last_batch() {
        use Class::{Cancel, Lead, Maker, Taker};
        let evs: Vec<Event> = [
            Lead, Maker, Cancel, Taker, Maker, Maker, Cancel, Taker, Taker,
        ]
        .into_iter()
        .map(ev)
        .collect();
        // Last batch starts at 4: post-only after its adds (6), takers
        // after its cancel (7), or after every taker when one paid (9).
        assert_eq!(arrival_points(&evs, false), (6, 7));
        assert_eq!(arrival_points(&evs, true), (6, 9));
        assert_eq!(arrival_points(&[], false), (0, 0));
        let only_takers: Vec<Event> = [Taker, Taker].into_iter().map(ev).collect();
        assert_eq!(arrival_points(&only_takers, false), (0, 0));
        let lead: Vec<Event> = [Lead, Taker].into_iter().map(ev).collect();
        assert_eq!(arrival_points(&lead, false), (1, 1));
    }
}

#[cfg(test)]
mod seek_tests {
    use super::*;

    #[test]
    fn split_preserves_partial_records_across_vector_and_chunk_boundaries() {
        let first = br#"{"block_time":"t","block_number":1,"events":[]}"#;
        let second = br#"{"block_time":"t","block_number":2,"events":[]}"#;
        let mut input = vec![b' '; 65_536 - first.len()];
        input.extend_from_slice(first);
        input.extend_from_slice(b"\n\r\n \t\n");
        input.extend_from_slice(second);
        input.extend_from_slice(b"\npartial");
        for width in [1, 15, 16, 31, 32, 63, 64, 65_536, 65_537, READ_CHUNK] {
            let mut tail = Tail::new(Stream::Diffs, PathBuf::new());
            let mut trouble = vec![];
            for part in input.chunks(width) {
                tail.split(part, &mut [], &mut trouble);
            }
            assert!(trouble.is_empty());
            assert_eq!(tail.out.len(), 2);
            assert_eq!(tail.out[0].line, input[..65_536]);
            assert_eq!(tail.out[1].line, second);
            assert_eq!(tail.partial, b"partial");
        }
    }

    #[test]
    fn a_future_checkpoint_waits_without_hiding_a_reachable_seed() {
        use std::fmt::Write as _;
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            last_complete_block(&tmp.path().join("rotated")).unwrap(),
            None
        );
        let root = tmp.path();
        for stream in ["fills", "raw_book_diffs"] {
            let dir = root.join(format!("node_{stream}_by_block/hourly/20261201"));
            std::fs::create_dir_all(&dir).unwrap();

            let mut text = String::new();
            for b in 123_457..=123_460 {
                writeln!(
                    text,
                    "{{\"block_number\":{b},\"block_time\":\"2026-12-01T00:00:00\",\"events\":[]}}"
                )
                .unwrap();
            }
            text.push_str("{\"block_number\":123500");
            std::fs::write(dir.join("1"), text).unwrap();
        }
        let dir = root.join("ck");
        std::fs::create_dir(&dir).unwrap();
        for h in [123_456, 123_458, 123_490] {
            std::fs::write(dir.join(format!("{h}.json")), r#"[["SOL",[[],[]]]]"#).unwrap();
        }
        let mut cfg = LiveConfig::new(root, dir, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        let mut live = Live::open(cfg).unwrap();
        assert_eq!(live.tails[0].start, 123_459);
        assert!(live.pending.contains_key(&123_490));
        let start = Instant::now();
        let mut heights = vec![];
        while heights.len() < 2 {
            assert!(start.elapsed() < Duration::from_secs(10));
            if let Some(block) = live.poll_block().unwrap().1 {
                heights.push(block.height);
            }
            std::thread::yield_now();
        }
        assert_eq!(heights, [123_459, 123_460]);
        assert_eq!(live.health(), &Health::Serving { verified: 123_458 });
    }

    #[test]
    fn line_before_lands_just_before_the_block() {
        use std::fmt::Write as _;
        let p = std::env::temp_dir().join(format!("hyperghost-seek-{}", std::process::id()));
        let mut text = String::new();
        let mut starts = Vec::new();
        for b in 1_000..6_000u64 {
            starts.push((b, text.len() as u64));
            // Lines of uneven length, as blocks are.
            let pad = " ".repeat(usize::try_from(b % 7).unwrap() * 150);
            let _ = writeln!(
                text,
                "{{\"local_time\":\"2026-12-16T19:16:31.215075875\",\"block_time\":\"2026-12-16T19:16:30.966113088\",\"block_number\":{b},\"events\":[{pad}]}}"
            );
        }
        std::fs::write(&p, &text).unwrap();
        let mut f = File::open(&p).unwrap();
        for from in [500, 1_000, 1_001, 3_333, 5_999, 6_000, 9_000] {
            let at = line_before(&mut f, from).unwrap();
            let (b, s) = *starts.iter().rev().find(|(_, s)| *s <= at).unwrap();
            assert_eq!(s, at, "not a line start");
            assert!(b < from || at == 0, "{from}: landed on {b}");
            let target = starts
                .iter()
                .find(|(x, _)| *x >= from)
                .map_or(text.len() as u64, |t| t.1);
            assert!(
                target - at <= 1 << 21,
                "{from}: {} bytes short",
                target - at
            );
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn seek_checks_repeated_blocks_across_hours() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let ck = root.join("ck");
        std::fs::create_dir(&ck).unwrap();
        let record = |h, sec| {
            format!(r#"{{"block_time":"2027-01-01T09:59:{sec}","block_number":{h},"events":[]}}"#)
                + "\n"
        };
        for (sec, seed, rewind) in [
            (59, 123_456, false),
            (58, 123_456, false),
            (59, 123_456, true),
            (58, 123_456, true),
            (59, 123_457, false),
        ] {
            std::fs::write(ck.join(format!("{seed}.json")), r#"[["SOL",[[],[]]]]"#).unwrap();
            for stream in ["fills", "raw_book_diffs"] {
                let day = root.join(format!("node_{stream}_by_block/hourly/20270101"));
                std::fs::create_dir_all(&day).unwrap();
                let mut prior = record(123_456, 57) + &record(123_457, 58);
                if rewind {
                    prior.push_str(&record(123_456, 57));
                }
                std::fs::write(day.join("9"), prior).unwrap();
                std::fs::write(day.join("10"), record(123_457, sec) + &record(123_458, 59))
                    .unwrap();
            }
            let mut cfg = LiveConfig::new(root, &ck, &[("SOL", Scale::perp(2))]);
            cfg.watch = false;
            let mut live = Live::open(cfg).unwrap();
            live.poll().unwrap();
            assert_eq!(live.head().unwrap().0, 123_458);
            if sec == 59 && seed == 123_456 {
                assert!(matches!(
                    live.health(),
                    Health::Resyncing { need: 123_457, .. }
                ));
                assert!(live.loading.is_none());
            } else {
                assert!(live.loading.is_some());
            }
            for (_, counts) in live.stream_counts() {
                assert_eq!(counts.duplicates, u64::from(seed == 123_456));
                assert_eq!(counts.received, 123_458 - seed);
            }
        }
    }

    #[test]
    fn seek_detects_a_rewind_from_before_the_window_after_a_compressed_hour() {
        let tmp = tempfile::tempdir().unwrap();
        let day = tmp.path().join("20270101");
        std::fs::create_dir(&day).unwrap();
        let line = |h, sec| {
            format!(r#"{{"block_time":"2027-01-01T09:59:{sec}","block_number":{h},"events":[]}}"#)
                + "\n"
        };
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all((line(110, 57) + &line(111, 58)).as_bytes())
            .unwrap();
        std::fs::write(day.join("9.gz"), z.finish().unwrap()).unwrap();
        std::fs::write(day.join("10"), line(110, 57) + &line(111, 59)).unwrap();
        let mut tail = Tail::new(Stream::Fills, tmp.path().to_owned());
        tail.seek(111).unwrap();
        let mut trouble = vec![];
        let start = Instant::now();
        while tail.archive.is_some() || tail.path.as_deref() != Some(&day.join("10")) {
            assert!(start.elapsed() < Duration::from_secs(10));
            tail.poll(usize::MAX, false, &mut vec![], &mut trouble)
                .unwrap();
            std::thread::yield_now();
        }
        assert!(matches!(&trouble[..], [Trouble::Conflict(111)]));
    }

    #[test]
    fn rollover_ignores_unpublished_hours_even_with_valid_records() {
        let tmp = tempfile::tempdir().unwrap();
        let day = tmp.path().join("20270101");
        std::fs::create_dir(&day).unwrap();
        let current = day.join("9");
        std::fs::write(&current, []).unwrap();
        let mut tail = Tail::new(Stream::Fills, tmp.path().to_owned());
        tail.open(current.clone()).unwrap();
        let line = |h| {
            format!(r#"{{"block_time":"2026-12-10T12:12:12","block_number":{h},"events":[]}}"#)
                + "\n"
        };
        let tmp_hour = day.join("10.tmp");
        std::fs::write(&tmp_hour, line(112)).unwrap();
        let mut trouble = vec![];
        tail.poll(usize::MAX, true, &mut vec![], &mut trouble)
            .unwrap();
        assert!(tail.pop().is_none(), "served an unpublished block");
        assert_eq!(hourly(tmp.path()).unwrap(), vec![current]);
        std::fs::write(&tmp_hour, line(111)).unwrap();
        std::fs::rename(&tmp_hour, day.join("10")).unwrap();
        tail.last_list = None;
        tail.poll(usize::MAX, true, &mut vec![], &mut trouble)
            .unwrap();
        assert_eq!(tail.pop().unwrap().block, 111);
        assert!(trouble.is_empty());
    }

    #[test]
    fn plain_prefix_scan_yields_and_wakes_but_fresh_snapshots_jump() {
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("20270101");
        std::fs::create_dir(&day).unwrap();
        let row = |h, size| {
            format!(
                "{{\"block_number\":{h},\"block_time\":\"t\",\"events\":[{}]}}\n",
                " ".repeat(size)
            )
        };
        let text = row(100, READ_CHUNK) + &row(101, 0) + &row(102, 0);
        std::fs::write(day.join("9"), text).unwrap();
        for fresh in [false, true] {
            let mut tail = Tail::new(Stream::Diffs, dir.path().to_owned());
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            tail.archive_wake = Some(tx);
            tail.jump_to = fresh.then_some(102);
            tail.seek(102).unwrap();
            let mut trouble = vec![];
            tail.poll(usize::MAX, false, &mut vec![], &mut trouble)
                .unwrap();
            if !fresh {
                assert!(tail.out.is_empty());
                assert!(tail.read_state == ReadState::Budget);
                rx.try_recv().unwrap();
                tail.poll(usize::MAX, false, &mut vec![], &mut trouble)
                    .unwrap();
            }
            assert!(trouble.is_empty());
            assert_eq!(tail.pop().unwrap().block, 102);
        }
    }

    #[test]
    fn live_successors_match_full_seek_order_even_after_retention() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for day in ["20261229", "20261230", "20261231", "20270101"] {
            std::fs::create_dir(root.join(day)).unwrap();
        }
        for name in [
            "20261229/23",
            "20261230/9.gz",
            "20261230/9",
            "20261230/10",
            "20261230/10.gz",
            "20261231/partial",
            "20270101/0.gz",
        ] {
            std::fs::write(root.join(name), []).unwrap();
        }
        let files = hourly(root).unwrap();
        assert_eq!(files.len(), 4);
        assert_eq!(next_hour(root, None).unwrap().as_ref(), files.first());
        for (i, current) in files.iter().enumerate() {
            assert_eq!(
                next_hour(root, Some(current)).unwrap().as_ref(),
                files.get(i + 1)
            );
            std::fs::remove_file(current).unwrap();
            assert_eq!(
                next_hour(root, Some(current)).unwrap().as_ref(),
                files.get(i + 1)
            );
        }
    }
}
