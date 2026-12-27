//! M3 cancels-before-takers study on the committed fixture.

use hyperghost::study::{
    Arm, DEFAULT_HORIZONS_NS, Report, SourceSums, Span, cancels_before_takers,
    cancels_before_takers_with_iocs, unfilled_iocs,
};

#[allow(missing_docs, dead_code)]
mod common;

fn run() -> Report {
    let f = common::load();
    let (scale, j) = (f.scale, f.reconciled());
    cancels_before_takers(
        j.seeded_book().unwrap(),
        &j.events,
        scale,
        &DEFAULT_HORIZONS_NS,
    )
    .unwrap()
}

#[test]
fn study_is_deterministic_and_bounded() {
    let r = run();
    assert_eq!(r, run());
    println!("{r:#?}");
    assert_eq!(r.anomalies, 0);
    assert_eq!((r.blocks, r.batches), (1776, 1782));
    assert!(r.cancels_with_takers <= r.cancels);
    // A cancel that moves to a random point among the takers is exposed to
    // a subset of what it sees when it moves after all of them.
    assert!(r.random.fills <= r.after_all.fills);
    assert!(r.random.size <= r.after_all.size + 1e-9);
    // Sharing trades among all twins cannot hand out more than was traded,
    // nor more than each twin alone would get.
    assert!(r.after_all_joint.size <= r.baseline.size + 1e-9);
    assert!(r.after_all_joint.size <= r.after_all.size + 1e-9);
    assert!(r.after_all.size > 0.0);
}

fn close(got: f64, want: f64, tolerance: f64) -> bool {
    (got - want).abs() < tolerance
}

/// Every number the study prints for the fixture. A change to the replay,
/// the queue model or the study that moves one of them shows here.
#[test]
fn the_fixture_numbers_are_pinned() {
    let r = run();
    assert_eq!((r.cancels, r.cancels_with_takers), (82_085, 58_185));
    // Orders, fills, size in BTC, then the side-balanced markout in bps at
    // the end of the block and 1 s, 10 s and 60 s later.
    let pinned = |a: &Arm, orders: u64, fills: u64, size: f64, bps: [f64; 4]| {
        (a.orders, a.fills) == (orders, fills)
            && close(a.size, size, 1e-6)
            && (0..4).all(|h| close(a.side_balanced_bps(h).unwrap(), bps[h], 5e-5))
    };
    let bps = [0.3140, 0.0871, 1.4694, 3.1013];
    assert!(pinned(&r.after_all, 388, 2151, 117.855, bps), "{r:#?}");
    let bps = [0.0693, -0.2602, 0.9687, 2.1511];
    assert!(pinned(&r.random, 221, 1129, 45.4609, bps), "{r:#?}");
    // 0.3.1: a twin that loses a joint claim keeps its size for later
    // flow (0.3.0 debited it: 181 orders, 503 fills, 20.39733 BTC, bps
    // [0.2352, -0.0425, 0.9018, 2.3689]).
    let bps = [-0.2128, -0.5674, 0.0832, 1.9004];
    assert!(
        pinned(&r.after_all_joint, 169, 513, 21.752_76, bps),
        "{r:#?}"
    );
    let bps = [0.1940, -0.5585, 2.4589, 2.3674];
    assert!(pinned(&r.baseline, 2245, 3253, 255.535_22, bps), "{r:#?}");
}

/// The fixture's 180 s are three minutes. They add up to the arms they
/// split, and they are far too few for an interval that means anything:
/// the joint arm's share of the traded size is 27.8%, 7.9% and 1.7% in the
/// three, and the interval is wider than a share can be.
#[test]
fn the_minutes_add_up_and_feed_the_jackknife() {
    let r = run();
    assert_eq!(r.minutes.len(), 3);
    let all = r.spans(3);
    let [
        Span {
            joint,
            baseline,
            joint_ioc,
            post_only,
        },
    ] = all.as_slice()
    else {
        panic!("one span of three minutes: {all:?}");
    };
    assert_eq!(joint_ioc, joint, "no IOCs given");
    for (sum, arm) in [
        (joint, &r.after_all_joint),
        (baseline, &r.baseline),
        (post_only, &r.post_only),
    ] {
        assert!(close(sum.size, arm.size, 1e-9));
        for (sums, arms) in sum.by_side.iter().zip(&arm.by_side) {
            for (s, a) in sums.iter().zip(arms) {
                assert_eq!(s.fills, a.fills);
                assert!(close(s.notional, a.notional, 1e-6) && close(s.pnl, a.pnl, 1e-6));
            }
        }
    }
    let shares: Vec<f64> = r.minutes.iter().map(|m| m.share().unwrap()).collect();
    let want = [0.277_650, 0.079_317, 0.016_889];
    assert!(
        shares.iter().zip(want).all(|(&s, w)| close(s, w, 1e-6)),
        "{shares:?}"
    );

    let j = r.jackknife(1);
    assert_eq!(j.spans, 3);
    let share = j.share.unwrap();
    assert!(
        close(share.value, 21.752_76 / 255.535_22, 1e-9),
        "{share:?}"
    );
    // Without the first minute the share is 2.8%, without the last 20.4%.
    let (lowest, highest) = share.leave_one_out;
    assert!(close(lowest, 0.027_945, 1e-6) && close(highest, 0.203_567, 1e-6));
    // Standard error 0.1033, times 4.302653 for two degrees of freedom.
    assert!(
        close(share.lo, -0.359_391, 1e-6) && close(share.hi, 0.529_644, 1e-6),
        "{share:?}"
    );
    // At 1 s the joint arm made -0.57 bps and the fills that happened
    // -0.56 bps: a gap of -0.01 bps, with an interval that spans zero.
    let m = j.markouts[1].unwrap();
    assert!(close(m.gap.value, -0.0090, 5e-5), "{m:?}");
    assert!(m.gap.lo < 0.0 && 0.0 < m.gap.hi, "{m:?}");
    assert!(j.markouts.iter().all(Option::is_some));
    let whole = r.jackknife(3);
    assert!(whole.spans == 1 && whole.share.is_none(), "one span");
}

/// The arm with unfilled IOC takers. It keeps every other arm as it was,
/// and adds 5.6 BTC to the joint arm's 21.8 from 82 of the 2,134 unfilled
/// IOCs: the others crossed no twin.
#[test]
fn unfilled_iocs_add_to_the_joint_arm_only() {
    let f = common::load();
    let (scale, j) = (f.scale, f.reconciled());
    let iocs = unfilled_iocs(&f.statuses, scale).unwrap();
    assert_eq!(iocs.len(), 2134);
    let r = cancels_before_takers_with_iocs(
        j.seeded_book().unwrap(),
        &j.events,
        scale,
        &DEFAULT_HORIZONS_NS,
        &iocs,
    )
    .unwrap();
    let plain = run();
    assert_eq!(r.after_all, plain.after_all);
    assert_eq!(r.random, plain.random);
    assert_eq!(r.after_all_joint, plain.after_all_joint);
    assert_eq!(r.baseline, plain.baseline);
    assert_eq!((r.unfilled_iocs, r.unfilled_iocs_with_twins), (2134, 82));
    assert_eq!(r.ambiguous_iocs, 8);
    let a = &r.joint_ioc;
    assert_eq!((a.orders, a.fills), (187, 547));
    assert!(close(a.size, 27.387_9, 1e-4), "{a:#?}");
    assert!(a.size <= r.after_all_joint.size + r.after_all.size);
    let total: f64 = r.minutes.iter().map(|m| m.joint_ioc.size).sum();
    assert!(close(total, a.size, 1e-9));
    // Outside audit A2: by source. 21.75 BTC are prints the data gave
    // other makers (displaced, no added volume); 5.64 BTC come from IOCs
    // that got nothing in the data (added); one residual of 12 lots.
    let lots = |x: f64| (x * 1e5).round();
    let src: Vec<(u64, f64)> = a
        .by_source
        .iter()
        .map(|s| (s.fills, lots(s.size)))
        .collect();
    assert_eq!(
        src,
        [(512, 2_175_264.0), (1, 12.0), (34, 563_513.0)],
        "{:#?}",
        a.by_source
    );
    assert!(close(
        a.by_source.iter().map(|s| s.size).sum(),
        a.size,
        1e-9
    ));
    assert_eq!(r.after_all_joint.by_source[2], SourceSums::default());
    assert_eq!(r.baseline.by_source[0].fills, r.baseline.fills);
    // The span helpers read the IOC arm, not the joint arm.
    let all = &r.spans(3)[0];
    assert!(close(
        all.share_ioc().unwrap(),
        a.size / r.baseline.size,
        1e-12
    ));
    assert!(all.share_ioc().unwrap() > all.share().unwrap());
    for h in 0..4 {
        let want = a.side_balanced_bps(h).unwrap() - r.baseline.side_balanced_bps(h).unwrap();
        assert!(
            close(all.gap_ioc_bps(h).unwrap(), want, 1e-9),
            "horizon {h}"
        );
    }
    let mut empty = all.clone();
    empty.baseline.size = 0.0;
    assert_eq!(empty.share_ioc(), None, "nothing traded");
}

/// M16: the post-only arm counts fills of orders placed post-only in the
/// same batch, a subset of the fills that happened; merging blocks only
/// widens both counterfactual arms, and a window of one block is the
/// study itself.
#[test]
fn merged_blocks_widen_both_arms() {
    use hyperghost::study::priority_rules;
    let j = common::load().reconciled();
    let scale = hyperghost::Scale::for_coin("BTC").unwrap();
    let run = |n| {
        priority_rules(
            j.seeded_book().unwrap(),
            &j.events,
            scale,
            &DEFAULT_HORIZONS_NS,
            &[],
            n,
        )
        .unwrap()
    };
    let one = run(1);
    assert_eq!(one, run(0));
    assert_eq!(
        one.after_all_joint,
        cancels_before_takers(
            j.seeded_book().unwrap(),
            &j.events,
            scale,
            &DEFAULT_HORIZONS_NS
        )
        .unwrap()
        .after_all_joint
    );
    assert!(one.post_only.size > 0.0 && one.post_only.size < one.baseline.size);
    println!(
        "n 1: joint {:.4} post-only {:.4} ({} orders)",
        one.after_all_joint.size, one.post_only.size, one.post_only.orders
    );
    let mut prev = one;
    for n in [2, 4, 8] {
        let r = run(n);
        println!(
            "n {n}: joint {:.4} post-only {:.4} of {:.4} traded, anomalies {}",
            r.after_all_joint.size, r.post_only.size, r.baseline.size, r.anomalies
        );
        assert_eq!(r.baseline, prev.baseline, "history is untouched");
        assert!(r.post_only.size >= prev.post_only.size);
        assert!(r.after_all_joint.size + 1e-9 >= prev.after_all_joint.size);
        assert_eq!(r.anomalies, 0);
        prev = r;
    }
}
