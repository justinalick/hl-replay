//! Allocate aggressor flow to the visible resting queue in a scratch book.

use super::Flow;
use hyperghost::{Book, Side, Sz};

/// Prints trade at one reported price. Submitted orders instead sweep the
/// opposite side through their limit. Leave zero-sized nodes in place so
/// subsequent removes and priority anchors still find the original order.
pub(super) fn consume(
    book: &mut Book,
    flow: Flow,
    exact_price: bool,
) -> Result<Vec<(u64, u64)>, String> {
    let maker = match flow.side {
        Side::Bid => Side::Ask,
        Side::Ask => Side::Bid,
    };
    let mut remaining = flow.sz.0;
    let mut fills = Vec::new();
    // Plan from one immutable traversal. A filled node must remain as a
    // priority anchor, so looking up the best price after each fill would
    // repeatedly scan the same exhausted levels.
    let mut take = |price| {
        for (oid, before) in book.iter_level_orders(maker, price) {
            let lots = remaining.min(before.0);
            if lots == 0 {
                continue;
            }
            fills.push((oid, lots));
            remaining -= lots;
            if remaining == 0 {
                break;
            }
        }
        remaining == 0
    };
    if exact_price {
        take(flow.px);
    } else {
        for (price, level) in book.levels_best_first(maker) {
            let marketable = match maker {
                Side::Ask => price <= flow.px,
                Side::Bid => price >= flow.px,
            };
            if !marketable || (level.total > 0 && take(price)) {
                break;
            }
        }
    }
    for &(oid, lots) in &fills {
        let before = book.size_of(oid).ok_or("missing planned order")?;
        book.fill(oid, before, Sz(before.0 - lots))
            .map_err(|e| e.to_string())?;
    }
    Ok(fills)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperghost::Px;

    fn order(side: Side, price: i64, lots: u64) -> Flow {
        Flow {
            side,
            px: Px(price),
            sz: Sz(lots),
            lead: false,
        }
    }

    #[test]
    fn print_respects_priority_and_never_spills_or_reuses_size() {
        let mut book = Book::default();
        book.add(1, Side::Ask, Px(101), Sz(3), None).unwrap();
        book.add(2, Side::Ask, Px(101), Sz(2), Some(1)).unwrap();
        book.add(3, Side::Ask, Px(100), Sz(6), None).unwrap();
        book.add(4, Side::Ask, Px(102), Sz(6), None).unwrap();
        book.add(5, Side::Bid, Px(99), Sz(6), None).unwrap();
        let buy = order(Side::Bid, 101, 4);
        assert_eq!(consume(&mut book, buy, true).unwrap(), [(2, 2), (1, 2)]);
        assert_eq!(book.size_of(1), Some(Sz(1)));
        assert_eq!(consume(&mut book, buy, true).unwrap(), [(1, 1)]);
        assert_eq!(consume(&mut book, buy, true).unwrap(), Vec::new());
        for oid in [3, 4, 5] {
            assert_eq!(book.size_of(oid), Some(Sz(6)));
        }
    }

    #[test]
    fn sell_sweeps_best_bids_first_then_stops_at_limit() {
        let mut book = Book::default();
        for (oid, price) in [(1, 99), (2, 100), (3, 101), (4, 100)] {
            book.add(oid, Side::Bid, Px(price), Sz(2), None).unwrap();
        }
        book.add(5, Side::Ask, Px(102), Sz(3), None).unwrap();
        let sell = order(Side::Ask, 100, 9);
        assert_eq!(
            consume(&mut book, sell, false).unwrap(),
            [(3, 2), (2, 2), (4, 2)]
        );
        assert_eq!(consume(&mut book, sell, false).unwrap(), Vec::new());
        assert_eq!(book.size_of(1), Some(Sz(2)));
        assert_eq!(book.size_of(5), Some(Sz(3)));
    }

    #[test]
    fn buy_stops_partway_through_the_last_marketable_level() {
        let mut book = Book::default();
        book.add(1, Side::Ask, Px(101), Sz(3), None).unwrap();
        book.add(2, Side::Ask, Px(100), Sz(1), None).unwrap();
        book.add(3, Side::Ask, Px(102), Sz(5), None).unwrap();
        let buy = order(Side::Bid, 101, 3);
        assert_eq!(consume(&mut book, buy, false).unwrap(), [(2, 1), (1, 2)]);
        assert_eq!(consume(&mut book, buy, false).unwrap(), [(1, 1)]);
        assert_eq!(book.best_ask(), Some(Px(102)));
    }

    #[test]
    fn deep_sweep_skips_emptied_levels_and_keeps_priority_anchors() {
        let mut book = Book::default();
        for i in 1..=1024 {
            book.add(i, Side::Ask, Px(i64::try_from(i).unwrap()), Sz(2), None)
                .unwrap();
        }
        let buy = order(Side::Bid, 1023, 2045);
        let fills = consume(&mut book, buy, false).unwrap();
        assert_eq!(fills.len(), 1023);
        assert_eq!(fills[0], (1, 2));
        assert_eq!(fills[1022], (1023, 1));
        book.add(1025, Side::Ask, Px(101), Sz(1), Some(101))
            .unwrap();
        assert_eq!(
            consume(&mut book, buy, false).unwrap(),
            [(1025, 1), (1023, 1)]
        );
        assert_eq!(book.best_ask(), Some(Px(1024)));
        assert_eq!(book.size_of(101), Some(Sz(0)));
    }
}
