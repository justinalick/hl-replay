//! Unobserved horizons give no estimate, just like unobserved sides.
use hyperghost::study::{Arm, Markout, Span};

#[test]
fn absent_horizons_do_not_panic() {
    let mark = Markout {
        fills: 1,
        notional: 100.0,
        pnl: 1.0,
    };
    let arm = Arm {
        by_side: [vec![mark], vec![mark]],
        ..Arm::default()
    };
    assert_eq!(arm.side_balanced_bps(0), Some(100.0));
    assert_eq!(arm.side_balanced_bps(1), None);
    assert_eq!(Arm::default().side_balanced_bps(0), None);
    let mut span = Span::default();
    span.joint.by_side[0].push(mark);
    assert_eq!(span.gap_bps(0), None);
    assert_eq!(span.gap_ioc_bps(usize::MAX), None);
}
