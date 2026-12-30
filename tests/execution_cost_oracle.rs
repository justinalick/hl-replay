//! Independent lot-by-lot checks for the aggregate displayed-depth walk.
use hyperghost::execution_cost::{Request, snapshot};

// Deliberately unsorted. At mid 10,000 each price unit is exactly one bp.
const DEPTH: &str = r#"{"market":"X","sz_decimals":0,
    "bids":[["9975","1"],["9999","2"],["9995","3"]],
    "asks":[["10005","3"],["10025","1"],["10001","2"]]}"#;

fn request(direction: &str, size: Option<u64>, budget: Option<u64>) -> Request {
    Request {
        side: direction.into(),
        size: size.map(|x| x.to_string()),
        quote_budget: budget.map(|x| x.to_string()),
        limit: None,
        limit_bps: None,
        fee_bps: 3.0,
    }
}

fn check_lots(direction: &str, size: Option<u64>, budget: Option<u64>) {
    let price = |distance| {
        if direction == "buy" {
            10_000 + distance
        } else {
            10_000 - distance
        }
    };
    for cap in [0_u64, 1, 4, 5, 24, 25, 26] {
        let mut filled = 0;
        let mut gross = 0;
        for distance in [1, 1, 5, 5, 5, 25] {
            let px = price(distance);
            if distance > cap || Some(filled) == size || budget.is_some_and(|b| gross + px > b) {
                break;
            }
            filled += 1;
            gross += px;
        }
        let mut r = request(direction, size, budget);
        r.limit = Some(price(cap).to_string());
        let report = snapshot(DEPTH, &r).unwrap();
        assert_eq!(report["filled"], filled.to_string());
        assert_eq!(report["quote"], gross.to_string());
        if let Some(n) = size {
            assert_eq!(report["remaining_size"], (n - filled).to_string());
        }
        if let Some(b) = budget {
            assert_eq!(report["remaining_budget"], (b - gross).to_string());
        }
        r.limit = None;
        r.limit_bps = Some(u32::try_from(cap).unwrap());
        assert_eq!(snapshot(DEPTH, &r).unwrap(), report);
    }
}

#[test]
fn absolute_and_relative_caps_match_individual_lot_walk() {
    for n in 1..=7 {
        check_lots("buy", Some(n), None);
        check_lots("sell", Some(n), None);
    }
    // Probe each affordable prefix and the neighboring budgets.
    let mut total = 0;
    for price in [10001, 10001, 10005, 10005, 10005, 10025] {
        total += price;
        for budget in [total - 1, total, total + 1] {
            check_lots("buy", None, Some(budget));
        }
    }
}

#[test]
fn stop_when_multiple_constraints_bind() {
    // After exactly two lots, the next level is outside the cap. Exact
    // exhaustion wins, then sub-lot dust, then the price cap.
    for (cash, expected) in [
        (20002, "complete"),
        (20003, "lot_rounding"),
        (30003, "limit"),
    ] {
        let mut r = request("buy", None, Some(cash));
        r.limit = Some("10001".into());
        let report = snapshot(DEPTH, &r).unwrap();
        assert_eq!(report["stop"], expected);
        assert_eq!(report["filled"], "2");
    }
}

#[test]
fn capacity_overflow_is_rejected_even_when_the_order_is_small() {
    // Each p*q fits in i128, but summing two such levels in the same
    // capacity band does not. A tiny order still requests all bands.
    let book = r#"{"market":"X","sz_decimals":6,
        "bids":[["9223372036854775805","1"]],
        "asks":[["9223372036854775806","18446744073709.551615"],
                ["9223372036854775807","18446744073709.551615"]]}"#;
    let r = request("buy", Some(1), None);
    assert_eq!(snapshot(book, &r).unwrap_err(), "depth overflow");
}

#[test]
fn nonpositive_opposite_best_price_cannot_set_the_midpoint() {
    use hyperghost::execution_cost::walk;
    use hyperghost::{Book, Px, Scale, Side, Sz};

    let r = request("buy", Some(1), None);
    for bid in [0, -100] {
        let mut book = Book::with_capacity(2, 2);
        book.add(1, Side::Bid, Px(bid), Sz(1_000_000), None)
            .unwrap();
        book.add(2, Side::Ask, Px(100), Sz(1_000_000), None)
            .unwrap();
        let report = walk(&book, Scale::perp(6), &r);
        assert!(report.is_err(), "accepted bid {bid}: {report:?}");
    }
}

#[test]
fn off_grid_cost_inputs_never_round_up_to_a_whole_lot() {
    // The node stream can print noisy sizes. A budget, order or displayed
    // depth supplied to the calculator must retain its exact decimal cap.
    let mut r = request("buy", None, None);
    r.quote_budget = Some("10000.999999999999".into());
    assert_eq!(snapshot(DEPTH, &r).unwrap_err(), "invalid quote budget");
    r.quote_budget = Some("10001.0000000".into());
    assert_eq!(snapshot(DEPTH, &r).unwrap()["quote"], "10001");

    r.quote_budget = None;
    r.size = Some("0.9999999999999999".into());
    assert_eq!(snapshot(DEPTH, &r).unwrap_err(), "invalid base size");
    r.size = Some("1.00".into());
    let noise = DEPTH.replace("\"10001\",\"2\"", "\"10001\",\"1.9999999999999998\"");
    assert_eq!(snapshot(&noise, &r).unwrap_err(), "invalid depth size");
    assert_eq!(snapshot(DEPTH, &r).unwrap()["filled"], "1");
}
