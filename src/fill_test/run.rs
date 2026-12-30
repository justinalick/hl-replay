//! Two ways to answer a test: the reference, and this crate's simulator.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::json;

use super::market::{Ask, Block, Fills, Market, Row, UNITS, read_market, read_orders};
use super::{FillTestError, Result};
use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Sz};
use crate::replay::{Replay, ReplayConfig};
use crate::sim::{Flow, SimConfig, Simulator, Tif};

fn reply(fills: &[Fills]) -> String {
    let mut out = String::new();
    for (id, f) in (1..).zip(fills) {
        let line = json!({"id": id, "fills": f.to_json(UNITS)});
        writeln!(out, "{line}").expect("writing to a string");
    }
    out
}

/// Orders by the block they arrive in, and by the block their cancel does.
type ByBlock = BTreeMap<usize, Vec<usize>>;

/// The orders of each block in the order they arrive, whatever the order of
/// the list.
fn by_block(orders: &[Ask], blocks: &[Block]) -> Result<(ByBlock, ByBlock)> {
    let (mut places, mut cancels) = (ByBlock::new(), ByBlock::new());
    for (n, o) in orders.iter().enumerate() {
        let (block, rows_before) = o.place;
        if block >= blocks.len() || o.cancel.is_some_and(|c| c >= blocks.len() || c <= block) {
            return Err(FillTestError::new(format!(
                "order {} is outside the market's blocks",
                o.id
            )));
        }
        if rows_before > blocks[block].rows.len() {
            return Err(FillTestError::new(format!(
                "order {} arrives after {rows_before} events of block {block}, which has {}",
                o.id,
                blocks[block].rows.len()
            )));
        }
        places.entry(block).or_default().push(n);
        if let Some(c) = o.cancel {
            cancels.entry(c).or_default().push(n);
        }
    }
    for arriving in places.values_mut() {
        arriving.sort_by_key(|&n| orders[n].place.1);
    }
    Ok((places, cancels))
}

/// Listed orders rest under ids counted down from the top.
fn own(n: usize) -> u64 {
    u64::MAX - n as u64
}

/// An order that traded, with its size before and after.
type Hit = (u64, Sz, Sz);

/// Trade `sz` against the orders resting at one side and price, first come
/// first served. Returns each order hit with its size before and after, and
/// what found no order.
fn take(book: &mut Book, side: Side, px: Px, sz: Sz) -> Result<(Vec<Hit>, Sz)> {
    let mut left = sz.0;
    let mut hit = Vec::new();
    for (oid, before) in book.level_orders(side, px) {
        if left == 0 {
            break;
        }
        let after = Sz(before.0.saturating_sub(left));
        left -= before.0 - after.0;
        if after.0 == 0 {
            book.remove(oid).map(|_| ())
        } else {
            book.fill(oid, before, after)
        }
        .map_err(|e| FillTestError::new(e.to_string()))?;
        hit.push((oid, before, after));
    }
    Ok((hit, Sz(left)))
}

/// Answer a test by plain price-time priority: rest every order where the
/// texts say, run each block's events in order with cancels of the listed
/// orders ahead of its first unscheduled trade, and give each trade to the
/// queue from the front.
///
/// # Errors
///
/// If the texts can't be read or don't fit together: an event names an
/// order that does not rest, or a trade is larger than the queue it hits.
pub fn solve(market: &str, orders: &str) -> Result<String> {
    let Market { start, blocks } = read_market(market)?;
    let orders = read_orders(orders)?;
    let (places, cancels) = by_block(&orders, &blocks)?;
    let mut book = start;
    let mut fills = vec![Fills::default(); orders.len()];
    for (i, block) in blocks.iter().enumerate() {
        let wrong = |e: &dyn std::fmt::Display| FillTestError::new(format!("block {i}: {e}"));
        let mut arriving = places.get(&i).into_iter().flatten().copied().peekable();
        let mut leaving = cancels.get(&i);
        for k in 0..=block.rows.len() {
            while let Some(n) = arriving.next_if(|&n| orders[n].place.1 <= k) {
                let o = orders[n];
                book.add(own(n), o.side, o.px, o.sz, None)
                    .map_err(|e| wrong(&e))?;
            }
            let row = block.rows.get(k);
            let trades = matches!(
                row,
                Some(Row::Take {
                    scheduled: false,
                    ..
                })
            );
            if trades || row.is_none() {
                for &n in leaving.take().into_iter().flatten() {
                    if book.contains(own(n)) {
                        book.remove(own(n)).map_err(|e| wrong(&e))?;
                    }
                }
            }
            match row {
                None => {}
                Some(&Row::Add {
                    oid,
                    side,
                    px,
                    sz,
                    before,
                }) => book.add(oid, side, px, sz, before).map_err(|e| wrong(&e))?,
                Some(&(Row::Cancel(oid) | Row::Skip(oid))) => {
                    book.remove(oid).map_err(|e| wrong(&e))?;
                }
                Some(&Row::Resize(oid, sz)) => {
                    let before = book
                        .size_of(oid)
                        .ok_or_else(|| wrong(&format!("order {oid} does not rest")))?;
                    book.fill(oid, before, sz).map_err(|e| wrong(&e))?;
                }
                Some(&Row::Take { side, px, sz, .. }) => {
                    let (hit, left) = take(&mut book, side, px, sz)?;
                    if left.0 > 0 {
                        return Err(wrong(&"a trade is larger than the queue it hits"));
                    }
                    for (oid, before, after) in hit {
                        let n = usize::try_from(u64::MAX - oid).unwrap_or(usize::MAX);
                        if let Some(f) = fills.get_mut(n) {
                            f.push(i, Sz(before.0 - after.0));
                        }
                    }
                }
            }
        }
    }
    Ok(reply(&fills))
}

/// Where row `k` of a block runs inside its batch, by what it is: a
/// scheduled trade opens the batch, an order placed runs with the post-only
/// orders, a cancel with the cancels, and any other trade with the takers.
/// The texts don't say which orders were post-only, so every one counts as
/// post-only. What the matching does on its way has no place of its own: an
/// order it skips and cancels runs with the trade that follows, and one it
/// resizes with the row before, as in a node's recording.
///
/// A row that runs earlier in a batch than the row before it starts a new
/// batch, as it does in a recording ([`crate::replay::next_batch`]): the
/// simulator places an order by its block's batches.
fn class_at(rows: &[Row], k: usize) -> Class {
    let trade = |row: &Row| match row {
        Row::Take { scheduled, .. } => Some(if *scheduled {
            Class::Lead
        } else {
            Class::Taker
        }),
        _ => None,
    };
    match rows[k] {
        Row::Take { .. } => trade(&rows[k]).unwrap_or(Class::Taker),
        Row::Cancel(_) => Class::Cancel,
        Row::Add { .. } => Class::Maker,
        Row::Skip(_) => rows[k..].iter().find_map(trade).unwrap_or(Class::Taker),
        Row::Resize(..) => {
            let before = rows[..k]
                .iter()
                .rposition(|r| !matches!(r, Row::Resize(..)));
            before.map_or(Class::Lead, |k| class_at(rows, k))
        }
    }
}

/// The listed orders, where they arrive and where their cancels do.
struct Listed<'a> {
    orders: &'a [Ask],
    places: ByBlock,
    cancels: ByBlock,
}

/// Put `event` with the cancels that precede the taker trades at the end of
/// `events[first..]`, the block so far: no new batch starts there.
fn before_takers(events: &mut Vec<Event>, first: usize, event: Event) {
    let takers = events[first..]
        .iter()
        .rposition(|e| e.class != Class::Taker)
        .map_or(first, |last| first + last + 1);
    events.insert(takers, event);
}

/// The market as it would have been without the orders marked `out`. Every
/// other listed order rests where the texts say, as in [`solve`], and each
/// trade is matched again against the orders that are there. What finds
/// nobody at its price trades with an order made for it at the back of the
/// queue, so that the traded size stays what it was.
///
/// `class` says where row `k` of block `i` runs inside its batch
/// ([`class_at`]).
#[allow(clippy::too_many_lines)] // one walk over the rows, an arm per kind
fn without_orders(
    market: &Market,
    listed: &Listed,
    out: &[bool],
    class: &impl Fn(usize, usize, &Row) -> Class,
) -> Result<Vec<Event>> {
    let orders = listed.orders;
    let mut book = market.start.clone();
    let mut events: Vec<Event> = Vec::new();
    // Made-up orders get ids above any real one and below the listed ones.
    let mut spare = own(orders.len());
    for (i, block) in market.blocks.iter().enumerate() {
        let wrong = |e: &dyn std::fmt::Display| FillTestError::new(format!("block {i}: {e}"));
        let first = events.len();
        let event = |oid, side, px, kind, class| Event {
            ts_ns: block.time_ns,
            block: Some(i as u64),
            seq: 0,
            oid,
            side,
            px,
            kind,
            class,
        };
        let stay = |n: &usize| !out[*n];
        let mut arriving = listed.places.get(&i).into_iter().flatten().copied();
        let mut arriving = arriving.by_ref().filter(stay).peekable();
        let mut leaving = listed.cancels.get(&i);
        for k in 0..=block.rows.len() {
            // A listed order that stays is the post-only order it was.
            while let Some(n) = arriving.next_if(|&n| orders[n].place.1 <= k) {
                let o = orders[n];
                book.add(own(n), o.side, o.px, o.sz, None)
                    .map_err(|e| wrong(&e))?;
                let kind = EventKind::Add {
                    sz: o.sz,
                    insert_before: None,
                };
                events.push(event(own(n), o.side, o.px, kind, Class::Maker));
            }
            let row = block.rows.get(k);
            let trades = matches!(
                row,
                Some(Row::Take {
                    scheduled: false,
                    ..
                })
            );
            if trades || row.is_none() {
                for n in leaving.take().into_iter().flatten().copied().filter(stay) {
                    if let Some((side, px, _)) = book.order(own(n)) {
                        book.remove(own(n)).map_err(|e| wrong(&e))?;
                        let reason = RemoveReason::Cancel;
                        let kind = EventKind::Remove { reason };
                        let cancel = event(own(n), side, px, kind, Class::Cancel);
                        before_takers(&mut events, first, cancel);
                    }
                }
            }
            let Some(row) = row else { break };
            let class = class(i, k, row);
            match *row {
                Row::Add {
                    oid,
                    side,
                    px,
                    sz,
                    before,
                } => {
                    // The order it went in front of may be gone here. The
                    // queue fills from the front, so then all ahead of that
                    // order are gone too, and its place is the front.
                    let before = before.and_then(|b| {
                        if book.contains(b) {
                            Some(b)
                        } else {
                            book.level_orders(side, px).first().map(|o| o.0)
                        }
                    });
                    book.add(oid, side, px, sz, before).map_err(|e| wrong(&e))?;
                    let kind = EventKind::Add {
                        sz,
                        insert_before: before,
                    };
                    events.push(event(oid, side, px, kind, class));
                }
                Row::Cancel(oid) | Row::Skip(oid) => {
                    if let Some((side, px, _)) = book.order(oid) {
                        book.remove(oid).map_err(|e| wrong(&e))?;
                        let reason = RemoveReason::Cancel;
                        let kind = EventKind::Remove { reason };
                        events.push(event(oid, side, px, kind, class));
                    }
                }
                Row::Resize(oid, after) => {
                    if let Some((side, px, before)) = book.order(oid).filter(|o| o.2 > after) {
                        book.fill(oid, before, after).map_err(|e| wrong(&e))?;
                        let kind = EventKind::Resize { before, after };
                        events.push(event(oid, side, px, kind, class));
                    }
                }
                Row::Take { side, px, sz, .. } => {
                    let (mut hit, left) = take(&mut book, side, px, sz)?;
                    if left.0 > 0 {
                        let kind = EventKind::Add {
                            sz: left,
                            insert_before: None,
                        };
                        if class == Class::Taker {
                            // The made-up order stands for a post-only order
                            // that rested, not for a taker's order coming to
                            // rest, which the simulator would trade against
                            // the orders it crosses. With the cancels it is
                            // behind an order the simulator places in this
                            // batch.
                            let made_up = event(spare, side, px, kind, Class::Cancel);
                            before_takers(&mut events, first, made_up);
                        } else {
                            events.push(event(spare, side, px, kind, class));
                        }
                        hit.push((spare, left, Sz(0)));
                        spare -= 1;
                    }
                    for (oid, before, after) in hit {
                        let kind = if after.0 == 0 {
                            EventKind::Remove {
                                reason: RemoveReason::Fill,
                            }
                        } else {
                            EventKind::Fill { before, after }
                        };
                        events.push(event(oid, side, px, kind, class));
                    }
                }
            }
        }
        if events.len() == first {
            // Keep the block clock without leaving synthetic liquidity.
            // A bid at even one millionth can reject a listed ask or
            // stand ahead of a listed bid. Both events run before makers.
            let add = EventKind::Add {
                sz: Sz(0),
                insert_before: None,
            };
            let remove = EventKind::Remove {
                reason: RemoveReason::Cancel,
            };
            for kind in [add, remove] {
                events.push(event(spare, Side::Bid, Px(0), kind, Class::Lead));
            }
            spare -= 1;
        }
        for (seq, e) in (first..).zip(&mut events[first..]) {
            e.seq = seq as u64;
        }
    }
    Ok(events)
}

/// The orders to simulate together, as rounds of the list: each order is
/// asked what it would trade on its own, so the market of its round must
/// hold every other listed order that could change its answer. Two orders
/// don't share a round if they rest at one side and price and a trade
/// reaches both while they rest (one's fills decide the queue ahead of the
/// other), or if one would cross the other and rests when the other
/// arrives (a post-only order that crosses is rejected).
fn rounds(market: &Market, orders: &[Ask]) -> Vec<Vec<bool>> {
    // The lowest price takers sold at in each block, and the highest they
    // bought at.
    let reach: Vec<(Option<Px>, Option<Px>)> = market
        .blocks
        .iter()
        .map(|block| {
            let (mut low, mut high) = (None, None);
            for row in &block.rows {
                if let Row::Take { side, px, .. } = *row {
                    match side {
                        Side::Bid => low = Some(low.map_or(px, |p: Px| p.min(px))),
                        Side::Ask => high = Some(high.map_or(px, |p: Px| p.max(px))),
                    }
                }
            }
            (low, high)
        })
        .collect();
    let life = |o: &Ask| o.place.0..=o.cancel.unwrap_or(market.blocks.len() - 1);
    let touched: Vec<bool> = orders
        .iter()
        .map(|o| {
            reach[life(o)].iter().any(|&(low, high)| match o.side {
                Side::Bid => low.is_some_and(|px| px <= o.px),
                Side::Ask => high.is_some_and(|px| px >= o.px),
            })
        })
        .collect();
    let apart = |m: usize, n: usize| {
        let (a, b) = (&orders[m], &orders[n]);
        if a.side == b.side {
            return a.px == b.px && touched[m] && touched[n];
        }
        let (bid, ask) = if a.side == Side::Bid { (a, b) } else { (b, a) };
        bid.px >= ask.px && (life(a).contains(&b.place.0) || life(b).contains(&a.place.0))
    };
    let mut rounds: Vec<Vec<usize>> = Vec::new();
    for n in 0..orders.len() {
        let free = rounds
            .iter_mut()
            .find(|round| !round.iter().any(|&m| apart(m, n)));
        match free {
            Some(round) => round.push(n),
            None => rounds.push(vec![n]),
        }
    }
    rounds
        .into_iter()
        .map(|round| {
            let mut out = vec![false; orders.len()];
            for n in round {
                out[n] = true;
            }
            out
        })
        .collect()
}

/// Answer a test with this crate's [`Simulator`], used as its users use it:
/// on a market the order was never in, each order and cancel sent one block
/// ahead so that it lands in the block the texts name.
///
/// The simulator does not take an order's place inside its block, because
/// nobody knows it for an order that was never sent. It has two bounds, and
/// so has this: in the block's last batch behind the orders that batch
/// adds, or with `first_in_block` in its first batch ahead of them
/// ([`Simulator::assume_first_in_block`]). The texts have no batches, so
/// they are told from the kinds of the rows: a row that runs earlier in a
/// batch than the row before it starts a new batch.
///
/// # Errors
///
/// If the texts can't be read or don't replay.
pub fn simulate(market: &str, orders: &str, first_in_block: bool) -> Result<String> {
    let market = read_market(market)?;
    let orders = read_orders(orders)?;
    let class = |i: usize, k: usize, _: &Row| class_at(&market.blocks[i].rows, k);
    simulate_as(&market, &orders, first_in_block, &class)
}

fn simulate_as(
    market: &Market,
    orders: &[Ask],
    first_in_block: bool,
    class: &impl Fn(usize, usize, &Row) -> Class,
) -> Result<String> {
    let (places, cancels) = by_block(orders, &market.blocks)?;
    let listed = Listed {
        orders,
        places,
        cancels,
    };
    let mut fills = vec![Fills::default(); orders.len()];
    for out in rounds(market, orders) {
        let events = without_orders(market, &listed, &out, class)?;
        answer(market, &listed, &out, &events, first_in_block, &mut fills)?;
    }
    Ok(reply(&fills))
}

/// What the simulator fills of the orders marked `out` on `events`, the
/// market without them.
fn answer(
    market: &Market,
    listed: &Listed,
    out: &[bool],
    events: &[Event],
    first_in_block: bool,
    fills: &mut [Fills],
) -> Result<()> {
    // The blocks are the file's, one after the other: those of a quiet
    // market can be far apart.
    let gaps = ReplayConfig {
        check_heights: false,
        ..ReplayConfig::default()
    };
    let replay = Replay::new(market.start.clone(), events, gaps);
    // The listed orders are unrelated: each is asked what it would trade on
    // its own, so they don't share the market as one trader's orders would.
    let config = SimConfig {
        flow: Flow::PerOrder,
        ..SimConfig::default()
    };
    let mut sim = Simulator::unverified(replay, config);
    if first_in_block {
        sim = sim.assume_first_in_block();
    }
    let orders = listed.orders;
    let mut ids = vec![None; orders.len()];
    // Simulator ids are dense in submission order. Input rows can be
    // scheduled out of order, so keep both directions of the mapping.
    let mut rows = Vec::new();
    for i in 0..market.blocks.len() {
        let asked = |n: &&usize| out[**n];
        for &n in listed.places.get(&i).into_iter().flatten().filter(asked) {
            let o = orders[n];
            let id = sim.submit(o.side, o.px, o.sz, Tif::Alo);
            debug_assert_eq!(id.0 as usize, rows.len());
            rows.push(n);
            ids[n] = Some(id);
        }
        for &n in listed.cancels.get(&i).into_iter().flatten().filter(asked) {
            sim.cancel(ids[n].expect("placed in an earlier block"));
        }
        let wrong = |e: &dyn std::fmt::Display| FillTestError::new(format!("block {i}: {e}"));
        sim.step()
            .ok_or_else(|| wrong(&"missing"))?
            .map_err(|e| wrong(&e))?;
    }
    for f in sim.fills() {
        let n = rows[f.id.0 as usize];
        let block = usize::try_from(f.block).expect("a block of the test");
        fills[n].push(block, f.sz);
    }
    Ok(())
}
