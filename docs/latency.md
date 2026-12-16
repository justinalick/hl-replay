# Latency in blocks: how fast the book reacts, and what a block costs a quoter

Two questions on Hyperliquid's book. How many blocks pass between a sweep and the first maker action at the swept prices? And what does each extra block of latency cost one fixed post-only quoter? Data: the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; doi:10.5281/zenodo.18184441, CC BY 4.0).

The analysis was fixed in advance in [latency-plan.md](latency-plan.md), committed before any hour was run. Departures are listed under "Deviations from the plan". Every number below comes from [latency-results.md](latency-results.md) and [latency-results.json](latency-results.json), which `scripts/latency.py` writes from the committed per-hour sums.

Sample: the 681 coin-hours of the cancel-first study (BTC, ETH, SOL; 10 days of December 2025), each reconciled and passing the queue-model check before anything ran. A block here is a block that touches the coin, about 1.2 chain blocks on average for BTC (DESIGN.md D3). Square brackets are 95% intervals from M9's wild cluster bootstrap-t, days as clusters, 9,999 draws.

## Headline

**Each extra block of latency makes the quoter's fills worse.** The 1 s markout of its fills, side-balanced bps, at k extra blocks minus at k = 0:

| | k = 1 | k = 2 | k = 3 | k = 4 | k = 5 |
|---|---:|---:|---:|---:|---:|
| BTC | -0.038 [-0.045, -0.031] | -0.079 [-0.091, -0.067] | -0.110 [-0.130, -0.091] | -0.127 [-0.153, -0.101] | -0.137 [-0.171, -0.104] |
| ETH | -0.086 [-0.100, -0.071] | -0.173 [-0.205, -0.142] | -0.245 [-0.275, -0.216] | -0.302 [-0.343, -0.261] | -0.334 [-0.381, -0.286] |
| SOL | -0.142 [-0.165, -0.118] | -0.263 [-0.306, -0.220] | -0.370 [-0.412, -0.329] | -0.463 [-0.509, -0.417] | -0.518 [-0.567, -0.470] |
| pooled | -0.077 [-0.087, -0.068] | -0.153 [-0.174, -0.133] | -0.217 [-0.242, -0.193] | -0.268 [-0.297, -0.239] | -0.300 [-0.332, -0.268] |

All 15 coin-k tests reject zero after Holm (each adjusted p is 0.0015, the floor for 15 tests at 9,999 draws). The cost grows about linearly for the first two blocks, then flattens: pooled steps of -0.077, -0.076, -0.064, -0.051 and -0.032 bps. It is largest for SOL and smallest for BTC, per block that touches the coin. Those blocks are not the same length of time for each coin (for BTC one is about 1.2 chain blocks; the other coins were not measured), so this ranks the coins per block, not per millisecond.

**The quoter loses money at every latency, and a slower one does not lose more per hour.** Per coin-hour, pooled:

| k | fills | maker notional ($) | 1 s markout (bps) | gross ($) | net at 1.5 bps ($) |
|---:|---:|---:|---:|---:|---:|
| 0 | 1,263,410 | 350,484 | -0.92 [-1.02, -0.83] | -40.9 [-54.9, -26.8] | -93.4 [-124.3, -62.5] |
| 1 | 1,216,470 | 330,318 | -1.00 | -41.8 | -91.3 |
| 3 | 1,083,543 | 283,129 | -1.14 | -40.9 | -83.3 |
| 5 | 971,008 | 253,054 | -1.22 [-1.35, -1.10] | -39.1 [-52.0, -26.1] | -77.0 [-100.2, -53.8] |

Fills are totals over the sample. A slower quoter fills less (28% less notional at k = 5), so its worse markout falls on fewer dollars. Gross PnL against k = 0 differs by coin. BTC gains (+$12.76 per hour at k = 5 [+7.61, +17.92]), because BTC fills shrink the most. SOL loses (-$7.26 [-9.82, -4.69]), and ETH is within noise from k = 4. Pooled, it moves by less than $2 per hour at every k. Net of an illustrative 1.5 bps fee, the slower quoter loses less, because it pays the fee on less notional. **This says the quoter has no edge to protect, not that latency is good.** Per dollar traded, which is what a maker with an edge cares about, every block costs.

## Part 1. How fast the book reacts to a sweep

A **sweep** is a block whose fills empty at least one price level of a side that rested at the block's start. The **reaction** is the first later block with an owner cancel or a post-only add on that side, at a swept price or at the new best price. The **placebo** applies the same rule to blocks with no fill on that side, at the best level.

| | sweeps | next block, after a sweep | next block, placebo | difference | median blocks (ms) of those that reacted | no reaction in 50 blocks |
|---|---:|---:|---:|---:|---:|---:|
| BTC | 207,577 | 14.7% [12.9, 16.5] | 42.6% [37.9, 47.3] | -27.9 [-31.1, -24.7] | 3 (320 ms) | 30.6% |
| ETH | 128,976 | 19.8% [18.2, 21.4] | 50.3% [46.1, 54.5] | -30.5 [-34.6, -26.4] | 3 (280 ms) | 23.3% |
| SOL | 81,570 | 24.5% [21.8, 27.1] | 44.9% [40.4, 49.3] | -20.4 [-24.2, -16.6] | 3 (250 ms) | 16.2% |
| pooled | 418,123 | 18.2% [16.5, 19.8] | 45.9% [41.3, 50.4] | -27.7 [-31.0, -24.4] | 3 (290 ms) | 25.6% |

The full delay distributions are in the results file. **This is not a measure of how fast makers are.** After a sweep, the next block holds a maker action at the swept prices or the new touch in only 18% of sweeps, against 46% for the touch in an ordinary block. A quarter of sweeps see no action there within 50 blocks. Two readings fit the data, and it cannot tell them apart:

- Makers step back after a sweep instead of refilling at once.
- The placebo is the wrong comparator. The touch in an ordinary block is the busiest price in the book. The new touch after a sweep is often a level nobody was managing, so ordinary churn reaches it less.

The data has no account ids, so neither reading can be checked against a known maker. What Part 1 supports is narrow: book-level activity at a freshly swept price is slower than at an ordinary touch, and when it comes, it is typically 3 blocks later, about 0.3 s.

## Part 2. The quoter

Fixed in the plan before any run, and run through the M12 strategy runner at latency 1 + k blocks, k = 0 to 5. It acts after every block:

- **Size:** Q lots per side, the lot count nearest to $1,000 at the hour's first mid, at least 1.
- **Inventory:** I = position / Q, rounded toward zero.
- **Bid target:** none if I >= 3. The second-best bid level if I is 1 or 2 (the best if there is no second). The best bid otherwise. The ask mirrors it with -I.
- **Actions per side:**
  - With no target, cancel the order.
  - With no order, submit a post-only order of Q at the target.
  - With an order resting at another price, modify it to the target.
  - A pending order is left alone. A rejected or filled order is replaced the next block.

Its fills come from the queue model of DESIGN.md section 7. It has no market impact: no trader ever reacts to it, and it fills only from flow that happened. So every number here is **a bound for this one rule**, not the cost of latency for market making in general. The per-coin table with every k is in the results file.

## Deviations from the plan

1. **Differences from k = 0 have intervals only for markout and gross profit.** The plan's secondary outcomes also list net profit and maker notional as differences from k = 0. The script reports their levels at each k, net with an interval and notional as a point estimate, but not their differences with intervals. The net difference is the gross difference plus the fee on the change in notional, so its sign follows from the tables above. It was not tested.
2. **The sums are committed as one tarball,** `study/m15/m15_sums.tar.gz` (681 per-hour JSON files, deterministic tar), following `study/m9/m9_sums.tar.gz`. The plan only said they would be committed.

## Limits

- Bound, not forecast: no market impact, one fixed rule, one lot size.
- Part 1 counts book-level actions with no owner ids. It is not any one maker's latency, and its placebo is a weak comparator (above).
- Blocks are blocks that touch the coin. One is at least one chain block, about 1.2 for BTC on two checked hours (DESIGN.md D3).
- Three coins, one month, before Hyperliquid's priority fees (ROADMAP.md data limit).
- The hours ran on the engine before the ingest speedup of PR 31. That change was checked bit-identical in output on the fixture and on a full hour, so it is not expected to affect these sums; they were not rerun on it.

## Reproduce

From the committed sums (seconds):

```
mkdir m15 && tar -xzf study/m15/m15_sums.tar.gz -C m15
python3 scripts/latency.py m15 --hours docs/m9-hours.tsv --out docs/latency-results.json > docs/latency-results.md
```

From the data (several hours at 4 jobs; needs the Oxford mirror written by `scripts/mirror_oxford.py`): `scripts/latency_run.sh <mirror dir> <out dir> 4`, then the command above on the output directory.

Code: `src/latency.rs` (sweep delays, the quoter), `src/strategy.rs` (runner, fees, PnL), `examples/latency_sums.rs`, `scripts/latency_run.sh`, `scripts/latency.py`, `scripts/m9_pooled.py`.
