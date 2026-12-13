//! Join book diffs to order statuses and trades, and build the seed
//! (DESIGN.md section 5).
//!
//! Diffs carry no time and no removal reason. Statuses carry both for
//! orders, and trades carry the time of every fill. Each diff takes its `ts`
//! from the matching record:
//!
//! - `new`: the `triggered` status for trigger orders, else the `open` status.
//! - `remove`: the first terminal status (reason Fill or Cancel).
//! - `update`: the next trade in the trade file, when that trade names this
//!   order, price and size. The update is then a trade ([`EventKind::Fill`])
//!   and takes the trade's block time. Fills and trades are in the same
//!   order, so a single cursor walks the trade file. An update that the next
//!   trade does not match is a size cut that is not a trade
//!   ([`EventKind::Resize`], a reduce-only order clipped to the position,
//!   for example) and takes the previous event's `ts`.
//!
//! Each event also gets its in-batch [`Class`]: ALO adds are makers, user
//! and scheduled cancels are cancels, and everything else (GTC adds, trigger
//! activations, fills, fill removals, system cancels) belongs to the taker
//! phase that caused it.
//!
//! Orders touched before their `new` were resting before the data starts.
//! They become seed orders, ordered by (creation time, oid).

use std::collections::{HashMap, HashSet};

use super::diff::{DiffKind, RawDiff};
use super::status::{StatusRecord, status_id, tif_id};
use super::trade::Trade;
use crate::book::{Book, BookError};
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Scale, Sz};

/// An order resting before the first event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeedOrder {
    /// Order id.
    pub oid: u64,
    /// Side.
    pub side: Side,
    /// Price.
    pub px: Px,
    /// Size at the start of the data.
    pub sz: Sz,
    /// True when the size is an upper bound (order removed by a fill with no
    /// earlier partial-fill diff, so only `origSz` is known).
    pub sz_uncertain: bool,
    /// Creation time in ns (`ts - timestampDiff`), if a status exists.
    pub created_ns: Option<u64>,
}

/// A diff that could not be joined cleanly. Reconciliation reports these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinIssue {
    /// A `new` with no `open` or `triggered` status.
    NewWithoutStatus {
        /// Diff index.
        seq: u64,
        /// Order id.
        oid: u64,
    },
    /// A `remove` with no terminal status.
    RemoveWithoutStatus {
        /// Diff index.
        seq: u64,
        /// Order id.
        oid: u64,
    },
    /// Joined time went backwards.
    TimeReversal {
        /// Diff index.
        seq: u64,
        /// Order id.
        oid: u64,
        /// Previous event time.
        prev_ts: u64,
        /// This event's joined time.
        ts: u64,
    },
    /// An Oxford fixed-point value did not fit the coin's scale.
    Number {
        /// Order id.
        oid: u64,
        /// Message.
        msg: String,
    },
    /// A fill whose trade time differs from the time of the order's own
    /// `filled` status for the same remaining size.
    FillTimeMismatch {
        /// Diff index.
        seq: u64,
        /// Order id.
        oid: u64,
        /// Block time of the trade.
        trade_ts: u64,
        /// Time of the `filled` status.
        status_ts: u64,
    },
    /// The diffs ended with trades left over: the first trade that no
    /// `update` diff matched, in trade-file order.
    TradeWithoutFill {
        /// Index of the trade in the trade slice.
        index: usize,
        /// Oid of the resting order the trade names.
        oid: u64,
        /// Trades from `index` to the end of the slice.
        left: usize,
    },
}

/// Output of [`join`].
#[derive(Clone, Debug, Default)]
pub struct Joined {
    /// Orders resting before the first event, in (creation time, oid) order.
    pub seeds: Vec<SeedOrder>,
    /// Timestamped book events, in diff-stream order.
    pub events: Vec<Event>,
    /// The trades behind the fills: the k-th [`EventKind::Fill`] in `events`
    /// is `trades[k]`.
    pub trades: Vec<Trade>,
    /// Problems found while joining.
    pub issues: Vec<JoinIssue>,
}

/// Statuses indexed by oid for the join.
struct StatusIndex<'a> {
    entry: HashMap<u64, &'a StatusRecord>,
    terminal: HashMap<u64, &'a StatusRecord>,
    first: HashMap<u64, &'a StatusRecord>,
    partial: HashMap<(u64, u32), u64>,
}

impl<'a> StatusIndex<'a> {
    fn new(statuses: &'a [StatusRecord]) -> Self {
        let mut ix = Self {
            entry: HashMap::new(),
            terminal: HashMap::new(),
            first: HashMap::new(),
            partial: HashMap::new(),
        };
        for r in statuses {
            ix.first.entry(r.oid).or_insert(r);
            match r.status_id {
                status_id::TRIGGERED => {
                    ix.entry.insert(r.oid, r);
                }
                status_id::OPEN => {
                    ix.entry.entry(r.oid).or_insert(r);
                }
                status_id::FILLED if !r.is_terminal() => {
                    ix.partial.entry((r.oid, r.sz)).or_insert(r.ts);
                }
                _ => {}
            }
            if r.is_terminal() {
                ix.terminal.entry(r.oid).or_insert(r);
            }
        }
        ix
    }
}

impl Joined {
    /// A book holding the seed orders, with capacity for every order and
    /// price level in the input so the replay never reallocates.
    ///
    /// # Errors
    ///
    /// Returns [`BookError`] if two seeds share an oid.
    pub fn seeded_book(&self) -> Result<Book, BookError> {
        let mut levels: HashSet<(bool, Px)> = HashSet::new();
        let mut orders = self.seeds.len();
        for s in &self.seeds {
            levels.insert((s.side == Side::Bid, s.px));
        }
        for e in &self.events {
            if matches!(e.kind, EventKind::Add { .. }) {
                orders += 1;
                levels.insert((e.side == Side::Bid, e.px));
            }
        }
        let mut book = Book::with_capacity(orders, levels.len());
        for s in &self.seeds {
            book.add(s.oid, s.side, s.px, s.sz, None)?;
        }
        Ok(book)
    }
}

/// Join diffs to statuses and trades. All three slices must be for one coin
/// and cover the same time window.
pub fn join(
    diffs: &[RawDiff],
    statuses: &[StatusRecord],
    trades: &[Trade],
    scale: Scale,
) -> Joined {
    let mut j = Joiner {
        ix: StatusIndex::new(statuses),
        trades,
        scale,
        next_trade: 0,
        seen_new: HashSet::new(),
        seeded: HashSet::new(),
        prev_ts: None,
        out: Joined::default(),
    };
    for (i, d) in diffs.iter().enumerate() {
        let seq = i as u64;
        let (ts, kind) = j.date(seq, d);
        j.seed(d);
        j.push(seq, d, ts, kind);
    }
    j.finish()
}

/// Working state of one [`join`] call.
struct Joiner<'a> {
    ix: StatusIndex<'a>,
    trades: &'a [Trade],
    scale: Scale,
    /// Index of the first trade no fill has claimed yet.
    next_trade: usize,
    seen_new: HashSet<u64>,
    seeded: HashSet<u64>,
    prev_ts: Option<u64>,
    out: Joined,
}

impl Joiner<'_> {
    /// The joined time of one diff, if a record gives one, and its kind.
    fn date(&mut self, seq: u64, d: &RawDiff) -> (Option<u64>, EventKind) {
        match d.kind {
            DiffKind::New { sz } => {
                self.seen_new.insert(d.oid);
                let ts = self.ix.entry.get(&d.oid).map(|r| r.ts);
                if ts.is_none() {
                    self.out
                        .issues
                        .push(JoinIssue::NewWithoutStatus { seq, oid: d.oid });
                }
                let insert_before = None;
                (ts, EventKind::Add { sz, insert_before })
            }
            DiffKind::Update { orig, new } => {
                let (before, after) = (orig, new);
                if let Some(ts) = self.fill_time(seq, d, orig, new) {
                    (Some(ts), EventKind::Fill { before, after })
                } else {
                    (None, EventKind::Resize { before, after })
                }
            }
            DiffKind::Remove => {
                if let Some(r) = self.ix.terminal.get(&d.oid) {
                    let reason = if r.status_id == status_id::FILLED {
                        RemoveReason::Fill
                    } else {
                        RemoveReason::Cancel(r.status_id)
                    };
                    (Some(r.ts), EventKind::Remove { reason })
                } else {
                    self.out
                        .issues
                        .push(JoinIssue::RemoveWithoutStatus { seq, oid: d.oid });
                    let reason = RemoveReason::Unknown;
                    (None, EventKind::Remove { reason })
                }
            }
        }
    }

    /// If the next unclaimed trade is the trade behind this `update` diff,
    /// claim it and return its block time.
    fn fill_time(&mut self, seq: u64, d: &RawDiff, orig: Sz, new: Sz) -> Option<u64> {
        let t = self.trades.get(self.next_trade)?;
        if !is_fill_of(t, d, orig, new) {
            return None;
        }
        self.next_trade += 1;
        // The order's own `filled` status, when it has one for this remaining
        // size, must agree with the trade.
        let status_ts = if new.0 == 0 {
            self.ix
                .terminal
                .get(&d.oid)
                .filter(|r| r.status_id == status_id::FILLED)
                .map(|r| r.ts)
        } else {
            partial_ts(&self.ix.partial, d.oid, new, self.scale)
        };
        if let Some(status_ts) = status_ts.filter(|&s| s != t.ts_ns) {
            self.out.issues.push(JoinIssue::FillTimeMismatch {
                seq,
                oid: d.oid,
                trade_ts: t.ts_ns,
                status_ts,
            });
        }
        Some(t.ts_ns)
    }

    /// Record `d`'s order as a seed if the data touches it before its `new`.
    fn seed(&mut self, d: &RawDiff) {
        if !self.seen_new.contains(&d.oid) && self.seeded.insert(d.oid) {
            let seed = seed_for(
                d,
                self.ix.terminal.get(&d.oid).copied(),
                self.ix.first.get(&d.oid).copied(),
                self.scale,
                &mut self.out.issues,
            );
            self.out.seeds.push(seed);
        }
    }

    /// Append the event for `d`. A diff with no time of its own takes the
    /// previous event's.
    fn push(&mut self, seq: u64, d: &RawDiff, ts: Option<u64>, kind: EventKind) {
        let ts = match (ts, self.prev_ts) {
            (Some(t), Some(p)) if t < p => {
                self.out.issues.push(JoinIssue::TimeReversal {
                    seq,
                    oid: d.oid,
                    prev_ts: p,
                    ts: t,
                });
                t
            }
            (Some(t), _) => t,
            (None, Some(p)) => p,
            (None, None) => 0,
        };
        self.prev_ts = Some(ts);
        self.out.events.push(Event {
            class: class_of(kind, self.ix.entry.get(&d.oid).copied()),
            ts_ns: ts,
            block: None,
            seq,
            oid: d.oid,
            side: d.side,
            px: d.px,
            kind,
        });
    }

    fn finish(mut self) -> Joined {
        if let Some(t) = self.trades.get(self.next_trade) {
            self.out.issues.push(JoinIssue::TradeWithoutFill {
                index: self.next_trade,
                oid: t.maker_oid,
                left: self.trades.len() - self.next_trade,
            });
        }
        self.out.trades = self.trades[..self.next_trade].to_vec();
        self.out
            .seeds
            .sort_by_key(|s| (s.created_ns.unwrap_or(0), s.oid));
        self.out
    }
}

/// True when `t` is the trade behind the `update` diff `d`: same resting
/// order, side and price, and the trade's size is the size the diff removes.
fn is_fill_of(t: &Trade, d: &RawDiff, orig: Sz, new: Sz) -> bool {
    t.maker_oid == d.oid
        && t.maker_side == d.side
        && t.px == d.px
        && orig.0.checked_sub(new.0) == Some(t.sz.0)
}

/// In-batch class of a joined event (see the module docs).
fn class_of(kind: EventKind, entry: Option<&StatusRecord>) -> Class {
    match kind {
        EventKind::Add { .. } => match entry {
            Some(r) if r.tif_id == tif_id::ALO && !r.is_trigger => Class::Maker,
            _ => Class::Taker,
        },
        EventKind::Remove {
            reason: RemoveReason::Cancel(status_id::CANCELED | status_id::SCHEDULED_CANCEL),
        } => Class::Cancel,
        EventKind::Fill { .. } | EventKind::Resize { .. } | EventKind::Remove { .. } => {
            Class::Taker
        }
    }
}

fn partial_ts(partial: &HashMap<(u64, u32), u64>, oid: u64, new: Sz, scale: Scale) -> Option<u64> {
    // Partial-fill statuses are rare; scan the few candidate encodings of `new`.
    (0..8u32).find_map(|dec| {
        let sd = scale.sz_decimals;
        let mantissa = if dec >= sd {
            new.0.checked_mul(10u64.pow(dec - sd))?
        } else {
            let div = 10u64.pow(sd - dec);
            if new.0 % div != 0 {
                return None;
            }
            new.0 / div
        };
        let m = u32::try_from(mantissa).ok().filter(|m| *m <= 0x1FFF_FFFF)?;
        partial.get(&(oid, (dec << 29) | m)).copied()
    })
}

fn seed_for(
    d: &RawDiff,
    terminal: Option<&StatusRecord>,
    first: Option<&StatusRecord>,
    scale: Scale,
    issues: &mut Vec<JoinIssue>,
) -> SeedOrder {
    let mut num = |r: Result<Sz, crate::num::NumError>| {
        r.unwrap_or_else(|e| {
            issues.push(JoinIssue::Number {
                oid: d.oid,
                msg: e.to_string(),
            });
            Sz(0)
        })
    };
    let (sz, sz_uncertain) = match (d.kind, terminal) {
        (DiffKind::Update { orig, .. }, _) => (orig, false),
        (DiffKind::Remove, Some(t)) if t.status_id != status_id::FILLED => {
            (num(scale.oxford_sz(t.sz)), false)
        }
        (DiffKind::Remove, Some(t)) => (num(scale.oxford_sz(t.orig_sz)), true),
        _ => (Sz(0), true),
    };
    let created_ns = first.map(|r| {
        r.ts.saturating_sub(u64::from(r.timestamp_diff_ms) * 1_000_000)
    });
    SeedOrder {
        oid: d.oid,
        side: d.side,
        px: d.px,
        sz,
        sz_uncertain,
        created_ns,
    }
}
