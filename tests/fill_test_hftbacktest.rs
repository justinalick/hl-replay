//! hftbacktest 0.9.4 on the fill test (docs/fill-test.md), through
//! `examples/fill_test_hftbacktest.rs`. The scores in the document are
//! pinned here.

use hyperghost::fill_test::{FillTest, Options, Score, make, score};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeDir, Source, Window};

#[allow(dead_code)] // its `main`
#[path = "../examples/fill_test_hftbacktest.rs"]
mod example;

fn recorded(dir: &str, coin: &str, decimals: u32, unknown_is_cancel: bool) -> FillTest {
    let market = Market::perp(coin, decimals);
    let loaded = NodeDir::new(dir, dir)
        .load(&market, Window::default())
        .unwrap();
    let verified = loaded.verify(ReplayConfig::default()).unwrap();
    let opts = Options {
        unknown_is_cancel,
        ..Options::default()
    };
    make(verified, market.scale, opts).unwrap()
}

/// Found, exact size, right block; wrongly filled among the passed over and
/// the untouched; orders rejected on arrival.
fn scores(t: &FillTest, before_block: bool) -> ([usize; 6], Score) {
    let (reply, rejected) = example::answer(&t.market, &t.orders, before_block).unwrap();
    let s = score(&t.answers, &t.orders, &reply).unwrap();
    let n = [
        s.filled.found,
        s.filled.exact_size,
        s.filled.right_block,
        s.passed_over.wrongly_filled,
        s.untouched.wrongly_filled,
        rejected,
    ];
    (n, s)
}

#[test]
fn hftbacktest_on_the_two_public_recordings() {
    let sol = recorded("tests/fixtures/node", "SOL", 2, true);
    let (n, s) = scores(&sol, false);
    assert_eq!(n, [293, 176, 293, 15, 0, 0]);
    // It fills an order whole or not at all.
    assert_eq!(s.filled.matched, s.filled.real);
    assert_eq!(scores(&sol, true).0, [290, 176, 289, 26, 0, 12]);

    let gold = recorded("tests/fixtures/node_hip3", "xyz:GOLD", 4, false);
    assert_eq!(scores(&gold, false).0, [36, 5, 36, 0, 0, 0]);
    assert_eq!(scores(&gold, true).0, [35, 5, 34, 0, 0, 1]);
}

/// Order 1 rests alone behind order 7. Takers then trade all of order 7 and
/// 1 of order 1's 4. Order 2 joins a price where a later order pays to go
/// ahead of order 9, and the trade ends in that one.
const MARKET: &str = r#"{"bids":[[7,"10.5","5"]],"asks":[[8,"11","1"],[9,"12","2"]]}
{"i":0,"height":null,"time_ns":1,"events":[["cancel",8]]}
{"i":1,"height":null,"time_ns":1,"events":[["add",10,"ask","12","3",9]]}
{"i":2,"height":null,"time_ns":1,"events":[["take","bid","10.5","5"]]}
{"i":3,"height":null,"time_ns":1,"events":[["take","bid","10.5","1"]]}
{"i":4,"height":null,"time_ns":1,"events":[["take","ask","12","3"]]}
"#;
const ORDERS: &str = r#"{"id":1,"side":"bid","px":"10.5","sz":"4","place":[0,0],"cancel":4}
{"id":2,"side":"ask","px":"12","sz":"1","place":[0,1],"cancel":null}
"#;

#[test]
fn what_its_feed_can_not_express() {
    let ours = hyperghost::fill_test::solve(MARKET, ORDERS).unwrap();
    assert_eq!(
        ours,
        "{\"fills\":[[3,\"1\"]],\"id\":1}\n{\"fills\":[],\"id\":2}\n"
    );
    let (theirs, _) = example::answer(MARKET, ORDERS, false).unwrap();
    assert_eq!(
        theirs,
        "{\"fills\":[[3,\"4\"]],\"id\":1}\n{\"fills\":[[4,\"1\"]],\"id\":2}\n"
    );
}

/// Order 1, an ask at 10, is lifted in block 1. Order 2, a bid at 10, arrives
/// after that trade, and nothing trades with it.
const CROSS: &str = r#"{"bids":[[7,"9","5"]],"asks":[[8,"12","5"]]}
{"i":0,"height":null,"time_ns":1,"events":[]}
{"i":1,"height":null,"time_ns":2,"events":[["take","ask","10","1"]]}
{"i":2,"height":null,"time_ns":3,"events":[]}
"#;
const CROSS_ORDERS: &str = r#"{"id":1,"side":"ask","px":"10","sz":"1","place":[0,0],"cancel":null}
{"id":2,"side":"bid","px":"10","sz":"1","place":[1,1],"cancel":2}
"#;

/// Sent before its block, order 2 would cross order 1, which still rests
/// then, and a post-only order that crosses is rejected. Order 1 is not
/// something for it to trade with: both are asked on their own.
#[test]
fn a_listed_order_does_not_trade_with_another() {
    let real = "{\"fills\":[[1,\"1\"]],\"id\":1}\n{\"fills\":[],\"id\":2}\n";
    assert_eq!(
        hyperghost::fill_test::solve(CROSS, CROSS_ORDERS).unwrap(),
        real
    );
    for (before_block, rejected) in [(false, 0), (true, 1)] {
        let theirs = example::answer(CROSS, CROSS_ORDERS, before_block).unwrap();
        assert_eq!(theirs, (real.to_owned(), rejected));
    }
}

/// Order 9 is alone at 10 and a taker sells it 1. The listed bid then
/// arrives at 10, in the same block, and a second sell of 1 hits it.
const BETWEEN: &str = r#"{"bids":[[9,"10","1"]],"asks":[[8,"12","5"]]}
{"i":0,"height":null,"time_ns":1,"events":[["take","bid","10","1"],["take","bid","10","1"]]}
{"i":1,"height":null,"time_ns":2,"events":[]}
"#;
const BETWEEN_ORDERS: &str = r#"{"id":1,"side":"bid","px":"10","sz":"1","place":[0,1],"cancel":null}
"#;

/// Trades in a row on one side are written as one sweep, at one time. Not
/// across an order's arrival: the second trade comes after it.
#[test]
fn a_trade_after_an_order_arrives_can_reach_it() {
    let real = "{\"fills\":[[0,\"1\"]],\"id\":1}\n";
    assert_eq!(
        hyperghost::fill_test::solve(BETWEEN, BETWEEN_ORDERS).unwrap(),
        real
    );
    let theirs = example::answer(BETWEEN, BETWEEN_ORDERS, false).unwrap();
    assert_eq!(theirs, (real.to_owned(), 0));
}

/// The listed bid rests behind order 9. In the block of its cancel a
/// scheduled cancel of another order is listed before a TWAP slice that
/// sells 2.
const SLICE: &str = r#"{"bids":[[9,"10","1"]],"asks":[[8,"12","5"],[7,"13","1"]]}
{"i":0,"height":null,"time_ns":1,"events":[]}
{"i":1,"height":null,"time_ns":2,"events":[["cancel",7],["take","bid","10","2","scheduled"]]}
"#;
const SLICE_ORDERS: &str = r#"{"id":1,"side":"bid","px":"10","sz":"1","place":[0,0],"cancel":1}
"#;

/// A scheduled trade runs before the block's cancels wherever it is listed,
/// so the slice reaches the order.
#[test]
fn a_scheduled_trade_runs_before_a_cancel_wherever_it_is_listed() {
    let real = "{\"fills\":[[1,\"1\"]],\"id\":1}\n";
    assert_eq!(
        hyperghost::fill_test::solve(SLICE, SLICE_ORDERS).unwrap(),
        real
    );
    let theirs = example::answer(SLICE, SLICE_ORDERS, false).unwrap();
    assert_eq!(theirs, (real.to_owned(), 0));
}
