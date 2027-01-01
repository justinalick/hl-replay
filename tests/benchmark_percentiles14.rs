//! Canonical bootstrap, checked against the full nearest-rank sort.
#![cfg(feature = "tools")]

#[test]
fn benchmark_selects_both_published_ranks() {
    let report = hyperghost::benchmark::uncertainty().unwrap();
    for (group, expected) in [
        (
            &report["overall"],
            [0.565_044_372_018_901_7, 0.659_561_413_037_334_4],
        ),
        (
            &report["by_coin"]["BTC"],
            [0.542_054_771_611_244, 0.687_854_166_505_926_7],
        ),
        (
            &report["by_coin"]["ETH"],
            [0.525_126_351_518_921, 0.674_623_081_680_934_4],
        ),
        (
            &report["by_coin"]["SOL"],
            [0.573_871_370_678_221_1, 0.680_291_770_646_270_6],
        ),
    ] {
        for (i, rank) in expected.into_iter().enumerate() {
            assert!((group["interval_95"][i].as_f64().unwrap() - rank).abs() < 1e-12);
        }
    }
}
