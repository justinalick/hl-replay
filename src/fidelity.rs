//! Fidelity of the fill simulator on held-out orders (`docs/fidelity-plan.md`).
//!
//! [`crate::sim::validate_queue_model`] puts a twin at the queue position of
//! every order that traded and checks that the twin fills as the order did.
//! The twin reads the order's own fills, so that check only shows that the
//! queue model is consistent with the data. It cannot show how well the
//! simulator predicts an order it has not seen.
//!
//! [`holdout`] does that. For each real resting order in a sample it asks the
//! [`Simulator`] the user's question, through the public API: a twin of the
//! same side, price, size and time in force, submitted to reach the book in
//! the order's own block, with the real order hidden from it
//! ([`Simulator::submit_replacing`]). The twin never reads the order's own
//! trades, and it is cut off when the real order ends. The result sets the
//! twin's predicted fills against the real ones: orders that filled,
//! orders that were canceled with or without fills, and orders still
//! resting at the end of the data.
//!
//! [`drop_untouched`] builds the book a window would seed if it started
//! later, for the invisible-queue measurement.

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::book::{Book, BookError};
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Sz};
use crate::price_index::PriceIndex;
use crate::priority::AloRates;
use crate::replay::{Replay, ReplayConfig, ReplayError, next_block};
use crate::sim::{Flow, Liquidity, OrderId, Queue, SimConfig, Simulator, Status, Tif, event_sizes};

/// How a held-out order ended in the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// Removed by a fill.
    Filled,
    /// Canceled by its owner.
    Canceled,
    /// Still resting at the end of the data.
    Live,
}

/// One held-out order: what it did, and what its twin was predicted to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldOut {
    /// Order id.
    pub oid: u64,
    /// Side.
    pub side: Side,
    /// Limit price.
    pub px: Px,
    /// Size it came to rest with.
    pub sz: Sz,
    /// Time in force of the twin: [`Tif::Alo`] for a post-only order,
    /// [`Tif::Gtc`] for an order that could take and came to rest.
    pub tif: Tif,
    /// Block of its add ([`crate::replay::Block::index`]).
    pub add_block: u64,
    /// Block time of its add.
    pub add_ts_ns: u64,
    /// Block of its removal, if removed.
    pub end_block: Option<u64>,
    /// How it ended.
    pub fate: Fate,
    /// Size resting ahead of it at its price right after its add.
    pub ahead_at_add: Sz,
    /// Size ahead of it at the end of its add block, if it still rested.
    pub ahead_end_of_block: Option<Sz>,
    /// Size it traded, removal by fill included.
    pub filled: Sz,
    /// First block in which it traded.
    pub first_fill_block: Option<u64>,
    /// Status of the twin when the order ended (or at the end of the data).
    pub twin_status: Status,
    /// Size ahead of the twin at the end of its first block, if it rested.
    pub twin_ahead_end_of_block: Option<Sz>,
    /// Size the twin filled while the order lived: through the order's
    /// last block if it was filled, before its cancel block if it was
    /// canceled (cancels run before takers), to the end otherwise.
    pub twin_filled: Sz,
    /// First block in which the twin filled, within that cutoff.
    pub twin_first_fill_block: Option<u64>,
    /// What the twin would have filled, by the same cutoff, had it been put
    /// at the order's exact place in the queue ([`Queue::in_place_of`])
    /// instead of where the simulator places a new order. The difference
    /// from [`Self::twin_filled`] is the cost of placement; the difference
    /// from [`Self::filled`] is the flow that history shows only because
    /// the order was there.
    pub exact_filled: Sz,
    /// Why the order is left out of the comparison, if it is: `"crossed"`
    /// when the twin took liquidity on arrival (the data shows the order's
    /// resting part only).
    pub excluded: Option<&'static str>,
}

/// Orders that can be held out (see [`candidates`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidates {
    /// Orders added inside the data as a post-only or a taker-class order
    /// that came to rest, added once, not reusing a seed order ID,
    /// never resized, never removed by the
    /// matching engine or for an unknown reason, and still resting at the
    /// end of their add block. In order of their add.
    pub eligible: Vec<u64>,
    /// Orders that pass every test but the last: added and removed in the
    /// same block. A hypothetical action joins the last batch of its block
    /// ([`crate::sim`]), so it cannot stand in for them.
    pub within_one_block: Vec<u64>,
}

/// Sort the orders added in `events` into those that can be held out and
/// those that lived inside one block.
#[must_use]
pub fn candidates(events: &[Event]) -> Candidates {
    candidates_with(events, false)
}

/// [`candidates`], for data without order statuses: with
/// `unknown_is_cancel`, a removal of unknown reason
/// ([`RemoveReason::Unknown`], node data read without statuses, where every
/// removal that is not a fill is one) counts as the owner's cancel instead
/// of ruling the order out. A system cancel (statuses that say so) still
/// rules it out.
#[must_use]
pub fn candidates_with(events: &[Event], unknown_is_cancel: bool) -> Candidates {
    candidates_where(events, unknown_is_cancel, |_| false)
}

/// [`candidates_with`], plus the orders the node placed by priority
/// (`insertBefore`) whose rate is in `rates`. Hold these out with
/// [`HoldoutOpts::alo_rates`], so that each twin pays what its order paid.
/// An `insertBefore` order whose rate was not read stays out.
#[must_use]
pub fn candidates_paid(events: &[Event], unknown_is_cancel: bool, rates: &AloRates) -> Candidates {
    candidates_where(events, unknown_is_cancel, |oid| {
        rates.rate(oid).is_some_and(|r| r > 0)
    })
}

/// [`candidates_with`]; `priced` says which `insertBefore` orders to admit.
fn candidates_where(
    events: &[Event],
    unknown_is_cancel: bool,
    priced: impl Fn(u64) -> bool,
) -> Candidates {
    let blocks = block_of_events(events);
    let mut bad: FxHashSet<u64> = FxHashSet::default();
    let mut adds: FxHashMap<u64, (u32, u64)> = FxHashMap::default();
    let mut same_block: FxHashSet<u64> = FxHashSet::default();
    let mut order = Vec::new();
    for (i, e) in events.iter().enumerate() {
        match e.kind {
            EventKind::Add { insert_before, .. } => {
                let n = adds.entry(e.oid).or_insert((0, blocks[i]));
                n.0 += 1;
                if n.0 == 1 {
                    order.push(e.oid);
                }
                if (insert_before.is_some() && !priced(e.oid))
                    || !matches!(e.class, Class::Maker | Class::Taker)
                {
                    bad.insert(e.oid);
                }
            }
            EventKind::Resize { .. }
            | EventKind::Remove {
                reason: RemoveReason::SystemCancel(_),
            } => {
                bad.insert(e.oid);
            }
            EventKind::Remove {
                reason: RemoveReason::Unknown,
            } if !unknown_is_cancel => {
                bad.insert(e.oid);
            }
            EventKind::Remove { .. } => {
                // A removal before any add belongs to a seed order. The
                // ID-only visibility counts would mix its fills into a
                // later placement with the same ID.
                let Some(&(_, placed)) = adds.get(&e.oid) else {
                    bad.insert(e.oid);
                    continue;
                };
                if placed == blocks[i] {
                    same_block.insert(e.oid);
                }
            }
            EventKind::Fill { .. } => {}
        }
    }
    let mut out = Candidates::default();
    for o in order {
        if bad.contains(&o) || adds[&o].0 != 1 {
            continue;
        }
        if same_block.contains(&o) {
            out.within_one_block.push(o);
        } else {
            out.eligible.push(o);
        }
    }
    out
}

/// Draw `n` of `candidates` without replacement, by `seed`, in a fixed way
/// (`SplitMix64` and a partial Fisher-Yates shuffle). Returns them sorted.
#[must_use]
pub fn sample(candidates: &[u64], seed: u64, n: usize) -> Vec<u64> {
    let mut v = candidates.to_vec();
    let mut state = seed;
    let mut next = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let n = n.min(v.len());
    for i in 0..n {
        let span = (v.len() - i) as u64;
        let j = i + usize::try_from(next() % span).expect("fits");
        v.swap(i, j);
    }
    v.truncate(n);
    v.sort_unstable();
    v
}

/// What the data says about one held-out order (first pass).
pub(crate) struct Truth {
    pub(crate) side: Side,
    pub(crate) px: Px,
    pub(crate) sz: Sz,
    pub(crate) tif: Tif,
    pub(crate) add_block: u64,
    pub(crate) add_ts_ns: u64,
    pub(crate) end_block: Option<u64>,
    pub(crate) fate: Fate,
    pub(crate) ahead_at_add: Sz,
    pub(crate) ahead_end_of_block: Option<Sz>,
    pub(crate) filled: u64,
    pub(crate) first_fill_block: Option<u64>,
}

/// Block index of every event, by the replay's rule for blocks.
pub(crate) fn block_of_events(events: &[Event]) -> Vec<u64> {
    let mut out = vec![0; events.len()];
    let (mut at, mut index) = (0, 0);
    while let Some(b) = next_block(events, at, index) {
        out[b.start..b.end].fill(index);
        at = b.end;
        index += 1;
    }
    out
}

pub(crate) fn truths(
    start: &Book,
    events: &[Event],
    blocks: &[u64],
    oids: &FxHashSet<u64>,
) -> Result<FxHashMap<u64, Truth>, BookError> {
    let mut book = start.clone();
    let mut out: FxHashMap<u64, Truth> = FxHashMap::default();
    let mut pending_end: Vec<u64> = Vec::new();
    for (i, e) in events.iter().enumerate() {
        let blk = blocks[i];
        // Sizes ahead at the end of an add block, once the block is over.
        if i > 0 && blk != blocks[i - 1] {
            for oid in pending_end.drain(..) {
                if let Some(t) = out.get_mut(&oid) {
                    t.ahead_end_of_block = book.queue_ahead(oid);
                }
            }
        }
        if oids.contains(&e.oid) {
            let traded = match e.kind {
                EventKind::Fill { before, after } => before.0.saturating_sub(after.0),
                EventKind::Remove {
                    reason: RemoveReason::Fill,
                } => book.size_of(e.oid).map_or(0, |s| s.0),
                _ => 0,
            };
            if let Some(t) = out.get_mut(&e.oid) {
                t.filled += traded;
                if traded > 0 && t.first_fill_block.is_none() {
                    t.first_fill_block = Some(blk);
                }
                if let EventKind::Remove { reason } = e.kind {
                    t.end_block = Some(blk);
                    t.fate = if reason == RemoveReason::Fill {
                        Fate::Filled
                    } else {
                        Fate::Canceled
                    };
                }
            }
        }
        book.apply(e)?;
        if let EventKind::Add { sz, .. } = e.kind {
            if oids.contains(&e.oid) {
                out.insert(
                    e.oid,
                    Truth {
                        side: e.side,
                        px: e.px,
                        sz,
                        tif: if e.class == Class::Maker {
                            Tif::Alo
                        } else {
                            Tif::Gtc
                        },
                        add_block: blk,
                        add_ts_ns: e.ts_ns,
                        end_block: None,
                        fate: Fate::Live,
                        ahead_at_add: book.queue_ahead(e.oid).unwrap_or(Sz(0)),
                        ahead_end_of_block: None,
                        filled: 0,
                        first_fill_block: None,
                    },
                );
                pending_end.push(e.oid);
            }
        }
    }
    for oid in pending_end {
        if let Some(t) = out.get_mut(&oid) {
            t.ahead_end_of_block = book.queue_ahead(oid);
        }
    }
    Ok(out)
}

/// Fills of a queue at each held-out order's exact place, with the order
/// hidden: counted up to its cancel, through the end of its last block if
/// it was filled, or to the end of the data.
pub(crate) fn exact_place(
    start: &Book,
    events: &[Event],
    blocks: &[u64],
    oids: &FxHashSet<u64>,
) -> Result<FxHashMap<u64, u64>, BookError> {
    let mut book = start.clone();
    let mut live: FxHashMap<u64, Queue> = FxHashMap::default();
    let mut by_price: PriceIndex<u64> = PriceIndex::default();
    let mut got: FxHashMap<u64, u64> = FxHashMap::default();
    // Within one block: queues owed size, and orders removed by a fill.
    let (mut owed, mut done) = (Vec::new(), Vec::new());
    for (i, e) in events.iter().enumerate() {
        if i > 0 && blocks[i] != blocks[i - 1] {
            for oid in owed.drain(..) {
                if let Some(q) = live.get_mut(&oid) {
                    q.end_block();
                }
            }
            for oid in done.drain(..) {
                if let Some(q) = live.remove(&oid) {
                    by_price.remove(q.side(), q.px(), oid);
                }
            }
        }
        if let EventKind::Remove { reason } = e.kind {
            if reason == RemoveReason::Fill {
                if live.contains_key(&e.oid) {
                    done.push(e.oid); // count the rest of this block
                }
            } else if let Some(q) = live.remove(&e.oid) {
                by_price.remove(q.side(), q.px(), e.oid);
            }
        }
        if !live.is_empty() {
            let (traded, left) = event_sizes(&book, e);
            by_price.reached(e, traded, |oid| {
                let q = live.get_mut(&oid).expect("indexed queues are live");
                let f = q.on_flow(e, traded, left, None);
                if q.owed().0 > 0 {
                    owed.push(oid);
                }
                if f > 0 {
                    *got.entry(oid).or_default() += f;
                }
            });
        }
        book.apply(e)?;
        if let EventKind::Add { sz, .. } = e.kind {
            if oids.contains(&e.oid) {
                if let Some((_, mut q)) = Queue::in_place_of(&book, e.oid, sz) {
                    q.hide(e.oid);
                    let (side, px) = (q.side(), q.px());
                    if let Some(old) = live.insert(e.oid, q) {
                        // Filled earlier in this block and added again.
                        by_price.remove(old.side(), old.px(), e.oid);
                        done.retain(|&o| o != e.oid);
                    }
                    by_price.insert(side, px, e.oid);
                    got.entry(e.oid).or_default();
                }
            }
        }
    }
    Ok(got)
}

/// Hold out each order in `oids` (from [`candidates`]) and predict it.
///
/// One [`Simulator`] runs over `events` from `start` at latency 1, the
/// default cancel timing, no impact and [`Flow::PerOrder`]. Each twin is submitted after the
/// block before the order's add, so it reaches the book in the order's
/// block, placed by Hyperliquid's sort as any hypothetical order is. The
/// twins never interact (each reads the flow on its own), and each hides
/// only its own order, so they are as good as one run per order. Results come back in
/// the order of `oids`; an oid with no add in `events` is skipped.
///
/// # Errors
///
/// Returns [`ReplayError`] if the replay fails; run reconciliation first.
pub fn holdout(start: &Book, events: &[Event], oids: &[u64]) -> Result<Vec<HeldOut>, ReplayError> {
    holdout_with(start, events, oids, &HoldoutOpts::default())
}

/// The node-data rules [`holdout`] leaves at their defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HoldoutOpts {
    /// Block times of blocks where a historical taker paid a priority fee
    /// (`NodeData::paid_taker_blocks`), for [`Simulator::with_paid_takers`].
    /// `None`: not known, the simulator's conservative default.
    /// For heights that share a timestamp, use [`holdout_observed_with_heights`].
    pub paid_takers: Option<Vec<u64>>,
    /// [`Simulator::assume_window_adds_paid`]: every same-level add inside
    /// the post-only priority window goes ahead of the twin (the
    /// pessimistic bound), not only adds the data proves paid.
    pub assume_window_adds_paid: bool,
    /// [`Simulator::assume_first_in_block`]: a post-only twin runs first in
    /// its block, ahead of the recorded post-only adds (the optimistic
    /// bound of placement). The twin can then sit ahead of the real order
    /// and fill where it did not.
    pub first_in_block: bool,
    /// The post-only priority rate every real order paid, by oid
    /// ([`crate::priority::AloRates::rate_map`]). Each post-only twin then
    /// pays the rate its order paid (0 if it is not in the map), and the
    /// others' rates decide who goes ahead of it
    /// ([`Simulator::with_alo_priority`]), in place of the bounds above.
    /// `None`: rates not known, twins pay nothing.
    pub alo_rates: Option<Arc<FxHashMap<u64, u64>>>,
    /// With [`Self::alo_rates`]: every post-only twin pays this rate instead
    /// of its order's own. For controls (0, or a rate above all others).
    pub twin_rate: Option<u64>,
    /// Replay settings: those of the verified replay the events came from
    /// (node data turns off the block-height check, since a coin has no
    /// event in most blocks).
    pub replay: ReplayConfig,
}

/// [`holdout`] with the simulator options of `opts`: for node data after
/// priority fees went live, pass the data's paid-taker blocks.
///
/// # Errors
///
/// Returns [`ReplayError`] if the replay fails; run reconciliation first.
pub fn holdout_with(
    start: &Book,
    events: &[Event],
    oids: &[u64],
    opts: &HoldoutOpts,
) -> Result<Vec<HeldOut>, ReplayError> {
    holdout_observed(start, events, oids, opts, |_, _| {})
}

/// Run the same holdout and observe every credited twin print before aggregation.
/// The callback receives the original order id and the simulated execution.
///
/// # Errors
/// As for [`holdout_with`].
pub fn holdout_observed(
    start: &Book,
    events: &[Event],
    oids: &[u64],
    opts: &HoldoutOpts,
    observe: impl FnMut(u64, &crate::sim::SimFill),
) -> Result<Vec<HeldOut>, ReplayError> {
    holdout_observed_with_heights(start, events, oids, opts, None, observe)
}

/// Like [`holdout_observed`], with optional paid-taker heights to distinguish
/// node blocks sharing a timestamp. When supplied, these take precedence over
/// [`HoldoutOpts::paid_takers`], including when the slice is empty.
///
/// # Errors
/// As for [`holdout_with`].
pub fn holdout_observed_with_heights(
    start: &Book,
    events: &[Event],
    oids: &[u64],
    opts: &HoldoutOpts,
    paid_heights: Option<&[u64]>,
    observe: impl FnMut(u64, &crate::sim::SimFill),
) -> Result<Vec<HeldOut>, ReplayError> {
    let blocks = block_of_events(events);
    let set: FxHashSet<u64> = oids.iter().copied().collect();
    let truth = truths(start, events, &blocks, &set)
        .map_err(|err| ReplayError::Book { seq: u64::MAX, err })?;
    let exact = exact_place(start, events, &blocks, &set)
        .map_err(|err| ReplayError::Book { seq: u64::MAX, err })?;
    let n_blocks = blocks.last().map_or(0, |b| b + 1);
    // Submissions due before each block, and the cancels that end the twins.
    let mut submit_at: FxHashMap<u64, Vec<u64>> = FxHashMap::default();
    let mut cancel_at: FxHashMap<u64, Vec<u64>> = FxHashMap::default();
    for &oid in oids {
        let Some(t) = truth.get(&oid) else { continue };
        submit_at.entry(t.add_block).or_default().push(oid);
        let stop = match (t.fate, t.end_block) {
            (Fate::Filled, Some(b)) => Some(b + 1),
            (Fate::Canceled, Some(b)) => Some(b),
            _ => None,
        };
        if let Some(b) = stop.filter(|&b| b < n_blocks) {
            cancel_at.entry(b).or_default().push(oid);
        }
    }
    let mut sim = Simulator::unverified(
        Replay::new(start.clone(), events, opts.replay),
        SimConfig {
            flow: Flow::PerOrder,
            ..SimConfig::default()
        },
    );
    if let Some(heights) = paid_heights {
        sim = sim.with_paid_taker_heights(heights.iter().copied());
    } else if let Some(p) = &opts.paid_takers {
        sim = sim.with_paid_takers(p.iter().copied());
    }
    if opts.assume_window_adds_paid {
        sim = sim.assume_window_adds_paid();
    }
    if opts.first_in_block {
        sim = sim.assume_first_in_block();
    }
    if let Some(rates) = &opts.alo_rates {
        sim = sim.with_shared_alo_priority(0, Arc::clone(rates));
    }
    let mut twin: FxHashMap<u64, OrderId> = FxHashMap::default();
    let mut twin_ahead: FxHashMap<u64, Sz> = FxHashMap::default();
    let mut stopping: Vec<OrderId> = Vec::new();
    loop {
        let next = sim.replay().blocks_done();
        if let Some(list) = submit_at.get(&next) {
            for &oid in list {
                let t = &truth[&oid];
                if let Some(rates) = &opts.alo_rates {
                    let own = rates.get(&oid).copied().unwrap_or(0);
                    sim.set_alo_rate(opts.twin_rate.unwrap_or(own));
                }
                let id = sim.submit_replacing(oid, t.side, t.px, t.sz, t.tif);
                twin.insert(oid, id);
            }
        }
        if let Some(list) = cancel_at.get(&next) {
            stopping.extend(list.iter().filter_map(|oid| twin.get(oid)));
        }
        // A cancel can miss a twin that is placed later in the same block
        // (a GTC twin runs after the cancels); keep cancelling until it ends.
        stopping.retain(|&id| matches!(sim.order(id).status, Status::Resting | Status::Pending));
        for &id in &stopping {
            sim.cancel(id);
        }
        match sim.step() {
            None => break,
            Some(r) => {
                r?;
            }
        }
        if let Some(list) = submit_at.get(&next) {
            for oid in list {
                if let Some(p) = sim.queue_position(twin[oid]) {
                    twin_ahead.insert(*oid, p.ahead);
                }
            }
        }
    }
    Ok(collect(
        &sim,
        oids,
        &truth,
        &twin,
        &twin_ahead,
        &exact,
        observe,
    ))
}

/// Set each twin's fills, cut off at its order's end, beside the truth.
fn collect(
    sim: &Simulator<'_>,
    oids: &[u64],
    truth: &FxHashMap<u64, Truth>,
    twin: &FxHashMap<u64, OrderId>,
    twin_ahead: &FxHashMap<u64, Sz>,
    exact: &FxHashMap<u64, u64>,
    mut observe: impl FnMut(u64, &crate::sim::SimFill),
) -> Vec<HeldOut> {
    let mut filled: FxHashMap<OrderId, (u64, Option<u64>, bool)> = FxHashMap::default();
    let cutoff: FxHashMap<OrderId, (u64, (u64, bool))> = oids
        .iter()
        .filter_map(|oid| {
            let t = truth.get(oid)?;
            let id = *twin.get(oid)?;
            let c = match (t.fate, t.end_block) {
                (Fate::Filled, Some(b)) => (b, true),
                (Fate::Canceled, Some(b)) => (b, false),
                _ => (u64::MAX, true),
            };
            Some((id, (*oid, c)))
        })
        .collect();
    for f in sim.fills() {
        let Some(&(oid, (last, inclusive))) = cutoff.get(&f.id) else {
            continue;
        };
        let e = filled.entry(f.id).or_insert((0, None, false));
        if f.liquidity == Liquidity::Taker {
            e.2 = true;
        }
        if f.block < last || (inclusive && f.block == last) {
            observe(oid, f);
            e.0 += f.sz.0;
            e.1.get_or_insert(f.block);
        }
    }
    oids.iter()
        .filter_map(|oid| {
            let t = truth.get(oid)?;
            let id = twin[oid];
            let (got, first, crossed) = filled.get(&id).copied().unwrap_or((0, None, false));
            Some(HeldOut {
                oid: *oid,
                side: t.side,
                px: t.px,
                sz: t.sz,
                tif: t.tif,
                add_block: t.add_block,
                add_ts_ns: t.add_ts_ns,
                end_block: t.end_block,
                fate: t.fate,
                ahead_at_add: t.ahead_at_add,
                ahead_end_of_block: t.ahead_end_of_block,
                filled: Sz(t.filled),
                first_fill_block: t.first_fill_block,
                twin_status: sim.order(id).status,
                twin_ahead_end_of_block: twin_ahead.get(oid).copied(),
                twin_filled: Sz(got),
                twin_first_fill_block: first,
                exact_filled: Sz(exact.get(oid).copied().unwrap_or(0)),
                excluded: crossed.then_some("crossed"),
            })
        })
        .collect()
}

/// `book` without the orders that no event in `events` touches: the book a
/// window starting here would seed, since Oxford-style seeding only finds
/// orders that some later event touches. Order within each level is kept.
///
/// # Errors
///
/// Returns [`BookError`] if the slab cannot hold the orders.
pub fn drop_untouched(book: &Book, events: &[Event]) -> Result<Book, BookError> {
    let touched: FxHashSet<u64> = events.iter().map(|e| e.oid).collect();
    let mut out = Book::with_capacity(book.len() + 4096, 1024);
    for side in [Side::Bid, Side::Ask] {
        for (px, _) in book.levels_best_first(side) {
            for (oid, sz) in book.level_orders(side, px) {
                if touched.contains(&oid) {
                    out.add(oid, side, px, sz, None)?;
                }
            }
        }
    }
    Ok(out)
}

/// How much of each order's real fill size left a trace in the rest of the
/// book: in the block of the fill, another order on the same side traded
/// at a worse price or behind it in the queue at its price, or an order
/// that could take came to rest on the other side through its price. Flow
/// that stopped inside the order leaves no such trace, so no simulator
/// that sees the market without the order can credit it. An exploratory
/// diagnostic, not part of the preregistered plan.
///
/// "Behind" is read from the queue, not from the time of the add: under
/// priority fees a later post-only add can stand ahead (`insertBefore`).
/// Through 0.11.0 it was read from the order of the adds, which counted such
/// an add as behind, missed a trace between two orders of the starting
/// book, and did not count a taker that came to rest.
///
/// # Errors
/// If the book rejects an event.
pub fn visible_fills(
    start: &Book,
    events: &[Event],
    oids: &[u64],
) -> Result<FxHashMap<u64, u64>, BookError> {
    let set: FxHashSet<u64> = oids.iter().copied().collect();
    let trades = |e: &Event| {
        matches!(
            e.kind,
            EventKind::Fill { .. }
                | EventKind::Remove {
                    reason: RemoveReason::Fill
                }
        )
    };
    let ahead_of = |book: &Book, oid: u64| -> Option<FxHashSet<u64>> {
        let (side, px, _) = book.order(oid)?;
        let level = book.level_orders(side, px);
        Some(
            level
                .into_iter()
                .map(|(o, _)| o)
                .take_while(|&o| o != oid)
                .collect(),
        )
    };
    let mut book = start.clone();
    let mut out: FxHashMap<u64, u64> = oids.iter().map(|&o| (o, 0)).collect();
    let (mut at, mut index) = (0, 0);
    while let Some(b) = next_block(events, at, index) {
        let block = &events[b.start..b.end];
        (at, index) = (b.end, index + 1);
        // The orders of `oids` that trade in this block.
        let mine: FxHashSet<u64> = block
            .iter()
            .filter(|e| trades(e) && set.contains(&e.oid))
            .map(|e| e.oid)
            .collect();
        if mine.is_empty() {
            for e in block {
                book.apply(e)?;
            }
            continue;
        }
        // Who stands ahead of each of them: at the start of the block, or
        // when it is added inside it.
        let mut ahead: FxHashMap<u64, FxHashSet<u64>> = mine
            .iter()
            .filter_map(|&o| Some((o, ahead_of(&book, o)?)))
            .collect();
        let mut fills: Vec<(usize, u64)> = Vec::new();
        let mut rests: Vec<usize> = Vec::new();
        for (i, e) in block.iter().enumerate() {
            let t = match e.kind {
                EventKind::Fill { before, after } => before.0.saturating_sub(after.0),
                EventKind::Remove {
                    reason: RemoveReason::Fill,
                } => book.size_of(e.oid).map_or(0, |s| s.0),
                _ => 0,
            };
            if t > 0 {
                fills.push((i, t));
            }
            book.apply(e)?;
            if let EventKind::Add { insert_before, .. } = e.kind {
                if e.class == Class::Taker {
                    rests.push(i);
                }
                // A priority add in front of the order, or of one ahead of
                // it, is ahead of it.
                if let Some(x) = insert_before {
                    for (o, a) in &mut ahead {
                        if x == *o || a.contains(&x) {
                            a.insert(e.oid);
                        }
                    }
                }
                if mine.contains(&e.oid) {
                    if let Some(a) = ahead_of(&book, e.oid) {
                        ahead.insert(e.oid, a);
                    }
                }
            }
        }
        for &(i, t) in &fills {
            let e = &block[i];
            if !set.contains(&e.oid) {
                continue;
            }
            let worse = |px: Px| match e.side {
                Side::Bid => px < e.px,
                Side::Ask => px > e.px,
            };
            let in_front = |o: u64| ahead.get(&e.oid).is_some_and(|a| a.contains(&o));
            // Only what comes after the fill counts: under price-time
            // priority nothing behind the order or through its price trades
            // before it does, and in a block of several batches an earlier
            // batch can trade at its price before the order is added.
            let seen = fills.iter().any(|&(k, _)| {
                let o = &block[k];
                k > i
                    && o.oid != e.oid
                    && o.side == e.side
                    && (worse(o.px) || (o.px == e.px && !in_front(o.oid)))
            }) || rests.iter().any(|&k| {
                let o = &block[k];
                k > i && o.side != e.side && (o.px == e.px || worse(o.px))
            });
            if seen {
                *out.entry(e.oid).or_default() += t;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::priority::AloOrder;

    fn ev(ts: u64, oid: u64, side: Side, px: i64, kind: EventKind, class: Class) -> Event {
        Event {
            ts_ns: ts,
            block: None,
            seq: 0,
            oid,
            side,
            px: Px(px),
            kind,
            class,
        }
    }
    fn add(ts: u64, oid: u64, px: i64, sz: u64) -> Event {
        let k = EventKind::Add {
            sz: Sz(sz),
            insert_before: None,
        };
        ev(ts, oid, Side::Bid, px, k, Class::Maker)
    }
    fn fill(ts: u64, oid: u64, px: i64, before: u64, after: u64) -> Event {
        let k = EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        };
        ev(ts, oid, Side::Bid, px, k, Class::Taker)
    }
    fn gone(ts: u64, oid: u64, px: i64, reason: RemoveReason) -> Event {
        let class = if reason == RemoveReason::Fill {
            Class::Taker
        } else {
            Class::Cancel
        };
        ev(ts, oid, Side::Bid, px, EventKind::Remove { reason }, class)
    }

    fn numbered(mut v: Vec<Event>) -> Vec<Event> {
        for (i, e) in v.iter_mut().enumerate() {
            e.seq = i as u64;
        }
        v
    }

    #[test]
    fn a_seed_fill_cannot_be_scored_against_a_later_add() {
        let mut seed = Book::default();
        seed.apply(&add(0, 7, 100, 3)).unwrap();
        seed.apply(&add(0, 8, 100, 2)).unwrap();
        let events = numbered(vec![
            gone(10, 7, 100, RemoveReason::Fill),
            fill(10, 8, 100, 2, 1),
            add(20, 7, 99, 1),
            add(20, 9, 98, 1),
        ]);
        // The only visible trade of 7 is the seed order's three lots.
        // The later one-lot placement never trades.
        assert_eq!(visible_fills(&seed, &events, &[7]).unwrap()[&7], 3);
        assert_eq!(holdout(&seed, &events, &[7]).unwrap()[0].filled, Sz(0));
        for c in [candidates(&events), candidates_with(&events, true)] {
            assert_eq!(c.eligible, vec![9]);
        }
    }

    #[test]
    fn a_taker_that_stops_at_the_order_is_a_miss_and_one_that_goes_on_is_a_hit() {
        let ev = numbered(vec![
            add(10, 1, 100, 2), // A
            add(20, 2, 100, 3), // R1: the taker stops in it
            add(20, 3, 100, 4), // R2: behind R1; the taker goes through it to D
            add(30, 4, 100, 5), // D
            gone(40, 1, 100, RemoveReason::Fill),
            fill(40, 2, 100, 3, 1),
            add(50, 5, 100, 1), // R3: canceled before any fill
            gone(60, 5, 100, RemoveReason::Cancel),
            gone(70, 2, 100, RemoveReason::Fill),
            gone(70, 3, 100, RemoveReason::Fill),
            fill(70, 4, 100, 5, 2),
        ]);
        let c = candidates(&ev);
        assert_eq!(c.eligible, vec![1, 2, 3, 4, 5]);
        assert_eq!(c.within_one_block, Vec::<u64>::new());
        let r = holdout(&Book::default(), &ev, &[2, 3, 5]).unwrap();
        // Each twin sees the historical book independently, even when
        // two twins draw on the same swept level in one block.
        for row in &r {
            let alone = holdout(&Book::default(), &ev, &[row.oid]).unwrap();
            assert_eq!(row, &alone[0]);
        }
        let by = |oid| r.iter().find(|h| h.oid == oid).unwrap();
        // R1: ahead 2 (A). Its own fills are hidden; the 70 sweep goes on
        // to R2 and D, all behind the twin of R1, so the twin fills 3 there.
        assert_eq!(by(2).ahead_at_add, Sz(2));
        assert_eq!(by(2).filled, Sz(3));
        assert_eq!(by(2).twin_filled, Sz(3));
        assert_eq!(by(2).first_fill_block, Some(3));
        assert_eq!(by(2).twin_first_fill_block, Some(6));
        // R2: ahead A and R1 (5). The twin sees R1's fills reduce the queue
        // and fills only on D's 3 at block 6, which R2 itself took all of.
        assert_eq!(by(3).fate, Fate::Filled);
        assert_eq!(by(3).filled, Sz(4));
        assert_eq!(by(3).twin_filled, Sz(3));
        // At their exact places, R1 has only A ahead; R2 has A and R1.
        assert_eq!(by(2).exact_filled, Sz(3));
        assert_eq!(by(3).exact_filled, Sz(3));
        // R3: canceled, no trade at its price while it rested.
        assert_eq!(by(5).fate, Fate::Canceled);
        assert_eq!((by(5).filled, by(5).twin_filled), (Sz(0), Sz(0)));
        assert!(r.iter().all(|h| h.excluded.is_none()));
    }

    /// An order that paid to go ahead of another can be held out once its
    /// rate is known: the twin pays the same and lands in the same place. A
    /// twin that pays nothing lands behind the order the real one passed,
    /// and so misses the fill.
    #[test]
    fn an_order_that_paid_is_held_out_with_a_twin_that_pays_the_same() {
        let ms = 1_000_000;
        let mut paid = add(400 * ms, 2, 100, 3);
        paid.kind = EventKind::Add {
            sz: Sz(3),
            insert_before: Some(1),
        };
        let ev = numbered(vec![
            add(100 * ms, 1, 100, 5), // paid nothing, 300 ms old at the next
            paid,                     // queue: 2, 1
            gone(900 * ms, 2, 100, RemoveReason::Fill),
            fill(900 * ms, 1, 100, 5, 2), // the taker goes 3 into order 1
        ]);
        let order = |rate| AloOrder {
            ts_ns: 0,
            asset: 0,
            side: Side::Bid,
            px: 100.0,
            sz: 1.0,
            rate,
            modify: false,
        };
        let mut rates = AloRates::default();
        assert_eq!(candidates_with(&ev, false).eligible, vec![1]);
        assert_eq!(candidates_paid(&ev, false, &rates).eligible, vec![1]);
        rates.orders.insert(1, order(0));
        rates.orders.insert(2, order(50));
        assert_eq!(candidates_paid(&ev, false, &rates).eligible, vec![1, 2]);
        let run = |twin_rate| {
            let opts = HoldoutOpts {
                alo_rates: Some(Arc::new(rates.rate_map())),
                twin_rate,
                ..HoldoutOpts::default()
            };
            holdout_with(&Book::default(), &ev, &[2], &opts).unwrap()[0].clone()
        };
        let own = run(None);
        assert_eq!((own.filled, own.exact_filled), (Sz(3), Sz(3)));
        assert_eq!(own.ahead_end_of_block, Some(Sz(0)));
        assert_eq!(own.twin_ahead_end_of_block, Some(Sz(0)));
        assert_eq!(own.twin_filled, Sz(3));
        let zero = run(Some(0));
        assert_eq!(zero.twin_ahead_end_of_block, Some(Sz(5)));
        assert_eq!(zero.twin_filled, Sz(0));
    }

    #[test]
    fn the_last_order_in_line_cannot_be_predicted_to_fill() {
        let ev = numbered(vec![
            add(10, 1, 100, 2),
            add(20, 2, 100, 3),
            gone(30, 1, 100, RemoveReason::Fill),
            gone(30, 2, 100, RemoveReason::Fill),
        ]);
        let r = holdout(&Book::default(), &ev, &[2]).unwrap();
        assert_eq!(r[0].filled, Sz(3));
        assert_eq!(r[0].twin_filled, Sz(0));
        assert_eq!(
            r[0].twin_status,
            Status::Resting,
            "no block after the fill to cancel in"
        );
    }

    #[test]
    fn an_order_that_lives_inside_one_block_is_set_apart() {
        let ev = numbered(vec![
            add(10, 1, 100, 2),
            gone(10, 1, 100, RemoveReason::Cancel),
            add(10, 2, 100, 2),
        ]);
        let c = candidates(&ev);
        assert_eq!((c.eligible, c.within_one_block), (vec![2], vec![1]));
    }

    #[test]
    fn sampling_is_fixed_by_the_seed() {
        let c: Vec<u64> = (0..1000).collect();
        let a = sample(&c, 7, 10);
        assert_eq!(a, sample(&c, 7, 10));
        assert_ne!(a, sample(&c, 8, 10));
        assert_eq!(a.len(), 10);
        assert_eq!(sample(&c, 7, 5000).len(), 1000);
    }

    #[test]
    fn a_later_window_does_not_see_orders_nothing_touches() {
        let mut b = Book::default();
        b.add(1, Side::Bid, Px(100), Sz(1), None).unwrap();
        b.add(2, Side::Bid, Px(100), Sz(2), None).unwrap();
        b.add(3, Side::Bid, Px(100), Sz(3), None).unwrap();
        let later = vec![gone(5, 3, 100, RemoveReason::Cancel), fill(6, 1, 100, 1, 0)];
        let d = drop_untouched(&b, &later).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d.queue_ahead(3), Some(Sz(1)), "2 is gone, 1 is still ahead");
    }
    #[test]
    fn a_fill_is_visible_only_when_the_taker_went_on_past_the_order() {
        let ev = numbered(vec![
            add(10, 1, 100, 2),
            add(10, 2, 100, 3),
            add(10, 3, 99, 4),
            fill(20, 1, 100, 2, 1), // stops in 1: nothing behind it trades
            gone(30, 1, 100, RemoveReason::Fill),
            fill(30, 2, 100, 3, 2), // 2 is behind 1 at the same price
            fill(40, 2, 100, 2, 1), // stops in 2
            gone(50, 2, 100, RemoveReason::Fill),
            fill(50, 3, 99, 4, 3), // through 2's price
        ]);
        let v = visible_fills(&Book::default(), &ev, &[1, 2]).unwrap();
        assert_eq!(v[&1], 1, "only the block-30 fill shows behind order 1");
        assert_eq!(v[&2], 1, "only the block-50 fill goes through order 2");
    }
    /// Under priority fees an order added later can stand ahead: a post-only
    /// add that paid goes in front of the order it names (`insertBefore`).
    /// Its fill is not a trace of the order behind it.
    #[test]
    fn a_priority_add_ahead_of_the_order_is_not_a_trace() {
        let mut jump = add(20, 3, 100, 4);
        jump.kind = EventKind::Add {
            sz: Sz(4),
            insert_before: Some(2),
        };
        let ev = numbered(vec![
            add(10, 1, 100, 2),
            add(10, 2, 100, 5),
            jump, // queue: 1, 3, 2
            gone(30, 1, 100, RemoveReason::Fill),
            gone(30, 3, 100, RemoveReason::Fill),
            fill(30, 2, 100, 5, 4), // the taker stops in 2
        ]);
        let v = visible_fills(&Book::default(), &ev, &[2, 3]).unwrap();
        assert_eq!(v[&2], 0, "3 traded ahead of 2, not behind it");
        assert_eq!(v[&3], 4, "2 is behind 3");
    }

    /// Orders in the starting book have no add in the events; the queue
    /// says which is behind.
    #[test]
    fn a_trace_among_orders_of_the_starting_book() {
        let mut b = Book::default();
        b.add(1, Side::Bid, Px(100), Sz(2), None).unwrap();
        b.add(2, Side::Bid, Px(100), Sz(3), None).unwrap();
        let ev = numbered(vec![
            gone(10, 1, 100, RemoveReason::Fill),
            fill(10, 2, 100, 3, 1),
        ]);
        let v = visible_fills(&b, &ev, &[1, 2]).unwrap();
        assert_eq!((v[&1], v[&2]), (2, 0));
    }

    /// A taker that fills the order and comes to rest through its price
    /// had size left for it: the simulator reads that too
    /// ([`crate::sim::Queue::on_event`]).
    #[test]
    fn a_taker_that_rests_through_the_order_is_a_trace() {
        let rest = |px| {
            let k = EventKind::Add {
                sz: Sz(7),
                insert_before: None,
            };
            ev(20, 9, Side::Ask, px, k, Class::Taker)
        };
        for (px, seen) in [(100, 2), (99, 2), (101, 0)] {
            let e = numbered(vec![
                add(10, 1, 100, 2),
                gone(20, 1, 100, RemoveReason::Fill),
                rest(px),
            ]);
            let v = visible_fills(&Book::default(), &e, &[1]).unwrap();
            assert_eq!(v[&1], seen, "ask resting at {px}");
        }
        // A post-only ask at the order's price says nothing about a taker.
        let e = numbered(vec![
            add(10, 1, 100, 2),
            gone(20, 1, 100, RemoveReason::Fill),
            ev(
                20,
                9,
                Side::Ask,
                100,
                EventKind::Add {
                    sz: Sz(7),
                    insert_before: None,
                },
                Class::Maker,
            ),
        ]);
        assert_eq!(visible_fills(&Book::default(), &e, &[1]).unwrap()[&1], 0);
    }
    /// A block can run several batches. A trade in an earlier batch, before
    /// the order was even added, is not a trace of it.
    #[test]
    fn a_trade_before_the_order_in_its_block_is_not_a_trace() {
        let ev = numbered(vec![
            add(10, 1, 100, 2),
            gone(20, 1, 100, RemoveReason::Fill), // first batch: 1 is filled
            add(20, 2, 100, 5),                   // second batch: 2 is added
            fill(20, 2, 100, 5, 4),               // and a taker stops in it
        ]);
        let v = visible_fills(&Book::default(), &ev, &[2]).unwrap();
        assert_eq!(v[&2], 0);
    }
}
