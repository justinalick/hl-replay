//! The hftbacktest export, run inside hftbacktest itself (the crate, pinned
//! to 0.9.4), on the committed fixture.
//!
//! `hftbacktest_export.rs` reads the exported file back with a reader of
//! its own. Here hftbacktest reads it, and the tests ask two things.
//!
//! **Does hftbacktest rebuild the same book?** Yes. After the last event it
//! holds the same resting orders as the replay, each with the same side,
//! price and size.
//!
//! **Does a resting order fill at the same time in both simulators?** The
//! same post-only orders of one lot go to hftbacktest's simulator and to
//! hl-replay's. Most fill at the same block time in both. Every other order
//! falls under one of three differences between the two fill rules, and the
//! test checks it against the data:
//!
//! 1. *hftbacktest fills it later.* When a trade prints at a worse price
//!    than a backtest order, hftbacktest walks the prices from the trade up
//!    to the best price of its depth. The depth holds market orders only,
//!    so an order that rests alone at a better price is passed over
//!    (`fill_bid_between` and `fill_ask_between` in its
//!    `backtest/models/queue.rs`; a shortcut taken when fewer backtest
//!    orders rest than there are prices to walk does fill it). hl-replay
//!    fills the order at that trade: the aggressor would have reached it
//!    first.
//! 2. *hftbacktest fills it earlier, against a post-only order.*
//!    hftbacktest matches a backtest order with any order added at a price
//!    that crosses it. Hyperliquid rejects a post-only order that would
//!    cross (DESIGN.md S5), so hl-replay fills nothing and history stays
//!    as it was. When the post-only order arrives in the block where the
//!    test order goes live, hl-replay sorts the test order behind it and
//!    rejects the test order instead.
//! 3. *hftbacktest fills it earlier, against a TWAP slice.* A TWAP slice
//!    runs at the head of its block, before the block's own orders
//!    (DESIGN.md section 7). A test order that goes live in that block is
//!    behind the slice in hl-replay. hftbacktest has no blocks: it got the
//!    order a nanosecond earlier, so the slice trades with it.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use hftbacktest::backtest::assettype::LinearAsset;
use hftbacktest::backtest::models::{
    CommonFees, ConstantLatency, L3FIFOQueueModel, TradingValueFeeModel,
};
use hftbacktest::backtest::{Backtest, DataSource, ExchangeKind, L3AssetBuilder};
use hftbacktest::depth::{HashMapMarketDepth, L3MarketDepth, MarketDepth};
use hftbacktest::types::{Bot, ElapseResult, OrdType, Side as HbtSide, Status, TimeInForce};
use hl_replay::hftbacktest::{convert, write_npy};
use hl_replay::oxford::Joined;
use hl_replay::replay::{Replay, ReplayConfig, next_block};
use hl_replay::sim::{self, OrderId, SimConfig, Simulator, Tif};
use hl_replay::{Class, Event, EventKind, Px, Scale, Side, Sz};
use rustc_hash::FxHashMap;

#[allow(missing_docs, dead_code)]
mod common;

/// Price and size units of the feed: hftbacktest works in `f64`.
#[derive(Clone, Copy)]
struct Units {
    tick: f64,
    lot: f64,
}

impl Units {
    fn of(scale: Scale) -> Self {
        let unit = |decimals: u32| 10f64.powi(-i32::try_from(decimals).unwrap());
        Self {
            tick: unit(scale.px_decimals),
            lot: unit(scale.sz_decimals),
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn price(self, px: Px) -> f64 {
        px.0 as f64 * self.tick
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn lots(self, qty: f64) -> u64 {
        (qty / self.lot).round() as u64
    }
}

/// Write the export of `joined` to a file and return its path.
fn export(joined: &Joined, scale: Scale, name: &str) -> String {
    let events = convert(&joined.seeded_book().unwrap(), &joined.events, scale, 0);
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let mut w = BufWriter::new(File::create(&path).unwrap());
    write_npy(&mut w, &events).unwrap();
    w.flush().unwrap();
    path.to_str().unwrap().to_owned()
}

/// The exported file as hftbacktest reads it.
#[cfg(not(windows))]
fn source(path: &str) -> DataSource<hftbacktest::types::Event> {
    DataSource::File(path.to_owned())
}

/// hftbacktest 0.9.4 cannot open a file on Windows: `read_npy_file` calls
/// `sync_all` on a read-only handle, which Windows refuses with "Access is
/// denied" (os error 5). There the test reads the same file with this
/// crate's reader and hands hftbacktest its records.
#[cfg(windows)]
fn source(path: &str) -> DataSource<hftbacktest::types::Event> {
    let bytes = std::fs::read(path).unwrap();
    let events: Vec<_> = hl_replay::hftbacktest::read_npy(&bytes)
        .unwrap()
        .into_iter()
        .map(|e| hftbacktest::types::Event {
            ev: e.ev,
            exch_ts: e.exch_ts,
            local_ts: e.local_ts,
            px: e.px,
            qty: e.qty,
            order_id: e.order_id,
            ival: e.ival,
            fval: e.fval,
        })
        .collect();
    DataSource::Data(hftbacktest::backtest::data::Data::from_data(&events))
}

/// hftbacktest over the exported feed: its L3 queue model, the exchange
/// model that fills whole orders, no latency and no fees.
fn backtest(path: &str, units: Units) -> Backtest<HashMapMarketDepth> {
    let asset = L3AssetBuilder::new()
        .data(vec![source(path)])
        .latency_model(ConstantLatency::new(0, 0))
        .asset_type(LinearAsset::new(1.0))
        .fee_model(TradingValueFeeModel::new(CommonFees::new(0.0, 0.0)))
        .exchange(ExchangeKind::NoPartialFillExchange)
        .queue_model(L3FIFOQueueModel::new())
        .depth(move || HashMapMarketDepth::new(units.tick, units.lot))
        .build()
        .unwrap();
    Backtest::builder().add_asset(asset).build().unwrap()
}

#[test]
fn hftbacktest_rebuilds_the_same_book() {
    let f = common::load();
    let (j, units) = (f.reconciled(), Units::of(f.scale));
    let mut book = j.seeded_book().unwrap();
    for e in &j.events {
        book.apply(e).unwrap();
    }

    let mut hbt = backtest(&export(&j, f.scale, "book.npy"), units);
    assert!(matches!(hbt.goto_end(), Ok(ElapseResult::EndOfData)));
    let depth = hbt.depth(0);
    let theirs = depth.orders();

    let mut resting = 0;
    for (side, want) in [(Side::Bid, HbtSide::Buy), (Side::Ask, HbtSide::Sell)] {
        for (px, _) in book.levels_best_first(side) {
            for (oid, sz) in book.level_orders(side, px) {
                let o = theirs
                    .get(&oid)
                    .unwrap_or_else(|| panic!("hftbacktest lacks order {oid}"));
                assert_eq!(o.side, want, "order {oid}");
                assert_eq!(
                    (o.price_tick, units.lots(o.qty)),
                    (px.0, sz.0),
                    "order {oid}"
                );
                resting += 1;
            }
        }
    }
    assert_eq!(
        theirs.len(),
        resting,
        "hftbacktest has orders the replay lacks"
    );
    assert_eq!(resting, 2063);
    assert_eq!(depth.best_bid_tick(), book.best_bid().unwrap().0);
    assert_eq!(depth.best_ask_tick(), book.best_ask().unwrap().0);
}

/// One test order, sent to both simulators.
struct TestOrder {
    side: Side,
    px: Px,
    /// Time of the block it goes live in.
    live_ns: u64,
    /// Its handle in hl-replay's simulator.
    id: OrderId,
}

impl TestOrder {
    /// `px` is a worse price than the order's, so a trade there on the
    /// order's side went through it.
    fn is_through(&self, px: Px) -> bool {
        match self.side {
            Side::Bid => px < self.px,
            Side::Ask => px > self.px,
        }
    }

    /// A trade on the order's side printed through its price.
    fn traded_through(&self, block: &[Event]) -> bool {
        block.iter().any(|e| {
            e.side == self.side && matches!(e.kind, EventKind::Fill { .. }) && self.is_through(e.px)
        })
    }

    /// A post-only order was placed on the other side at a price that
    /// crosses the order.
    fn crossed_by_post_only(&self, block: &[Event]) -> bool {
        block.iter().any(|e| {
            let crosses = match self.side {
                Side::Bid => e.px <= self.px,
                Side::Ask => e.px >= self.px,
            };
            e.side != self.side
                && e.class == Class::Maker
                && matches!(e.kind, EventKind::Add { .. })
                && crosses
        })
    }

    /// The block opens with a TWAP slice that trades at the order's price
    /// or through it.
    fn swept_by_twap(&self, block: &[Event]) -> bool {
        block
            .iter()
            .take_while(|e| e.class == Class::Lead)
            .any(|e| {
                e.side == self.side
                    && matches!(e.kind, EventKind::Fill { .. })
                    && (e.px == self.px || self.is_through(e.px))
            })
    }
}

/// Send the orders to hftbacktest, each one nanosecond before the block it
/// goes live in. Returns the time at which each was filled, if it was.
fn fill_times_in_hftbacktest(path: &str, units: Units, orders: &[TestOrder]) -> Vec<Option<u64>> {
    let mut hbt = backtest(path, units);
    hbt.elapse(0).unwrap();
    for (id, o) in (0u64..).zip(orders) {
        let at = i64::try_from(o.live_ns).unwrap() - 1;
        hbt.elapse(at - hbt.current_timestamp()).unwrap();
        let px = units.price(o.px);
        let (tif, kind) = (TimeInForce::GTX, OrdType::Limit);
        match o.side {
            Side::Bid => hbt.submit_buy_order(0, id, px, units.lot, tif, kind, false),
            Side::Ask => hbt.submit_sell_order(0, id, px, units.lot, tif, kind, false),
        }
        .unwrap();
    }
    assert!(matches!(hbt.goto_end(), Ok(ElapseResult::EndOfData)));
    let theirs = hbt.orders(0);
    (0u64..)
        .zip(orders)
        .map(|(id, _)| {
            let o = &theirs[&id];
            (o.status == Status::Filled).then(|| u64::try_from(o.exch_timestamp).unwrap())
        })
        .collect()
}

/// How the two simulators compare over all test orders.
#[derive(Debug, Default, PartialEq, Eq)]
struct Tally {
    /// Filled in both at the same block time.
    same: u32,
    /// Difference 1: hftbacktest passes over the order and fills it later.
    later: u32,
    /// Difference 2: hftbacktest fills it against a post-only order.
    earlier_post_only: u32,
    /// Difference 2, in the block where the order goes live: hl-replay
    /// rejects the order.
    rejected: u32,
    /// Difference 3: hftbacktest fills it against a TWAP slice.
    earlier_twap: u32,
    /// Filled in neither.
    neither: u32,
}

#[test]
fn test_orders_fill_at_the_same_time_or_for_a_named_reason() {
    let f = common::load();
    let (j, units) = (f.reconciled(), Units::of(f.scale));
    let events = &j.events;

    // hl-replay. After every third block, join the best bid and the best
    // ask with a post-only order of one lot. It goes live in the next
    // block, behind that block's own post-only orders. hftbacktest gets it
    // just before the block instead, so no order is sent where the block
    // places a post-only order at the same price: the two queues would
    // differ by construction.
    let replay = Replay::new(j.seeded_book().unwrap(), events, ReplayConfig::default());
    let mut sim = Simulator::unverified(replay, SimConfig::default());
    let mut orders: Vec<TestOrder> = Vec::new();
    let mut blocks: FxHashMap<u64, &[Event]> = FxHashMap::default();
    while let Some(b) = sim.step() {
        let b = b.unwrap();
        blocks.insert(b.ts_ns, &events[b.start..b.end]);
        let Some(next) = next_block(events, b.end, b.index + 1) else {
            break;
        };
        if b.index == 0 || b.index % 3 != 0 {
            continue;
        }
        for side in [Side::Bid, Side::Ask] {
            let px = match side {
                Side::Bid => sim.book().best_bid().unwrap(),
                Side::Ask => sim.book().best_ask().unwrap(),
            };
            let same_queue = !events[next.start..next.end].iter().any(|e| {
                e.class == Class::Maker
                    && e.side == side
                    && e.px == px
                    && matches!(e.kind, EventKind::Add { .. })
            });
            if same_queue {
                let id = sim.submit(side, px, Sz(1), Tif::Alo);
                orders.push(TestOrder {
                    side,
                    px,
                    live_ns: next.ts_ns,
                    id,
                });
            }
        }
    }
    assert_eq!(sim.anomalies(), 0);
    let ours: FxHashMap<OrderId, u64> = sim.fills().iter().map(|f| (f.id, f.ts_ns)).collect();

    let theirs = fill_times_in_hftbacktest(&export(&j, f.scale, "fills.npy"), units, &orders);

    let mut tally = Tally::default();
    for (o, &theirs) in orders.iter().zip(&theirs) {
        let what = format!("{:?} at {:?}, live at {}", o.side, o.px, o.live_ns);
        match (ours.get(&o.id).copied(), theirs) {
            (None, None) => tally.neither += 1,
            (Some(x), Some(y)) if x == y => tally.same += 1,
            (Some(x), Some(y)) if x < y => {
                assert!(o.traded_through(blocks[&x]), "{what}: no trade through");
                tally.later += 1;
            }
            (Some(_), Some(y)) if o.crossed_by_post_only(blocks[&y]) => {
                tally.earlier_post_only += 1;
            }
            (Some(_), Some(y)) => {
                assert!(
                    y == o.live_ns && o.swept_by_twap(blocks[&y]),
                    "{what}: hftbacktest filled it earlier for no named reason"
                );
                tally.earlier_twap += 1;
            }
            (None, Some(y)) => {
                assert_eq!(sim.order(o.id).status, sim::Status::Rejected, "{what}");
                assert!(
                    y == o.live_ns && o.crossed_by_post_only(blocks[&y]),
                    "{what}"
                );
                tally.rejected += 1;
            }
            (Some(_), None) => panic!("{what}: filled in hl-replay only"),
        }
    }
    println!("{} test orders: {tally:?}", orders.len());
    assert_eq!(orders.len(), 627);
    assert_eq!(
        tally,
        Tally {
            same: 473,
            later: 15,
            earlier_post_only: 98,
            rejected: 2,
            earlier_twap: 1,
            neither: 38,
        }
    );
}
