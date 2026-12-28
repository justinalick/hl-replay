//! Two ways to answer a test: the reference, and this crate's simulator.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::json;

use super::market::{Ask, Fills, Market, Row, UNITS, read_market, read_orders};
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

fn by_block(orders: &[Ask], blocks: usize) -> Result<(ByBlock, ByBlock)> {
    let (mut places, mut cancels) = (ByBlock::new(), ByBlock::new());
    for (n, o) in orders.iter().enumerate() {
        if o.place.0 >= blocks || o.cancel.is_some_and(|c| c >= blocks || c <= o.place.0) {
            return Err(FillTestError::new(format!(
                "order {} is outside the market's blocks",
                o.id
            )));
        }
        places.entry(o.place.0).or_default().push(n);
        if let Some(c) = o.cancel {
            cancels.entry(c).or_default().push(n);
        }
    }
    Ok((places, cancels))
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
    // Listed orders rest under ids counted down from the top.
    let own = |n: usize| u64::MAX - n as u64;
    let Market { start, blocks } = read_market(market)?;
    let orders = read_orders(orders)?;
    let (places, cancels) = by_block(&orders, blocks.len())?;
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
                Some(&Row::Cancel(oid)) => {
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

/// The market as it would have been had the listed orders never existed:
/// each trade is matched again against the orders that were there. What
/// finds nobody at its price trades with an order made for it at the back
/// of the queue, so that the traded size stays what it was.
#[allow(clippy::too_many_lines)] // one pass over the rows, read top to bottom
fn without_orders(market: &Market) -> Result<Vec<Event>> {
    let mut book = market.start.clone();
    let mut events: Vec<Event> = Vec::new();
    // Made-up orders get ids far above any real one.
    let mut spare = u64::MAX;
    for (i, block) in market.blocks.iter().enumerate() {
        let wrong = |e: &dyn std::fmt::Display| FillTestError::new(format!("block {i}: {e}"));
        let first = events.len();
        let mut push = |oid, side, px, kind, class| {
            events.push(Event {
                ts_ns: block.time_ns,
                block: Some(i as u64),
                seq: events.len() as u64,
                oid,
                side,
                px,
                kind,
                class,
            });
        };
        let mut trading = false;
        for row in &block.rows {
            trading |= matches!(
                row,
                Row::Take {
                    scheduled: false,
                    ..
                }
            );
            let phase = |class| if trading { Class::Taker } else { class };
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
                    push(oid, side, px, kind, phase(Class::Maker));
                }
                Row::Cancel(oid) => {
                    if let Some((side, px, _)) = book.order(oid) {
                        book.remove(oid).map_err(|e| wrong(&e))?;
                        let reason = RemoveReason::Cancel;
                        let kind = EventKind::Remove { reason };
                        push(oid, side, px, kind, phase(Class::Cancel));
                    }
                }
                Row::Resize(oid, after) => {
                    if let Some((side, px, before)) = book.order(oid).filter(|o| o.2 > after) {
                        book.fill(oid, before, after).map_err(|e| wrong(&e))?;
                        let kind = EventKind::Resize { before, after };
                        push(oid, side, px, kind, phase(Class::Maker));
                    }
                }
                Row::Take { side, px, sz, .. } => {
                    let class = phase(Class::Lead);
                    let (mut hit, left) = take(&mut book, side, px, sz)?;
                    if left.0 > 0 {
                        let kind = EventKind::Add {
                            sz: left,
                            insert_before: None,
                        };
                        push(spare, side, px, kind, class);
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
                        push(oid, side, px, kind, class);
                    }
                }
            }
        }
        if events.len() == first {
            // The simulator counts blocks by their events, so a block with
            // none gets a bid too low to matter.
            let kind = EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            };
            book.add(spare, Side::Bid, Px(1), Sz(1), None)
                .map_err(|e| wrong(&e))?;
            events.push(Event {
                ts_ns: block.time_ns,
                block: Some(i as u64),
                seq: first as u64,
                oid: spare,
                side: Side::Bid,
                px: Px(1),
                kind,
                class: Class::Maker,
            });
            spare -= 1;
        }
    }
    Ok(events)
}

/// Answer a test with this crate's [`Simulator`], used as its users use it:
/// on a market the orders were never in, each order and cancel sent one
/// block ahead so that it lands in the block the texts name.
///
/// The simulator does not take an order's place inside its block, because
/// nobody knows it for an order that was never sent. It has two bounds, and
/// so has this: behind the block's recorded orders, or with
/// `first_in_block` ahead of them ([`Simulator::assume_first_in_block`]).
///
/// # Errors
///
/// If the texts can't be read or don't replay.
pub fn simulate(market: &str, orders: &str, first_in_block: bool) -> Result<String> {
    let market = read_market(market)?;
    let orders = read_orders(orders)?;
    let (places, cancels) = by_block(&orders, market.blocks.len())?;
    let events = without_orders(&market)?;
    let replay = Replay::new(market.start, &events, ReplayConfig::default());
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
    let mut ids = vec![None; orders.len()];
    // Simulator ids are dense in submission order. Input rows can be
    // scheduled out of order, so keep both directions of the mapping.
    let mut rows = Vec::with_capacity(orders.len());
    for i in 0..market.blocks.len() {
        for &n in places.get(&i).into_iter().flatten() {
            let o = orders[n];
            let id = sim.submit(o.side, o.px, o.sz, Tif::Alo);
            debug_assert_eq!(id.0 as usize, rows.len());
            rows.push(n);
            ids[n] = Some(id);
        }
        for &n in cancels.get(&i).into_iter().flatten() {
            sim.cancel(ids[n].expect("placed in an earlier block"));
        }
        let wrong = |e: &dyn std::fmt::Display| FillTestError::new(format!("block {i}: {e}"));
        sim.step()
            .ok_or_else(|| wrong(&"missing"))?
            .map_err(|e| wrong(&e))?;
    }
    let mut fills = vec![Fills::default(); orders.len()];
    for f in sim.fills() {
        let n = rows[f.id.0 as usize];
        let block = usize::try_from(f.block).expect("a block of the test");
        fills[n].push(block, f.sz);
    }
    Ok(reply(&fills))
}
