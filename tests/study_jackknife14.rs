//! Excluding a dominant span must expose the residual orders.
use hyperghost::study::{Report, Span, SpanArm};

#[test]
fn partial_span_survives_a_much_larger_neighbor() {
    let minute = |size| Span {
        joint: SpanArm {
            size: 1.0,
            ..SpanArm::default()
        },
        baseline: SpanArm {
            size,
            ..SpanArm::default()
        },
        ..Span::default()
    };
    // Three spans with baseline sizes 2, 2^60 and 1. The final
    // minute stands alone. Subtracting the middle from the total
    // would lose all three remaining units to rounding.
    let huge = 2.0_f64.powi(59);
    let r = Report {
        minutes: vec![
            minute(1.0),
            minute(1.0),
            minute(huge),
            minute(huge),
            minute(1.0),
        ],
        ..Report::default()
    };
    let estimate = r.jackknife(2);
    assert_eq!(estimate.spans, 3);
    assert_eq!(
        estimate.share.unwrap().leave_one_out,
        (3.0 / (2.0 * huge), 1.0)
    );
}
