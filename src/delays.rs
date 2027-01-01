//! Order delays that differ by action and are drawn from measured ones.
//!
//! [`SimConfig::latency`](crate::sim::SimConfig) is one constant for every
//! action. [`Simulator::with_delays`](crate::sim::Simulator::with_delays)
//! replaces it with a [`Delays`]: for each [`Action`] either a constant of
//! its own, or a draw from delays you measured. A run with drawn delays is
//! one possible outcome; run it with many seeds to see how much of the
//! result is delay luck (`docs/random-delays.md`).
//!
//! **Why by action.** Hyperliquid's mempool lets cancels and post-only
//! orders go ahead of IOC and GTC orders sent at the same time, and "this
//! prioritization spans several blocks"
//! ([optimizing latency](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/optimizing-latency)),
//! so one constant is too slow for the first two or too fast for the last.
//!
//! **Why in stretches.** Slow moments last. Drawing each order on its own
//! would scatter them, so that no run ever sees a slow spell, and a strategy
//! that a slow spell hurts would show too narrow a range over seeds. So a
//! draw replays the log instead. Block time is
//! cut into stretches of `run_ns`. Each stretch starts at the send time of
//! one sample, picked at random with every sample equally likely, and moves
//! through the log at the pace of the chain's clock: an action sent `x` ns
//! into the stretch gets the delay of the sample of its own kind sent
//! nearest to `x` ns after that start. Past its end the log starts over.
//! This is a circular block bootstrap in time.
//!
//! Three things follow. Actions of one kind sent after the same block get
//! the same delay. Cancels and orders are slow together when they were in
//! the log. And a stretch depends only on the seed and the clock, not on
//! what a strategy does, so two strategies run with one seed face the same
//! moments.

use std::num::NonZeroU64;

use serde::Serialize;

/// What is sent, as far as its delay goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// A cancel.
    Cancel,
    /// A post-only order, or a modify (its replacement is post-only).
    #[serde(rename = "alo")]
    PostOnly,
    /// An IOC or GTC order.
    Taker,
}

impl Action {
    /// Every kind, in the order of the constants of [`Delays::measured`].
    pub const ALL: [Self; 3] = [Self::Cancel, Self::PostOnly, Self::Taker];

    /// `"cancel"`, `"alo"` or `"taker"`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Cancel => "cancel",
            Self::PostOnly => "alo",
            Self::Taker => "taker",
        }
    }

    /// The kind called `name` by [`Self::name`].
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == name)
    }
}

/// One measured delay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// When the action was sent, ns since the epoch. Only the times between
    /// samples matter, so any one clock will do.
    pub sent_ns: u64,
    /// What was sent.
    pub action: Action,
    /// Its delay in replay blocks, as
    /// [`SimConfig::latency`](crate::sim::SimConfig) counts them.
    pub blocks: NonZeroU64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Constant(NonZeroU64),
    /// (send time, delay), oldest first; never empty.
    Measured(Vec<(u64, NonZeroU64)>),
}

/// The delay of every action of a run. See the [module](self).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delays {
    /// By [`Action`], in the order of [`Action::ALL`].
    by_action: [Source; 3],
    /// Send time of every sample drawn from, oldest first.
    starts: Vec<u64>,
    /// Earliest arrival among active sources, independent of draw and seed.
    minimum: NonZeroU64,
    run_ns: NonZeroU64,
}

impl Delays {
    /// Default length of a stretch, 30 s. On the public SOL node fixture the
    /// shortest delay the node allowed (the blocks already stamped when it
    /// wrote one) has an autocorrelation of 0.65 at 5 s and 0.24 at 11 s,
    /// and none by 21 s, so a stretch of 30 s holds a slow moment whole.
    pub const DEFAULT_RUN_NS: NonZeroU64 = NonZeroU64::new(30_000_000_000).unwrap();

    /// A constant delay per action, nothing drawn.
    #[must_use]
    pub fn fixed(cancel: NonZeroU64, post_only: NonZeroU64, taker: NonZeroU64) -> Self {
        Self {
            by_action: [cancel, post_only, taker].map(Source::Constant),
            starts: Vec::new(),
            minimum: cancel.min(post_only).min(taker),
            run_ns: Self::DEFAULT_RUN_NS,
        }
    }

    /// Draw from `samples`, in stretches of `run_ns`. A kind with a constant
    /// in `fixed` (in the order of [`Action::ALL`]) always takes that, and
    /// its samples are not used.
    ///
    /// # Errors
    ///
    /// A kind that has neither samples nor a constant. It is not filled in
    /// from another kind: a taker given the delay of a post-only order would
    /// be too fast.
    pub fn measured(
        samples: impl IntoIterator<Item = Sample>,
        run_ns: NonZeroU64,
        fixed: [Option<NonZeroU64>; 3],
    ) -> Result<Self, String> {
        let mut by: [Vec<(u64, NonZeroU64)>; 3] = Default::default();
        let mut minimum = fixed
            .iter()
            .flatten()
            .copied()
            .min()
            .unwrap_or(NonZeroU64::MAX);
        for s in samples {
            if fixed[s.action as usize].is_none() {
                minimum = minimum.min(s.blocks);
                by[s.action as usize].push((s.sent_ns, s.blocks));
            }
        }
        for a in Action::ALL {
            if by[a as usize].is_empty() && fixed[a as usize].is_none() {
                return Err(format!(
                    "no measured delay for {0} actions: give {0} a constant one",
                    a.name()
                ));
            }
        }
        let mut starts: Vec<u64> = by.iter().flatten().map(|s| s.0).collect();
        starts.sort_unstable();
        let mut fixed = fixed.into_iter();
        let by_action = by.map(|mut v| {
            if let Some(k) = fixed.next().flatten() {
                return Source::Constant(k);
            }
            v.sort_by_key(|s| s.0); // stable: ties keep the log's order
            Source::Measured(v)
        });
        Ok(Self {
            by_action,
            starts,
            minimum,
            run_ns,
        })
    }

    /// Whether anything is drawn, so that the seed matters.
    #[must_use]
    pub fn is_random(&self) -> bool {
        !self.starts.is_empty()
    }

    /// The length of a stretch.
    #[must_use]
    pub fn run_ns(&self) -> NonZeroU64 {
        self.run_ns
    }

    /// The delay a share `p` of the action's samples met (nearest rank), or
    /// its constant.
    #[must_use]
    pub fn quantile(&self, action: Action, p: f64) -> NonZeroU64 {
        match &self.by_action[action as usize] {
            Source::Constant(k) => *k,
            Source::Measured(v) => {
                let index = nearest_rank(p, v.len()) - 1;
                let values = v.iter().map(|s| s.1);
                // Endpoint ranks need no scratch buffer. For other ranks
                // partition a copy to preserve the time order used by draw.
                if index == 0 {
                    return values.min().unwrap();
                }
                if index == v.len() - 1 {
                    return values.max().unwrap();
                }
                // Short logs fit in a small stack buffer. Sorting these
                // also avoids the overhead of partitioning tiny slices.
                let mut short = [NonZeroU64::MIN; 16];
                if v.len() <= short.len() {
                    let ks = &mut short[..v.len()];
                    for (out, value) in ks.iter_mut().zip(values) {
                        *out = value;
                    }
                    ks.sort_unstable();
                    return ks[index];
                }
                let mut ks: Vec<_> = values.collect();
                *ks.select_nth_unstable(index).1
            }
        }
    }

    /// Every action at its quantile `p`, as constants.
    #[must_use]
    pub fn at_quantile(&self, p: f64) -> Self {
        let [c, a, t] = Action::ALL.map(|x| self.quantile(x, p));
        Self::fixed(c, a, t)
    }

    /// The shortest delay any action can get.
    #[must_use]
    pub fn min(&self) -> NonZeroU64 {
        self.minimum
    }

    /// The delay of an `action` sent when the last block time was `now_ns`,
    /// in the run numbered `seed`.
    #[must_use]
    pub fn draw(&self, seed: u64, now_ns: u64, action: Action) -> NonZeroU64 {
        let v = match &self.by_action[action as usize] {
            Source::Constant(k) => return *k,
            Source::Measured(v) => v,
        };
        let (stretch, into) = (now_ns / self.run_ns, now_ns % self.run_ns);
        let pick = mix(mix(seed) ^ stretch);
        // The high half of a 64 by 64 bit product: uniform over the samples.
        #[allow(clippy::cast_possible_truncation)] // below starts.len()
        let i = ((u128::from(pick) * self.starts.len() as u128) >> 64) as usize;
        let (first, last) = (self.starts[0], self.starts[self.starts.len() - 1]);
        // Compare the offset with the time left before adding it. A log
        // ending at u64::MAX must wrap just like one starting at zero.
        let remaining = last - self.starts[i];
        let at = if into > remaining {
            first + (into - remaining) % (last - first).max(1)
        } else {
            self.starts[i] + into
        };
        // The nearest sample of this kind, the earlier one on a tie.
        let next = v.partition_point(|s| s.0 < at);
        let near = match (next.checked_sub(1), v.get(next)) {
            (Some(before), Some(after)) if after.0 - at < at - v[before].0 => next,
            (Some(before), _) => before,
            (None, _) => next,
        };
        v[near].1
    }
}

/// First rank whose observed share meets p, for a nonempty sample.
/// Compare shares before rounding up: 0.81 * 300 is just above 243 in f64.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub(crate) fn nearest_rank(p: f64, n: usize) -> usize {
    let p = p.clamp(0.0, 1.0);
    let lower = (p * n as f64) as usize;
    let round_up = lower as f64 / (n as f64) < p;
    (lower + usize::from(round_up)).clamp(1, n)
}

/// `SplitMix64`'s output function: the same draws on every platform and in
/// every version.
fn mix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000_000;

    fn n(k: u64) -> NonZeroU64 {
        NonZeroU64::new(k).unwrap()
    }

    fn s(sent_s: u64, action: Action, k: u64) -> Sample {
        Sample {
            sent_ns: sent_s * S,
            action,
            blocks: n(k),
        }
    }

    #[test]
    fn mix_is_splitmix64() {
        // The generator's first output from state 0, a published vector.
        assert_eq!(mix(0), 0xe220_a839_7b1d_cdaf);
    }

    #[test]
    fn a_kind_without_samples_needs_a_constant() {
        let log = [s(1, Action::Cancel, 2), s(2, Action::PostOnly, 3)];
        let e = Delays::measured(log, n(S), [None; 3]).unwrap_err();
        assert!(e.contains("taker"), "{e}");
        let d = Delays::measured(log, n(S), [None, None, Some(n(7))]).unwrap();
        assert_eq!(d.draw(1, 0, Action::Taker), n(7));
        assert_eq!(d.min(), n(2));
        // A constant wins over samples, and they no longer start a stretch.
        let d = Delays::measured(log, n(S), [Some(n(9)), None, Some(n(7))]).unwrap();
        assert_eq!(d.draw(1, 0, Action::Cancel), n(9));
        assert_eq!(d.starts, [2 * S]);
    }

    #[test]
    fn nearest_rank_boundary_for_measured_delays() {
        let log = (1..=300).map(|i| s(i, Action::Taker, if i <= 243 { 1 } else { 9 }));
        let d = Delays::measured(log, n(S), [Some(n(4)), Some(n(5)), None]).unwrap();
        assert_eq!(d.quantile(Action::Taker, 0.81), n(1));
        assert_eq!(d.quantile(Action::Taker, 0.810_001), n(9));
    }

    #[test]
    fn quantiles_are_nearest_rank() {
        let log = (1..=10).map(|i| s(i, Action::Taker, 11 - i));
        let d = Delays::measured(log, n(S), [Some(n(4)), Some(n(5)), None]).unwrap();
        let q = |p| d.quantile(Action::Taker, p).get();
        assert_eq!([q(0.0), q(0.5), q(0.9), q(1.0)], [1, 5, 9, 10]);
        assert_eq!(d.at_quantile(0.9), Delays::fixed(n(4), n(5), n(9)));
        assert!(d.is_random() && !d.at_quantile(0.9).is_random());
    }

    /// Every sample starts a stretch equally often.
    #[test]
    fn stretches_start_uniformly() {
        let log = (0..10).map(|i| s(i * 100, Action::Taker, i + 1));
        let d = Delays::measured(log, n(S), [Some(n(1)), Some(n(1)), None]).unwrap();
        let mut seen = [0u32; 10];
        for run in 0..10_000 {
            // Offset 0 of a stretch: the sample it starts at.
            seen[usize::try_from(d.draw(5, run * S, Action::Taker).get()).unwrap() - 1] += 1;
        }
        // Binomial(10,000, 0.1): sd 30. Five of them either way.
        assert!(seen.iter().all(|c| (850..=1150).contains(c)), "{seen:?}");
    }

    /// Inside a stretch the log is walked at the clock's pace, wrapping at
    /// its end, and all kinds walk it together.
    #[test]
    fn a_stretch_walks_the_log() {
        // Delay i + 1 sent at second i; cancels 100 more, half a second on.
        let log = (0..50u64).flat_map(|i| {
            [
                s(i, Action::PostOnly, i + 1),
                Sample {
                    sent_ns: i * S + S / 2,
                    action: Action::Cancel,
                    blocks: n(i + 101),
                },
            ]
        });
        let d = Delays::measured(log, n(20 * S), [None, None, Some(n(6))]).unwrap();
        for seed in 0..50 {
            let at = |sec: u64, a| d.draw(seed, 40 * S + sec * S, a).get();
            let first = at(0, Action::PostOnly);
            for sec in 1..20 {
                let want = (first + sec - 1) % 50 + 1;
                let got = at(sec, Action::PostOnly);
                // The log is 49.5 s long, so a wrap shifts by under one.
                let off = (got + 50 - want) % 50;
                assert!(off <= 1, "seed {seed} second {sec}: {got}, not {want}");
                let c = at(sec, Action::Cancel) - 100;
                assert!((c + 50 - got) % 50 <= 1 || (got + 50 - c) % 50 <= 1);
            }
        }
    }

    /// Seeds and stretches differ; one seed repeats.
    #[test]
    fn draws_depend_on_seed_and_stretch_only() {
        let log = (0..1000).map(|i| s(i, Action::Taker, i + 1));
        let d = Delays::measured(log, n(S), [Some(n(1)), Some(n(1)), None]).unwrap();
        let row = |seed| -> Vec<u64> {
            (0..20)
                .map(|r| d.draw(seed, r * S, Action::Taker).get())
                .collect()
        };
        assert_eq!(row(1), row(1));
        assert_ne!(row(1), row(2));
        let mut one = row(1);
        one.sort_unstable();
        one.dedup();
        assert!(one.len() > 15);
    }

    #[test]
    fn shifting_a_log_to_the_clock_limit_preserves_every_draw() {
        let log = |start| {
            let samples = [0, 4, 8].map(|offset| Sample {
                sent_ns: start + offset,
                action: Action::Taker,
                blocks: n(offset + 1),
            });
            Delays::measured(samples, n(32), [Some(n(1)), Some(n(1)), None]).unwrap()
        };
        let low = log(0);
        let high = log(u64::MAX - 8);
        for seed in 0..10 {
            for now in 0..32 {
                assert_eq!(
                    high.draw(seed, now, Action::Taker),
                    low.draw(seed, now, Action::Taker)
                );
            }
        }
    }

    #[test]
    fn one_sample_and_extreme_times_do_not_panic() {
        let one = [Sample {
            sent_ns: u64::MAX,
            action: Action::Taker,
            blocks: n(u64::MAX),
        }];
        let d = Delays::measured(one, n(u64::MAX), [Some(n(1)), Some(n(1)), None]).unwrap();
        for now in [0, 1, u64::MAX] {
            assert_eq!(d.draw(0, now, Action::Taker), n(u64::MAX));
        }
    }
}
