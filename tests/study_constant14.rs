//! An identical leave-one-out statistic has zero standard error.
use hyperghost::study::{Report, Span, SpanArm};

#[test]
fn identical_fractional_shares_have_zero_interval_width() {
    let span = Span {
        joint: SpanArm {
            size: 1.0,
            ..SpanArm::default()
        },
        baseline: SpanArm {
            size: 10.0,
            ..SpanArm::default()
        },
        ..Span::default()
    };
    let mut report = Report {
        minutes: vec![span; 100],
        ..Report::default()
    };
    let estimate = report.jackknife(1).share.unwrap();
    assert_eq!(estimate.leave_one_out, (0.1, 0.1));
    assert_eq!((estimate.lo, estimate.hi), (0.1, 0.1));
    report.minutes[0].joint.size += 1.0e-10;
    let varied = report.jackknife(1).share.unwrap();
    assert!(varied.lo < varied.hi);
}
