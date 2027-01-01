//! Cancels-before-takers study (DESIGN.md D6, ROADMAP.md M3).
//!
//! Hyperliquid runs the cancels of a block before its taker orders. The
//! study measures the other extreme, **takers before cancels**: what would
//! have traded, and at what markout, had each cancel run after the takers
//! it ran ahead of. The order in which actions arrived is not in the data,
//! so this bounds what the rule keeps from trading. It is not the outcome
//! "without the rule".
//!
//! Method. Take every user cancel of a resting order with takers behind it
//! in its batch (a run of one block in which the classes do not go back,
//! [`crate::replay::Batch`]; nearly every block is one batch). A virtual
//! twin takes the order's exact queue position and size at the moment of
//! the cancel and stays on the book for the taker phase of that batch,
//! collecting the fills the order would have received (same [`Queue`]
//! model as the simulator). Three arms:
//!
//! - **after all takers**: the cancel runs after every taker in its batch.
//!   Each cancel is moved alone and the others stay where they were, so
//!   this is the exposure of one maker.
//! - **random position**: the cancel runs at a uniformly drawn point among
//!   the batch's taker events (a deterministic hash of the oid), a proxy
//!   for arrival order. Also one cancel at a time.
//! - **joint**: every cancel in a batch moves at once and each trade is
//!   shared among the twins in price-time priority. Its totals bound what
//!   makers as a group were spared and cannot exceed the traded size. The
//!   headline numbers are this arm's.
//!
//! Each of those fills is marked to the mid at several horizons after it:
//! the mid after the first block at or past the fill's time plus the
//! horizon (for horizon 0, after the fill's own block). Maker profit per
//! fill is `size * (mid - px)` for a bid and `size * (px - mid)` for an
//! ask, before fees and rebates. The same markouts on the fills that did
//! happen give a baseline.
//!
//! Not counted as cancels: the cancel half of a modify (it runs with the
//! order that replaces it), scheduled cancels (the exchange runs them at
//! the head of the block), cancels by the matching engine, and cancels of
//! orders with nothing left.
//!
//! Held fixed: the flow that happened, with no market impact and no
//! reaction to the changed fills. The takers are the trades that printed,
//! plus taker orders that came to rest through a twin's price. An IOC
//! order that found nothing to trade with, perhaps because the quote had
//! just been canceled, left no trade. [`cancels_before_takers`] leaves
//! those out and so understates what the rule keeps from trading;
//! [`cancels_before_takers_with_iocs`] adds them (see [`UnfilledIoc`]) in
//! one more arm, [`Report::joint_ioc`].
//!
//! Most of what a twin fills is not added volume. A print in the data that
//! a twin takes instead moves from the maker that had it; only takers
//! that rested in the data and IOCs that got nothing can add volume.
//! [`Arm::by_source`] splits every arm by [`Source`].
//!
//! Uncertainty. [`Report::minutes`] splits the joint arm and the baseline
//! by minute, and [`Report::jackknife`] puts intervals on them.

use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{NumError, Px, Scale, Sz};
use crate::oxford::StatusRecord;
use crate::oxford::status::{status_id, tif_id};
use crate::price_index::PriceIndex;
use crate::replay::{Batch, Block, Observer, Replay, ReplayConfig, ReplayError};
use crate::sim::{Queue, event_sizes};

/// Markouts at one horizon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Markout {
    /// Fills with a mid at this horizon (later fills run past the data).
    pub fills: u64,
    /// Notional of those fills, quote currency.
    pub notional: f64,
    /// Maker profit of those fills against the mid, quote currency.
    pub pnl: f64,
}

impl Markout {
    /// Profit in basis points of notional. `None` when no fill has a mid at
    /// this horizon: there is nothing to average, and zero would read as a
    /// measured value.
    pub fn bps(&self) -> Option<f64> {
        (self.notional > 0.0).then_some(self.pnl / self.notional * 1e4)
    }

    /// Profit after a maker fee `maker_rate` (a fraction of notional,
    /// negative for a rebate, as in [`Fees`](crate::strategy::Fees)). Every
    /// markout fill is a maker fill, so the fee is the rate times the
    /// notional.
    pub fn net_pnl(&self, maker_rate: f64) -> f64 {
        self.pnl - self.notional * maker_rate
    }

    /// [`Self::net_pnl`] in basis points of notional; `None` as for
    /// [`Self::bps`].
    pub fn net_bps(&self, maker_rate: f64) -> Option<f64> {
        (self.notional > 0.0).then(|| self.net_pnl(maker_rate) / self.notional * 1e4)
    }
}

/// Where a hypothetical fill's size came from. Only [`Source::Ioc`] and
/// [`Source::Residual`] can be size that did not trade in the data; a
/// [`Source::Print`] lot traded in the data with another maker, so a twin
/// that takes it displaces that maker and adds nothing to the volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A trade in the data: the lot moves from the maker that had it.
    Print = 0,
    /// A taker's order that rested in the data and would have crossed the
    /// twin. Added volume, unless that resting order later traded in the
    /// data anyway; the study does not follow it, so this is an upper
    /// bound on the volume it adds.
    Residual = 1,
    /// An IOC that got no fill in the data ([`UnfilledIoc`]): added volume.
    Ioc = 2,
}

impl Source {
    /// Every source, in index order of [`Arm::by_source`].
    pub const ALL: [Source; 3] = [Source::Print, Source::Residual, Source::Ioc];

    fn of(e: &Event) -> Self {
        if matches!(e.kind, EventKind::Add { .. }) {
            Self::Residual
        } else {
            Self::Print
        }
    }
}

/// Fills of one arm from one [`Source`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct SourceSums {
    /// Fills.
    pub fills: u64,
    /// Filled size, coin units.
    pub size: f64,
    /// Filled notional, quote currency.
    pub notional: f64,
}

impl SourceSums {
    fn push(&mut self, size: f64, notional: f64) {
        self.fills += 1;
        self.size += size;
        self.notional += notional;
    }

    fn add(&mut self, other: &Self) {
        self.fills += other.fills;
        self.size += other.size;
        self.notional += other.notional;
    }
}

/// Fills of one arm.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arm {
    /// Orders with at least one fill.
    pub orders: u64,
    /// Fills.
    pub fills: u64,
    /// Filled size, coin units.
    pub size: f64,
    /// Filled notional, quote currency.
    pub notional: f64,
    /// Markouts, one per horizon.
    pub markouts: Vec<Markout>,
    /// Markouts of bid fills and ask fills, one per horizon.
    pub by_side: [Vec<Markout>; 2],
    /// The same fills by [`Source`], indexed as [`Source::ALL`].
    pub by_source: [SourceSums; 3],
}

impl Arm {
    fn push(&mut self, size: f64, notional: f64, src: Source) {
        self.fills += 1;
        self.size += size;
        self.notional += notional;
        self.by_source[src as usize].push(size, notional);
    }

    /// Markout at horizon `h` in bps, averaged over the bid and ask sides
    /// with equal weight. Price drift moves the two sides in opposite
    /// directions, so this removes it to first order. `None` unless both
    /// sides have a fill at the horizon.
    pub fn side_balanced_bps(&self, h: usize) -> Option<f64> {
        side_balanced_bps(&self.by_side, h)
    }
}

fn side_balanced_bps(by_side: &[Vec<Markout>; 2], h: usize) -> Option<f64> {
    Some(f64::midpoint(
        by_side[0].get(h)?.bps()?,
        by_side[1].get(h)?.bps()?,
    ))
}

/// Sums of one arm over a span of time, by side.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SpanArm {
    /// Filled size, coin units.
    pub size: f64,
    /// Markouts of bid fills and ask fills, one per horizon.
    pub by_side: [Vec<Markout>; 2],
    /// The same fills by [`Source`], indexed as [`Source::ALL`].
    pub by_source: [SourceSums; 3],
}

impl SpanArm {
    fn new(horizons: usize) -> Self {
        let none = vec![Markout::default(); horizons];
        Self {
            size: 0.0,
            by_side: [none.clone(), none],
            by_source: Default::default(),
        }
    }

    fn add(&mut self, other: &Self) {
        self.size += other.size;
        for (mine, theirs) in self.by_source.iter_mut().zip(&other.by_source) {
            mine.add(theirs);
        }
        for (mine, theirs) in self.by_side.iter_mut().zip(&other.by_side) {
            for (m, t) in mine.iter_mut().zip(theirs) {
                m.fills += t.fills;
                m.notional += t.notional;
                m.pnl += t.pnl;
            }
        }
    }

    /// Same definition as [`Arm::side_balanced_bps`].
    pub fn side_balanced_bps(&self, h: usize) -> Option<f64> {
        side_balanced_bps(&self.by_side, h)
    }
}

/// A span of the data, by the time of the fill: the fills the joint arm
/// adds and the fills that happened. [`Report::minutes`] holds one per
/// minute, [`Report::spans`] sums them over longer spans, and
/// [`Report::jackknife`] puts intervals on those.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Span {
    /// Joint arm ([`Report::after_all_joint`]).
    pub joint: SpanArm,
    /// Fills that happened ([`Report::baseline`]).
    pub baseline: SpanArm,
    /// Joint arm plus unfilled IOC takers ([`Report::joint_ioc`]).
    pub joint_ioc: SpanArm,
    /// Fills of orders placed post-only in the same batch
    /// ([`Report::post_only`]).
    pub post_only: SpanArm,
}

impl Span {
    fn new(horizons: usize) -> Self {
        Self {
            joint: SpanArm::new(horizons),
            baseline: SpanArm::new(horizons),
            joint_ioc: SpanArm::new(horizons),
            post_only: SpanArm::new(horizons),
        }
    }

    fn add(&mut self, other: &Self) {
        self.joint.add(&other.joint);
        self.baseline.add(&other.baseline);
        self.joint_ioc.add(&other.joint_ioc);
        self.post_only.add(&other.post_only);
    }

    /// Size of the joint arm as a share of the size that traded. `None`
    /// if nothing traded.
    pub fn share(&self) -> Option<f64> {
        (self.baseline.size > 0.0).then_some(self.joint.size / self.baseline.size)
    }

    /// Side-balanced markout of the joint arm minus that of the fills that
    /// happened, at horizon `h`, in bps. `None` unless both have a fill on
    /// both sides at the horizon.
    pub fn gap_bps(&self, h: usize) -> Option<f64> {
        Some(self.joint.side_balanced_bps(h)? - self.baseline.side_balanced_bps(h)?)
    }

    /// [`Self::share`] for the joint arm plus unfilled IOC takers.
    pub fn share_ioc(&self) -> Option<f64> {
        (self.baseline.size > 0.0).then_some(self.joint_ioc.size / self.baseline.size)
    }

    /// [`Self::gap_bps`] for the joint arm plus unfilled IOC takers.
    pub fn gap_ioc_bps(&self, h: usize) -> Option<f64> {
        Some(self.joint_ioc.side_balanced_bps(h)? - self.baseline.side_balanced_bps(h)?)
    }
}

/// A statistic with a 95% interval from [`Report::jackknife`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    /// The statistic on all of the data.
    pub value: f64,
    /// Lower end of the 95% interval.
    pub lo: f64,
    /// Upper end of the 95% interval.
    pub hi: f64,
    /// The lowest and the highest value with one span left out: how far a
    /// single span moves the statistic.
    pub leave_one_out: (f64, f64),
}

/// Side-balanced markouts at one horizon, in bps, with their intervals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkoutEstimates {
    /// Joint arm: the fills that takers before cancels would give the canceled quotes (mostly moved from other makers, see [`Source`]).
    pub joint: Estimate,
    /// Fills that happened.
    pub baseline: Estimate,
    /// Joint arm minus baseline.
    pub gap: Estimate,
}

/// Result of [`Report::jackknife`].
#[derive(Clone, Debug, PartialEq)]
pub struct Jackknife {
    /// Spans the data was cut into.
    pub spans: usize,
    /// Size of the joint arm as a share of the size that traded. `None`
    /// with fewer than two spans, or if nothing traded outside one span.
    pub share: Option<Estimate>,
    /// One entry per horizon. `None` with fewer than two spans, or if a
    /// side of an arm has no fill at the horizon outside one span: there
    /// is too little to put an interval on.
    pub markouts: Vec<Option<MarkoutEstimates>>,
}

/// Study output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Horizons in ns; 0 means the end of the fill's block.
    pub horizons_ns: Vec<u64>,
    /// First and last event time.
    pub window_ns: (u64, u64),
    /// Blocks replayed.
    pub blocks: u64,
    /// Batches in those blocks (see [`crate::replay::Batch`]).
    pub batches: u64,
    /// User cancels of orders with size left.
    pub cancels: u64,
    /// Of those, cancels in batches with at least one taker event.
    pub cancels_with_takers: u64,
    /// Counterfactual: cancel after every taker in its batch.
    pub after_all: Arm,
    /// Counterfactual: cancel at a random point among the batch's takers.
    pub random: Arm,
    /// Fills that did happen, for comparison.
    pub baseline: Arm,
    /// Counterfactual for all makers at once: every cancel after every
    /// taker in its batch, trades shared among the twins by priority.
    pub after_all_joint: Arm,
    /// [`Self::after_all_joint`] plus the fills that unfilled IOC takers
    /// would have had against the twins ([`UnfilledIoc`]). Equal to it when
    /// no IOCs are given.
    pub joint_ioc: Arm,
    /// Fills that did happen to orders placed post-only in the same batch
    /// (in the same window of [`priority_rules`]): what placing post-only
    /// orders before takers handed them. Under takers before post-only
    /// placements, none of these fills reaches those orders.
    pub post_only: Arm,
    /// Unfilled IOC takers given to the study.
    pub unfilled_iocs: u64,
    /// Unfilled IOCs whose block contains multiple batches, before exclusions.
    pub ambiguous_iocs: u64,
    /// Of those, the ones in a batch that had twins: the only ones that
    /// can add a fill.
    pub unfilled_iocs_with_twins: u64,
    /// Trades behind a twin that the queue model could not explain. Zero
    /// under strict FIFO.
    pub anomalies: u64,
    /// Mid price after the first and the last block, quote currency.
    /// Each endpoint is zero if its block lacks a two-sided quote.
    pub mid_first_last: (f64, f64),
    /// The joint arms and the baseline by minute, counted from the first
    /// event. The last minute is cut short by the end of the data.
    pub minutes: Vec<Span>,
}

impl Report {
    /// [`Self::minutes`] summed over spans of `minutes` minutes each. The
    /// last span is shorter if the data does not fill it. Zero counts as
    /// one.
    pub fn spans(&self, minutes: usize) -> Vec<Span> {
        self.minutes
            .chunks(minutes.max(1))
            .map(|chunk| {
                let mut sum = Span::new(self.horizons_ns.len());
                for m in chunk {
                    sum.add(m);
                }
                sum
            })
            .collect()
    }

    /// Intervals for the joint arm against the fills that happened, from a
    /// delete-one jackknife over spans of time.
    ///
    /// Fills close in time share the same price path, so they are not
    /// independent draws. The data is cut into `n` spans of `span_minutes`
    /// minutes ([`Self::spans`]) and every statistic is computed `n` more
    /// times, each time with one span left out. The spread of those values
    /// gives the standard error, `se^2 = (n - 1) / n * sum((v_i - mean)^2)`,
    /// and the 95% interval is the value on all of the data plus and minus
    /// `se` times the 97.5% point of Student's t with `n - 1` degrees of
    /// freedom, which widens the interval when the spans are few.
    ///
    /// A span must be long against the longest horizon: a fill's markout
    /// reaches into the next span by its horizon, and that overlap is
    /// ignored. No interval can account for what the data does not hold.
    /// When one span carries most of a statistic, the interval understates
    /// the doubt, and [`Estimate::leave_one_out`] shows it.
    #[allow(clippy::cast_precision_loss)]
    pub fn jackknife(&self, span_minutes: usize) -> Jackknife {
        let h = self.horizons_ns.len();
        let spans = self.spans(span_minutes);
        let n = spans.len();
        let mut out = Jackknife {
            spans: n,
            share: None,
            markouts: vec![None; h],
        };
        if n < 2 {
            return out;
        }
        // Combine each exclusive prefix with its exclusive suffix.
        // Never subtract a dominant span: a tiny remaining side would
        // round to zero, invalidating an otherwise defined estimate.
        let mut all = Span::new(h);
        let mut left_out = Vec::with_capacity(n);
        for span in &spans {
            left_out.push(all.clone());
            all.add(span);
        }
        let mut suffix = Span::new(h);
        for (prefix, span) in left_out.iter_mut().zip(&spans).rev() {
            prefix.add(&suffix);
            suffix.add(span);
        }
        let estimate = |stat: &dyn Fn(&Span) -> Option<f64>, constant: bool| {
            let value = stat(&all)?;
            if constant {
                // Identical inputs make every deletion the same sample.
                // Use its forward sum: different prefix/suffix splits can
                // otherwise manufacture variation by rounding alone.
                let deleted = stat(left_out.last()?)?;
                return Some(Estimate {
                    value,
                    lo: value,
                    hi: value,
                    leave_one_out: (deleted, deleted),
                });
            }
            let values = left_out.iter().map(stat).collect::<Option<Vec<f64>>>()?;
            // Center before summing. A repeated fractional value can
            // otherwise acquire a nonzero standard error from rounding.
            let origin = values[0];
            let mean = values.iter().map(|v| v - origin).sum::<f64>() / n as f64;
            let squares: f64 = values.iter().map(|v| (v - origin - mean).powi(2)).sum();
            let se = ((n - 1) as f64 / n as f64 * squares).sqrt();
            let half = t975(n - 1) * se;
            Some(Estimate {
                value,
                lo: value - half,
                hi: value + half,
                leave_one_out: (
                    values.iter().copied().fold(f64::INFINITY, f64::min),
                    values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                ),
            })
        };
        // Compare the exact inputs to each statistic separately. Neither
        // source counts nor changes in unrelated horizons affect the test.
        let sizes = |s: &Span| (s.joint.size, s.baseline.size);
        out.share = estimate(
            &Span::share,
            spans.iter().all(|s| sizes(s) == sizes(&spans[0])),
        );
        for (k, m) in out.markouts.iter_mut().enumerate() {
            *m = (|| {
                let inputs = |a: &SpanArm| {
                    a.by_side
                        .each_ref()
                        .map(|side| (side[k].notional, side[k].pnl))
                };
                let joint = spans
                    .iter()
                    .all(|s| inputs(&s.joint) == inputs(&spans[0].joint));
                let baseline = spans
                    .iter()
                    .all(|s| inputs(&s.baseline) == inputs(&spans[0].baseline));
                Some(MarkoutEstimates {
                    joint: estimate(&|s| s.joint.side_balanced_bps(k), joint)?,
                    baseline: estimate(&|s| s.baseline.side_balanced_bps(k), baseline)?,
                    gap: estimate(&|s| s.gap_bps(k), joint && baseline)?,
                })
            })();
        }
        out
    }
}

/// The 97.5% point of Student's t distribution with `df` degrees of
/// freedom, `df` at least 1: the table up to 30, then the Cornish-Fisher
/// expansion around the normal point, within 2e-6 of the exact value.
#[allow(clippy::cast_precision_loss)]
fn t975(df: usize) -> f64 {
    const TABLE: [f64; 30] = [
        12.706_205, 4.302_653, 3.182_446, 2.776_445, 2.570_582, 2.446_912, 2.364_624, 2.306_004,
        2.262_157, 2.228_139, 2.200_985, 2.178_813, 2.160_369, 2.144_787, 2.131_450, 2.119_905,
        2.109_816, 2.100_922, 2.093_024, 2.085_963, 2.079_614, 2.073_873, 2.068_658, 2.063_899,
        2.059_539, 2.055_529, 2.051_831, 2.048_407, 2.045_230, 2.042_272,
    ];
    if let Some(&t) = TABLE.get(df.wrapping_sub(1)) {
        return t;
    }
    let (v, g) = (df as f64, CORNISH_FISHER);
    NORMAL_975 + g[0] / v + g[1] / v.powi(2) + g[2] / v.powi(3)
}

/// The 97.5% point of the normal distribution.
const NORMAL_975: f64 = 1.959_963_984_540_054;

/// The first three coefficients of the Cornish-Fisher expansion of
/// Student's t at `z = NORMAL_975`: `(z^3 + z) / 4`,
/// `(5 z^5 + 16 z^3 + 3 z) / 96` and
/// `(3 z^7 + 19 z^5 + 17 z^3 - 15 z) / 384`.
const CORNISH_FISHER: [f64; 3] = [
    2.372_271_230_298_562,
    2.822_498_615_739_611,
    2.555_849_679_507_722,
];

/// Default horizons: end of block, 1 s, 10 s, 60 s.
pub const DEFAULT_HORIZONS_NS: [u64; 4] = [0, 1_000_000_000, 10_000_000_000, 60_000_000_000];

const MINUTE_NS: u64 = 60_000_000_000;

/// Arm bits of a [`Fill`], in the order of the arms in the report.
const AFTER_ALL: u8 = 1;
const RANDOM: u8 = 2;
const BASELINE: u8 = 4;
const JOINT: u8 = 8;
const JOINT_IOC: u8 = 16;
const POST_ONLY: u8 = 32;

#[derive(Clone, Copy, Debug)]
struct Fill {
    side: Side,
    px: Px,
    lots: u64,
    ts_ns: u64,
    block: u64,
    /// The arms this fill belongs to: [`AFTER_ALL`], [`RANDOM`],
    /// [`BASELINE`], [`JOINT`], [`JOINT_IOC`], [`POST_ONLY`].
    arms: u8,
    /// Order key, to count orders per arm.
    key: usize,
    src: Source,
}

struct Twin {
    /// Independent arms: this twin alone reads all the flow.
    q: Queue,
    /// Joint arm: the twins of a batch share each event's flow, each lot to
    /// one twin, best price then queue order. A claim that loses keeps its
    /// size for the next event.
    joint: Queue,
    /// Joint arm with unfilled IOCs: the same, plus what the IOCs gave it.
    joint_ioc: Queue,
    /// Position among canceled orders at this level, including paid jumps.
    rank: usize,
    cutoff: usize,
    key: usize,
}

/// Where to place unfilled IOCs when block time alone cannot identify
/// their batch. These are sensitivity scenarios, not execution bounds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitIoc {
    /// Historical study convention.
    #[default]
    First,
    /// Wait until the final batch at this timestamp.
    Last,
    /// Ignore IOCs in multi-batch blocks only.
    Exclude,
}

#[derive(Default)]
struct State {
    split_ioc: SplitIoc,
    ambiguous_iocs: u64,
    batch: Option<Batch>,
    pos: usize,
    twins: Vec<Twin>,
    /// The twins (places in `twins`) by side and price.
    by_price: PriceIndex<usize>,
    /// Twins with a queue that is owed size in this batch.
    owing: Vec<usize>,
    fills: Vec<Fill>,
    /// First print position for each partially filled resting order.
    first_print: FxHashMap<u64, usize>,
    mids: Vec<(u64, Option<f64>)>,
    batches: u64,
    cancels: u64,
    cancels_with_takers: u64,
    anomalies: u64,
    iocs: Vec<UnfilledIoc>,
    /// First IOC not yet reached.
    next_ioc: usize,
    iocs_with_twins: u64,
    /// Blocks per merged batch ([`priority_rules`]); 0 and 1 both mean the
    /// data's own batches.
    window: u64,
    /// Orders placed by a post-only add in the current batch (or window).
    post_only: FxHashSet<u64>,
    /// Places in the events of the post-only adds that are labeled taker
    /// ([`priority_rules_relabeled`]).
    ran_late: FxHashSet<usize>,
}

fn mix(mut x: u64) -> u64 {
    // splitmix64 finalizer
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[allow(clippy::cast_precision_loss)]
fn mid(book: &Book) -> Option<f64> {
    Some(f64::midpoint(
        book.best_bid()?.0 as f64,
        book.best_ask()?.0 as f64,
    ))
}

impl State {
    /// A replacement may reuse its predecessor's oid. Keep one key
    /// through every partial fill and any terminal trade. Cancellation
    /// twins use the position of their cancellation in their own arms.
    fn print_key(&mut self, e: &Event, traded: u64) -> usize {
        if matches!(e.kind, EventKind::Remove { .. }) {
            self.first_print.remove(&e.oid).unwrap_or(self.pos)
        } else if traded > 0 {
            *self.first_print.entry(e.oid).or_insert(self.pos)
        } else {
            self.pos
        }
    }

    /// Whether an unfilled IOC was sent in the block at `ts_ns`.
    fn ioc_at(&self, ts_ns: u64) -> bool {
        let rest = &self.iocs[self.next_ioc..];
        let i = rest.partition_point(|x| x.ts_ns < ts_ns);
        rest.get(i).is_some_and(|x| x.ts_ns == ts_ns)
    }

    /// Run the unfilled IOCs of this batch's block against its twins,
    /// after every taker that printed: each IOC fills the twins it
    /// crosses, best price first and then queue order, up to what the
    /// joint arm has left them. Consume each IOC at most once.
    fn fill_iocs(&mut self, b: &Batch) {
        while self
            .iocs
            .get(self.next_ioc)
            .is_some_and(|x| x.ts_ns < b.ts_ns)
        {
            self.next_ioc += 1;
        }
        if b.nth == 0 && !b.last {
            let count = self.iocs[self.next_ioc..].partition_point(|x| x.ts_ns == b.ts_ns);
            self.ambiguous_iocs += count as u64;
            if self.split_ioc == SplitIoc::Exclude {
                self.next_ioc += count;
                return;
            }
        }
        if self.split_ioc == SplitIoc::Last && !b.last {
            return;
        }
        // The set of twins is fixed during this phase. Later IOCs may
        // cross more prices, but never need an exhausted order again.
        let (mut bids, mut asks) = (None, None);
        while let Some(&ioc) = self.iocs.get(self.next_ioc).filter(|x| x.ts_ns == b.ts_ns) {
            self.next_ioc += 1;
            let crossed = |t: &Twin| match ioc.side {
                Side::Bid => t.q.side() == Side::Ask && t.q.px() <= ioc.px,
                Side::Ask => t.q.side() == Side::Bid && t.q.px() >= ioc.px,
            };
            let side = if ioc.side == Side::Bid {
                &mut asks
            } else {
                &mut bids
            };
            let (order, cursor) = side.get_or_insert_with(|| {
                let more = self
                    .iocs
                    .get(self.next_ioc)
                    .is_some_and(|x| x.ts_ns == b.ts_ns);
                let twins = &self.twins;
                let mut order: Vec<_> = (0..twins.len())
                    .filter(|&i| twins[i].q.side() != ioc.side && (more || crossed(&twins[i])))
                    .collect();
                order.sort_by_key(|&i| {
                    let px = twins[i].q.px().0;
                    let better = if ioc.side == Side::Bid { px } else { !px };
                    (better, twins[i].rank)
                });
                (order, 0)
            });
            // As before, count crossing IOCs even if earlier flow spent
            // every eligible lot.
            if !order.first().is_some_and(|&i| crossed(&self.twins[i])) {
                continue;
            }
            self.iocs_with_twins += 1;
            let mut pool = ioc.sz.0;
            while let Some(&i) = order.get(*cursor) {
                let t = &mut self.twins[i];
                if pool == 0 || !crossed(t) {
                    break;
                }
                let got = t.joint_ioc.consume(pool);
                if t.joint_ioc.remaining().0 == 0 {
                    *cursor += 1;
                }
                if got == 0 {
                    continue;
                }
                pool -= got;
                self.fills.push(Fill {
                    side: t.q.side(),
                    px: t.q.px(),
                    lots: got,
                    ts_ns: ioc.ts_ns,
                    block: b.block,
                    arms: JOINT_IOC,
                    key: t.key,
                    src: Source::Ioc,
                });
            }
        }
    }

    /// Insert a canceled order in front of the older twins that still
    /// see it ahead, before the removal erases that information. Neither
    /// order IDs nor the order of cancellations imply queue priority.
    fn rank_cancel(&mut self, e: &Event, reached: &[usize]) -> usize {
        if e.class != Class::Cancel
            || !matches!(
                e.kind,
                EventKind::Remove {
                    reason: RemoveReason::Cancel
                }
            )
        {
            return 0;
        }
        let oid = e.oid;
        let mut rank = self.twins.len();
        for &i in reached {
            let t = &mut self.twins[i];
            if t.joint.has_ahead(oid) || t.joint_ioc.has_ahead(oid) {
                rank = rank.min(t.rank);
                t.rank += 1;
            }
        }
        rank
    }

    /// Joint counterfactual: every twin in the batch stays at once, so an
    /// event's flow is shared among them in price-time priority (better
    /// price first, then the order of the canceled quotes at their
    /// level) instead of each twin claiming all of it. Each joint arm
    /// keeps its own queue per twin, so a twin that loses a claim keeps its
    /// size for later flow; size owed by a match-time cancel was reserved
    /// from its event's flow when it was recorded.
    fn allocate_jointly(
        &mut self,
        e: &Event,
        (traded, left): (u64, u64),
        reached: &[usize],
        block: u64,
    ) {
        let flow = match e.kind {
            EventKind::Add { sz, .. } => sz.0,
            _ => traded,
        };
        let twins = &self.twins;
        let mut order = reached.to_vec();
        order.sort_by_key(|&i| {
            let q = &twins[i].q;
            let px = match q.side() {
                Side::Bid => !q.px().0,
                Side::Ask => q.px().0,
            };
            (px, twins[i].rank)
        });
        let (mut pool, mut pool_ioc) = (flow, flow);
        for i in order {
            let t = &mut self.twins[i];
            let a = t.joint.on_flow(e, traded, left, Some(&mut pool));
            let b = t.joint_ioc.on_flow(e, traded, left, Some(&mut pool_ioc));
            let mut push = |lots, arms| {
                if lots > 0 {
                    self.fills.push(Fill {
                        side: t.q.side(),
                        px: t.q.px(),
                        lots,
                        ts_ns: e.ts_ns,
                        block,
                        arms,
                        key: t.key,
                        src: Source::of(e),
                    });
                }
            };
            if a == b {
                push(a, JOINT | JOINT_IOC);
            } else {
                push(a, JOINT);
                push(b, JOINT_IOC);
            }
        }
    }
}

impl Observer for State {
    fn on_phase(&mut self, _book: &Book, b: &Batch, phase: Class) {
        if phase == Class::ORDER[0] {
            self.batch = Some(*b);
            self.pos = b.start;
        }
    }

    fn on_event(&mut self, book: &Book, e: &Event) {
        let b = self.batch.expect("on_phase runs first");
        // A post-only order that ran with the takers is still post-only to
        // a twin: one that crosses it would have been rejected, so it takes
        // nothing ([`crate::sim`]). Only the twins read it that way.
        let post_only = Event {
            class: Class::Maker,
            ..*e
        };
        let flow = if self.ran_late.contains(&self.pos) {
            &post_only
        } else {
            e
        };
        let sizes = event_sizes(book, e);
        let print_key = self.print_key(e, sizes.0);
        let mut reached = Vec::new();
        self.by_price.reached(e, sizes.0, |i| reached.push(i));
        reached.sort_unstable();
        for &i in &reached {
            let t = &mut self.twins[i];
            let lots = t.q.on_flow(flow, sizes.0, sizes.1, None);
            if lots > 0 {
                let random = if self.pos < t.cutoff { RANDOM } else { 0 };
                self.fills.push(Fill {
                    side: t.q.side(),
                    px: t.q.px(),
                    lots,
                    ts_ns: e.ts_ns,
                    block: b.block,
                    arms: AFTER_ALL | random,
                    key: t.key,
                    src: Source::of(e),
                });
            }
        }
        let rank = self.rank_cancel(e, &reached);
        self.allocate_jointly(flow, sizes, &reached, b.block);
        for &i in &reached {
            let t = &self.twins[i];
            if [&t.q, &t.joint, &t.joint_ioc]
                .iter()
                .any(|q| q.owed().0 > 0)
            {
                self.owing.push(i);
            }
        }
        match e.kind {
            // The simulator and the baseline must agree on printed size.
            // A filling remove can carry the last lots itself or follow
            // an explicit fill that has already taken them all.
            _ if sizes.0 > 0 => self.fills.push(Fill {
                side: e.side,
                px: e.px,
                lots: sizes.0,
                ts_ns: e.ts_ns,
                block: b.block,
                arms: if self.post_only.contains(&e.oid) {
                    BASELINE | POST_ONLY
                } else {
                    BASELINE
                },
                key: print_key,
                src: Source::Print,
            }),
            EventKind::Add { .. } if e.class == Class::Maker => {
                self.post_only.insert(e.oid);
            }
            EventKind::Remove {
                reason: RemoveReason::Cancel,
            } if e.class == Class::Cancel => {
                if let Some(sz) = book.size_of(e.oid).filter(|s| s.0 > 0) {
                    self.cancels += 1;
                    let takers = b.end - b.cancel_end;
                    if takers > 0 {
                        self.cancels_with_takers += 1;
                    }
                    // In a merged window, takers of later blocks can reach
                    // the twin, so every counted cancel gets one.
                    if takers > 0 || self.ioc_at(b.ts_ns) || self.window > 1 {
                        let (_, q) = Queue::in_place_of(book, e.oid, sz).expect("order rests");
                        let draw =
                            usize::try_from(mix(e.oid) % (takers as u64 + 1)).expect("fits usize");
                        self.by_price.insert(q.side(), q.px(), self.twins.len());
                        self.twins.push(Twin {
                            rank,
                            joint: q.clone(),
                            joint_ioc: q.clone(),
                            q,
                            // The random arm is defined for the data's own
                            // batches only.
                            cutoff: if self.window > 1 {
                                0
                            } else {
                                b.cancel_end + draw
                            },
                            key: self.pos,
                        });
                    }
                }
            }
            _ => {}
        }
        // Attribute the last trade before forgetting this lifetime.
        if matches!(e.kind, EventKind::Remove { .. }) {
            self.post_only.remove(&e.oid);
        }
        self.pos += 1;
    }

    fn on_batch_end(&mut self, _book: &Book, b: &Batch) {
        self.fill_iocs(b);
        // A batch ends the counterfactual's batch, or with a window of n
        // blocks, the last batch of every n-th block does.
        let ends = self.window <= 1 || (b.last && (b.block + 1).is_multiple_of(self.window));
        // Merged windows retain twins across batches. A later batch
        // can still explain a trade, but only within the same block.
        if ends || b.last {
            for i in self.owing.drain(..) {
                let t = &mut self.twins[i];
                t.joint.end_block();
                t.joint_ioc.end_block();
                // Count at settlement, including a partial final window.
                // A twin can appear here several times. Only the first visit
                // can find unpaid lots on its independent queue.
                self.anomalies += u64::from(t.q.owed().0 > 0);
                t.q.end_block();
            }
        }
        if ends {
            self.twins.clear();
            self.by_price = PriceIndex::default();
            self.post_only.clear();
        }
        self.batches += 1;
    }

    fn on_block_end(&mut self, book: &Book, b: &Block) {
        self.mids.push((b.ts_ns, mid(book)));
    }
}

/// An IOC order that traded nothing: the taker flow that left no trade.
///
/// Under takers before cancels it runs after the cancels it ran behind,
/// at its own block, and fills against twins whose price it crosses, best
/// price first, up to its size. Nothing ahead of a twin can take that size
/// first: a resting order the IOC crossed would have traded with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnfilledIoc {
    /// Block time.
    pub ts_ns: u64,
    /// Side of the taker: [`Side::Bid`] buys and fills twins on the ask.
    pub side: Side,
    /// Limit price.
    pub px: Px,
    /// Size, all of it unfilled.
    pub sz: Sz,
}

/// The IOC orders in `statuses` that ended unfilled: status
/// `iocCancelRejected` with time in force IOC and the size it was sent
/// with. Sorted by time, as the statuses are.
///
/// # Errors
///
/// Returns [`NumError`] for a price or size the scale cannot hold.
pub fn unfilled_iocs(
    statuses: &[StatusRecord],
    scale: Scale,
) -> Result<Vec<UnfilledIoc>, NumError> {
    statuses
        .iter()
        .filter(|r| {
            r.status_id == status_id::IOC_CANCEL_REJECTED
                && r.tif_id == tif_id::IOC
                && r.sz == r.orig_sz
        })
        .map(|r| {
            Ok(UnfilledIoc {
                ts_ns: r.ts,
                side: if r.is_ask { Side::Ask } else { Side::Bid },
                px: scale.oxford_px(r.limit_px)?,
                sz: scale.oxford_sz(r.sz)?,
            })
        })
        .filter(|x| x.as_ref().map_or(true, |x| x.sz.0 > 0))
        .collect()
}

/// Run the study over a reconciled replay.
///
/// # Errors
///
/// Returns [`ReplayError`] on a gap or an event the book rejects; run reconciliation
/// first.
pub fn cancels_before_takers(
    book: Book,
    events: &[Event],
    scale: Scale,
    horizons_ns: &[u64],
) -> Result<Report, ReplayError> {
    cancels_before_takers_with_iocs(book, events, scale, horizons_ns, &[])
}

/// [`cancels_before_takers`], plus the arm [`Report::joint_ioc`]: the
/// joint arm with `iocs` added to the taker flow. `iocs` must be sorted by
/// time ([`unfilled_iocs`] gives them so).
///
/// # Errors
///
/// As [`cancels_before_takers`].
pub fn cancels_before_takers_with_iocs(
    book: Book,
    events: &[Event],
    scale: Scale,
    horizons_ns: &[u64],
    iocs: &[UnfilledIoc],
) -> Result<Report, ReplayError> {
    priority_rules(book, events, scale, horizons_ns, iocs, 1)
}

/// [`cancels_before_takers_with_iocs`] with every `window` consecutive
/// blocks treated as one batch (ROADMAP.md M16, block-length arm): a twin
/// stays through the takers of the rest of its window, and
/// [`Report::post_only`] counts fills of orders placed post-only earlier
/// in the same window. Historical events keep their order; only what the
/// counterfactual arms count changes. `window` 1 is the data's own
/// batches, exactly as [`cancels_before_takers_with_iocs`].
///
/// This is a sensitivity, not a forecast of a longer block: in a merged
/// batch, cancels and post-only orders of a later block would also run
/// before the takers of an earlier one. The data cannot determine the
/// direction of the resulting change in allocation.
///
/// # Errors
///
/// As [`cancels_before_takers`].
pub fn priority_rules(
    book: Book,
    events: &[Event],
    scale: Scale,
    horizons_ns: &[u64],
    iocs: &[UnfilledIoc],
    window: u64,
) -> Result<Report, ReplayError> {
    let policy = SplitIoc::First;
    priority_rules_with_ioc_policy(book, events, scale, horizons_ns, iocs, window, policy)
}

/// Run [`priority_rules`] with an explicit split-block IOC policy.
/// Single-batch blocks are the same under every policy. Supply IOCs in
/// timestamp order, as returned by [`unfilled_iocs`].
///
/// # Errors
///
/// As [`priority_rules`].
pub fn priority_rules_with_ioc_policy(
    book: Book,
    events: &[Event],
    scale: Scale,
    horizons_ns: &[u64],
    iocs: &[UnfilledIoc],
    window: u64,
    split_ioc: SplitIoc,
) -> Result<Report, ReplayError> {
    let st = State {
        split_ioc,
        iocs: iocs.to_vec(),
        window,
        ..State::default()
    };
    run(st, book, events, scale, horizons_ns)
}

/// [`priority_rules`] for events relabeled by
/// [`crate::relabel::one_run_listing`]. `ran_late` holds the places in
/// `events` of the post-only adds that it labeled taker: each ran with the
/// takers, so it counts as a taker event of its batch and not as a fresh
/// post-only order, as its label says. It is still post-only, so it takes
/// from no twin: Hyperliquid would have rejected it at a price that crosses
/// a quote, as in [`crate::sim`]. Without the list, a twin would read such
/// an add as a taker's order that rests and trade with it
/// ([`Source::Residual`]). With an empty list this is [`priority_rules`].
///
/// # Errors
///
/// As [`priority_rules`].
pub fn priority_rules_relabeled(
    book: Book,
    events: &[Event],
    scale: Scale,
    horizons_ns: &[u64],
    iocs: &[UnfilledIoc],
    window: u64,
    ran_late: &[usize],
) -> Result<Report, ReplayError> {
    let st = State {
        iocs: iocs.to_vec(),
        window,
        ran_late: ran_late.iter().copied().collect(),
        ..State::default()
    };
    run(st, book, events, scale, horizons_ns)
}

/// Replay `events` through `st` and sum what it collects.
fn run(
    mut st: State,
    book: Book,
    events: &[Event],
    scale: Scale,
    horizons_ns: &[u64],
) -> Result<Report, ReplayError> {
    let mut replay = Replay::new(book, events, ReplayConfig::default());
    while let Some(b) = replay.step_observed(&mut st) {
        b?;
    }
    let mut r = Report {
        horizons_ns: horizons_ns.to_vec(),
        window_ns: (
            events.first().map_or(0, |e| e.ts_ns),
            events.last().map_or(0, |e| e.ts_ns),
        ),
        blocks: replay.blocks_done(),
        batches: st.batches,
        cancels: st.cancels,
        cancels_with_takers: st.cancels_with_takers,
        unfilled_iocs: st.iocs.len() as u64,
        ambiguous_iocs: st.ambiguous_iocs,
        unfilled_iocs_with_twins: st.iocs_with_twins,
        anomalies: st.anomalies,
        ..Report::default()
    };
    let px_div = 10f64.powi(i32::try_from(scale.px_decimals).unwrap_or(0));
    r.mid_first_last = (
        st.mids.first().and_then(|&(_, m)| m).unwrap_or(0.0) / px_div,
        st.mids.last().and_then(|&(_, m)| m).unwrap_or(0.0) / px_div,
    );
    let sz_div = 10f64.powi(i32::try_from(scale.sz_decimals).unwrap_or(0));
    let mut arms: [Arm; 6] = Default::default();
    let mut seen: [FxHashSet<usize>; 6] = Default::default();
    for a in &mut arms {
        a.markouts = vec![Markout::default(); horizons_ns.len()];
        a.by_side = [a.markouts.clone(), a.markouts.clone()];
    }
    let minute_of = |ts_ns: u64| usize::try_from((ts_ns - r.window_ns.0) / MINUTE_NS).ok();
    let minutes = events
        .last()
        .and_then(|e| minute_of(e.ts_ns))
        .map_or(0, |m| m + 1);
    r.minutes = vec![Span::new(horizons_ns.len()); minutes];
    // Profit of one fill against the mid at each horizon, where there is one.
    let mut marks: Vec<Option<f64>> = vec![None; horizons_ns.len()];
    for f in &st.fills {
        #[allow(clippy::cast_precision_loss)]
        let (size, px) = (f.lots as f64 / sz_div, f.px.0 as f64);
        let notional = size * px / px_div;
        let side_ix = usize::from(f.side == Side::Ask);
        mark(f, &st.mids, horizons_ns, (size, px, px_div), &mut marks);
        let add = |m: &mut Markout, pnl: f64| {
            m.fills += 1;
            m.notional += notional;
            m.pnl += pnl;
        };
        for (i, a) in arms.iter_mut().enumerate() {
            if f.arms & (1 << i) == 0 {
                continue;
            }
            a.push(size, notional, f.src);
            if seen[i].insert(f.key) {
                a.orders += 1;
            }
            for (k, pnl) in marks.iter().enumerate() {
                if let Some(pnl) = *pnl {
                    add(&mut a.markouts[k], pnl);
                    add(&mut a.by_side[side_ix][k], pnl);
                }
            }
        }
        let minute = minute_of(f.ts_ns).and_then(|m| r.minutes.get_mut(m));
        let Some(minute) = minute else { continue };
        for (bit, arm) in [
            (JOINT, &mut minute.joint),
            (BASELINE, &mut minute.baseline),
            (JOINT_IOC, &mut minute.joint_ioc),
            (POST_ONLY, &mut minute.post_only),
        ] {
            if f.arms & bit == 0 {
                continue;
            }
            arm.size += size;
            arm.by_source[f.src as usize].push(size, notional);
            for (k, pnl) in marks.iter().enumerate() {
                if let Some(pnl) = *pnl {
                    add(&mut arm.by_side[side_ix][k], pnl);
                }
            }
        }
    }
    let [after_all, random, baseline, joint, joint_ioc, post_only] = arms;
    r.after_all = after_all;
    r.random = random;
    r.baseline = baseline;
    r.after_all_joint = joint;
    r.joint_ioc = joint_ioc;
    r.post_only = post_only;
    Ok(r)
}

/// First block at or after a time deadline in nondecreasing timestamp order.
/// Ties use the first block. A missing mid there or a deadline past the
/// representable clock leaves the observation unmarked.
#[inline]
pub(crate) fn future_mid(
    mids: &[(u64, Option<f64>)],
    time_ns: u64,
    horizon_ns: u64,
) -> Option<f64> {
    let deadline = time_ns.checked_add(horizon_ns)?;
    let i = mids.partition_point(|&(ts, _)| ts < deadline);
    mids.get(i)?.1
}

/// Profit of fill `f` against the mid at each horizon, where there is one:
/// the mid after its own block for horizon 0, else after the first block
/// at or past the fill's time plus the horizon. `size` is in coin units,
/// `px` in price units, and `px_div` turns price units into quote currency.
fn mark(
    f: &Fill,
    mids: &[(u64, Option<f64>)],
    horizons_ns: &[u64],
    (size, px, px_div): (f64, f64, f64),
    out: &mut [Option<f64>],
) {
    for (mark, &h) in out.iter_mut().zip(horizons_ns) {
        let observed = if h == 0 {
            usize::try_from(f.block).ok().and_then(|i| mids.get(i)?.1)
        } else {
            future_mid(mids, f.ts_ns, h)
        };
        *mark = observed.map(|mid| {
            let edge = match f.side {
                Side::Bid => mid - px,
                Side::Ask => px - mid,
            };
            size * edge / px_div
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::num::Sz;

    /// One second in ns.
    const S: u64 = 1_000_000_000;

    fn ev(
        seq: u64,
        ts: u64,
        oid: u64,
        side: Side,
        px: i64,
        kind: EventKind,
        class: Class,
    ) -> Event {
        Event {
            ts_ns: ts,
            block: None,
            seq,
            oid,
            side,
            px: Px(px),
            kind,
            class,
        }
    }

    fn add(seq: u64, ts: u64, oid: u64, side: Side, px: i64, sz: u64) -> Event {
        let k = EventKind::Add {
            sz: Sz(sz),
            insert_before: None,
        };
        ev(seq, ts, oid, side, px, k, Class::Maker)
    }

    #[test]
    fn markout_deadline_distinguishes_own_block_from_first_tied_time() {
        let t = u64::MAX - 2;
        // Mid 110 on the first block. On the next block with the same
        // timestamp the ask cancels and the bid partially fills. The book
        // stays one-sided until the final representable nanosecond.
        let mut events = [
            add(0, t, 1, Side::Bid, 100, 2_000_000),
            add(1, t, 2, Side::Ask, 120, 1_000_000),
            ev(
                2,
                t,
                2,
                Side::Ask,
                120,
                EventKind::Remove {
                    reason: RemoveReason::Cancel,
                },
                Class::Cancel,
            ),
            ev(
                3,
                t,
                1,
                Side::Bid,
                100,
                EventKind::Fill {
                    before: Sz(2_000_000),
                    after: Sz(1_000_000),
                },
                Class::Taker,
            ),
            add(4, t + 1, 3, Side::Bid, 99, 1_000_000),
            add(5, t + 2, 4, Side::Ask, 150, 1_000_000),
        ];
        for (event, height) in events.iter_mut().zip([1, 1, 2, 2, 3, 4]) {
            event.block = Some(height);
        }
        let horizons = [0, 1, 2, 3];
        let scale = Scale::perp(6);
        let report = cancels_before_takers(Book::default(), &events, scale, &horizons).unwrap();
        let absent = Markout::default();
        let last = Markout {
            fills: 1,
            notional: 100.,
            pnl: 25.,
        };
        assert_eq!(report.baseline.markouts, [absent, absent, last, absent]);
        assert_eq!(report.baseline.markouts[3].bps(), None);

        // Toxicity uses the first matching timestamp even at zero.
        let trade = crate::oxford::Trade {
            ts_ns: t,
            px: Px(100),
            sz: Sz(1_000_000),
            maker_side: Side::Bid,
            maker_oid: 1,
            taker_oid: 5,
            taker_twap: false,
            off_book: false,
        };
        let tagged =
            crate::toxicity::run(Book::default(), &events, &[trade], scale, &horizons).unwrap();
        let first = Markout { pnl: 10., ..last };
        assert_eq!(tagged.all.by_side[0], [first, absent, last, absent]);
        assert_eq!(tagged.all.fills, 1);
        assert!(close(tagged.all.notional, 100.));
    }

    #[test]
    fn a_cancel_that_races_a_sweep_is_marked_to_the_later_mid() {
        let scale = Scale::perp(5); // 1 price decimal, 5 size decimals
        let sell = |seq, oid, px, before, after| {
            let k = EventKind::Fill {
                before: Sz(before),
                after: Sz(after),
            };
            ev(seq, 10, oid, Side::Bid, px, k, Class::Taker)
        };
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000), // bid 100.0, 1 coin: canceled
            add(1, 0, 2, Side::Bid, 990, 100_000),  // bid 99.0, 1 coin
            add(2, 0, 3, Side::Ask, 1010, 100_000), // ask 101.0
            // Batch at t=10: the bid at 100.0 cancels, then a sell sweeps 99.0.
            ev(
                3,
                10,
                1,
                Side::Bid,
                1000,
                EventKind::Remove {
                    reason: RemoveReason::Cancel,
                },
                Class::Cancel,
            ),
            sell(4, 2, 990, 100_000, 50_000),
        ];
        let r = cancels_before_takers(Book::default(), &events, scale, &[0]).unwrap();
        assert_eq!((r.cancels, r.cancels_with_takers), (1, 1));
        // Without priority the canceled bid at 100.0 is traded through.
        assert_eq!(r.after_all.fills, 1);
        assert!((r.after_all.size - 0.5).abs() < 1e-12);
        // Mid after the batch: (99.0 + 101.0) / 2 = 100.0, so the fill at
        // 100.0 marks to zero; the historical fill at 99.0 earns 1.0 * 0.5.
        assert!(r.after_all.markouts[0].pnl.abs() < 1e-12);
        assert!((r.baseline.markouts[0].pnl - 0.5).abs() < 1e-12);
        assert!((r.after_all_joint.size - r.after_all.size).abs() < 1e-12);
    }

    fn close(got: f64, want: f64) -> bool {
        (got - want).abs() < 1e-9
    }

    fn ioc(ts_ns: u64, side: Side, px: i64, sz: u64) -> UnfilledIoc {
        UnfilledIoc {
            ts_ns,
            side,
            px: Px(px),
            sz: Sz(sz),
        }
    }

    /// Two bids canceled at t=10 with no taker in their block: 1.0 at
    /// 100.0 (oid 1) and 1.0 at 99.0 (oid 2). An ask rests at 101.0.
    fn two_bids_canceled() -> Vec<Event> {
        vec![
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Bid, 990, 100_000),
            add(2, 0, 3, Side::Ask, 1010, 100_000),
            cancel(3, 10, 1, Side::Bid, 1000),
            cancel(4, 10, 2, Side::Bid, 990),
        ]
    }

    fn run_iocs(events: &[Event], iocs: &[UnfilledIoc]) -> Report {
        let scale = Scale::perp(5);
        cancels_before_takers_with_iocs(Book::default(), events, scale, &[0], iocs).unwrap()
    }

    #[test]
    fn split_ioc_moves_once_and_does_not_affect_later_blocks() {
        let mut events = two_bids_canceled();
        // Maker after cancel starts a second batch at the same timestamp.
        events.insert(4, add(4, 10, 4, Side::Bid, 980, 100_000));
        events[5].seq = 5;
        events.push(cancel(6, 20, 4, Side::Bid, 980));
        let iocs = [
            ioc(10, Side::Ask, 990, 50_000),
            ioc(20, Side::Ask, 980, 50_000),
        ];
        for (policy, expected) in [
            (SplitIoc::First, 99.0),
            (SplitIoc::Last, 98.5),
            (SplitIoc::Exclude, 49.0),
        ] {
            let report = priority_rules_with_ioc_policy(
                Book::default(),
                &events,
                Scale::perp(5),
                &[0],
                &iocs,
                1,
                policy,
            )
            .unwrap();
            assert_eq!(report.ambiguous_iocs, 1);
            assert!(close(report.joint_ioc.notional, expected));
            if policy == SplitIoc::First {
                assert_eq!(report, run_iocs(&events, &iocs));
            }
        }
    }

    #[test]
    fn an_unfilled_ioc_fills_the_twins_it_crosses_best_price_first() {
        // A sell IOC of 1.5 down to 99.0 takes all of the bid at 100.0,
        // then 0.5 of the bid at 99.0.
        let r = run_iocs(&two_bids_canceled(), &[ioc(10, Side::Ask, 990, 150_000)]);
        assert_eq!((r.cancels, r.cancels_with_takers), (2, 0));
        assert_eq!((r.unfilled_iocs, r.unfilled_iocs_with_twins), (1, 1));
        assert_eq!(r.after_all_joint.fills, 0, "no taker printed");
        assert_eq!((r.joint_ioc.orders, r.joint_ioc.fills), (2, 2));
        assert!(close(r.joint_ioc.size, 1.5));
        assert!(close(r.joint_ioc.notional, 100.0 + 0.5 * 99.0));
        assert!(close(r.minutes[0].joint_ioc.size, 1.5));
        assert!(close(r.minutes[0].share_ioc().unwrap_or(-1.0), -1.0) || r.baseline.size == 0.0);
    }

    /// Lots of the joint arm with unfilled IOCs, by source.
    fn lots_by_source(r: &Report) -> [u64; 3] {
        r.joint_ioc.by_source.map(|s| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let lots = (s.size * 1e5).round() as u64;
            lots
        })
    }

    /// The bids of [`two_bids_canceled`] plus a bid at 98.0 (oid 4) that
    /// stays, then `extra` in the cancels' block.
    fn canceled_then(extra: &[Event]) -> Vec<Event> {
        let mut events = two_bids_canceled();
        events.insert(3, add(3, 0, 4, Side::Bid, 980, 1_000_000));
        for (i, e) in events.iter_mut().enumerate() {
            e.seq = i as u64;
        }
        let next = events.len() as u64;
        events.extend(extra.iter().enumerate().map(|(i, e)| Event {
            seq: next + i as u64,
            ..*e
        }));
        events
    }

    fn sell_print(lots: u64) -> Event {
        let k = EventKind::Fill {
            before: Sz(1_000_000),
            after: Sz(1_000_000 - lots),
        };
        ev(0, 10, 4, Side::Bid, 980, k, Class::Taker)
    }

    #[test]
    fn a_print_taken_by_a_twin_is_displaced_not_added() {
        // A sell of 10 lots hits the bid at 98.0 in the data; the canceled
        // bid at 100.0 would have had it instead. Volume is unchanged.
        let r = run_iocs(&canceled_then(&[sell_print(10)]), &[]);
        assert_eq!(lots_by_source(&r), [10, 0, 0]);
        assert_eq!(r.baseline.by_source[0].fills, 1);
        assert_eq!(r.minutes[0].joint_ioc.by_source[0].fills, 1);
    }

    #[test]
    fn an_unfilled_ioc_taken_by_a_twin_is_added() {
        let r = run_iocs(&canceled_then(&[]), &[ioc(10, Side::Ask, 990, 3)]);
        assert_eq!(lots_by_source(&r), [0, 0, 3]);
        assert_eq!(r.after_all_joint.by_source, [SourceSums::default(); 3]);
    }

    #[test]
    fn a_resting_taker_that_crosses_a_twin_is_a_residual() {
        // A GTC sell rests at 99.5 in the data; the bid at 100.0 would
        // have taken 4 lots of it.
        let gtc = ev(
            0,
            10,
            9,
            Side::Ask,
            995,
            EventKind::Add {
                sz: Sz(4),
                insert_before: None,
            },
            Class::Taker,
        );
        let r = run_iocs(&canceled_then(&[gtc]), &[]);
        assert_eq!(lots_by_source(&r), [0, 4, 0]);
    }

    /// A post-only ask of 4 lots at 99.5 in the cancels' block.
    fn post_only_ask() -> Event {
        add(0, 10, 9, Side::Ask, 995, 4)
    }

    /// The study with the labels of [`crate::relabel::one_run_listing`],
    /// which must make the one post-only ask of `events` a taker.
    fn run_relabeled(mut events: Vec<Event>) -> Report {
        let plain = run_iocs(&events, &[]);
        let scale = Scale::perp(5);
        let same = priority_rules_relabeled(Book::default(), &events, scale, &[0], &[], 1, &[]);
        assert_eq!(same.unwrap(), plain, "no list, no difference");
        let mut ran_late = Vec::new();
        let changed = crate::relabel::one_run_listing(&mut events, &mut ran_late);
        assert_eq!((changed.maker_to_taker, ran_late.len()), (1, 1));
        assert_eq!(events[ran_late[0]].class, Class::Taker);
        let book = Book::default();
        priority_rules_relabeled(book, &events, scale, &[0], &[], 1, &ran_late).unwrap()
    }

    #[test]
    fn a_relabeled_post_only_add_does_not_fill_a_canceled_quote() {
        // A sell prints 10 lots at 98.0, then the post-only ask rests at
        // 99.5: the best bid is 98.0 by then. The sort rule makes it a
        // taker. Had the bid at 100.0 stayed, it would have been rejected.
        let r = run_relabeled(canceled_then(&[sell_print(10), post_only_ask()]));
        assert_eq!((r.cancels, r.cancels_with_takers), (2, 2));
        assert_eq!(lots_by_source(&r), [10, 0, 0]);
        let alone = r.after_all.by_source[Source::Residual as usize];
        assert_eq!(alone, SourceSums::default(), "one cancel moved at a time");
    }

    #[test]
    fn a_block_with_no_taker_gets_no_taker_fill() {
        // The cancels, then the post-only ask: the sort rule makes the ask
        // the taker, so the cancels have a taker event behind them, and
        // still nothing that could take.
        let r = run_relabeled(canceled_then(&[post_only_ask()]));
        assert_eq!((r.cancels, r.cancels_with_takers), (2, 2));
        assert_eq!(lots_by_source(&r), [0, 0, 0]);
        assert_eq!((r.after_all.fills, r.random.fills), (0, 0));
    }

    #[test]
    fn a_mixed_block_splits_displaced_from_added() {
        // 5 lots printed against the bid at 98.0, then an IOC of 2 lots
        // that got nothing in the data.
        let r = run_iocs(
            &canceled_then(&[sell_print(5)]),
            &[ioc(10, Side::Ask, 990, 2)],
        );
        assert_eq!(lots_by_source(&r), [5, 0, 2]);
        assert!(close(
            r.joint_ioc.by_source.iter().map(|s| s.size).sum::<f64>(),
            r.joint_ioc.size
        ));
    }

    #[test]
    fn an_unfilled_ioc_takes_only_what_it_crosses_and_only_its_size() {
        // Limit 99.5 crosses the bid at 100.0 only; 0.25 of it.
        let r = run_iocs(&two_bids_canceled(), &[ioc(10, Side::Ask, 995, 25_000)]);
        assert_eq!(r.joint_ioc.fills, 1);
        assert!(close(r.joint_ioc.size, 0.25));
        // Limit 100.5 crosses nothing; a buy IOC never meets bid twins.
        for i in [
            ioc(10, Side::Ask, 1005, 100_000),
            ioc(10, Side::Bid, 1010, 100_000),
        ] {
            let r = run_iocs(&two_bids_canceled(), &[i]);
            assert_eq!(
                (r.joint_ioc.fills, r.unfilled_iocs_with_twins),
                (0, 0),
                "{i:?}"
            );
        }
        // An IOC in another block meets no twin.
        let r = run_iocs(&two_bids_canceled(), &[ioc(5, Side::Ask, 990, 100_000)]);
        assert_eq!((r.joint_ioc.fills, r.unfilled_iocs_with_twins), (0, 0));
    }

    #[test]
    fn unfilled_iocs_share_a_twin_with_the_takers_that_printed() {
        // The bid at 100.0 is canceled, then a sell of 0.7 prints against
        // the bid at 99.0 (oid 2), which stays. The joint arm gives the
        // twin 0.7; two IOCs of 0.2 each then get 0.2 and 0.1.
        let fill = EventKind::Fill {
            before: Sz(100_000),
            after: Sz(30_000),
        };
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Bid, 990, 100_000),
            add(2, 0, 3, Side::Ask, 1010, 100_000),
            cancel(3, 10, 1, Side::Bid, 1000),
            ev(4, 10, 2, Side::Bid, 990, fill, Class::Taker),
        ];
        let iocs = [
            ioc(10, Side::Ask, 1000, 20_000),
            ioc(10, Side::Ask, 1000, 20_000),
        ];
        let r = run_iocs(&events, &iocs);
        assert!(close(r.after_all_joint.size, 0.7));
        assert_eq!(r.joint_ioc.fills, 3);
        assert!(close(r.joint_ioc.size, 1.0));
        assert_eq!(r.unfilled_iocs_with_twins, 2);
    }

    #[test]
    fn without_iocs_the_ioc_arm_is_the_joint_arm() {
        let fixture = |events: &[Event]| run_iocs(events, &[]);
        let sweep = EventKind::Fill {
            before: Sz(100_000),
            after: Sz(0),
        };
        let mut events = two_bids_canceled();
        events.push(ev(5, 10, 3, Side::Ask, 1010, sweep, Class::Taker));
        for e in [two_bids_canceled(), events] {
            let r = fixture(&e);
            assert_eq!(r.joint_ioc, r.after_all_joint);
            for m in &r.minutes {
                assert_eq!(m.joint_ioc, m.joint);
            }
            let plain = cancels_before_takers(Book::default(), &e, Scale::perp(5), &[0]).unwrap();
            assert_eq!(plain, r);
        }
    }

    #[test]
    fn unfilled_iocs_come_from_ioc_cancels_with_nothing_filled() {
        use crate::oxford::testkit::{Case, SCALE, enc_px, enc_sz};
        let mut c = Case::default();
        let mut push = |oid: u64, status: u8, tif: u8, sz: u64, orig: u64| {
            let r = c.status(7, 1, status, oid);
            r.tif_id = tif;
            r.is_ask = oid % 2 == 1;
            r.limit_px = enc_px(1000 + i64::try_from(oid).unwrap());
            r.sz = enc_sz(sz);
            r.orig_sz = enc_sz(orig);
        };
        push(1, status_id::IOC_CANCEL_REJECTED, tif_id::IOC, 5, 5); // kept, sell
        push(2, status_id::IOC_CANCEL_REJECTED, tif_id::IOC, 4, 4); // kept, buy
        push(3, status_id::IOC_CANCEL_REJECTED, tif_id::IOC, 2, 5); // part filled
        push(4, status_id::IOC_CANCEL_REJECTED, tif_id::GTC, 5, 5); // not IOC
        push(5, status_id::CANCELED, tif_id::IOC, 5, 5); // other status
        push(6, status_id::IOC_CANCEL_REJECTED, tif_id::IOC, 0, 0); // nothing
        let got = unfilled_iocs(&c.statuses, SCALE).unwrap();
        assert_eq!(
            got,
            vec![ioc(7, Side::Ask, 1001, 5), ioc(7, Side::Bid, 1002, 4)]
        );
    }

    /// A buy that is not post-only arrives after two asks at 100.0 were
    /// canceled in its block, finds nothing at or below its limit of 100.2
    /// and rests there with 0.6 coins. Had the cancels run after it, it
    /// would have bought from the canceled asks before resting.
    #[test]
    fn a_taker_that_rests_where_the_canceled_orders_were_fills_them() {
        let scale = Scale::perp(5);
        let cancel = |seq, oid| {
            let k = EventKind::Remove {
                reason: RemoveReason::Cancel,
            };
            ev(seq, 10, oid, Side::Ask, 1000, k, Class::Cancel)
        };
        let rests = EventKind::Add {
            sz: Sz(60_000),
            insert_before: None,
        };
        let events = [
            add(0, 0, 1, Side::Ask, 1000, 50_000),  // ask 100.0, 0.5 coins
            add(1, 0, 2, Side::Ask, 1000, 50_000),  // behind it, 0.5 coins
            add(2, 0, 3, Side::Ask, 1005, 100_000), // ask 100.5
            add(3, 0, 4, Side::Bid, 990, 100_000),  // bid 99.0
            cancel(4, 1),
            cancel(5, 2),
            ev(6, 10, 5, Side::Bid, 1002, rests, Class::Taker),
        ];
        let r = cancels_before_takers(Book::default(), &events, scale, &[0]).unwrap();
        assert_eq!((r.cancels, r.cancels_with_takers, r.anomalies), (2, 2, 0));
        assert_eq!(r.baseline.fills, 0, "nothing traded in the data");
        // One cancel moved at a time: each ask alone sells its 0.5 coins.
        assert_eq!((r.after_all.orders, r.after_all.fills), (2, 2));
        assert!(close(r.after_all.size, 1.0));
        // Both moved at once: the buy has 0.6 coins to trade, so the ask
        // first in the queue sells 0.5 and the one behind it 0.1.
        let joint = &r.after_all_joint;
        assert_eq!((joint.orders, joint.fills), (2, 2));
        assert!(close(joint.size, 0.6) && close(joint.notional, 60.0));
        // They sell at their own price, 100.0. The block ends with the bid
        // at 100.2 and the ask at 100.5, a mid of 100.35: 0.6 * -0.35.
        assert!(close(joint.markouts[0].pnl, -0.21));
    }

    #[test]
    fn bps_is_profit_per_notional_in_basis_points() {
        let m = |notional, pnl| Markout {
            fills: 1,
            notional,
            pnl,
        };
        // 30 earned on 200,000 traded is 1.5 parts in 10,000.
        assert!(close(m(200_000.0, 30.0).bps().unwrap(), 1.5));
        assert!(close(m(50_000.0, -10.0).bps().unwrap(), -2.0));
        assert_eq!(Markout::default().bps(), None, "no fills, no average");
        // A 1.5 bp maker fee takes 1.5 bp off; a 0.3 bp rebate adds 0.3.
        assert!(close(m(200_000.0, 30.0).net_bps(0.000_15).unwrap(), 0.0));
        assert!(close(m(200_000.0, 30.0).net_pnl(-0.000_03), 36.0));
        assert_eq!(Markout::default().net_bps(0.000_15), None);
    }

    #[test]
    fn side_balanced_bps_weights_the_two_sides_equally() {
        let m = |notional, pnl| Markout {
            fills: 1,
            notional,
            pnl,
        };
        // Bids: +3 bps on 1,000,000. Asks: -1 bps on 100,000.
        let (bid, ask) = (m(1_000_000.0, 300.0), m(100_000.0, -10.0));
        let both = m(1_100_000.0, 290.0);
        let arm = Arm {
            markouts: vec![both, bid],
            by_side: [vec![bid, bid], vec![ask, Markout::default()]],
            ..Arm::default()
        };
        // Pooled, the larger bid side dominates: 290 / 1,100,000.
        assert!(close(arm.markouts[0].bps().unwrap(), 2.636_363_636_363_636));
        // Balanced: (3 - 1) / 2.
        assert!(close(arm.side_balanced_bps(0).unwrap(), 1.0));
        assert_eq!(arm.side_balanced_bps(1), None, "no ask fills at horizon 1");
    }

    /// Every markout of a five-block stream, worked by hand. Prices have
    /// one decimal and sizes five, so `Px(1000)` is 100.0 and `Sz(100_000)`
    /// is one coin. The mid after each block:
    ///
    /// | block | time | what happens | best bid | best ask | mid |
    /// |---|---|---|---|---|---|
    /// | 0 | 0 s | bid 100.0, asks 100.8, 101.0 and 102.0 rest | 100.0 | 100.8 | 100.4 |
    /// | 1 | 1 s | a sell takes 0.4 of the bid at 100.0 | 100.0 | 100.8 | 100.4 |
    /// | 2 | 2 s | the ask at 100.8 cancels, a buy takes all of 101.0 | 100.0 | 102.0 | 101.0 |
    /// | 3 | 3 s | a bid rests at 101.0 | 101.0 | 102.0 | 101.5 |
    /// | 4 | 12 s | an ask rests at 101.5 | 101.0 | 101.5 | 101.25 |
    #[test]
    #[allow(clippy::too_many_lines)]
    fn markouts_match_a_hand_computed_stream() {
        let scale = Scale::perp(5);
        let fill = |seq, ts, oid, side, px, before, after| {
            let k = EventKind::Fill {
                before: Sz(before),
                after: Sz(after),
            };
            ev(seq, ts, oid, side, px, k, Class::Taker)
        };
        let gone = |seq, ts, oid, side, px, reason, class| {
            ev(seq, ts, oid, side, px, EventKind::Remove { reason }, class)
        };
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Ask, 1010, 100_000),
            add(2, 0, 4, Side::Ask, 1020, 100_000),
            add(3, 0, 7, Side::Ask, 1008, 50_000),
            fill(4, S, 1, Side::Bid, 1000, 100_000, 60_000),
            gone(
                5,
                2 * S,
                7,
                Side::Ask,
                1008,
                RemoveReason::Cancel,
                Class::Cancel,
            ),
            fill(6, 2 * S, 2, Side::Ask, 1010, 100_000, 0),
            gone(
                7,
                2 * S,
                2,
                Side::Ask,
                1010,
                RemoveReason::Fill,
                Class::Taker,
            ),
            add(8, 3 * S, 5, Side::Bid, 1010, 100_000),
            add(9, 12 * S, 6, Side::Ask, 1015, 100_000),
        ];
        let r =
            cancels_before_takers(Book::default(), &events, scale, &DEFAULT_HORIZONS_NS).unwrap();
        assert_eq!((r.blocks, r.batches, r.anomalies), (5, 5, 0));
        assert_eq!((r.cancels, r.cancels_with_takers), (1, 1));
        assert_eq!(r.horizons_ns, DEFAULT_HORIZONS_NS);
        assert_eq!(r.window_ns, (0, 12 * S));
        assert!(close(r.mid_first_last.0, 100.4) && close(r.mid_first_last.1, 101.25));

        // Fills that happened. A: bid, 0.4 at 100.0 (notional 40), block 1.
        // B: ask, 1.0 at 101.0 (notional 101), block 2.
        let b = &r.baseline;
        assert_eq!((b.orders, b.fills), (2, 2));
        assert!(close(b.size, 1.4) && close(b.notional, 141.0));
        // (fills with a mid, notional, profit) per horizon.
        let got = |m: &[Markout]| -> Vec<(u64, f64, f64)> {
            m.iter().map(|m| (m.fills, m.notional, m.pnl)).collect()
        };
        let same = |got: &[(u64, f64, f64)], want: &[(u64, f64, f64)]| {
            got.len() == want.len()
                && got
                    .iter()
                    .zip(want)
                    .all(|(g, w)| g.0 == w.0 && close(g.1, w.1) && close(g.2, w.2))
        };
        // A, a bid, earns mid - 100.0 per coin on 0.4 coins:
        //   block end (mid 100.4): 0.4 * 0.4 = 0.16
        //   1 s later, first block at or after 2 s (mid 101.0): 0.4 * 1.0 = 0.4
        //   10 s later, first block at or after 11 s (mid 101.25): 0.4 * 1.25 = 0.5
        //   60 s later: past the data, not counted.
        let bids = [
            (1, 40.0, 0.16),
            (1, 40.0, 0.4),
            (1, 40.0, 0.5),
            (0, 0.0, 0.0),
        ];
        // B, an ask, earns 101.0 - mid per coin on 1 coin:
        //   block end (mid 101.0): 0
        //   1 s later, first block at or after 3 s (mid 101.5): -0.5
        //   10 s later, the block at exactly 12 s (mid 101.25): -0.25
        let asks = [
            (1, 101.0, 0.0),
            (1, 101.0, -0.5),
            (1, 101.0, -0.25),
            (0, 0.0, 0.0),
        ];
        let all = [
            (2, 141.0, 0.16),
            (2, 141.0, -0.1),
            (2, 141.0, 0.25),
            (0, 0.0, 0.0),
        ];
        assert!(same(&got(&b.by_side[0]), &bids), "{:?}", b.by_side[0]);
        assert!(same(&got(&b.by_side[1]), &asks), "{:?}", b.by_side[1]);
        assert!(same(&got(&b.markouts), &all), "{:?}", b.markouts);
        // At 1 s: pooled -0.1 / 141 = -7.09 bps. By side: +0.4 / 40 = +100
        // bps and -0.5 / 101 = -49.50 bps, so balanced +25.25 bps.
        assert!(close(b.markouts[1].bps().unwrap(), -0.1 / 141.0 * 1e4));
        let balanced = f64::midpoint(100.0, -0.5 / 101.0 * 1e4);
        assert!(close(b.side_balanced_bps(1).unwrap(), balanced));
        assert!((balanced - 25.2475).abs() < 1e-4);
        assert_eq!(b.markouts[3].bps(), None);
        assert_eq!(b.side_balanced_bps(3), None);

        // The canceled ask: 0.5 at 100.8 (notional 50.4). Without priority
        // the buy that pays 101.0 in its block takes it first. It earns
        // 100.8 - mid per coin on 0.5 coins:
        //   block end (mid 101.0): 0.5 * -0.2 = -0.1
        //   1 s later (mid 101.5): 0.5 * -0.7 = -0.35
        //   10 s later (mid 101.25): 0.5 * -0.45 = -0.225
        let twin = [
            (1, 50.4, -0.1),
            (1, 50.4, -0.35),
            (1, 50.4, -0.225),
            (0, 0.0, 0.0),
        ];
        for a in [&r.after_all, &r.after_all_joint] {
            assert_eq!((a.orders, a.fills), (1, 1));
            assert!(close(a.size, 0.5) && close(a.notional, 50.4));
            assert!(same(&got(&a.markouts), &twin), "{:?}", a.markouts);
            assert!(same(&got(&a.by_side[1]), &twin));
            assert!(same(&got(&a.by_side[0]), &[(0, 0.0, 0.0); 4]));
            assert!(close(a.markouts[1].bps().unwrap(), -0.35 / 50.4 * 1e4));
            assert_eq!(a.side_balanced_bps(1), None, "no bid fills");
        }
    }

    /// The random arm keeps the twin on the book for a drawn number of the
    /// batch's taker events, from none of them to all of them.
    #[test]
    fn the_random_arm_cancels_after_a_drawn_number_of_takers() {
        let scale = Scale::perp(5);
        // Three sells of 0.1 coin each walk through the bid at 99.0. The
        // canceled bid rests at 100.0, so each sell trades through it.
        let run = |oid: u64| {
            let sell = |seq, before: u64| {
                let k = EventKind::Fill {
                    before: Sz(before),
                    after: Sz(before - 10_000),
                };
                ev(seq, 10, 1, Side::Bid, 990, k, Class::Taker)
            };
            let events = [
                add(0, 0, 1, Side::Bid, 990, 100_000),
                add(1, 0, oid, Side::Bid, 1000, 100_000),
                add(2, 0, 2, Side::Ask, 1010, 100_000),
                ev(
                    3,
                    10,
                    oid,
                    Side::Bid,
                    1000,
                    EventKind::Remove {
                        reason: RemoveReason::Cancel,
                    },
                    Class::Cancel,
                ),
                sell(4, 100_000),
                sell(5, 90_000),
                sell(6, 80_000),
            ];
            let r = cancels_before_takers(Book::default(), &events, scale, &[0]).unwrap();
            assert_eq!(r.after_all.fills, 3, "after all takers: every sell");
            r.random.fills
        };
        // The draw is `mix(oid) % 4`: the takers the cancel runs after.
        let mut seen = [false; 4];
        for oid in 100..200 {
            let draw = mix(oid) % 4;
            assert_eq!(run(oid), draw, "oid {oid}");
            seen[usize::try_from(draw).unwrap()] = true;
        }
        assert_eq!(seen, [true; 4], "every draw from 0 to 3 occurs");
    }

    /// A user cancel of the resting order `oid`.
    fn cancel(seq: u64, ts: u64, oid: u64, side: Side, px: i64) -> Event {
        let k = EventKind::Remove {
            reason: RemoveReason::Cancel,
        };
        ev(seq, ts, oid, side, px, k, Class::Cancel)
    }

    /// A taker trades `before - after` lots against the resting order `oid`.
    fn trade(seq: u64, ts: u64, oid: u64, side: Side, px: i64, before: u64, after: u64) -> Event {
        let k = EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        };
        ev(seq, ts, oid, side, px, k, Class::Taker)
    }

    fn study(events: &[Event], horizons_ns: &[u64]) -> Report {
        cancels_before_takers(Book::default(), events, Scale::perp(5), horizons_ns).unwrap()
    }

    /// The random arm draws from the finalizer of splitmix64. That
    /// generator is a counter that steps by 0x9e3779b97f4a7c15, put through
    /// `mix`; its first three outputs for seed 0 are published with it.
    #[test]
    fn mix_gives_the_published_splitmix64_outputs() {
        const STEP: u64 = 0x9e37_79b9_7f4a_7c15;
        let out: Vec<u64> = (1..=3).map(|i| mix(STEP.wrapping_mul(i))).collect();
        let want = [
            0xe220_a839_7b1d_cdaf,
            0x6e78_9e6a_a1b9_65f4,
            0x06c4_5d18_8009_454f,
        ];
        assert_eq!(out, want);
        assert_eq!((mix(0), mix(1)), (0, 0x5692_161d_100b_05e5));
    }

    /// Two canceled orders that one taker would have traded through. Each
    /// alone would fill its whole 0.5 coins. Together they share the 0.6
    /// coins that traded, the better price first.
    #[test]
    fn twins_share_a_trade_best_price_first() {
        // The canceled orders rest at `pxs` (the older one first), the
        // taker trades 0.6 coins with an order at `traded`.
        let run = |side: Side, pxs: [i64; 2], traded: i64, far: (Side, i64)| {
            let events = [
                add(0, 0, 1, side, pxs[0], 50_000),
                add(1, 0, 2, side, pxs[1], 50_000),
                add(2, 0, 3, side, traded, 100_000),
                add(3, 0, 4, far.0, far.1, 100_000),
                cancel(4, 10, 1, side, pxs[0]),
                cancel(5, 10, 2, side, pxs[1]),
                trade(6, 10, 3, side, traded, 100_000, 40_000),
            ];
            let r = study(&events, &[0]);
            assert_eq!((r.cancels, r.cancels_with_takers, r.anomalies), (2, 2, 0));
            for a in [&r.after_all, &r.after_all_joint] {
                assert_eq!((a.orders, a.fills), (2, 2));
            }
            assert!(close(r.after_all.size, 1.0), "{}", r.after_all.size);
            let joint = r.after_all_joint;
            assert!(close(joint.size, 0.6), "{}", joint.size);
            joint.notional
        };
        let ask = (Side::Ask, 1010);
        // Both bids at 100.0: 0.6 coins at 100.0.
        let same_px = run(Side::Bid, [1000, 1000], 990, ask);
        assert!(close(same_px, 60.0), "{same_px}");
        // The older bid at 99.5, the newer at 100.0: the bid at 100.0 sells
        // its 0.5 coins first and the one at 99.5 gets the last 0.1.
        let bids = run(Side::Bid, [995, 1000], 990, ask);
        assert!(close(bids, 0.5 * 100.0 + 0.1 * 99.5), "{bids}");
        // Asks at 100.5 and 100.0, a buy that pays 101.0: the ask at 100.0
        // is first.
        let asks = run(Side::Ask, [1005, 1000], 1010, (Side::Bid, 990));
        assert!(close(asks, 0.5 * 100.0 + 0.1 * 100.5), "{asks}");
    }

    /// Two twins at 100.0 and 99.0 compete for two prints at 98.0 of 1
    /// coin each. The twin at 100.0 (1 coin) takes the first print; the
    /// twin at 99.0 (1 coin) must still be there for the second.
    #[test]
    fn joint_losing_claim_survives_for_the_next_print() {
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Bid, 990, 100_000),
            add(2, 0, 3, Side::Bid, 980, 300_000),
            add(3, 0, 4, Side::Ask, 1010, 100_000),
            cancel(4, 10, 1, Side::Bid, 1000),
            cancel(5, 10, 2, Side::Bid, 990),
            trade(6, 10, 3, Side::Bid, 980, 300_000, 200_000),
            trade(7, 10, 3, Side::Bid, 980, 200_000, 100_000),
        ];
        let r = study(&events, &[0]);
        assert!(close(r.baseline.size, 2.0), "{}", r.baseline.size);
        assert!(close(r.after_all.size, 2.0), "{}", r.after_all.size);
        let j = r.after_all_joint;
        assert!(close(j.size, 2.0), "joint size {}", j.size);
        assert!(close(j.notional, 199.0), "joint notional {}", j.notional);
        assert_eq!(j.orders, 2);
        assert_eq!(r.anomalies, 0);
    }

    /// The cancel half of a modify runs with the order that replaces it,
    /// and a scheduled cancel is run by the exchange at the head of the
    /// block. Neither is a cancel that the rule put ahead of the takers.
    #[test]
    fn only_a_cancel_in_the_cancel_phase_gets_a_twin() {
        let run = |class: Class| {
            let mut gone = cancel(3, 10, 1, Side::Bid, 1000);
            gone.class = class;
            let events = [
                add(0, 0, 1, Side::Bid, 1000, 100_000),
                add(1, 0, 2, Side::Bid, 990, 100_000),
                add(2, 0, 3, Side::Ask, 1010, 100_000),
                gone,
                trade(4, 10, 2, Side::Bid, 990, 100_000, 50_000),
            ];
            let r = study(&events, &[0]);
            (r.cancels, r.cancels_with_takers, r.after_all.fills)
        };
        assert_eq!(run(Class::Cancel), (1, 1, 1), "a user cancel");
        assert_eq!(run(Class::Lead), (0, 0, 0), "a scheduled cancel");
        assert_eq!(run(Class::Maker), (0, 0, 0), "modify to a post-only order");
        assert_eq!(run(Class::Taker), (0, 0, 0), "modify to a GTC or IOC order");
    }

    /// An order that a trade emptied has nothing left for a taker.
    #[test]
    fn a_cancel_of_an_emptied_order_is_not_counted() {
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Bid, 990, 100_000),
            add(2, 0, 3, Side::Ask, 1010, 100_000),
            trade(3, 10, 1, Side::Bid, 1000, 100_000, 0),
            cancel(4, 20, 1, Side::Bid, 1000),
            trade(5, 20, 2, Side::Bid, 990, 100_000, 50_000),
        ];
        let r = study(&events, &[0]);
        assert_eq!((r.cancels, r.cancels_with_takers), (0, 0));
        assert_eq!((r.after_all.fills, r.baseline.fills), (0, 2));
    }

    /// A cancel with no taker in its batch had nothing to run ahead of, and
    /// a twin does not outlive its batch.
    #[test]
    fn a_twin_lives_in_a_batch_with_takers_and_no_longer() {
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Bid, 1000, 100_000),
            add(2, 0, 3, Side::Bid, 990, 100_000),
            add(3, 0, 4, Side::Ask, 1010, 100_000),
            // Alone in its batch.
            cancel(4, 10, 1, Side::Bid, 1000),
            // With a sell of 0.2 coins at 99.0 in its batch, then a sell of
            // 0.3 coins in the next block.
            cancel(5, 20, 2, Side::Bid, 1000),
            trade(6, 20, 3, Side::Bid, 990, 100_000, 80_000),
            trade(7, 30, 3, Side::Bid, 990, 80_000, 50_000),
        ];
        let r = study(&events, &[0]);
        assert_eq!((r.cancels, r.cancels_with_takers), (2, 1));
        assert_eq!((r.after_all.orders, r.after_all.fills), (1, 1));
        assert!(close(r.after_all.size, 0.2), "{}", r.after_all.size);
    }

    /// A trade on an order behind the canceled one, while an order ahead of
    /// it keeps its size and no match-time cancel clears it, cannot happen
    /// under price-time priority.
    #[test]
    fn a_trade_behind_a_twin_with_size_still_ahead_is_an_anomaly() {
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000), // first in the queue
            add(1, 0, 2, Side::Bid, 1000, 100_000), // canceled
            add(2, 0, 3, Side::Bid, 1000, 100_000), // last in the queue
            add(3, 0, 4, Side::Ask, 1010, 100_000),
            cancel(4, 10, 2, Side::Bid, 1000),
            trade(5, 10, 3, Side::Bid, 1000, 100_000, 50_000),
        ];
        let r = study(&events, &[0]);
        assert_eq!(r.anomalies, 1);
        assert_eq!((r.cancels, r.cancels_with_takers), (1, 1));
        assert_eq!(r.after_all.fills, 0);
    }

    /// Minutes count from the first event, here at 30 s. The mid after each
    /// block that moves it:
    ///
    /// | time | what happens | best bid | best ask | mid |
    /// |---|---|---|---|---|
    /// | 30 s | bid 100.0, asks 100.8, 101.0 and 102.0 rest | 100.0 | 100.8 | 100.4 |
    /// | 85 s | a sell takes 0.4 of the bid at 100.0 | 100.0 | 100.8 | 100.4 |
    /// | 95 s | the ask at 100.8 cancels, a buy takes all of 101.0 | 100.0 | 102.0 | 101.0 |
    /// | 105 s | an ask rests at 101.5 | 100.0 | 101.5 | 100.75 |
    /// | 150 s | a sell takes 0.2 of the bid at 100.0 | 100.0 | 101.5 | 100.75 |
    #[test]
    fn fills_are_summed_in_the_minute_they_happen() {
        let mut events = vec![
            add(0, 30 * S, 1, Side::Bid, 1000, 100_000),
            add(0, 30 * S, 2, Side::Ask, 1010, 100_000),
            add(0, 30 * S, 3, Side::Ask, 1008, 50_000),
            add(0, 30 * S, 4, Side::Ask, 1020, 100_000),
        ];
        // The replay refuses a step of more than 10 s between blocks, so a
        // bid far from the market rests every 10 s in between.
        let quiet = |events: &mut Vec<Event>, from: u64, to: u64| {
            for t in (from..=to).step_by(10) {
                events.push(add(0, t * S, 100 + t, Side::Bid, 900, 100_000));
            }
        };
        quiet(&mut events, 40, 80);
        events.push(trade(0, 85 * S, 1, Side::Bid, 1000, 100_000, 60_000));
        events.push(cancel(0, 95 * S, 3, Side::Ask, 1008));
        events.push(trade(0, 95 * S, 2, Side::Ask, 1010, 100_000, 0));
        let filled = EventKind::Remove {
            reason: RemoveReason::Fill,
        };
        events.push(ev(0, 95 * S, 2, Side::Ask, 1010, filled, Class::Taker));
        events.push(add(0, 105 * S, 5, Side::Ask, 1015, 100_000));
        quiet(&mut events, 115, 145);
        events.push(trade(0, 150 * S, 1, Side::Bid, 1000, 60_000, 40_000));
        for (seq, e) in (0..).zip(&mut events) {
            e.seq = seq;
        }
        let r = study(&events, &[0, 10 * S]);
        assert_eq!(r.window_ns, (30 * S, 150 * S));
        let m = |fills, notional, pnl| Markout {
            fills,
            notional,
            pnl,
        };
        let none = || vec![Markout::default(); 2];
        let empty = || SpanArm {
            size: 0.0,
            by_side: [none(), none()],
            by_source: Default::default(),
        };
        let want = [
            // 85 s is 55 s after the first event. The bid's 0.4 coins at
            // 100.0 earn 0.4 * (100.4 - 100.0) at the end of the block and
            // 0.4 * (101.0 - 100.0) at the first block 10 s later (95 s).
            Span {
                joint: empty(),
                baseline: SpanArm {
                    size: 0.4,
                    by_side: [vec![m(1, 40.0, 0.16), m(1, 40.0, 0.4)], none()],
                    by_source: Default::default(),
                },
                ..Span::default()
            },
            // 95 s, 65 s after the first event. The ask at 101.0 sells 1
            // coin: 0 against the mid of 101.0, then 101.0 - 100.75 at the
            // block of 105 s. Without priority the canceled ask sells its
            // 0.5 coins at 100.8 first: 0.5 * (100.8 - 101.0), then
            // 0.5 * (100.8 - 100.75).
            Span {
                joint: SpanArm {
                    size: 0.5,
                    by_side: [none(), vec![m(1, 50.4, -0.1), m(1, 50.4, 0.025)]],
                    by_source: Default::default(),
                },
                baseline: SpanArm {
                    size: 1.0,
                    by_side: [none(), vec![m(1, 101.0, 0.0), m(1, 101.0, 0.25)]],
                    by_source: Default::default(),
                },
                ..Span::default()
            },
            // 150 s, the first instant of the third minute. The bid sells
            // 0.2 more: 0.2 * (100.75 - 100.0). The data ends before 10 s
            // pass.
            Span {
                joint: empty(),
                baseline: SpanArm {
                    size: 0.2,
                    by_side: [vec![m(1, 20.0, 0.15), m(0, 0.0, 0.0)], none()],
                    by_source: Default::default(),
                },
                ..Span::default()
            },
        ];
        assert_eq!(r.minutes.len(), 3);
        let same = |got: &SpanArm, want: &SpanArm| {
            close(got.size, want.size)
                && got
                    .by_side
                    .iter()
                    .flatten()
                    .zip(want.by_side.iter().flatten())
                    .all(|(g, w)| {
                        g.fills == w.fills && close(g.notional, w.notional) && close(g.pnl, w.pnl)
                    })
        };
        for (i, (got, want)) in r.minutes.iter().zip(&want).enumerate() {
            assert!(same(&got.joint, &want.joint), "minute {i}: {got:?}");
            assert!(same(&got.baseline, &want.baseline), "minute {i}: {got:?}");
            assert!(same(&got.joint_ioc, &want.joint), "minute {i}: {got:?}");
        }
        // The joint arm sold 0.5 of the 1.6 coins that traded. It has no
        // bid fill, so it has no side-balanced markout.
        let j = r.jackknife(1);
        assert_eq!(j.spans, 3);
        assert!(close(j.share.unwrap().value, 0.5 / 1.6));
        assert_eq!(j.markouts, [None, None]);
    }

    /// (notional, profit) of the fills on one side, per horizon.
    type Marks<'a> = &'a [(f64, f64)];

    fn span_arm(size: f64, bids: Marks, asks: Marks) -> SpanArm {
        let markouts = |fills: Marks| -> Vec<Markout> {
            fills
                .iter()
                .map(|&(notional, pnl)| Markout {
                    fills: u64::from(notional > 0.0),
                    notional,
                    pnl,
                })
                .collect()
        };
        SpanArm {
            size,
            by_side: [markouts(bids), markouts(asks)],
            by_source: Default::default(),
        }
    }

    /// A report whose joint arm and baseline are the sums of `minutes`.
    fn report_of(horizons: usize, minutes: Vec<Span>) -> Report {
        let mut total = Span::new(horizons);
        for m in &minutes {
            total.add(m);
        }
        let arm = |a: SpanArm| Arm {
            size: a.size,
            by_side: a.by_side,
            ..Arm::default()
        };
        Report {
            horizons_ns: vec![0; horizons],
            after_all_joint: arm(total.joint),
            baseline: arm(total.baseline),
            minutes,
            ..Report::default()
        }
    }

    /// One horizon, 100 of notional on every side: `(joint size, traded
    /// size)` and the profits of the joint arm's bids and asks and of the
    /// baseline's bids and asks.
    fn minute(sizes: (f64, f64), pnl: [f64; 4]) -> Span {
        let [jb, ja, bb, ba] = pnl.map(|p| [(100.0, p)]);
        Span {
            joint: span_arm(sizes.0, &jb, &ja),
            baseline: span_arm(sizes.1, &bb, &ba),
            joint_ioc: SpanArm::new(1),
            post_only: SpanArm::new(1),
        }
    }

    #[test]
    fn spans_sum_whole_minutes() {
        let r = report_of(
            1,
            vec![
                minute((1.0, 10.0), [1.0, 2.0, 3.0, 4.0]),
                minute((2.0, 20.0), [10.0, 20.0, 30.0, 40.0]),
                minute((4.0, 40.0), [100.0, 200.0, 300.0, 400.0]),
                minute((8.0, 80.0), [1000.0, 2000.0, 3000.0, 4000.0]),
                minute((16.0, 160.0), [5.0, 6.0, 7.0, 8.0]),
            ],
        );
        // Two fills and 200 of notional on every side of a two-minute span.
        let two = |sizes: (f64, f64), pnl: [f64; 4]| {
            let side = |p| {
                vec![Markout {
                    fills: 2,
                    notional: 200.0,
                    pnl: p,
                }]
            };
            Span {
                joint: SpanArm {
                    size: sizes.0,
                    by_side: [side(pnl[0]), side(pnl[1])],
                    by_source: Default::default(),
                },
                baseline: SpanArm {
                    size: sizes.1,
                    by_side: [side(pnl[2]), side(pnl[3])],
                    by_source: Default::default(),
                },
                joint_ioc: SpanArm::new(1),
                post_only: SpanArm::new(1),
            }
        };
        let want = [
            two((3.0, 30.0), [11.0, 22.0, 33.0, 44.0]),
            two((12.0, 120.0), [1100.0, 2200.0, 3300.0, 4400.0]),
            r.minutes[4].clone(),
        ];
        assert_eq!(r.spans(2), want);
        assert_eq!(r.spans(1), r.minutes);
        assert_eq!(r.spans(0), r.minutes, "zero counts as one");
        assert_eq!(r.spans(5).len(), 1);
        assert_eq!(r.spans(6), r.spans(5), "a span longer than the data");
    }

    /// 97.5% point of Student's t with two degrees of freedom.
    const T2: f64 = 4.302_653;

    fn is(e: Estimate, value: f64, se: f64, t: f64, leave_one_out: (f64, f64)) -> bool {
        close(e.value, value)
            && close(e.lo, value - t * se)
            && close(e.hi, value + t * se)
            && close(e.leave_one_out.0, leave_one_out.0)
            && close(e.leave_one_out.1, leave_one_out.1)
    }

    /// Three spans, worked by hand. With equal weights in every span each
    /// statistic is the mean of its three per-span values, and the
    /// jackknife's standard error is the usual one of a mean: the square
    /// root of the sample variance over three.
    #[test]
    fn the_jackknife_matches_a_hand_computed_example() {
        let r = report_of(
            1,
            vec![
                minute((1.0, 10.0), [1.0, 1.0, 4.0, 0.0]),
                minute((2.0, 10.0), [2.0, 0.0, 0.0, 2.0]),
                minute((6.0, 10.0), [3.0, 5.0, 2.0, 0.0]),
            ],
        );
        let j = r.jackknife(1);
        assert_eq!(j.spans, 3);
        // Shares 0.1, 0.2 and 0.6: 9 of 30 coins. Without the first span
        // 8 of 20, without the second 7 of 20, without the third 3 of 20.
        // Variance (0.2^2 + 0.1^2 + 0.3^2) / 2 = 0.07.
        let se = (0.07_f64 / 3.0).sqrt();
        let share = j.share.unwrap();
        assert!(is(share, 0.3, se, T2, (0.15, 0.4)), "{share:?}");
        let m = j.markouts[0].unwrap();
        // Joint arm: each side has 100 of notional per span, so a span's
        // markout is (bid profit + ask profit) / 2 in percent: 100, 100
        // and 400 bps. Mean 200, variance (100^2 + 100^2 + 200^2) / 2.
        let se = (30_000.0_f64 / 3.0).sqrt();
        assert!(is(m.joint, 200.0, se, T2, (100.0, 250.0)), "{m:?}");
        // Fills that happened: 200, 100 and 100 bps. Mean 133.33, variance
        // (66.67^2 + 33.33^2 + 33.33^2) / 2 = 3,333.33.
        let se = (10_000.0_f64 / 9.0).sqrt();
        assert!(is(m.baseline, 400.0 / 3.0, se, T2, (100.0, 150.0)), "{m:?}");
        // Gap: -100, 0 and 300 bps. Mean 66.67, variance 43,333.33.
        let se = (130_000.0_f64 / 9.0).sqrt();
        assert!(is(m.gap, 200.0 / 3.0, se, T2, (-50.0, 150.0)), "{m:?}");
    }

    /// The statistics are ratios of sums, so a span counts by its weight.
    /// Two spans: the value with one left out is the other span alone.
    #[test]
    fn the_jackknife_weighs_spans_by_their_sums() {
        let r = report_of(
            1,
            vec![
                minute((1.0, 10.0), [1.0, 1.0, 4.0, 4.0]),
                minute((6.0, 20.0), [3.0, 5.0, 1.0, 2.0]),
            ],
        );
        let j = r.jackknife(1);
        // One degree of freedom: t is 12.706205. With two values the
        // standard error is half their distance.
        let t1 = 12.706_205;
        let share = j.share.unwrap();
        assert!(is(share, 7.0 / 30.0, 0.1, t1, (0.1, 0.3)), "{share:?}");
        // In bps: joint 100 and 400 (250 together), baseline 400 and 150
        // (275 together), gap -300 and +250.
        let m = j.markouts[0].unwrap();
        assert!(is(m.joint, 250.0, 150.0, t1, (100.0, 400.0)), "{m:?}");
        assert!(is(m.baseline, 275.0, 125.0, t1, (150.0, 400.0)), "{m:?}");
        assert!(is(m.gap, -25.0, 275.0, t1, (-300.0, 250.0)), "{m:?}");
    }

    #[test]
    fn spans_that_are_all_alike_give_an_interval_of_no_width() {
        let r = report_of(1, vec![minute((3.0, 12.0), [1.0, 3.0, 2.0, -1.0]); 6]);
        let j = r.jackknife(2);
        assert_eq!(j.spans, 3);
        let flat = |e: Estimate, value: f64| is(e, value, 0.0, T2, (value, value));
        assert!(flat(j.share.unwrap(), 0.25), "{:?}", j.share);
        // Joint: bids 100 bps, asks 300 bps. Baseline: bids 200, asks -100.
        let m = j.markouts[0].unwrap();
        assert!(flat(m.joint, 200.0) && flat(m.baseline, 50.0) && flat(m.gap, 150.0));
    }

    /// Each horizon gets its own interval.
    #[test]
    fn the_jackknife_keeps_horizons_apart() {
        // The second horizon has every profit of the first with its sign
        // turned.
        let span = |sizes: (f64, f64), pnl: [f64; 4]| {
            let [jb, ja, bb, ba] = pnl.map(|p| [(100.0, p), (100.0, -p)]);
            Span {
                joint: span_arm(sizes.0, &jb, &ja),
                baseline: span_arm(sizes.1, &bb, &ba),
                ..Span::default()
            }
        };
        let r = report_of(
            2,
            vec![
                span((1.0, 10.0), [1.0, 1.0, 4.0, 0.0]),
                span((2.0, 10.0), [2.0, 0.0, 0.0, 2.0]),
                span((6.0, 10.0), [3.0, 5.0, 2.0, 0.0]),
            ],
        );
        let j = r.jackknife(1);
        let (first, second) = (j.markouts[0].unwrap(), j.markouts[1].unwrap());
        let mirrored = |a: Estimate, b: Estimate| {
            close(a.value, -b.value)
                && close(a.lo, -b.hi)
                && close(a.hi, -b.lo)
                && close(a.leave_one_out.0, -b.leave_one_out.1)
                && close(a.leave_one_out.1, -b.leave_one_out.0)
        };
        assert!(close(first.joint.value, 200.0) && close(first.gap.value, 200.0 / 3.0));
        assert!(mirrored(first.joint, second.joint), "{second:?}");
        assert!(mirrored(first.baseline, second.baseline), "{second:?}");
        assert!(mirrored(first.gap, second.gap), "{second:?}");
    }

    #[test]
    fn no_interval_without_two_spans() {
        let r = report_of(
            1,
            (0..5)
                .map(|i| minute((f64::from(i), 10.0), [1.0, 2.0, 3.0, 4.0]))
                .collect(),
        );
        // Five minutes in spans of two: three spans, the last one short.
        let j = r.jackknife(2);
        assert!(j.spans == 3 && j.share.is_some() && j.markouts[0].is_some());
        let j = r.jackknife(5);
        assert!(j.spans == 1 && j.share.is_none() && j.markouts == [None]);
        assert_eq!(r.jackknife(0), r.jackknife(1), "zero counts as one");
        assert_eq!(r.jackknife(1).spans, 5);
        let empty = Report::default().jackknife(1);
        assert!(empty.spans == 0 && empty.share.is_none() && empty.markouts.is_empty());
    }

    /// A statistic needs its data outside every single span.
    #[test]
    fn a_statistic_that_one_span_carries_alone_has_no_interval() {
        let spans = || {
            vec![
                minute((1.0, 10.0), [1.0, 1.0, 1.0, 1.0]),
                minute((2.0, 10.0), [2.0, 1.0, 1.0, 1.0]),
                minute((3.0, 10.0), [3.0, 1.0, 1.0, 1.0]),
            ]
        };
        let j = report_of(1, spans()).jackknife(1);
        assert!(j.share.is_some() && j.markouts[0].is_some(), "{j:?}");
        // Only the first span has a bid fill in the joint arm: without it
        // the joint arm has no side-balanced markout, and so no gap.
        let mut one_sided = spans();
        for m in &mut one_sided[1..] {
            m.joint.by_side[0] = vec![Markout::default()];
        }
        let j = report_of(1, one_sided).jackknife(1);
        assert!(j.share.is_some() && j.markouts[0].is_none(), "{j:?}");
        // Only the first span traded: without it there is no share.
        let mut quiet = spans();
        for m in &mut quiet[1..] {
            m.baseline.size = 0.0;
        }
        let j = report_of(1, quiet).jackknife(1);
        assert!(j.share.is_none() && j.markouts[0].is_some(), "{j:?}");
    }

    /// Against the published table of Student's t, two-sided 95%.
    #[test]
    fn t975_matches_the_published_table() {
        let table = [
            (1, 12.706),
            (2, 4.303),
            (5, 2.571),
            (11, 2.201),
            (29, 2.045),
            (30, 2.042),
            (40, 2.021),
            (60, 2.000),
            (120, 1.980),
        ];
        for (df, want) in table {
            assert!((t975(df) - want).abs() < 5e-4, "{df}: {}", t975(df));
        }
        // The stored coefficients are the expansion's, at the normal point.
        let z = NORMAL_975;
        let want = [
            (z.powi(3) + z) / 4.0,
            (5.0 * z.powi(5) + 16.0 * z.powi(3) + 3.0 * z) / 96.0,
            (3.0 * z.powi(7) + 19.0 * z.powi(5) + 17.0 * z.powi(3) - 15.0 * z) / 384.0,
        ];
        for (got, want) in CORNISH_FISHER.iter().zip(want) {
            assert!((got - want).abs() < 1e-12, "{got} {want}");
        }
        // Past the table the expansion takes over without a step, and it
        // falls toward the normal point, 1.959964.
        assert!((t975(31) - 2.039_513).abs() < 2e-6, "{}", t975(31));
        assert!((t975(59) - 2.000_995).abs() < 2e-6, "{}", t975(59));
        assert!((t975(1000) - 1.962_339).abs() < 2e-6, "{}", t975(1000));
        assert!((t975(100_000_000) - 1.959_964).abs() < 2e-6);
        assert!((1..200).all(|df| t975(df) > t975(df + 1)));
    }
}
