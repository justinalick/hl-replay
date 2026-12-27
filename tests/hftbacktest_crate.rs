//! The hftbacktest export, run inside hftbacktest itself (the crate, pinned
//! to 0.9.4), on the committed Oxford fixture and on the node fixture.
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
//! hyperghost's. Most fill at the same block time in both. Every other order
//! falls under one of three differences between the two fill rules, and the
//! test checks it against the data:
//!
//! 1. *hftbacktest fills it later.* When a trade prints at a worse price
//!    than a backtest order, hftbacktest walks the prices from the trade up
//!    to the best price of its depth. The depth holds market orders only,
//!    so an order that rests alone at a better price is passed over
//!    (`fill_bid_between` and `fill_ask_between` in its
//!    `backtest/models/queue.rs`; a shortcut taken when fewer backtest
//!    orders rest than there are prices to walk does fill it). hyperghost
//!    fills the order at that trade: the aggressor would have reached it
//!    first.
//! 2. *hftbacktest fills it earlier, against a post-only order.*
//!    hftbacktest matches a backtest order with any order added at a price
//!    that crosses it. Hyperliquid rejects a post-only order that would
//!    cross (DESIGN.md S5), so hyperghost fills nothing and history stays
//!    as it was. When the post-only order arrives in the block where the
//!    test order goes live, hyperghost sorts the test order behind it and
//!    rejects the test order instead.
//! 3. *hftbacktest fills it earlier, against a TWAP slice.* A TWAP slice
//!    runs at the head of its block, before the block's own orders
//!    (DESIGN.md section 7). A test order that goes live in that block is
//!    behind the slice in hyperghost. hftbacktest has no blocks: it got the
//!    order a nanosecond earlier, so the slice trades with it.
//!
//! Node data from 2026 adds two more:
//!
//! 4. *hftbacktest fills it earlier, ahead of a priority add.* For 400 ms
//!    after a post-only order rests, an add at its level that paid for
//!    priority goes ahead of it (`sim::ALO_PRIORITY_WINDOW_NS`; the node
//!    marks such adds with `insertBefore`). hftbacktest's L3 feed has no
//!    field for a placement: it appends every add, so the paid add sits
//!    behind the test order there. The export counts these adds
//!    (`ExportReport::insert_before_adds`).
//! 5. *hftbacktest fills it earlier, in an earlier batch.* A block can
//!    hold several batches. hyperghost places the test order in the last
//!    one (the conservative choice, `sim`), so a trade through its price in
//!    an earlier batch misses it; hftbacktest has no batches.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use hftbacktest::backtest::assettype::LinearAsset;
use hftbacktest::backtest::models::{
    CommonFees, ConstantLatency, L3FIFOQueueModel, TradingValueFeeModel,
};
use hftbacktest::backtest::{Backtest, DataSource, ExchangeKind, L3AssetBuilder};
use hftbacktest::depth::{HashMapMarketDepth, L3MarketDepth, MarketDepth};
use hftbacktest::types::{Bot, ElapseResult, OrdType, Side as HbtSide, Status, TimeInForce};
use hyperghost::hftbacktest::{Converter, NpyWriter, convert};
use hyperghost::node::{self, NodeReader};
use hyperghost::replay::{Replay, ReplayConfig, next_block};
use hyperghost::sim::{self, Flow, OrderId, SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Scale, Side, Sz};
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

/// A verified window: the book before it, its events and its units.
struct Case {
    seed: Book,
    events: Vec<Event>,
    scale: Scale,
    /// Data from after 2026-04-13 needs the priority-fee rules (node data).
    paid: Option<Vec<u64>>,
}

/// The committed Oxford fixture (December 2025, BTC).
fn oxford() -> Case {
    let f = common::load();
    let j = f.reconciled();
    Case {
        seed: j.seeded_book().unwrap(),
        events: j.events,
        scale: f.scale,
        paid: None,
    }
}

/// The committed node fixture (December 2026, SOL), verified against the
/// node's checkpoint at its end.
fn node() -> Case {
    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
    let scale = Scale::perp(2);
    let ck = |h: u64| {
        node::read_checkpoint_file(
            format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
            "SOL",
            scale,
            Some(h),
        )
        .unwrap()
    };
    let base = format!("{DIR}/sol_1260150001_1260160000");
    let data = NodeReader::new("SOL", scale)
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let cks = [ck(1_260_150_000), ck(1_260_160_000)];
    let seed = node::verified_replay(&data, &cks, ReplayConfig::default())
        .unwrap()
        .0
        .into_replay()
        .book()
        .clone();
    Case {
        seed,
        paid: Some(data.paid_taker_blocks.clone()),
        events: data.events,
        scale,
    }
}

/// Write the export of `case` to a file, the way `hyperghost export
/// hftbacktest` does, and return its path.
fn export(case: &Case, name: &str) -> String {
    let mut c = Converter::new(&case.seed, case.scale, 0);
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let mut w = NpyWriter::new(BufWriter::new(File::create(&path).unwrap())).unwrap();
    let mut out = Vec::new();
    c.push(&case.events, &mut out).unwrap();
    c.finish(&mut out);
    w.write(&out).unwrap();
    assert_eq!(out, convert(&case.seed, &case.events, case.scale, 0));
    w.finish().unwrap();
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
    let events: Vec<_> = hyperghost::hftbacktest::read_npy(&bytes)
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

/// hftbacktest ends with the same resting orders as the replay; returns
/// how many.
fn rebuilds_the_same_book(case: &Case, name: &str) -> usize {
    let units = Units::of(case.scale);
    let mut book = case.seed.clone();
    for e in &case.events {
        book.apply(e).unwrap();
    }

    let mut hbt = backtest(&export(case, name), units);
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
    assert_eq!(depth.best_bid_tick(), book.best_bid().unwrap().0);
    assert_eq!(depth.best_ask_tick(), book.best_ask().unwrap().0);
    resting
}

#[test]
fn hftbacktest_rebuilds_the_same_book() {
    assert_eq!(rebuilds_the_same_book(&oxford(), "book.npy"), 2063);
}

/// Node data: the book at the end equals the node's own checkpoint (11,939
/// orders), so hftbacktest's equals it too.
#[test]
fn hftbacktest_rebuilds_the_node_checkpoint() {
    assert_eq!(rebuilds_the_same_book(&node(), "node_book.npy"), 11_939);
}

/// One test order, sent to both simulators.
struct TestOrder {
    side: Side,
    px: Px,
    /// Time of the block it goes live in.
    live_ns: u64,
    /// Its handle in hyperghost's simulator.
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

impl TestOrder {
    /// An add that paid for ALO priority (it carries `insertBefore`) came
    /// to the order's level by time `until`, inside the order's priority
    /// window. hyperghost puts it ahead of the order, which paid no fee;
    /// hftbacktest appends it behind.
    fn jumped_by_priority(&self, events: &[Event], until: u64) -> bool {
        let end = until.min(self.live_ns + sim::ALO_PRIORITY_WINDOW_NS - 1);
        events.iter().any(|e| {
            e.side == self.side
                && e.px == self.px
                && (self.live_ns..=end).contains(&e.ts_ns)
                && matches!(
                    e.kind,
                    EventKind::Add {
                        insert_before: Some(_),
                        ..
                    }
                )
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
    /// Difference 2, in the block where the order goes live: hyperghost
    /// rejects the order.
    rejected: u32,
    /// Difference 3: hftbacktest fills it against a TWAP slice.
    earlier_twap: u32,
    /// Difference 4 (node data from 2026): an add that paid for ALO
    /// priority went in front of the order in hyperghost; hftbacktest put
    /// it behind.
    earlier_priority: u32,
    /// Difference 5 (node data): a trade went through the order's price in
    /// the block it goes live in, in an earlier batch of that block.
    /// hyperghost puts the order in the block's last batch.
    earlier_batch: u32,
    /// Filled in neither.
    neither: u32,
}

/// hftbacktest fills each of the user's orders on its own, so the test
/// orders do not share what traded here either.
fn each_on_its_own() -> SimConfig {
    SimConfig {
        flow: Flow::PerOrder,
        ..SimConfig::default()
    }
}

/// Send the same test orders to both simulators and sort every
/// difference into a named reason, checked against the data.
fn compare(case: &Case, name: &str) -> (usize, u64, Tally) {
    let units = Units::of(case.scale);
    let events = &case.events;

    // hyperghost. After every third block, join the best bid and the best
    // ask with a post-only order of one lot. It goes live in the next
    // block, behind that block's own post-only orders. hftbacktest gets it
    // just before the block instead, so no order is sent where the block
    // places a post-only order at the same price: the two queues would
    // differ by construction.
    let cfg = ReplayConfig {
        check_heights: case.paid.is_none(),
        ..ReplayConfig::default()
    };
    let replay = Replay::new(case.seed.clone(), events, cfg);
    let mut sim = Simulator::unverified(replay, each_on_its_own());
    if let Some(paid) = &case.paid {
        sim = sim.with_paid_takers(paid.iter().copied());
    }
    let mut orders: Vec<TestOrder> = Vec::new();
    let mut blocks: FxHashMap<u64, &[Event]> = FxHashMap::default();
    let mut batches: FxHashMap<u64, u32> = FxHashMap::default();
    while let Some(b) = sim.step() {
        let b = b.unwrap();
        blocks.insert(b.ts_ns, &events[b.start..b.end]);
        batches.insert(b.ts_ns, b.batches);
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
    let anomalies = sim.anomalies();
    let ours: FxHashMap<OrderId, u64> = sim.fills().iter().map(|f| (f.id, f.ts_ns)).collect();

    let theirs = fill_times_in_hftbacktest(&export(case, name), units, &orders);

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
            (Some(_), Some(y)) if o.jumped_by_priority(events, y) => {
                tally.earlier_priority += 1;
            }
            (Some(_), Some(y)) if y == o.live_ns && batches[&y] > 1 => {
                assert!(o.traded_through(blocks[&y]), "{what}: no trade through");
                tally.earlier_batch += 1;
            }
            (Some(_), Some(y)) => {
                assert!(
                    y == o.live_ns && o.swept_by_twap(blocks[&y]),
                    "{what}: hftbacktest filled it earlier for no named reason"
                );
                tally.earlier_twap += 1;
            }
            (None, Some(y)) if sim.order(o.id).status == sim::Status::Rejected => {
                assert!(
                    y == o.live_ns && o.crossed_by_post_only(blocks[&y]),
                    "{what}"
                );
                tally.rejected += 1;
            }
            // hyperghost never fills it: same reasons as above.
            (None, Some(y)) if o.crossed_by_post_only(blocks[&y]) => {
                tally.earlier_post_only += 1;
            }
            (None, Some(y)) if o.jumped_by_priority(events, y) => {
                tally.earlier_priority += 1;
            }
            (None, Some(_)) => panic!("{what}: filled in hftbacktest only, for no named reason"),
            (Some(_), None) => panic!("{what}: filled in hyperghost only"),
        }
    }
    println!(
        "{name}: {} test orders, {anomalies} anomalies: {tally:?}",
        orders.len()
    );
    (orders.len(), anomalies, tally)
}

#[test]
fn test_orders_fill_at_the_same_time_or_for_a_named_reason() {
    assert_eq!(
        compare(&oxford(), "fills.npy"),
        (
            627,
            0,
            Tally {
                same: 473,
                later: 15,
                earlier_post_only: 98,
                rejected: 2,
                earlier_twap: 1,
                earlier_priority: 0,
                earlier_batch: 0,
                neither: 38,
            }
        )
    );
}

/// The node fixture (SOL, 10,000 blocks of December 2026). It has no order
/// statuses, so the time in force of most adds is unknown and hyperghost
/// takes them as post-only (`adds_tif_guessed`): an add that rests across
/// a test order then fills nothing in hyperghost, while hftbacktest fills
/// the order against it. That guess makes difference 2 the largest here;
/// with statuses, the adds that were not post-only would fill in both.
/// No block ends with size owed to a test order (anomalies): in a test
/// order's window a fee-paying add goes ahead of it together with the
/// orders behind it that the add skipped, which paid too (0.5.2; ten in
/// 0.5.0, which moved the add but not what it skipped).
#[test]
fn node_test_orders_fill_at_the_same_time_or_for_a_named_reason() {
    assert_eq!(
        compare(&node(), "node_fills.npy"),
        (
            3755,
            0,
            Tally {
                same: 842,
                later: 20,
                earlier_post_only: 2676,
                rejected: 37,
                earlier_twap: 0,
                earlier_priority: 53,
                earlier_batch: 2,
                neither: 125,
            }
        )
    );
}
