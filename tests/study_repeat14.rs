//! Removing any of several identical decimal measurements has the same effect.
use hyperghost::study::{Markout, Report, Span, SpanArm};

#[test]
fn repeated_decimal_spans_have_identical_delete_one_estimates() {
    for n in [7, 100, 1000] {
        for (a, b) in [(0.1, 1.0), (0.3, 0.7)] {
            let arm = |size| {
                let m = Markout {
                    fills: 1,
                    notional: b,
                    pnl: size,
                };
                SpanArm {
                    size,
                    by_side: [vec![m], vec![m]],
                    ..SpanArm::default()
                }
            };
            let mut r = Report {
                horizons_ns: vec![0],
                minutes: vec![
                    Span {
                        joint: arm(a),
                        baseline: arm(b),
                        ..Span::default()
                    };
                    n
                ],
                ..Report::default()
            };
            // The two other arms play no part in these estimates.
            r.minutes[0].post_only.size = 4.0;
            let j = r.jackknife(1);
            let marks = j.markouts[0].unwrap();
            for estimate in [j.share.unwrap(), marks.joint, marks.baseline, marks.gap] {
                assert_eq!(estimate.lo.to_bits(), estimate.hi.to_bits());
                let (lo, hi) = estimate.leave_one_out;
                assert_eq!(lo.to_bits(), hi.to_bits(), "n={n}: {estimate:?}");
            }
            r.minutes[0].joint.size += 1.0e-9;
            let j = r.jackknife(1);
            let (lo, hi) = j.share.unwrap().leave_one_out;
            assert!(lo < hi);
            let (lo, hi) = j.markouts[0].unwrap().gap.leave_one_out;
            assert_eq!(lo.to_bits(), hi.to_bits());
            r.minutes[1].baseline.by_side[1][0].pnl += 1.0e-9;
            let marks = r.jackknife(1).markouts[0].unwrap();
            assert!(marks.baseline.lo < marks.baseline.hi);
            assert!(marks.gap.lo < marks.gap.hi);
            assert_eq!(marks.joint.lo.to_bits(), marks.joint.hi.to_bits());
        }
    }
}
