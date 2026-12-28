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
//! A trade whose `dir` says it was no book trade, a netting between vaults
//! for example, and whose order no status knows, is left out and counted.
//!
//! Each event also gets the [`Class`] that says where its action runs
//! inside a batch:
//!
//! - An add is a maker if its order is post-only (ALO), else a taker (GTC
//!   orders and trigger activations).
//! - A fill is a lead event if the aggressor of its trade is a TWAP slice,
//!   else a taker.
//! - A scheduled cancel is a lead event. Any other cancel its owner asked
//!   for is a cancel.
//! - A modify is one action that cancels an order and places its
//!   replacement, and Hyperliquid sorts it by the new order. The data shows
//!   it as a user cancel directly followed, in the same block, by the new
//!   order of the same user on the same side: either its add, or, when the
//!   new order trades on arrival, its first fill. Such a cancel takes the
//!   class of that event.
//! - A side effect has no category of its own. The removal of a filled
//!   order has the class of the fill that emptied it. A cancel by the
//!   matching engine (margin, self-trade, reduce-only and the like) or a
//!   resize has the class of the event before it in the block, or is a
//!   lead event when it opens the block.
//!
//! Orders touched before their `new` were resting before the data starts.
//! They become seed orders, ordered by (creation time, oid).
//!
//! So the seed holds only the pre-window orders that some event inside the
//! window touches; an order that rested through the whole window untouched
//! never appears. The seed is chosen by the future: every seed order is
//! touched (filled, resized or cancelled) at least once in the window. A
//! strategy run on this seed sees a book and queues conditioned on later
//! events (see
//! [`Strategy`](crate::strategy::Strategy#look-ahead-in-oxford-seeds));
//! node checkpoints list every resting order and have no such selection.
//!
//! Where ALO priority fees exist (some add in the data names an
//! `insertBefore`), oid order is not always queue order: an order can have
//! paid to stand ahead of orders up to [`ALO_PRIORITY_WINDOW_NS`] older than
//! itself. Inside the window the diffs say so. For a seed they do not, and
//! the first trade that takes a seed while older ones still rest ahead of it
//! is the evidence that it paid. Such a seed is moved in front of them, but
//! only when the fee could have bought the place: the order is post-only and
//! every live order it passes is a seed placed at most 400 ms before it.
//! Anything else is left alone and fails reconciliation. A seed that paid
//! and is never taken out of turn keeps its oid place, unnoticed.
//!
//! Trigger orders that triggered in the same millisecond have no recorded
//! order either, and oid order is only a tie-break for them. The first trade
//! that takes one ahead of another settles it the same way, in any data.

use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use super::diff::{DiffKind, RawDiff};
use super::index::{OrderStatuses, StatusIndex};
use super::status::{StatusRecord, status_id, tif_id};
use super::trade::Trade;
use crate::book::{Book, BookError};
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Scale, Sz};
use crate::oidmap::{OidBuildHasher, OidSet};
use crate::sim::ALO_PRIORITY_WINDOW_NS;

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
    /// Creation time in ns (`ts - timestampDiff`), if a status exists. Only
    /// the millisecond is meaningful: `timestampDiff` is whole milliseconds.
    /// Seeds queue by oid, not by this time, unless triggered.
    pub created_ns: Option<u64>,
    /// A trigger order that triggered before the data. It joined its queue
    /// when it triggered, not when its oid was handed out, and
    /// `created_ns` is then that time.
    pub triggered: bool,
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
    /// The fill that empties an order, with a trade time that differs from
    /// the time of the order's `filled` status.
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
    /// User cancels that are the first half of a modify and carry the class
    /// of the order the modify placed.
    pub modifies: usize,
    /// Seeds moved ahead of others at their level because a trade took them
    /// first: places bought before the window with an ALO priority fee, and
    /// ties between orders that triggered together (see the module docs).
    pub seeds_moved_ahead: usize,
    /// Trades left out because they never touched the book (see the module
    /// docs).
    pub trades_off_book: usize,
    /// Problems found while joining.
    pub issues: Vec<JoinIssue>,
}

impl Joined {
    /// A book holding the seed orders, with room for the most orders that
    /// rest at once and for every price level in the input, so the replay
    /// never reallocates.
    ///
    /// The room for orders is the peak, not every order the input adds. An
    /// hour of BTC adds 2.5 million orders and never has more than about
    /// 8,000 resting. Sized for all of them, the order index outgrows the
    /// processor's cache and every lookup misses it (audit finding 6).
    ///
    /// # Errors
    ///
    /// Returns [`BookError`] if two seeds share an oid.
    pub fn seeded_book(&self) -> Result<Book, BookError> {
        let mut levels: FxHashSet<(bool, Px)> = FxHashSet::default();
        let mut live = self.seeds.len();
        let mut peak = live;
        for s in &self.seeds {
            levels.insert((s.side == Side::Bid, s.px));
        }
        for e in &self.events {
            match e.kind {
                EventKind::Add { .. } => {
                    live += 1;
                    peak = peak.max(live);
                    levels.insert((e.side == Side::Bid, e.px));
                }
                EventKind::Remove { .. } => live = live.saturating_sub(1),
                EventKind::Fill { .. } | EventKind::Resize { .. } => {}
            }
        }
        let mut book = Book::with_capacity(peak, levels.len());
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
    join_with(diffs, statuses, trades, scale, &Later::default())
}

/// What later windows say about the orders resting before a window: see
/// [`super::hours::older_orders`].
#[derive(Clone, Debug, Default)]
pub struct Later {
    /// Orders that only a later window touches.
    pub seeds: Vec<SeedOrder>,
    /// When an order was placed ([`SeedOrder::created_ns`]) and whether it
    /// was triggered, for orders whose first status is in a later window.
    pub placed: FxHashMap<u64, (u64, bool)>,
    /// The later events of all those orders, in time order.
    pub events: Vec<Event>,
    /// Those that are post-only.
    pub post_only: FxHashSet<u64>,
    /// True when some later add names an `insertBefore`.
    pub paid: bool,
}

/// [`join`], with what later windows know of the orders resting before the
/// data. The seeds, and their order, are those of one join over all the
/// windows.
pub fn join_with(
    diffs: &[RawDiff],
    statuses: &[StatusRecord],
    trades: &[Trade],
    scale: Scale,
    later: &Later,
) -> Joined {
    let ix = StatusIndex::new(statuses);
    // A transfer away from the book leaves no diff, and its order has no
    // status. One that has a status stays, and must have its fill.
    let on_book: Vec<Trade>;
    let transfer = |t: &Trade| t.off_book && ix.first(t.maker_oid).is_none();
    let count = trades.iter().filter(|t| transfer(t)).count();
    let trades = if count == 0 {
        trades
    } else {
        on_book = trades.iter().filter(|t| !transfer(t)).copied().collect();
        &on_book
    };
    let mut j = Joiner {
        ix,
        trades,
        scale,
        next_trade: 0,
        touched: OidSet::with_capacity_and_hasher(diffs.len() / 2, OidBuildHasher::default()),
        prev_ts: None,
        own: Vec::with_capacity(diffs.len()),
        user: Vec::with_capacity(diffs.len()),
        out: Joined::default(),
    };
    j.out.trades_off_book = count;
    j.out.events.reserve(diffs.len());
    for (i, d) in diffs.iter().enumerate() {
        let seq = i as u64;
        // One lookup per diff: the order's statuses serve every step.
        let st = j.ix.get(d.oid);
        let (ts, kind) = j.date(seq, d, &st);
        j.seed(d, &st);
        j.push(seq, d, ts, kind);
    }
    for s in &mut j.out.seeds {
        if let (None, Some(&(at, triggered))) = (s.created_ns, later.placed.get(&s.oid)) {
            (s.created_ns, s.triggered) = (Some(at), triggered);
        }
    }
    j.out.seeds.extend_from_slice(&later.seeds);
    j.finish(later)
}

/// Working state of one [`join`] call.
struct Joiner<'a> {
    ix: StatusIndex<'a>,
    trades: &'a [Trade],
    scale: Scale,
    /// Index of the first trade no fill has claimed yet.
    next_trade: usize,
    /// Orders some diff has touched.
    touched: OidSet,
    prev_ts: Option<u64>,
    /// Per event, its own class, or `None` for a side effect (see
    /// [`Self::classify`]).
    own: Vec<Option<Class>>,
    /// Per event, the user a modify is matched on: the owner of a canceled
    /// order, the placer of an added order that is not a trigger order, or
    /// the user whose order took a fill.
    user: Vec<Option<u32>>,
    out: Joined,
}

impl<'a> Joiner<'a> {
    /// The joined time of one diff, if a record gives one, and its kind.
    /// Also records the event's own class and modify user.
    fn date(&mut self, seq: u64, d: &RawDiff, st: &OrderStatuses<'a>) -> (Option<u64>, EventKind) {
        let (mut own, mut user) = (None, None);
        let dated = match d.kind {
            DiffKind::New { sz, insert_before } => {
                own = Some(match st.entry {
                    Some(r) if r.tif_id == tif_id::ALO && !r.is_trigger => Class::Maker,
                    _ => Class::Taker,
                });
                user = st.entry.filter(|r| !r.is_trigger).map(|r| r.user_id);
                let ts = st.entry.map(|r| r.ts);
                if ts.is_none() {
                    self.out
                        .issues
                        .push(JoinIssue::NewWithoutStatus { seq, oid: d.oid });
                }
                (ts, EventKind::Add { sz, insert_before })
            }
            DiffKind::Update { orig, new } => {
                let (before, after) = (orig, new);
                if let Some((ts, taker)) = self.fill_time(seq, d, st, orig, new) {
                    own = Some(if taker.taker_twap {
                        Class::Lead
                    } else {
                        Class::Taker
                    });
                    user = self.ix.first(taker.taker_oid).map(|r| r.user_id);
                    (Some(ts), EventKind::Fill { before, after })
                } else {
                    (None, EventKind::Resize { before, after })
                }
            }
            DiffKind::Remove => {
                if let Some(r) = st.terminal {
                    let reason = match r.status_id {
                        status_id::FILLED => RemoveReason::Fill,
                        status_id::CANCELED => RemoveReason::Cancel,
                        status_id::SCHEDULED_CANCEL => {
                            own = Some(Class::Lead);
                            RemoveReason::Cancel
                        }
                        other => RemoveReason::SystemCancel(other),
                    };
                    if r.status_id == status_id::CANCELED {
                        own = Some(Class::Cancel);
                        user = Some(r.user_id);
                    }
                    (Some(r.ts), EventKind::Remove { reason })
                } else {
                    self.out
                        .issues
                        .push(JoinIssue::RemoveWithoutStatus { seq, oid: d.oid });
                    let reason = RemoveReason::Unknown;
                    (None, EventKind::Remove { reason })
                }
            }
        };
        self.own.push(own);
        self.user.push(user);
        dated
    }

    /// If the next unclaimed trade is the trade behind this `update` diff,
    /// claim it and return its block time and the trade.
    fn fill_time(
        &mut self,
        seq: u64,
        d: &RawDiff,
        st: &OrderStatuses,
        orig: Sz,
        new: Sz,
    ) -> Option<(u64, &'a Trade)> {
        let t = self.trades.get(self.next_trade)?;
        if !is_fill_of(t, d, orig, new) {
            return None;
        }
        self.next_trade += 1;
        // A resting order has a `filled` status only for the fill that
        // empties it, and that status must agree with the trade. A fill
        // that leaves size has none: a `filled` status with size left is
        // the aggressor's own, for what it took on arrival.
        let status_ts = st
            .terminal
            .filter(|r| new.0 == 0 && r.status_id == status_id::FILLED)
            .map(|r| r.ts);
        if let Some(status_ts) = status_ts.filter(|&s| s != t.ts_ns) {
            self.out.issues.push(JoinIssue::FillTimeMismatch {
                seq,
                oid: d.oid,
                trade_ts: t.ts_ns,
                status_ts,
            });
        }
        Some((t.ts_ns, t))
    }

    /// Record `d`'s order as a seed if the data touches it before its `new`:
    /// if `d` is the order's first diff and not a `new`.
    fn seed(&mut self, d: &RawDiff, st: &OrderStatuses) {
        let first_touch = self.touched.insert(d.oid);
        if first_touch && !matches!(d.kind, DiffKind::New { .. }) {
            let seed = seed_for(d, st.terminal, st.first, self.scale, &mut self.out.issues);
            self.out.seeds.push(seed);
        }
    }

    /// Append the event for `d`. A diff with no time of its own takes the
    /// previous event's. The class is set in [`Self::classify`].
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
            class: Class::Taker,
            ts_ns: ts,
            block: None,
            seq,
            oid: d.oid,
            side: d.side,
            px: d.px,
            kind,
        });
    }

    /// Set the class of every event (see the module docs), in three passes:
    /// events with a category of their own, then modifies, then side
    /// effects.
    fn classify(&mut self) {
        let events = &mut self.out.events;
        // Pass 1 ran while joining: `own` and `user`.
        let (mut own, user) = (
            std::mem::take(&mut self.own),
            std::mem::take(&mut self.user),
        );
        // Pass 2. The cancel half of a modify takes the class of the new
        // order: its add, or its first fill when it trades on arrival.
        for i in 1..events.len() {
            let (cancel, next) = (events[i - 1], events[i]);
            if own[i - 1] != Some(Class::Cancel) || cancel.ts_ns != next.ts_ns {
                continue;
            }
            let owner = user[i - 1];
            let new_order_user = match next.kind {
                // A trigger order that activates is not a replacement
                // (its `user` is `None`).
                EventKind::Add { .. } if next.side == cancel.side => user[i],
                // The new order takes the other side's resting orders.
                EventKind::Fill { .. } if next.side != cancel.side => user[i],
                _ => None,
            };
            if owner.is_some() && owner == new_order_user {
                own[i - 1] = own[i];
                self.out.modifies += 1;
            }
        }
        // Pass 3. Side effects take the class of what caused them.
        let mut emptied_by: FxHashMap<u64, Class> = FxHashMap::default();
        let mut prev: Option<(u64, Class)> = None;
        for (e, own) in events.iter_mut().zip(own) {
            let inherited = match prev {
                Some((ts, class)) if ts == e.ts_ns => class,
                _ => Class::Lead,
            };
            e.class = match (own, e.kind) {
                (Some(class), EventKind::Fill { after, .. }) => {
                    if after.0 == 0 {
                        emptied_by.insert(e.oid, class);
                    }
                    class
                }
                (Some(class), _) => class,
                (
                    None,
                    EventKind::Remove {
                        reason: RemoveReason::Fill,
                    },
                ) => emptied_by.remove(&e.oid).unwrap_or(inherited),
                (None, _) => inherited,
            };
            prev = Some((e.ts_ns, e.class));
        }
    }

    fn finish(mut self, later: &Later) -> Joined {
        if let Some(t) = self.trades.get(self.next_trade) {
            self.out.issues.push(JoinIssue::TradeWithoutFill {
                index: self.next_trade,
                oid: t.maker_oid,
                left: self.trades.len() - self.next_trade,
            });
        }
        self.out.trades = self.trades[..self.next_trade].to_vec();
        // A size cut that is no trade takes the time of the event before it.
        // With none before it in the data, the event after it is closest.
        let events = &mut self.out.events;
        if let Some(k) = events.iter().position(|e| e.ts_ns > 0) {
            let ts_ns = events[k].ts_ns;
            events[..k].iter_mut().for_each(|e| e.ts_ns = ts_ns);
        }
        self.classify();
        queue_seeds(&mut self.out.seeds);
        self.move_seeds_ahead(later);
        self.out
    }

    /// Move seeds that a trade shows to stand ahead of others at their level,
    /// where the data leaves their order open (see the module docs).
    fn move_seeds_ahead(&mut self, later: &Later) {
        let paid = later.paid || self.out.events.iter().any(is_paid_add);
        let seeds = &self.out.seeds;
        // Tied trigger orders are next to each other (`queue_seeds`).
        if !paid && !seeds.windows(2).any(|w| triggered_together(&w[0], &w[1])) {
            return;
        }
        let index: FxHashMap<u64, usize> =
            seeds.iter().enumerate().map(|(i, s)| (s.oid, i)).collect();
        // Every level's seeds, front first, as indices into `seeds`.
        let mut levels: FxHashMap<(bool, Px), Vec<usize>> = FxHashMap::default();
        for (i, s) in seeds.iter().enumerate() {
            levels
                .entry((s.side == Side::Bid, s.px))
                .or_default()
                .push(i);
        }
        // When the matching engine canceled an order: trades of that block
        // pass it by.
        let skipped: FxHashMap<u64, u64> = self
            .out
            .events
            .iter()
            .chain(&later.events)
            .filter_map(|e| match e.kind {
                EventKind::Remove {
                    reason: RemoveReason::SystemCancel(_),
                } => Some((e.oid, e.ts_ns)),
                _ => None,
            })
            .collect();
        let mut gone = vec![false; seeds.len()];
        let mut moved = 0;
        for e in self.out.events.iter().chain(&later.events) {
            let Some(&i) = index.get(&e.oid) else {
                continue;
            };
            if let EventKind::Fill { .. } = e.kind {
                let level = levels
                    .get_mut(&(e.side == Side::Bid, e.px))
                    .filter(|l| l.contains(&i));
                if let Some(level) = level {
                    let live = |&&k: &&usize| {
                        k != i && !gone[k] && skipped.get(&seeds[k].oid) != Some(&e.ts_ns)
                    };
                    let at = level.iter().position(|&k| k == i).unwrap_or(0);
                    let passed: Vec<usize> = level[..at].iter().filter(live).copied().collect();
                    let may_pay =
                        paid && (self.is_post_only(e.oid) || later.post_only.contains(&e.oid));
                    let order_open = |&k: &usize| {
                        may_pay && fee_reaches(&seeds[k], &seeds[i])
                            || triggered_together(&seeds[k], &seeds[i])
                    };
                    if !passed.is_empty() && passed.iter().all(order_open) {
                        let front = level.iter().position(|k| *k == passed[0]).unwrap_or(0);
                        level[front..=at].rotate_right(1);
                        moved += 1;
                    }
                }
            }
            gone[i] |= match e.kind {
                EventKind::Remove { .. } => true,
                EventKind::Fill { after, .. } => after.0 == 0,
                _ => false,
            };
        }
        if moved == 0 {
            return;
        }
        // Each level keeps the slots it had; only who stands in them changes.
        let mut next: FxHashMap<(bool, Px), std::vec::IntoIter<usize>> = levels
            .into_iter()
            .map(|(k, v)| (k, v.into_iter()))
            .collect();
        let queued = seeds
            .iter()
            .filter_map(|s| next.get_mut(&(s.side == Side::Bid, s.px))?.next())
            .map(|i| seeds[i])
            .collect();
        self.out.seeds = queued;
        self.out.seeds_moved_ahead = moved;
    }

    fn is_post_only(&self, oid: u64) -> bool {
        self.ix.first(oid).is_some_and(is_post_only)
    }
}

/// Whether an order's first status in the data says it was post-only.
pub(super) fn is_post_only(first: &StatusRecord) -> bool {
    first.tif_id == tif_id::ALO && !first.is_trigger
}

/// Whether the event places an order that paid for its queue place.
pub(super) fn is_paid_add(e: &Event) -> bool {
    matches!(
        e.kind,
        EventKind::Add {
            insert_before: Some(_),
            ..
        }
    )
}

/// Whether an ALO priority fee could have put `later` in front of
/// `earlier`: placed after it, by at most the priority window. Creation
/// times are whole milliseconds, so one is allowed for rounding.
fn fee_reaches(earlier: &SeedOrder, later: &SeedOrder) -> bool {
    match (earlier.created_ns, later.created_ns) {
        (Some(a), Some(b)) => {
            earlier.oid < later.oid && b.saturating_sub(a) <= ALO_PRIORITY_WINDOW_NS + 1_000_000
        }
        _ => false,
    }
}

/// Whether two trigger orders triggered in the same millisecond.
fn triggered_together(a: &SeedOrder, b: &SeedOrder) -> bool {
    let ms = |s: &SeedOrder| s.created_ns.map(|ns| ns / 1_000_000);
    a.triggered && b.triggered && a.created_ns.is_some() && ms(a) == ms(b)
}

/// Put seeds in the order they joined their queues. Oids are handed out in
/// sequence (D5), so they give the order orders were placed in; creation
/// time would not, being whole milliseconds, and missing for a seed with no
/// status in the data. A triggered order joined when it triggered: it goes
/// after every order placed before that millisecond. Each plain seed is
/// dated by the latest creation time known up to its oid.
fn queue_seeds(seeds: &mut [SeedOrder]) {
    seeds.sort_by_key(|s| s.oid);
    let mut placed = 0;
    let mut key = FxHashMap::with_capacity_and_hasher(seeds.len(), FxBuildHasher);
    for s in seeds.iter() {
        let ms = s.created_ns.map_or(0, |ns| ns / 1_000_000);
        if s.triggered {
            key.insert(s.oid, (ms, true));
        } else {
            placed = placed.max(ms);
            key.insert(s.oid, (placed, false));
        }
    }
    seeds.sort_by_key(|s| (key[&s.oid], s.oid));
}

/// True when `t` is the trade behind the `update` diff `d`: same resting
/// order, side and price, and the trade's size is the size the diff removes.
fn is_fill_of(t: &Trade, d: &RawDiff, orig: Sz, new: Sz) -> bool {
    t.maker_oid == d.oid
        && t.maker_side == d.side
        && t.px == d.px
        && orig.0.checked_sub(new.0) == Some(t.sz.0)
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
        triggered: first.is_some_and(|r| r.triggered),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::{Case, PX, SZ, enc_sz};
    use super::*;
    use Class::{Cancel, Lead, Maker, Taker};

    const BID: Side = Side::Bid;
    const ASK: Side = Side::Ask;
    const REDUCE_ONLY_CANCELED: u8 = 7;
    const SELF_TRADE_CANCELED: u8 = 12;

    #[test]
    fn a_paid_add_goes_in_front_of_the_order_it_names() {
        let mut c = Case::default();
        c.add(10, 1, 1, BID, tif_id::ALO);
        c.add_paid(20, 2, 2, BID, 1);
        let j = c.join();
        let mut book = j.seeded_book().unwrap();
        for e in &j.events {
            book.apply(e).unwrap();
        }
        assert_eq!(book.level_orders(BID, Px(PX)), [(2, Sz(SZ)), (1, Sz(SZ))]);
    }

    /// Two seeds, 1 then 2, placed `gap_ms` apart. A trade takes 2 while 1
    /// rests, both are then canceled. `paid`: some later add names an
    /// `insertBefore`. Returns the seed order and the count of moves.
    fn seeds_after_a_trade_on_the_younger(gap_ms: u32, tif: u8, paid: bool) -> (Vec<u64>, usize) {
        let ms = 1_000_000;
        let ts = 10_000 * ms;
        let mut c = Case::default();
        c.seed(1, BID, PX, SZ);
        c.seed(2, BID, PX, SZ);
        c.taker(ts, 9, 50, 2);
        c.fill(ts, 2, 2, 50);
        for (i, oid) in [1, 2].into_iter().enumerate() {
            let at = ts + (1 + i as u64) * ms;
            c.remove(at, 1, oid, status_id::CANCELED);
            let r = c.status_mut(oid, status_id::CANCELED);
            r.tif_id = tif;
            // Order 1 was placed at 5,000 ms, order 2 `gap_ms` later.
            r.timestamp_diff_ms = if oid == 1 { 5_001 } else { 5_002 - gap_ms };
        }
        c.add(ts + 5 * ms, 3, 60, ASK, tif_id::ALO);
        if paid {
            c.add_paid(ts + 6 * ms, 3, 61, ASK, 60);
        }
        let j = c.join();
        assert!(j.issues.is_empty(), "{:?}", j.issues);
        (j.seeds.iter().map(|s| s.oid).collect(), j.seeds_moved_ahead)
    }

    #[test]
    fn a_seed_traded_out_of_turn_moves_only_where_a_fee_could_have_put_it() {
        let f = seeds_after_a_trade_on_the_younger;
        assert_eq!(f(0, tif_id::ALO, true), (vec![2, 1], 1));
        assert_eq!(f(401, tif_id::ALO, true), (vec![2, 1], 1)); // rounding
        // Placed too late to buy the place, not post-only, or data without
        // paid places: left for reconciliation to refuse.
        assert_eq!(f(402, tif_id::ALO, true), (vec![1, 2], 0));
        assert_eq!(f(0, tif_id::GTC, true), (vec![1, 2], 0));
        assert_eq!(f(0, tif_id::ALO, false), (vec![1, 2], 0));
    }

    /// BTC, 2026-07-22 15:03:39 UTC: two take-profit orders that triggered
    /// together filled in the reverse of their oid order.
    #[test]
    fn a_trade_settles_the_order_of_seeds_that_triggered_together() {
        let ms = 1_000_000;
        let ts = 10_000 * ms;
        let seeds = |second_diff_ms: u32| {
            let mut c = Case::default();
            c.seed(1, BID, PX, SZ);
            c.seed(2, BID, PX, SZ);
            c.taker(ts, 9, 50, 2);
            c.fill(ts, 2, 2, 50);
            for (oid, diff) in [(1, 5_000), (2, second_diff_ms)] {
                c.remove(ts + ms, 1, oid, status_id::CANCELED);
                let r = c.status_mut(oid, status_id::CANCELED);
                (r.triggered, r.tif_id, r.timestamp_diff_ms) = (true, tif_id::GTC, diff);
            }
            let j = c.join();
            let oids: Vec<u64> = j.seeds.iter().map(|s| s.oid).collect();
            (oids, j.seeds_moved_ahead)
        };
        assert_eq!(seeds(5_000), (vec![2, 1], 1));
        assert_eq!(seeds(4_999), (vec![1, 2], 0)); // triggered a millisecond later
    }

    /// Audit finding 6: up to 0.1.1 the book had room for every order the
    /// input ever adds, here 52.
    #[test]
    fn the_seeded_book_has_room_for_the_orders_that_rest_at_once() {
        let mut c = Case::default();
        // An ask from before the data, canceled last, and 50 bids, each
        // canceled before the next is placed.
        c.seed(100, ASK, PX + 10, SZ);
        for oid in 1..=50 {
            c.add(10 * oid, 1, oid, BID, tif_id::ALO);
            c.remove(10 * oid + 5, 1, oid, status_id::CANCELED);
        }
        c.remove(1000, 2, 100, status_id::CANCELED);
        // A last bid at the price the ask had: a level of its own.
        c.add_at(1010, 1, 51, BID, tif_id::ALO, (PX + 10, SZ));
        let j = c.join();
        assert_eq!((j.seeds.len(), j.events.len()), (1, 102));
        let mut book = j.seeded_book().unwrap();
        // Two orders rest at the peak: the ask and one bid. Three levels
        // exist over the run: the ask's, and a bid level at each price.
        assert_eq!((book.len(), book.order_capacity()), (1, 2));
        assert_eq!(book.level_capacity(), 3);
        for e in &j.events {
            book.apply(e).unwrap();
        }
        assert_eq!((book.len(), book.order_capacity()), (1, 2), "never grew");
        assert_eq!(book.level_capacity(), 3, "never grew");
    }

    /// A resting order has a `filled` status only for the fill that
    /// empties it. A fill that leaves size is dated by its trade alone and
    /// is not held against that later status. (A `filled` status with size
    /// left exists, but it is the aggressor's: on two full hours, all 6,344
    /// of them belong to the order that took a trade at that time.)
    #[test]
    fn only_the_fill_that_empties_an_order_is_checked_against_its_status() {
        let mut c = Case::default();
        c.add(10, 1, 1, BID, tif_id::ALO);
        c.taker(20, 2, 2, 2);
        c.fill(20, 1, 2, 2);
        c.taker(30, 2, 3, 3);
        c.fill(30, 1, 3, 3);
        c.remove(30, 1, 1, status_id::FILLED);
        c.status_mut(1, status_id::FILLED).sz = enc_sz(0);
        let j = c.join();
        assert!(j.issues.is_empty(), "{:?}", j.issues);
        let times: Vec<u64> = j.events.iter().map(|e| e.ts_ns).collect();
        assert_eq!(times, [10, 20, 30, 30]);
        // The status disagrees with the trade that empties the order.
        c.status_mut(1, status_id::FILLED).ts = 31;
        let issue = JoinIssue::FillTimeMismatch {
            seq: 2,
            oid: 1,
            trade_ts: 30,
            status_ts: 31,
        };
        assert_eq!(c.join().issues, [issue]);
    }

    /// Trades left over when the diffs run out are reported from the first
    /// one, with their number.
    #[test]
    fn trades_without_a_fill_are_counted() {
        let mut c = Case::default();
        c.add(10, 1, 1, BID, tif_id::ALO);
        c.taker(20, 2, 2, 2);
        c.fill(20, 1, 2, 2);
        let trade = c.trades[0];
        c.trades.extend([trade; 3]);
        let issue = JoinIssue::TradeWithoutFill {
            index: 1,
            oid: 1,
            left: 3,
        };
        assert_eq!(c.join().issues, [issue]);
    }

    /// LIT, 2026-07-22 20:04:20 UTC: "Net Child Vaults" moved a position
    /// between two vaults through orders that no other stream has.
    #[test]
    fn a_transfer_off_the_book_needs_no_fill() {
        let mut c = Case::default();
        c.add(10, 1, 1, BID, tif_id::ALO);
        c.taker(20, 2, 2, 2);
        c.fill(20, 1, 2, 2);
        let mut transfer = c.trades[0];
        (transfer.maker_oid, transfer.off_book) = (77, true);
        c.trades.insert(0, transfer);
        let j = c.join();
        assert!(j.issues.is_empty(), "{:?}", j.issues);
        assert_eq!((j.trades.len(), j.trades_off_book), (1, 1));
        // The same trade on an order the statuses know must have its fill.
        c.trades[0].maker_oid = 1;
        assert_eq!(c.join().issues.len(), 1);
    }

    /// An order from before the data that the data only removes. A
    /// cancel's status reports the size that was left. A `filled` status
    /// reports the original size only, an upper bound.
    #[test]
    fn a_seed_that_is_only_removed_takes_its_size_from_its_status() {
        let mut c = Case::default();
        c.seed(1, BID, PX, SZ);
        c.remove(10, 1, 1, status_id::CANCELED);
        c.status_mut(1, status_id::CANCELED).sz = enc_sz(SZ - 2);
        c.seed(2, ASK, PX + 10, SZ);
        c.remove(10, 2, 2, status_id::FILLED);
        c.status_mut(2, status_id::FILLED).sz = enc_sz(0);
        let j = c.join();
        assert!(j.issues.is_empty(), "{:?}", j.issues);
        let seeds: Vec<_> = j
            .seeds
            .iter()
            .map(|s| (s.oid, s.sz, s.sz_uncertain))
            .collect();
        assert_eq!(seeds, [(1, Sz(SZ - 2), false), (2, Sz(SZ), true)]);
    }

    /// Seeds queue in oid order. Two orders placed in the same millisecond
    /// have statuses at different sub-millisecond times, so
    /// `ts - timestampDiff` puts the later oid first by a fraction of a
    /// millisecond (BTC, 2025-12-02 05:00 UTC: oids 255261403078 and
    /// 255261403568, both 04:59:50.523). A seed with no status in the data
    /// has no creation time at all, and up to 0.1.2 went to the front of
    /// its level (BTC, 2025-12-11 19:00 UTC: oid 265613241396 ahead of
    /// 265361857698).
    #[test]
    fn seeds_queue_in_oid_order() {
        let mut c = Case::default();
        c.seed(1, BID, PX, SZ);
        c.seed(2, BID, PX, SZ);
        c.remove(1_764_651_605_071_944_368, 1, 1, status_id::CANCELED);
        c.status_mut(1, status_id::CANCELED).timestamp_diff_ms = 14_548;
        c.remove(1_764_651_613_331_013_418, 2, 2, status_id::CANCELED);
        c.status_mut(2, status_id::CANCELED).timestamp_diff_ms = 22_808;
        let j = c.join();
        let created: Vec<_> = j.seeds.iter().map(|s| (s.oid, s.created_ns)).collect();
        assert_eq!(
            created,
            [
                (1, Some(1_764_651_590_523_944_368)),
                (2, Some(1_764_651_590_523_013_418))
            ]
        );
        // A later order with no status in the data: only its fill shows.
        c.seed(3, BID, PX, SZ);
        c.taker(1_764_651_600_000_000_000, 2, 4, 1);
        c.fill(1_764_651_600_000_000_000, 3, 1, 4);
        let seeds: Vec<_> = c
            .join()
            .seeds
            .iter()
            .map(|s| (s.oid, s.created_ns))
            .collect();
        assert_eq!(seeds.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(seeds[2].1, None);
    }

    /// A trigger order resting from before the data joined its queue when
    /// it triggered, which its oid does not show (BTC, 2025-12-26 02:00
    /// UTC: a stop that triggered at 23:11 sat behind a GTC order placed at
    /// 22:41 with a later oid).
    #[test]
    fn a_triggered_seed_queues_by_the_time_it_triggered() {
        let mut c = Case::default();
        for oid in 1..=3 {
            c.seed(oid, BID, PX, SZ);
        }
        // Order 1 triggered at 3 s; order 2 was placed at 2 s, order 3 at 4 s.
        for (oid, ts, diff_ms) in [
            (1, 10_000_000_000, 7_000),
            (2, 10_000_000_000, 8_000),
            (3, 10_000_000_000, 6_000),
        ] {
            c.remove(ts, 1, oid, status_id::CANCELED);
            c.status_mut(oid, status_id::CANCELED).timestamp_diff_ms = diff_ms;
        }
        c.status_mut(1, status_id::CANCELED).triggered = true;
        let order: Vec<_> = c
            .join()
            .seeds
            .iter()
            .map(|s| (s.oid, s.triggered))
            .collect();
        assert_eq!(order, [(2, false), (1, true), (3, false)]);
    }

    #[test]
    fn an_add_is_a_maker_only_if_it_is_post_only() {
        let mut c = Case::default();
        c.add(10, 1, 1, BID, tif_id::ALO);
        c.add(10, 1, 2, BID, tif_id::GTC);
        c.activate(10, 1, 3, BID);
        assert_eq!(c.classes(10), [Maker, Taker, Taker]);
    }

    #[test]
    fn exchange_run_events_lead_the_block() {
        let mut c = Case::default();
        c.add(10, 1, 1, BID, tif_id::ALO);
        c.add(10, 2, 2, ASK, tif_id::ALO);
        // A scheduled cancel, then a TWAP slice that fills order 2 down to
        // zero, then an ordinary post-only order.
        c.remove(20, 1, 1, status_id::SCHEDULED_CANCEL);
        c.twap_fill(20, 2, 5, 90);
        c.remove(20, 2, 2, status_id::FILLED);
        c.add(20, 3, 3, BID, tif_id::ALO);
        assert_eq!(c.classes(20), [Lead, Lead, Lead, Maker]);
        assert_eq!(c.join().modifies, 0);
    }

    #[test]
    fn a_modify_takes_the_class_of_the_order_it_places() {
        let mut c = Case::default();
        for oid in 1..=3 {
            c.add(10, 1, oid, BID, tif_id::ALO);
        }
        c.add(10, 2, 4, ASK, tif_id::ALO);
        // Into a post-only order.
        c.remove(20, 1, 1, status_id::CANCELED);
        c.add(20, 1, 11, BID, tif_id::ALO);
        // Into a GTC order that rests.
        c.remove(30, 1, 2, status_id::CANCELED);
        c.add(30, 1, 12, BID, tif_id::GTC);
        // Into a buy order that trades on arrival against the ask.
        c.remove(40, 1, 3, status_id::CANCELED);
        c.taker(40, 1, 13, 1);
        c.fill(40, 4, 1, 13);
        assert_eq!(c.classes(20), [Maker, Maker]);
        assert_eq!(c.classes(30), [Taker, Taker]);
        assert_eq!(c.classes(40), [Taker, Taker]);
        assert_eq!(c.join().modifies, 3);
    }

    #[test]
    fn a_cancel_next_to_an_unrelated_order_is_a_cancel() {
        let mut c = Case::default();
        for oid in 1..=5 {
            c.add(10, 1, oid, BID, tif_id::ALO);
        }
        c.add(10, 2, 6, BID, tif_id::ALO);
        // Another user's order.
        c.remove(20, 1, 1, status_id::CANCELED);
        c.add(20, 2, 11, BID, tif_id::ALO);
        // The same user's order on the other side.
        c.remove(30, 1, 2, status_id::CANCELED);
        c.add(30, 1, 12, ASK, tif_id::ALO);
        // The same user's sell order trading against a bid: the new order
        // is on the other side of the canceled one.
        c.remove(40, 1, 3, status_id::CANCELED);
        c.taker(40, 1, 13, 1);
        c.fill(40, 6, 1, 13);
        // The same user's trigger order activating.
        c.remove(50, 1, 4, status_id::CANCELED);
        c.activate(50, 1, 14, BID);
        // The same user's order in the next block.
        c.remove(60, 1, 5, status_id::CANCELED);
        c.add(70, 1, 15, BID, tif_id::ALO);
        assert_eq!(c.classes(20), [Cancel, Maker]);
        assert_eq!(c.classes(30), [Cancel, Maker]);
        assert_eq!(c.classes(40), [Cancel, Taker]);
        assert_eq!(c.classes(50), [Cancel, Taker]);
        assert_eq!(c.classes(60), [Cancel]);
        assert_eq!(c.join().modifies, 0);
    }

    #[test]
    fn a_side_effect_runs_with_its_cause() {
        let mut c = Case::default();
        for oid in 1..=6 {
            c.add(10, 1, oid, BID, tif_id::ALO);
        }
        // A post-only order whose placement clips order 1 and cancels order 2.
        c.add(20, 2, 11, ASK, tif_id::ALO);
        c.cut(1, 4);
        c.remove(20, 1, 2, REDUCE_ONLY_CANCELED);
        // A cancel, with an engine cancel behind it.
        c.remove(20, 1, 3, status_id::CANCELED);
        c.remove(20, 1, 4, SELF_TRADE_CANCELED);
        // A taker that fills order 5 to zero and trades with order 6 before
        // order 5 leaves the book.
        c.fill(20, 5, 5, 30);
        c.fill(20, 6, 1, 30);
        c.remove(20, 1, 5, status_id::FILLED);
        assert_eq!(
            c.classes(20),
            [Maker, Maker, Maker, Cancel, Cancel, Taker, Taker, Taker]
        );
        // An engine cancel that opens its block has no cause in the data.
        c.remove(30, 1, 6, SELF_TRADE_CANCELED);
        assert_eq!(c.classes(30), [Lead]);
    }
}
