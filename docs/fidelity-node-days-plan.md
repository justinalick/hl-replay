# Plan: the held-out fill test on a second 2026 day

Committed on 2026-12-27, before the test was run on any block of the second day. Nothing above the addendum line is edited after the first run. Anything done differently is listed with its reason in the report ([fidelity-node.md](fidelity-node.md)).

## Why

The published node result (60.5% of real maker fill notional recovered) comes from 1 hour 46 minutes of one evening, and the one HIP-3 market in it, xyz:GOLD, has 224 traded orders. That says nothing about how the result moves from day to day.

## Data

Every full checkpoint interval of our own node output that carries order statuses. The rule for windows is the one already used: 50,000 blocks, then the rest, per perp, and one window for xyz:GOLD.

| Day | Coins | Blocks | UTC | State |
|---|---|---|---|---|
| 2026-12-16 | BTC, ETH, SOL | 1260140001 to 1260230000 | 19:05 to 20:51 | published, not rerun |
| 2026-12-17 | xyz:GOLD | 1260570001 to 1260630000 | 03:31 to 04:42 | published, not rerun |
| 2026-12-24 | BTC, ETH, SOL | 1269270001 to 1269320000 (a), 1269320001 to 1269360000 (b) | 08:01 to 09:49, both parts | **new** |
| 2026-12-24 | xyz:GOLD | 1269270001 to 1269360000 | 08:01 to 09:49 | **new** |

- **Not used, and why.** The ends of each recording that do not lie between two checkpoints cannot be verified. xyz:SP500 stays private. Vendor data is not read. The 24-hour live runs of 2026-12-25 and 2026-12-26 kept logs and measurements, not market data.
- **Input.** The second day's input has trader addresses replaced and unused fields removed. The test reads neither. All of it stays private; only sums are published.
- **Every eligible order** is held out (`N` = 10,000,000). No sampling.
- **A window that fails** to verify against a checkpoint is reported with its error and dropped from the totals. It is not shortened until it passes.

## Code

`examples/holdout_node.rs` at bdce74e (main when this was written), with its default rules. The definition of the test does not change: same twin, same cutoff, same pessimistic run. If the test gains new options later, they are reported beside this result, not in place of it.

`scripts/fidelity_node_days.py`, committed with this plan, builds the tables. It was tried on the published sums, and on those sums relabeled as a second day (which gave a difference of 0.0 points).

**One change to the intervals.** The published intervals redraw five-minute buckets of each coin separately. The coins share the same minutes, so the new script redraws clock buckets with all coins in them, inside each day. On the published day the interval goes from [54.6, 65.6] to [54.8, 65.2]. Both kinds cover only the minutes recorded. Two days cannot give an honest interval for "a typical day", and the report will not claim one.

## What is reported

1. **Primary:** fill recall by notional for BTC, ETH and SOL together on 2026-12-24 **alone**, with its interval. This is the only number the first day had no part in.
2. The difference between the two days, with its interval.
3. Both days together, per coin and pooled.
4. xyz:GOLD on each day and together.
5. For all of these: exact-place recall, the pessimistic window, false fills, order recall, post-only and GTC apart, the share of maker fills that paid a priority fee, and the largest five-minute bucket's share of real fills with the recall without it.

## Rules fixed now

- **The headline changes whichever way the result goes.** The README and docs will give both days' numbers and the two-day total. If the second day is lower, the lower number is shown as plainly.
- **"The days agree"** is not claimed from an interval that contains 0. The report states the difference and how large a difference the data could have missed.
- **xyz:GOLD** is called measured only if both days together have at least 1,000 traded orders and an interval no wider than 20 points. Otherwise it stays "too thin to rely on".
- **Any false fill** is looked into order by order before anything is published.

## What was already known about 2026-12-24

Only that the blocks reconcile with the node's checkpoints, and counts per coin of events, fills and trades (BTC 34,645 trades, ETH 12,371, SOL 7,699, xyz:GOLD 1,183). No simulator has been run on it.

## Addendum

**2026-12-27, after the run.** The runs used a faster build of the same test, 69f8183, not bdce74e. On SOL (2026-12-16, second window) and xyz:GOLD (2026-12-17) its output was byte-identical to bdce74e's. The first start stopped at once on a stray file in the checkpoint folder and produced no results.

**2026-12-28: interval implementation correction.** The published report grouped window-relative buckets by part, not the shared UTC five-minute buckets specified above. The producer now defaults to absolute UTC buckets of order add time; the report joins every coin and part on that clock within each day. The original sums cannot recover timestamps within their bins, so they are accepted only in an explicitly labeled legacy mode. The original tables remain available, with corrected UTC intervals pending reaggregation from retained order rows. Point estimates and counts are not changed by regrouping.
