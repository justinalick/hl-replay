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

/// The market without the listed orders, as hftbacktest's feed.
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

/// When a block's cancels of listed orders arrive: after the scheduled trades
/// that open it, before everything else.
fn cancels_at(block: usize, events: &[Value]) -> i64 {
    let open = events.iter().take_while(|e| e[4] == "scheduled").count();
    time(block, open) - 1
}

/// What the strategy does, in time order: place or cancel order `n`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Act {
    Place(usize),
    Cancel(usize),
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

    // hftbacktest wants the market's price and size steps.
    let resting = || {
        let sides = ["bids", "asks"].into_iter();
        sides.flat_map(|s| opening[s].as_array().into_iter().flatten())
    };
    let tick = unit(resting().filter_map(|o| o[1].as_str()));
    let events_of = |b: &'_ Value| b["events"].as_array().cloned().unwrap_or_default();
    let mut sizes: Vec<String> = resting()
        .filter_map(|o| o[2].as_str().map(str::to_owned))
        .collect();
    let mut prices: Vec<String> = Vec::new();
    for e in blocks.iter().flat_map(events_of) {
        let (px, sz) = match e[0].as_str() {
            Some("add") => (e[3].as_str(), e[4].as_str()),
            Some("take") => (e[2].as_str(), e[3].as_str()),
            Some("resize") => (None, e[2].as_str()),
            _ => (None, None),
        };
        prices.extend(px.map(str::to_owned));
        sizes.extend(sz.map(str::to_owned));
    }
    let tick = tick.min(unit(prices.iter().map(String::as_str)));
    let lot = unit(sizes.iter().map(String::as_str));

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
    let mut cancel_time = Vec::with_capacity(blocks.len());
    for (i, block) in blocks.iter().enumerate() {
        write_block(&mut feed, i, rows(&block["events"])?)?;
        cancel_time.push(cancels_at(i, rows(&block["events"])?));
    }

    let mut acts: Vec<(i64, Act)> = Vec::new();
    for (n, o) in orders.iter().enumerate() {
        let (block, row) = (index(&o["place"][0])?, index(&o["place"][1])?);
        let row = if before_block { 0 } else { row };
        acts.push((time(block, row) - 1, Act::Place(n)));
        if !o["cancel"].is_null() {
            let block = index(&o["cancel"])?;
            let at = if before_block {
                time(block, 0) - 1
            } else {
                *cancel_time.get(block).ok_or("a cancel outside the test")?
            };
            acts.push((at, Act::Cancel(n)));
        }
    }
    acts.sort_unstable();
    run(&feed.events, &orders, &acts, tick, lot)
}

fn write_block(feed: &mut Feed, i: usize, events: &[Value]) -> Result<()> {
    // One taker can sweep several prices: trades in a row on one side are one
    // sweep, at one time. A scheduled trade is another taker's.
    let mut sweep: Option<(&Value, &Value, i64)> = None;
    let mut after = Vec::new();
    for (k, e) in events.iter().enumerate() {
        let mut at = time(i, k);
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
            // Without the listed orders, trades reach further down the queue.
            // So an order may be gone, or smaller, before this comes.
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

fn run(
    feed: &[Event],
    orders: &[Value],
    acts: &[(i64, Act)],
    tick: f64,
    lot: f64,
) -> Result<(String, usize)> {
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

    let (mut out, mut rejected) = (String::new(), 0);
    for (n, o) in orders.iter().enumerate() {
        let theirs = &hbt.orders(0)[&(n as u64)];
        // This exchange model fills all of an order or nothing, and it is the
        // only one that hftbacktest has for order-by-order data.
        let fills = match theirs.status {
            Status::Filled => json!([[block_at(theirs.exch_timestamp), o["sz"]]]),
            _ => json!([]),
        };
        rejected += usize::from(theirs.status == Status::Expired);
        writeln!(out, "{}", json!({"id": o["id"], "fills": fills}))?;
    }
    Ok((out, rejected))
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
