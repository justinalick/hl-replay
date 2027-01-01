//! A horizon with no observations cannot produce a balanced estimate.
use hyperghost::study::Markout;
use hyperghost::toxicity::Cell;

#[test]
fn missing_horizons_on_either_side_have_no_markout() {
    let mark = Markout {
        fills: 1,
        notional: 100.0,
        pnl: 1.0,
    };
    let mut c = Cell::default();
    assert_eq!(c.side_balanced_bps(0), None);
    c.by_side[0].push(mark);
    assert_eq!(c.side_balanced_bps(0), None);
    c.by_side[1].push(mark);
    assert_eq!(c.side_balanced_bps(0), Some(100.0));
    assert_eq!(c.side_balanced_bps(usize::MAX), None);
}
