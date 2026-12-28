//! M17 taker tags and maker markouts on the committed fixture.

use hyperghost::Scale;
use hyperghost::study::{self, DEFAULT_HORIZONS_NS};
use hyperghost::toxicity;

#[allow(missing_docs, dead_code)]
mod common;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

#[test]
#[allow(clippy::many_single_char_names)]
fn the_buckets_split_every_maker_fill_once() {
    let j = common::load().reconciled();
    let scale = Scale::for_coin("BTC").unwrap();
    let r = toxicity::run(
        j.seeded_book().unwrap(),
        &j.events,
        &j.trades,
        scale,
        &DEFAULT_HORIZONS_NS,
    )
    .unwrap();
    let fills = |c: &[toxicity::Cell]| c.iter().map(|c| c.fills).sum::<u64>();
    assert_eq!(r.all.fills, j.trades.len() as u64);
    assert_eq!(fills(&r.twap), r.all.fills);
    assert_eq!(fills(&r.size), r.twap[1].fills);
    assert_eq!(fills(&r.levels), r.twap[1].fills);
    // Per side and horizon, the buckets add up to the non-TWAP cell.
    for cells in [&r.size[..], &r.levels[..]] {
        for side in 0..2 {
            for h in 0..DEFAULT_HORIZONS_NS.len() {
                let (n, p) = cells.iter().fold((0.0, 0.0), |(n, p), c| {
                    (n + c.by_side[side][h].notional, p + c.by_side[side][h].pnl)
                });
                let o = r.twap[1].by_side[side][h];
                assert!(close(n, o.notional) && close(p, o.pnl), "side {side} h {h}");
            }
        }
    }
    println!(
        "fills {} twap {} size {:?} levels {:?}",
        r.all.fills,
        r.twap[0].fills,
        r.size.iter().map(|c| c.fills).collect::<Vec<_>>(),
        r.levels.iter().map(|c| c.fills).collect::<Vec<_>>()
    );
    for h in 0..DEFAULT_HORIZONS_NS.len() {
        println!(
            "h {h}: all {:?} twap {:?} other {:?} small {:?} large {:?} one level {:?} more {:?}",
            r.all.side_balanced_bps(h),
            r.twap[0].side_balanced_bps(h),
            r.twap[1].side_balanced_bps(h),
            r.size[0].side_balanced_bps(h),
            r.size[2].side_balanced_bps(h),
            r.levels[0].side_balanced_bps(h),
            r.levels[1].side_balanced_bps(h),
        );
    }
    // Every maker fill is the study's baseline arm, with the same markouts.
    let s = study::cancels_before_takers(
        j.seeded_book().unwrap(),
        &j.events,
        scale,
        &DEFAULT_HORIZONS_NS,
    )
    .unwrap();
    assert_eq!(s.baseline.fills, r.all.fills);
    assert!(close(s.baseline.notional, r.all.notional));
    for side in 0..2 {
        for h in 0..DEFAULT_HORIZONS_NS.len() {
            let (a, b) = (s.baseline.by_side[side][h], r.all.by_side[side][h]);
            assert_eq!(a.fills, b.fills, "side {side} h {h}");
            assert!(
                close(a.notional, b.notional) && close(a.pnl, b.pnl),
                "side {side} h {h}"
            );
        }
    }
}
