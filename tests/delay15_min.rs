//! Earliest effective block from the complete set of active delays.
use hyperghost::Book;
use hyperghost::delays::{Action, Delays, Sample};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator};
use std::num::NonZeroU64;

fn n(x: u64) -> NonZeroU64 {
    NonZeroU64::new(x).unwrap()
}

#[test]
fn minimum_uses_only_active_sources() {
    let log = [
        (Action::Cancel, 1),
        (Action::PostOnly, 7),
        (Action::Taker, 9),
        (Action::PostOnly, 5),
    ]
    .map(|(action, k)| Sample {
        action,
        sent_ns: 10 * k,
        blocks: n(k),
    });
    for (cancel, expected) in [(None, 1), (Some(n(3)), 3), (Some(n(12)), 5)] {
        let delays = Delays::measured(log, n(90), [cancel, None, None]).unwrap();
        assert_eq!(delays.min(), n(expected));
        let replay = Replay::new(Book::default(), &[], ReplayConfig::default());
        let sim = Simulator::unverified(replay, SimConfig::default()).with_delays(delays, 42);
        assert_eq!(sim.effective_block(), expected - 1);
    }
    assert_eq!(Delays::fixed(n(5), n(7), n(3)).min(), n(3));
    assert_eq!(
        Delays::measured([], n(90), [Some(NonZeroU64::MAX); 3])
            .unwrap()
            .min(),
        NonZeroU64::MAX
    );
}
