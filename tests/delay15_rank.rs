//! Compare quantile selection with a sorted oracle and preserve timed draws.
use hyperghost::delays::{Action, Delays, Sample};
use std::num::NonZeroU64;

fn n(x: u64) -> NonZeroU64 {
    NonZeroU64::new(x).unwrap()
}

#[test]
fn selection_preserves_draws_and_nearest_ranks() {
    for len in [1, 2, 8, 128, 2048] {
        let log: Vec<_> = (0..len)
            .map(|i| Sample {
                action: Action::Taker,
                sent_ns: i / 2,
                blocks: n(1 + (i * 47) % 39),
            })
            .collect();
        let d =
            Delays::measured(log.iter().copied(), n(113), [Some(n(1)), Some(n(4)), None]).unwrap();
        let draws = || {
            (0..32)
                .map(|seed| d.draw(seed, seed * 73, Action::Taker))
                .collect::<Vec<_>>()
        };
        let before = draws();
        let mut sorted: Vec<_> = log.iter().map(|s| s.blocks).collect();
        sorted.sort_unstable();
        for q in 0_u32..=128 {
            let p = f64::from(q) / 128.0;
            let rank = (usize::try_from(q).unwrap() * sorted.len())
                .div_ceil(128)
                .max(1);
            assert_eq!(d.quantile(Action::Taker, p), sorted[rank - 1]);
        }
        assert_eq!(d.quantile(Action::Taker, -1.0), sorted[0]);
        assert_eq!(d.quantile(Action::Taker, 2.0), sorted[sorted.len() - 1]);
        assert_eq!(draws(), before);
    }
}
