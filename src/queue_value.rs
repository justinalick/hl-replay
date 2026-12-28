//! What a place in the queue is worth (ROADMAP.md M14,
//! `docs/queue-value-plan.md`).
//!
//! At fixed instants, every order resting at the best bid and the best ask
//! gets a **twin**: a hypothetical order of one lot placed directly in
//! front of it ([`Queue::in_place_of`]), plus one twin at the back of the
//! level ([`Queue::join_back`]). A twin is held, never canceled, and fills
//! only by the queue model of DESIGN.md section 7. The run records, for
//! each twin, its place, when it filled, and the mid at each horizon, so
//! fill probability and the value of holding each place can be summed
//! afterwards.

use crate::book::Book;
use crate::event::{Event, Side};
use crate::num::{Px, Sz};
use crate::price_index::PriceIndex;
use crate::replay::{Block, Observer, Replay, ReplayConfig, ReplayError};
use crate::sim::{Queue, event_sizes};
use std::collections::VecDeque;

/// Settings of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Time the instants are counted from, in ns (the start of the hour).
    pub start_ns: u64,
    /// Time between instants.
    pub every_ns: u64,
    /// Last instant, counted from `start_ns`, inclusive.
    pub last_ns: u64,
    /// Horizons after each instant, ascending.
    pub horizons_ns: Vec<u64>,
}

impl Config {
    /// The plan's settings for an hour starting at `start_ns`: an instant
    /// every 10 s from 0 to 3,520 s, horizons 1, 10 and 60 s.
    pub fn plan(start_ns: u64) -> Self {
        Self {
            start_ns,
            every_ns: 10_000_000_000,
            last_ns: 3_520_000_000_000,
            horizons_ns: vec![1_000_000_000, 10_000_000_000, 60_000_000_000],
        }
    }
}

/// The first replay block at or after a scheduled horizon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    /// Offset in nanoseconds from [`Config::start_ns`].
    pub marked_ns: u64,
    /// Zero-based coin-active replay index ([`Block::index`]).
    pub marked_block: u64,
    /// Whether both sides of the book had a best price at this block's close.
    pub has_mid: bool,
}

/// Timing of one scheduled sample, including samples with no resting orders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    /// Scheduled offset in nanoseconds from [`Config::start_ns`].
    pub instant_ns: u64,
    /// Offset from the same start to the first block at or after the instant.
    pub placed_ns: u64,
    /// Zero-based coin-active replay index ([`Block::index`]).
    pub placed_block: u64,
    /// Number of twins placed at this instant, counting both sides.
    pub twins: usize,
    /// One mark per [`Config::horizons_ns`] entry. `None` means the data
    /// ended before the horizon, even if no twin was placed.
    pub marks: Vec<Option<Mark>>,
}

/// One twin and what happened to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Twin {
    /// Instant, counted from [`Config::start_ns`].
    pub instant_ns: u64,
    /// Side.
    pub side: Side,
    /// Price (the best price on its side at the instant).
    pub px: Px,
    /// Historical size in front of the twin at the instant.
    pub ahead: Sz,
    /// Size of the level at the instant.
    pub total: Sz,
    /// True for the twin at the back of the level.
    pub back: bool,
    /// Time of the fill, counted from [`Config::start_ns`]; `None` if it had
    /// not filled when the last horizon closed.
    pub fill_ns: Option<u64>,
    /// Mid after the first block at or past the instant plus each horizon,
    /// in price units; `None` with an empty side, or past the data.
    pub mids: Vec<Option<f64>>,
    /// Queue anomalies of the twin (zero under strict FIFO).
    pub anomalies: u64,
}

impl Twin {
    /// Place in the queue: size ahead over the level's size, 0 at the front.
    #[allow(clippy::cast_precision_loss)]
    pub fn share(&self) -> f64 {
        if self.total.0 == 0 {
            return 0.0;
        }
        self.ahead.0 as f64 / self.total.0 as f64
    }

    /// Whether the twin filled by horizon `h` (an index into
    /// [`Config::horizons_ns`]).
    pub fn filled_by(&self, cfg: &Config, h: usize) -> bool {
        self.fill_ns
            .is_some_and(|f| f <= self.instant_ns + cfg.horizons_ns[h])
    }

    /// Value of holding the twin to horizon `h`, in bps against the mid:
    /// zero unless it filled by then. `None` without a mid.
    #[allow(clippy::cast_precision_loss)]
    pub fn value_bps(&self, cfg: &Config, h: usize) -> Option<f64> {
        let mid = self.mids[h]?;
        if !self.filled_by(cfg, h) {
            return Some(0.0);
        }
        let px = self.px.0 as f64;
        let edge = match self.side {
            Side::Bid => mid - px,
            Side::Ask => px - mid,
        };
        Some(1e4 * edge / px)
    }
}

#[allow(clippy::cast_precision_loss)]
fn mid(book: &Book) -> Option<f64> {
    Some(f64::midpoint(
        book.best_bid()?.0 as f64,
        book.best_ask()?.0 as f64,
    ))
}

struct Schedule<'a> {
    placements: &'a mut Vec<Placement>,
    /// For each horizon, the first placement still awaiting its mark.
    next: Vec<usize>,
}

impl Schedule<'_> {
    fn close(&mut self, horizons: &[u64], mark: Mark) {
        // Placement times are ordered, so each pair is marked exactly once.
        for (h, cursor) in self.next.iter_mut().enumerate() {
            while let Some(p) = self.placements.get_mut(*cursor) {
                if p.instant_ns + horizons[h] > mark.marked_ns {
                    break;
                }
                p.marks[h] = Some(mark);
                *cursor += 1;
            }
        }
    }
}

struct State<'c> {
    cfg: &'c Config,
    schedule: Option<Schedule<'c>>,
    twins: Vec<Twin>,
    // Queue i corresponds to twins[open + i]. Expiration is FIFO.
    live: VecDeque<Queue>,
    by_price: PriceIndex<usize>,
    next_mark: Vec<usize>,
    filled: Vec<usize>,
    owing: Vec<usize>,
    /// Index of the first twin whose last mid is not yet recorded.
    open: usize,
    next_instant: Option<u64>,
    block_ts: u64,
}

impl Observer for State<'_> {
    fn on_event(&mut self, book: &Book, e: &Event) {
        if self.live.is_empty() {
            return;
        }
        let (traded, left) = event_sizes(book, e);
        self.by_price.reached(e, traded, |out| {
            let q = &mut self.live[out - self.open];
            let owed = q.owed();
            if q.on_flow(e, traded, left, None) > 0 {
                // Each twin is one lot. Keep its price marks running, but
                // retire it from event dispatch when this block ends.
                self.filled.push(out);
                self.twins[out].fill_ns = e.ts_ns.checked_sub(self.cfg.start_ns);
            } else if owed.0 == 0 && q.owed().0 > 0 {
                self.owing.push(out);
            }
        });
    }

    fn on_block_end(&mut self, book: &Book, block: &Block) {
        // Only an outstanding claim can change at block end.
        for out in self.owing.drain(..) {
            self.live[out - self.open].end_block();
        }
        for out in self.filled.drain(..) {
            let t = &self.twins[out];
            self.by_price.remove(t.side, t.px, out);
        }
        // Replay earlier blocks to build the starting book, but never
        // sample them as though they were at instant zero.
        let Some(elapsed) = block.ts_ns.checked_sub(self.cfg.start_ns) else {
            return;
        };
        self.block_ts = elapsed;
        while let Some(instant) = self.next_instant {
            if instant > self.cfg.last_ns || instant > self.block_ts {
                break;
            }
            let before = self.twins.len();
            self.place(book, instant);
            if let Some(schedule) = &mut self.schedule {
                schedule.placements.push(Placement {
                    instant_ns: instant,
                    placed_ns: elapsed,
                    placed_block: block.index,
                    twins: self.twins.len() - before,
                    marks: vec![None; self.cfg.horizons_ns.len()],
                });
            }
            self.next_instant = instant.checked_add(self.cfg.every_ns);
        }
        // After placing: a block that comes more than a horizon after an
        // instant is that horizon's block too.
        let price = mid(book);
        if let Some(schedule) = &mut self.schedule {
            schedule.close(
                &self.cfg.horizons_ns,
                Mark {
                    marked_ns: elapsed,
                    marked_block: block.index,
                    has_mid: price.is_some(),
                },
            );
        }
        self.mark(price);
    }
}

impl State<'_> {
    /// Record the mid for every horizon this block closes, and stop
    /// following twins whose last horizon has closed.
    fn mark(&mut self, mid: Option<f64>) {
        let hs = &self.cfg.horizons_ns;
        // Instants are sorted, so each horizon closes a prefix. Multiple
        // horizons can close on the same block, including at placement.
        for (&dt, cursor) in hs.iter().zip(&mut self.next_mark) {
            while let Some(t) = self.twins.get_mut(*cursor) {
                if self.block_ts < t.instant_ns + dt {
                    break;
                }
                t.mids.push(mid);
                *cursor += 1;
            }
        }
        while self.open < self.next_mark[hs.len() - 1] {
            let t = &mut self.twins[self.open];
            if t.fill_ns.is_none() {
                self.by_price.remove(t.side, t.px, self.open);
            }
            t.anomalies = self
                .live
                .pop_front()
                .expect("one queue per twin")
                .anomalies();
            self.open += 1;
        }
    }

    fn place(&mut self, book: &Book, instant: u64) {
        for side in [Side::Bid, Side::Ask] {
            let best = match side {
                Side::Bid => book.best_bid(),
                Side::Ask => book.best_ask(),
            };
            let Some(px) = best else { continue };
            let level = book.level_orders(side, px);
            let total = Sz(level.iter().map(|o| o.1.0).sum());
            let mut ahead = 0;
            for &(oid, sz) in &level {
                if sz.0 > 0 {
                    let (_, q) = Queue::in_place_of(book, oid, Sz(1)).expect("resting");
                    self.add(instant, side, px, Sz(ahead), total, false, q);
                }
                ahead += sz.0;
            }
            let q = Queue::join_back(book, side, px, Sz(1));
            self.add(instant, side, px, total, total, true, q);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        instant: u64,
        side: Side,
        px: Px,
        ahead: Sz,
        total: Sz,
        back: bool,
        q: Queue,
    ) {
        self.by_price.insert(side, px, self.twins.len());
        self.live.push_back(q);
        self.twins.push(Twin {
            instant_ns: instant,
            side,
            px,
            ahead,
            total,
            back,
            fill_ns: None,
            mids: Vec::with_capacity(self.cfg.horizons_ns.len()),
            anomalies: 0,
        });
    }
}

/// Run the twins over a replay of `events` from `book`.
///
/// Twins still open when the data ends keep the mids they have; a twin
/// whose horizon was not reached has `None` at that index.
///
/// # Errors
///
/// Rejects zero cadence, empty or non-increasing horizons and timestamps
/// outside the nanosecond range. Otherwise returns the first replay error;
/// reconcile the data first.
pub fn run(book: Book, events: &[Event], cfg: &Config) -> Result<Vec<Twin>, ReplayError> {
    run_inner(book, events, cfg, None)
}

/// Run as in [`run`], recording each reached instant once in schedule order.
///
/// A gap may put several instants on the same block. Horizons still count
/// from the scheduled instant, even if they close on the placement block.
/// The schedule includes empty books and omits instants beyond the data.
///
/// # Errors
///
/// Returns the same schedule and replay errors as [`run`].
pub fn run_with_schedule(
    book: Book,
    events: &[Event],
    cfg: &Config,
) -> Result<(Vec<Twin>, Vec<Placement>), ReplayError> {
    let mut schedule = Vec::new();
    let twins = run_inner(book, events, cfg, Some(&mut schedule))?;
    Ok((twins, schedule))
}

fn run_inner(
    book: Book,
    events: &[Event],
    cfg: &Config,
    schedule: Option<&mut Vec<Placement>>,
) -> Result<Vec<Twin>, ReplayError> {
    if cfg.every_ns == 0 {
        return Err(ReplayError::InvalidSchedule("zero sampling interval"));
    }
    let Some(&last) = cfg.horizons_ns.last() else {
        return Err(ReplayError::InvalidSchedule("missing horizons"));
    };
    if cfg.horizons_ns.windows(2).any(|w| w[0] >= w[1]) {
        return Err(ReplayError::InvalidSchedule("horizons must increase"));
    }
    let final_sample = cfg.last_ns - cfg.last_ns % cfg.every_ns;
    cfg.start_ns
        .checked_add(final_sample)
        .and_then(|t| t.checked_add(last))
        .ok_or(ReplayError::InvalidSchedule("timestamp overflow"))?;
    let mut replay = Replay::new(book, events, ReplayConfig::default());
    let mut st = State {
        cfg,
        schedule: schedule.map(|placements| Schedule {
            placements,
            next: vec![0; cfg.horizons_ns.len()],
        }),
        twins: Vec::new(),
        live: VecDeque::new(),
        by_price: PriceIndex::default(),
        filled: Vec::new(),
        owing: Vec::new(),
        next_mark: vec![0; cfg.horizons_ns.len()],
        open: 0,
        next_instant: Some(0),
        block_ts: 0,
    };
    while let Some(b) = replay.step_observed(&mut st) {
        b?;
    }
    for (t, q) in st.twins[st.open..].iter_mut().zip(&st.live) {
        t.anomalies = q.anomalies();
    }
    for t in &mut st.twins {
        t.mids.resize(cfg.horizons_ns.len(), None);
    }
    Ok(st.twins)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_are_validated_even_without_events() {
        let mut cfg = Config::plan(0);
        let check = |cfg: &Config| run(Book::default(), &[], cfg);
        cfg.every_ns = 0;
        assert!(check(&cfg).is_err());
        cfg.every_ns = 10;
        for horizons in [vec![], vec![2, 1], vec![1, 1]] {
            cfg.horizons_ns = horizons;
            assert!(check(&cfg).is_err());
        }
        cfg.last_ns = 19;
        cfg.start_ns = u64::MAX - 12;
        cfg.horizons_ns = vec![0, 2];
        assert!(check(&cfg).is_ok());
        cfg.horizons_ns.push(3);
        assert!(check(&cfg).is_err());
    }
}
