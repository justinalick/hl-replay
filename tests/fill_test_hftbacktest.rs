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
    assert_eq!(scores(&sol, true).0, [290, 176, 289, 26, 2, 10]);

    let gold = recorded("tests/fixtures/node_hip3", "xyz:GOLD", 4, false);
    assert_eq!(scores(&gold, false).0, [36, 5, 36, 0, 0, 0]);
    assert_eq!(scores(&gold, true).0, [36, 5, 34, 0, 0, 0]);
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
