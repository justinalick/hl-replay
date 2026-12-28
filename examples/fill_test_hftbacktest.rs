//! Answer a fill test (docs/fill-test.md) with hftbacktest 0.9.4.
//!
//! ```text
//! hyperghost fill-test make tests/fixtures/node SOL 2 sol-test
//! cargo run --release --example fill_test_hftbacktest -- sol-test > fills.jsonl
//! hyperghost fill-test score sol-test fills.jsonl
//! ```
//!
//! With `--before-block`, orders and cancels arrive just before their block,
//! as with a feed that has block times only. Without it they arrive where the
//! test says, between two events of the block.
//!
//! This reads the test's two public files and uses nothing of hyperghost, so
//! it is also an example of putting someone else's simulator to the test. The
//! settings, and what hftbacktest's feed can't express, are in the document.
//!
//! hftbacktest fills its own orders beside the market's and does not take
//! their size out of it, so each listed order is asked in a market that has
//! the others in it: the list is run in rounds ([`rounds`]).

use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use hftbacktest::backtest::assettype::LinearAsset;
use hftbacktest::backtest::data::Data;
use hftbacktest::backtest::models::{
    CommonFees, ConstantLatency, L3FIFOQueueModel, TradingValueFeeModel,
};
use hftbacktest::backtest::{Backtest, DataSource, ExchangeKind, L3AssetBuilder};
use hftbacktest::depth::HashMapMarketDepth;
use hftbacktest::types::{
    ADD_ORDER_EVENT, BUY_EVENT, Bot, CANCEL_ORDER_EVENT, ElapseResult, Event, FILL_EVENT,
    MODIFY_ORDER_EVENT, OrdType, SELL_EVENT, Status, TimeInForce,
};
use hftbacktest::types::{EXCH_EVENT, LOCAL_EVENT};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// The clock counts events, not time: with no latency only their order
/// matters. Block `i` starts at `(i + 1) * BLOCK`. Its events run at even
/// times and the simulated orders arrive at odd ones, in between.
const BLOCK: i64 = 1 << 24;

fn time(block: usize, row: usize) -> i64 {
    let row = i64::try_from(row).expect("a row of a block") * 2 + 2;
    assert!(row < BLOCK, "a block has too many events");
    (i64::try_from(block).expect("a block") + 1) * BLOCK + row
}

fn block_at(time: i64) -> usize {
    usize::try_from(time / BLOCK - 1).expect("after the first block began")
}

/// The smallest unit used by any of `texts`, all decimal numbers.
fn unit<'a>(texts: impl Iterator<Item = &'a str>) -> f64 {
    let decimals = |t: &str| t.split_once('.').map_or(0, |(_, d)| d.len());
    let most = texts.map(decimals).max().unwrap_or(0);
    10f64.powi(-i32::try_from(most).expect("a few decimals"))
}

fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or_else(|| format!("{v} is not text").into())
}

fn id(v: &Value) -> Result<u64> {
    v.as_u64().ok_or_else(|| format!("{v} is not an id").into())
}

fn index(v: &Value) -> Result<usize> {
    Ok(usize::try_from(id(v)?)?)
}

fn rows(v: &Value) -> Result<&Vec<Value>> {
    v.as_array()
        .ok_or_else(|| format!("{v} is not a list").into())
}

/// The market without a round's listed orders, as hftbacktest's feed.
#[derive(Default)]
struct Feed {
    lot: f64,
    /// Queues by side and price, first in the queue first.
    levels: HashMap<(String, String), VecDeque<u64>>,
    /// Side, price and lots of each resting order.
    orders: HashMap<u64, (String, String, i64)>,
    made_up: u64,
    events: Vec<Event>,
}

impl Feed {
    #[allow(clippy::cast_possible_truncation)] // rounded, and far below 2^53
    fn lots(&self, size: &Value) -> Result<i64> {
        Ok((text(size)?.parse::<f64>()? / self.lot).round() as i64)
    }

    #[allow(clippy::cast_precision_loss)]
    fn event(&self, at: i64, kind: u64, oid: u64, side: &str, px: &str, lots: i64) -> Event {
        let side = if side == "bid" { BUY_EVENT } else { SELL_EVENT };
        Event {
            ev: EXCH_EVENT | LOCAL_EVENT | side | kind,
            exch_ts: at,
            local_ts: at,
            px: px.parse().expect("checked when it was read"),
            qty: lots as f64 * self.lot,
            order_id: oid,
            ival: 0,
            fval: 0.0,
        }
    }

    fn add(
        &mut self,
        at: i64,
        (oid, side, px, lots): (u64, &str, &str, i64),
        ahead_of: Option<u64>,
    ) -> Result<()> {
        px.parse::<f64>()?;
        let queue = self.levels.entry((side.into(), px.into())).or_default();
        // The queue empties from the front. If the order it went ahead of is
        // gone here, so are all that were ahead of that one.
        let place = ahead_of.map_or(queue.len(), |other| {
            queue.iter().position(|&o| o == other).unwrap_or(0)
        });
        queue.insert(place, oid);
        self.orders.insert(oid, (side.into(), px.into(), lots));
        // The feed has no field for the place.
        let e = self.event(at, ADD_ORDER_EVENT, oid, side, px, lots);
        self.events.push(e);
        Ok(())
    }

    /// Set an order's size, or take it out at 0. Returns the feed's event.
    fn change(&mut self, at: i64, oid: u64, lots: i64) -> Result<Event> {
        let (side, px, left) = self
            .orders
            .get_mut(&oid)
            .ok_or_else(|| format!("order {oid} does not rest"))?;
        *left = lots;
        let (side, px) = (side.clone(), px.clone());
        if lots > 0 {
            return Ok(self.event(at, MODIFY_ORDER_EVENT, oid, &side, &px, lots));
        }
        let e = self.event(at, CANCEL_ORDER_EVENT, oid, &side, &px, 0);
        self.orders.remove(&oid);
        let queue = self.levels.get_mut(&(side, px)).expect("it rested here");
        queue.retain(|&o| o != oid);
        Ok(e)
    }

    /// Trade `lots` against the queue from the front, and what finds nobody
    /// against an order made for it. Changes to the book go to `after`:
    /// hftbacktest compares a trade with its best price, so a sweep must be
    /// written whole before the book moves.
    fn take(
        &mut self,
        at: i64,
        side: &str,
        px: &str,
        mut lots: i64,
        after: &mut Vec<Event>,
    ) -> Result<()> {
        while lots > 0 {
            let queue = self.levels.get(&(side.into(), px.into()));
            let Some(&oid) = queue.and_then(VecDeque::front) else {
                self.made_up += 1;
                self.add(at, (u64::MAX - self.made_up, side, px, lots), None)?;
                continue;
            };
            let rests = self.orders[&oid].2;
            let got = lots.min(rests);
            lots -= got;
            self.events
                .push(self.event(at, FILL_EVENT, oid, side, px, got));
            after.push(self.change(at, oid, rests - got)?);
        }
        Ok(())
    }
}

/// A listed order, as the test gives it.
struct Listed<'a> {
    side: &'a str,
    px: &'a str,
    sz: &'a Value,
    /// Its price in ticks.
    ticks: i64,
    /// The block it arrives in, and how many of the block's events run first.
    place: (usize, usize),
    /// The block of its cancel, and how many of that block's events run first.
    cancel: Option<(usize, usize)>,
    /// A trade reached its price in a block it rested in.
    touched: bool,
}

/// Whether the trade `e` is at the price of an order of `side`, or past it.
fn reaches(e: &Value, side: &str, ticks: i64, tick: f64) -> bool {
    let at = e[2].as_str().and_then(|px| in_ticks(px, tick).ok());
    e[0] == "take"
        && e[1] == side
        && at.is_some_and(|at| {
            if side == "bid" {
                at <= ticks
            } else {
                at >= ticks
            }
        })
}

#[allow(clippy::cast_possible_truncation)] // rounded, and far below 2^53
fn in_ticks(px: &str, tick: f64) -> Result<i64> {
    Ok((px.parse::<f64>()? / tick).round() as i64)
}

/// How many of a block's events run before the cancel of an order at `ticks`:
/// the scheduled trades that reach it, up to the block's first trade that is
/// not scheduled. A cancel runs before the block's trades, except those.
fn cancel_at(events: &[Value], side: &str, ticks: i64, tick: f64) -> usize {
    let trade = |e: &Value| e[0] == "take" && e[4] != "scheduled";
    let first = events.iter().position(trade).unwrap_or(events.len());
    let last = |e: &Value| reaches(e, side, ticks, tick);
    events[..first].iter().rposition(last).map_or(0, |k| k + 1)
}

fn listed<'a>(blocks: &[&[Value]], orders: &'a [Value], tick: f64) -> Result<Vec<Listed<'a>>> {
    // The lowest price takers sold at in each block, and the highest they
    // bought at.
    let mut reach = Vec::with_capacity(blocks.len());
    for events in blocks {
        let (mut low, mut high) = (i64::MAX, i64::MIN);
        for e in events.iter().filter(|e| e[0] == "take") {
            let at = in_ticks(text(&e[2])?, tick)?;
            if e[1] == "bid" {
                low = low.min(at);
            } else {
                high = high.max(at);
            }
        }
        reach.push((low, high));
    }
    let mut out = Vec::with_capacity(orders.len());
    for o in orders {
        let (side, px) = (text(&o["side"])?, text(&o["px"])?);
        let ticks = in_ticks(px, tick)?;
        let place = (index(&o["place"][0])?, index(&o["place"][1])?);
        let events = blocks.get(place.0).ok_or("an order outside the test")?;
        if place.1 > events.len() {
            return Err(format!("order {} arrives after its block's last event", o["id"]).into());
        }
        let cancel = match &o["cancel"] {
            Value::Null => None,
            block => {
                let block = index(block)?;
                let events = blocks.get(block).ok_or("a cancel outside the test")?;
                Some((block, cancel_at(events, side, ticks, tick)))
            }
        };
        let until = cancel.map_or(blocks.len() - 1, |(block, _)| block);
        let touched = reach.get(place.0..=until).is_some_and(|life| {
            let hit = |&(low, high): &(i64, i64)| {
                if side == "bid" {
                    low <= ticks
                } else {
                    high >= ticks
                }
            };
            life.iter().any(hit)
        });
        out.push(Listed {
            side,
            px,
            sz: &o["sz"],
            ticks,
            place,
            cancel,
            touched,
        });
    }
    Ok(out)
}

/// The orders to run together, as rounds of the list. A listed order that is
/// not in a round is in that round's market, as the order it was. Two orders
/// don't share a round if they rest at one side and price and a trade
/// reaches both while they rest (without the first, the trades that hit it
/// reach further down the queue that the second joins), or if one would
/// cross the other and rests when the other arrives (a post-only order that
/// crosses is rejected, and here an order arriving before its block can
/// cross one that was gone when it really arrived).
fn rounds(listed: &[Listed], blocks: usize) -> Vec<Vec<bool>> {
    let life = |o: &Listed| o.place.0..=o.cancel.map_or(blocks - 1, |(block, _)| block);
    let apart = |a: &Listed, b: &Listed| {
        if a.side == b.side {
            return a.ticks == b.ticks && a.touched && b.touched;
        }
        let (bid, ask) = if a.side == "bid" { (a, b) } else { (b, a) };
        bid.ticks >= ask.ticks && (life(a).contains(&b.place.0) || life(b).contains(&a.place.0))
    };
    let mut rounds: Vec<Vec<bool>> = Vec::new();
    for (n, o) in listed.iter().enumerate() {
        let alone = |round: &&mut Vec<bool>| {
            let shares = |(m, other)| round[m] && apart(other, o);
            !listed[..n].iter().enumerate().any(shares)
        };
        if let Some(round) = rounds.iter_mut().find(alone) {
            round[n] = true;
        } else {
            rounds.push((0..listed.len()).map(|m| m == n).collect());
        }
    }
    rounds
}

/// What the strategy does, in time order: place or cancel order `n`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Act {
    Place(usize),
    Cancel(usize),
}

/// A listed order that is not in the round rests in its market under this
/// id plus its place in the list.
const BACK: u64 = 1 << 62;

/// One round: the listed orders in it are for hftbacktest to fill, and the
/// others are part of the market.
struct Round<'a> {
    listed: &'a [Listed<'a>],
    mine: &'a [bool],
    before_block: bool,
    /// The listed orders that arrive in each block, by their place in it.
    arrive: &'a HashMap<usize, Vec<usize>>,
    /// Those whose cancel does.
    leave: &'a HashMap<usize, Vec<usize>>,
    acts: Vec<(i64, Act)>,
}

/// hftbacktest's answers to the test in `market` and `orders`, one line per
/// order, and how many of the orders it rejected.
pub(crate) fn answer(market: &str, orders: &str, before_block: bool) -> Result<(String, usize)> {
    let lines = |t: &str| -> Result<Vec<Value>> {
        Ok(t.lines()
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?)
    };
    let (market, orders) = (lines(market)?, lines(orders)?);
    let (opening, blocks) = market.split_first().ok_or("the market is empty")?;
    let blocks: Vec<&[Value]> = blocks
        .iter()
        .map(|b| rows(&b["events"]).map(Vec::as_slice))
        .collect::<Result<_>>()?;

    // hftbacktest wants the market's price and size steps.
    let resting = || {
        let sides = ["bids", "asks"].into_iter();
        sides.flat_map(|s| opening[s].as_array().into_iter().flatten())
    };
    let mut prices: Vec<&str> = resting().filter_map(|o| o[1].as_str()).collect();
    let mut sizes: Vec<&str> = resting().filter_map(|o| o[2].as_str()).collect();
    for e in blocks.iter().copied().flatten() {
        let (px, sz) = match e[0].as_str() {
            Some("add") => (e[3].as_str(), e[4].as_str()),
            Some("take") => (e[2].as_str(), e[3].as_str()),
            Some("resize") => (None, e[2].as_str()),
            _ => (None, None),
        };
        prices.extend(px);
        sizes.extend(sz);
    }
    prices.extend(orders.iter().filter_map(|o| o["px"].as_str()));
    sizes.extend(orders.iter().filter_map(|o| o["sz"].as_str()));
    let (tick, lot) = (unit(prices.into_iter()), unit(sizes.into_iter()));

    let listed = listed(&blocks, &orders, tick)?;
    let (mut arrive, mut leave) = (HashMap::<_, Vec<_>>::new(), HashMap::<_, Vec<_>>::new());
    for (n, o) in listed.iter().enumerate() {
        arrive.entry(o.place.0).or_default().push(n);
        if let Some((block, _)) = o.cancel {
            leave.entry(block).or_default().push(n);
        }
    }
    // By place in the block, whatever the order of the list.
    for orders in arrive.values_mut() {
        orders.sort_by_key(|&n| listed[n].place.1);
    }
    for orders in leave.values_mut() {
        orders.sort_by_key(|&n| listed[n].cancel.map(|(_, events)| events));
    }

    let mut fills = vec![json!([]); orders.len()];
    let mut rejected = 0;
    for mine in rounds(&listed, blocks.len()) {
        let mut feed = Feed {
            lot,
            ..Feed::default()
        };
        for (name, side) in [("bids", "bid"), ("asks", "ask")] {
            for o in rows(&opening[name])? {
                let order = (id(&o[0])?, side, text(&o[1])?, feed.lots(&o[2])?);
                feed.add(1, order, None)?;
            }
        }
        let mut round = Round {
            listed: &listed,
            mine: &mine,
            before_block,
            arrive: &arrive,
            leave: &leave,
            acts: Vec::new(),
        };
        for (i, events) in blocks.iter().enumerate() {
            write_block(&mut feed, i, events, &mut round)?;
        }
        round.acts.sort_unstable();
        rejected += run(&feed.events, &orders, &round.acts, (tick, lot), &mut fills)?;
    }
    let mut out = String::new();
    for (o, fills) in orders.iter().zip(fills) {
        writeln!(out, "{}", json!({"id": o["id"], "fills": fills}))?;
    }
    Ok((out, rejected))
}

/// Write block `i` of a round's market, and note when the round's own
/// orders and cancels arrive.
fn write_block(feed: &mut Feed, i: usize, events: &[Value], round: &mut Round) -> Result<()> {
    let none = Vec::new();
    let mut arrive = round.arrive.get(&i).unwrap_or(&none).iter().peekable();
    let mut leave = round.leave.get(&i).unwrap_or(&none).iter().peekable();
    // One taker can sweep several prices: trades in a row on one side are one
    // sweep, at one time. A scheduled trade is another taker's.
    let mut sweep: Option<(&Value, &Value, i64)> = None;
    let mut after = Vec::new();
    // The events of the round's market so far: more than `k` where listed
    // orders were put back.
    let mut row = 0;
    for k in 0..=events.len() {
        // Listed orders that arrive after `k` events, then cancels.
        while let Some(&n) = arrive.next_if(|&&n| round.listed[n].place.1 == k) {
            let o = &round.listed[n];
            if round.mine[n] && round.before_block {
                round.acts.push((time(i, 0) - 1, Act::Place(n)));
                continue;
            }
            // A sweep ends where an order arrives: what comes after it can
            // reach that order.
            feed.events.append(&mut after);
            sweep = None;
            if round.mine[n] {
                round.acts.push((time(i, row) - 1, Act::Place(n)));
            } else {
                let lots = feed.lots(o.sz)?;
                feed.add(time(i, row), (BACK + n as u64, o.side, o.px, lots), None)?;
                row += 1;
            }
        }
        let cancels = |&&n: &&usize| round.listed[n].cancel == Some((i, k));
        while let Some(&n) = leave.next_if(cancels) {
            if round.mine[n] {
                let at = if round.before_block { 0 } else { row };
                round.acts.push((time(i, at) - 1, Act::Cancel(n)));
            } else if feed.orders.contains_key(&(BACK + n as u64)) {
                feed.events.append(&mut after);
                sweep = None;
                let change = feed.change(time(i, row), BACK + n as u64, 0)?;
                feed.events.push(change);
                row += 1;
            }
        }
        let Some(e) = events.get(k) else { break };
        let mut at = time(i, row);
        row += 1;
        let kind = text(&e[0])?;
        let same = matches!(sweep, Some((side, plan, _)) if kind == "take" && e[1] == *side && e[4] == *plan);
        if !same {
            feed.events.append(&mut after);
            sweep = None;
        }
        match kind {
            "add" => {
                let order = (id(&e[1])?, text(&e[2])?, text(&e[3])?, feed.lots(&e[4])?);
                feed.add(at, order, e[5].as_u64())?;
            }
            // Without the round's orders, trades reach further down the
            // queue. So an order may be gone, or smaller, before this comes.
            "cancel" | "resize" => {
                let oid = id(&e[1])?;
                let lots = match kind {
                    "resize" => feed.lots(&e[2])?,
                    _ => 0,
                };
                if feed.orders.get(&oid).is_some_and(|o| o.2 > lots) {
                    let change = feed.change(at, oid, lots)?;
                    feed.events.push(change);
                }
            }
            "take" => {
                let side = text(&e[1])?;
                at = sweep.get_or_insert((&e[1], &e[4], at)).2;
                feed.take(at, side, text(&e[2])?, feed.lots(&e[3])?, &mut after)?;
            }
            other => return Err(format!("unknown event {other}").into()),
        }
    }
    feed.events.append(&mut after);
    Ok(())
}

/// Run one round's orders against its market. Writes each one's fills to
/// `fills` and returns how many hftbacktest rejected.
fn run(
    feed: &[Event],
    orders: &[Value],
    acts: &[(i64, Act)],
    (tick, lot): (f64, f64),
    fills: &mut [Value],
) -> Result<usize> {
    let asset = L3AssetBuilder::new()
        .data(vec![DataSource::Data(Data::from_data(feed))])
        .latency_model(ConstantLatency::new(0, 0))
        .asset_type(LinearAsset::new(1.0))
        .fee_model(TradingValueFeeModel::new(CommonFees::new(0.0, 0.0)))
        .exchange(ExchangeKind::NoPartialFillExchange)
        .queue_model(L3FIFOQueueModel::new())
        .depth(move || HashMapMarketDepth::new(tick, lot))
        .build()?;
    let mut hbt = Backtest::builder().add_asset(asset).build()?;
    let failed = |what: &str, e: &dyn std::fmt::Debug| format!("hftbacktest: {what}: {e:?}");

    hbt.elapse(0).map_err(|e| failed("start", &e))?;
    for &(at, act) in acts {
        hbt.elapse(at - hbt.current_timestamp())
            .map_err(|e| failed("elapse", &e))?;
        match act {
            Act::Place(n) => {
                let o = &orders[n];
                let (px, sz) = (text(&o["px"])?.parse()?, text(&o["sz"])?.parse()?);
                let (tif, kind) = (TimeInForce::GTX, OrdType::Limit);
                if o["side"] == "bid" {
                    hbt.submit_buy_order(0, n as u64, px, sz, tif, kind, false)
                } else {
                    hbt.submit_sell_order(0, n as u64, px, sz, tif, kind, false)
                }
                .map_err(|e| failed("submit", &e))?;
            }
            Act::Cancel(n) => {
                if hbt.orders(0)[&(n as u64)].cancellable() {
                    hbt.cancel(0, n as u64, false)
                        .map_err(|e| failed("cancel", &e))?;
                }
            }
        }
    }
    match hbt.goto_end() {
        Ok(ElapseResult::EndOfData) => {}
        other => return Err(failed("end", &other).into()),
    }

    let mut rejected = 0;
    for &(_, act) in acts {
        let Act::Place(n) = act else { continue };
        let theirs = &hbt.orders(0)[&(n as u64)];
        // This exchange model fills all of an order or nothing, and it is the
        // only one that hftbacktest has for order-by-order data.
        if theirs.status == Status::Filled {
            fills[n] = json!([[block_at(theirs.exch_timestamp), orders[n]["sz"]]]);
        }
        rejected += usize::from(theirs.status == Status::Expired);
    }
    Ok(rejected)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dir, before_block) = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [dir] => (dir, false),
        [dir, "--before-block"] => (dir, true),
        _ => {
            eprintln!("usage: fill_test_hftbacktest TEST_DIR [--before-block]");
            return ExitCode::from(2);
        }
    };
    let read = |name| std::fs::read_to_string(Path::new(dir).join(name));
    let reply = || answer(&read("market.jsonl")?, &read("orders.jsonl")?, before_block);
    match reply() {
        Ok((fills, rejected)) => {
            print!("{fills}");
            eprintln!("orders rejected on arrival: {rejected}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
