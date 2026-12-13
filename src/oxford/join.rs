//! Join book diffs to order statuses and build the seed (DESIGN.md section 5).
//!
//! Diffs carry no time and no removal reason; statuses carry both. Each diff
//! takes the `ts` of its matching status:
//!
//! - `new`: the `triggered` status for trigger orders, else the `open` status.
//! - `remove`: the first terminal status (reason Fill or Cancel).
//! - `update`: a partial `filled` status with the same remaining size, else
//!   the previous event's `ts` (partial fills mostly have no status record).
//!   An update is a trade ([`EventKind::Fill`]) unless a live order rests at
//!   a better price on the same side, in which case it cannot have traded
//!   and becomes [`EventKind::Resize`] (reduce-only orders clipped to the
//!   position, for example).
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
}

/// Output of [`join`].
#[derive(Clone, Debug, Default)]
pub struct Joined {
    /// Orders resting before the first event, in (creation time, oid) order.
    pub seeds: Vec<SeedOrder>,
    /// Timestamped book events, in diff-stream order.
    pub events: Vec<Event>,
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

/// Join diffs to statuses. Both slices must be for one coin.
pub fn join(diffs: &[RawDiff], statuses: &[StatusRecord], scale: Scale) -> Joined {
    let StatusIndex {
        entry,
        terminal,
        first,
        partial,
    } = StatusIndex::new(statuses);
    let mut out = Joined::default();
    let mut seen_new: HashSet<u64> = HashSet::new();
    let mut seeded: HashSet<u64> = HashSet::new();
    let mut prev_ts: Option<u64> = None;

    for (i, d) in diffs.iter().enumerate() {
        let seq = i as u64;
        let (ts, kind) = match d.kind {
            DiffKind::New { sz } => {
                seen_new.insert(d.oid);
                let ts = entry.get(&d.oid).map(|r| r.ts);
                if ts.is_none() {
                    out.issues
                        .push(JoinIssue::NewWithoutStatus { seq, oid: d.oid });
                }
                (
                    ts,
                    EventKind::Add {
                        sz,
                        insert_before: None,
                    },
                )
            }
            DiffKind::Update { orig, new } => {
                let ts = partial_ts(&partial, d.oid, new, scale);
                (
                    ts,
                    EventKind::Fill {
                        before: orig,
                        after: new,
                    },
                )
            }
            DiffKind::Remove => {
                if let Some(r) = terminal.get(&d.oid) {
                    let reason = if r.status_id == status_id::FILLED {
                        RemoveReason::Fill
                    } else {
                        RemoveReason::Cancel(r.status_id)
                    };
                    (Some(r.ts), EventKind::Remove { reason })
                } else {
                    out.issues
                        .push(JoinIssue::RemoveWithoutStatus { seq, oid: d.oid });
                    (
                        None,
                        EventKind::Remove {
                            reason: RemoveReason::Unknown,
                        },
                    )
                }
            }
        };

        if !seen_new.contains(&d.oid) && seeded.insert(d.oid) {
            out.seeds.push(seed_for(
                d,
                terminal.get(&d.oid).copied(),
                first.get(&d.oid).copied(),
                scale,
                &mut out.issues,
            ));
        }

        let ts = match (ts, prev_ts) {
            (Some(t), Some(p)) if t < p => {
                out.issues.push(JoinIssue::TimeReversal {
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
        prev_ts = Some(ts);
        let class = class_of(kind, entry.get(&d.oid).copied());
        out.events.push(Event {
            class,
            ts_ns: ts,
            block: None,
            seq,
            oid: d.oid,
            side: d.side,
            px: d.px,
            kind,
        });
    }

    out.seeds
        .sort_by_key(|s| (s.created_ns.unwrap_or(0), s.oid));
    mark_resizes(&mut out);
    out
}

/// Turn size cuts that cannot be trades into [`EventKind::Resize`].
///
/// A resting order trades only when no live order rests at a better price
/// on its side. Orders removed in the same `ts` by a taker-phase cancel
/// (reduce-only, self-trade, margin) do not count as live: the matching
/// engine skips them, but the diff stream lists their removal after the
/// fills. A book error stops the pass; reconciliation reports it.
fn mark_resizes(out: &mut Joined) {
    let skipped: HashMap<u64, u64> = out
        .events
        .iter()
        .filter(|e| {
            e.class == Class::Taker
                && matches!(
                    e.kind,
                    EventKind::Remove {
                        reason: RemoveReason::Cancel(_)
                    }
                )
        })
        .map(|e| (e.oid, e.ts_ns))
        .collect();
    let Ok(mut book) = out.seeded_book() else {
        return;
    };
    for e in &mut out.events {
        if let EventKind::Fill { before, after } = e.kind {
            let blocked = book
                .levels_best_first(e.side)
                .take_while(|&(px, _)| px != e.px)
                .filter(|(_, l)| l.total > 0)
                .any(|(px, _)| {
                    book.level_orders(e.side, px)
                        .iter()
                        .any(|&(o, s)| s.0 > 0 && skipped.get(&o) != Some(&e.ts_ns))
                });
            if blocked {
                e.kind = EventKind::Resize { before, after };
            }
        }
        if book.apply(e).is_err() {
            return;
        }
    }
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
