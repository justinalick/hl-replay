//! Market accounting must use one traversal even for cloneable lazy streams.
use std::cell::RefCell;

use hyperghost::market::Market;
use hyperghost::sim::{Liquidity, OrderId, SimFill};
use hyperghost::strategy::{Fees, Pnl};
use hyperghost::{Px, Side, Sz};

#[test]
fn shared_fill_cursor_matches_slice_on_partial_exit() {
    let fill = |id, px, sz, liquidity| SimFill {
        id: OrderId(id),
        block: 1,
        ts_ns: 1,
        px: Px(px),
        sz: Sz(sz),
        liquidity,
    };
    let fills = [
        fill(0, 1000, 100_000, Liquidity::Maker),
        fill(1, 1100, 40_000, Liquidity::Taker),
    ];
    let side = |id: OrderId| if id.0 == 0 { Side::Bid } else { Side::Ask };
    let fees = Fees {
        maker: 0.00015,
        taker: 0.00045,
    };
    let mut hip = Market::perp("xyz:BTC", 5);
    hip.rules.deployer_fee_scale = 1.0;
    for market in [Market::perp("BTC", 5), hip] {
        let expected = Pnl::of_fills_on(&fills, side, fees, &market);
        let cursor = RefCell::new(fills.iter());
        let stream = std::iter::from_fn(|| cursor.borrow_mut().next());
        let actual = Pnl::of_fills_on(stream, side, fees, &market);
        assert_eq!(actual.position, 60_000);
        assert!((actual.cash + 56.0).abs() < 1e-12);
        assert_eq!(actual, expected);
        let share = market.rules.deployer_fee_scale * (100.0 * fees.maker + 44.0 * fees.taker);
        assert!((actual.deployer_fees - share).abs() < 1e-12);
    }
}
