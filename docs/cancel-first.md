# What Hyperliquid's cancels-before-takers rule keeps from trading

> **Corrected 2026-12-16 (0.4.0).** An outside audit found two problems, both confirmed. The addendum of 2026-12-16 gives the corrected figures, and the one of 2026-12-27 above it the current ones, with corrected labels. Everything after them is the 0.3.0 text and numbers, kept unchanged as the record; where they differ, the newest addendum wins.

## Addendum, 2026-12-27: corrected in-block labels

The same 681 coin-hours, rerun with the wrong in-block labels of [issue 30](https://github.com/justinalick/hyperghost/issues/30) corrected ([how, and how well](sorted-labels.md)). These are the current figures. In parentheses, the 0.4.0 ones.

| | BTC | ETH | SOL | pooled |
|---|---:|---:|---:|---:|
| Fills to canceled quotes, share of maker notional that traded | 11.79% [10.44, 13.14] (was 11.75%) | 10.63% [9.61, 11.65] (was 10.61%) | 10.31% [8.75, 11.86] (was 10.30%) | 11.30% [10.10, 12.49] (was 11.26%) |
| of which displaced: prints other makers had | 10.96% [9.72, 12.21] (was 10.94%) | 9.59% [8.49, 10.68] (was 9.56%) | 8.97% [7.71, 10.22] (was 8.96%) | 10.36% [9.25, 11.47] (was 10.34%) |
| of which added, at most | 0.83% [0.67, 0.99] (was 0.80%) | 1.05% [0.79, 1.30] (was 1.04%) | 1.34% [1.02, 1.65] (was 1.33%) | 0.94% [0.82, 1.06] (was 0.92%) |
| Same share without unfilled IOCs | 11.06% [9.78, 12.34] (was 11.04%) | 9.69% [8.54, 10.84] (was 9.67%) | 9.08% [7.77, 10.39] (was 9.07%) | 10.46% [9.34, 11.58] (was 10.44%) |
| Markout gap at 1 s, bps | -0.34 [-0.50, -0.17] (was -0.33) | -0.75 [-0.95, -0.55] (was -0.75) | -0.79 [-1.04, -0.54] (was -0.79) | -0.50 [-0.63, -0.36] (was -0.49) |
| Markout gap at 10 s, bps | -0.29 [-0.60, +0.03] (was -0.28) | -0.63 [-0.96, -0.31] (was -0.62) | -0.74 [-1.05, -0.43] (was -0.73) | -0.42 [-0.62, -0.23] (was -0.42) |
| Markout gap at 60 s, bps | -0.50 [-0.87, -0.12] (was -0.50) | -0.84 [-1.56, -0.11] (was -0.83) | -0.83 [-1.58, -0.09] (was -0.81) | -0.63 [-0.98, -0.28] (was -0.63) |

Holm-adjusted p-values of the 9 primary tests: 1 s 0.0009 for each coin; 10 s BTC 0.098, ETH 0.0075, SOL 0.0009; 60 s BTC 0.063, ETH 0.081, SOL 0.081.

**One finding of 0.4.0 is withdrawn: the BTC gap at 60 s is no longer significant** (adjusted p 0.063, was 0.042). The gap itself hardly moved; it was close to the 5% line. No coin has a significant gap at 60 s now. The rest of the 0.4.0 addendum below stands with these figures.

Sums: `study/m9/m9_sums_sorted.tar.gz`; results: [m9-results-sorted.json](m9-results-sorted.json); reproduce with `scripts/m9_reproduce.sh sorted /tmp/m9`.

## Addendum, 2026-12-16: corrected results (0.4.0)

**What changed.** (1) The joint arm used up the size of a canceled quote that lost a claim to a better-priced one, so it missed later trades it should have taken. Each twin now keeps its own queue in each joint arm (CHANGELOG 0.4.0). (2) The 0.3.0 share counted fills that other makers had in the data as if they were extra. Each fill now carries its source: a print another maker had (displaced: the volume is unchanged), a taker that rested in the data, or an IOC that got no fill (added, at most). Nothing else changed: same 681 coin-hours, same plan, same bootstrap and seed.

**How it was run.** All 720 sample coin-hours rerun from the raw Oxford files with `scripts/m9_run.sh` at commit 43b4365, into a fresh directory with a run manifest (clean tree). The same 39 coin-hours fail for the same Oxford file faults, so the sample is the same 681. The fills that happened (the baseline) are unchanged: $43.24 B of maker notional, as in 0.3.0. Pooled with `scripts/m9_pooled.py`, 9,999 draws, days as clusters, Holm over the 9 primary tests.

| | BTC | ETH | SOL | pooled |
|---|---:|---:|---:|---:|
| Fills to canceled quotes, takers before cancels incl. unfilled IOCs, share of maker notional that traded | 11.75% [10.40, 13.09] | 10.61% [9.60, 11.61] | 10.30% [8.75, 11.85] | **11.26%** [10.06, 12.45] |
| of which **displaced**: prints other makers had in the data | 10.94% [9.70, 12.19] | 9.56% [8.49, 10.64] | 8.96% [7.71, 10.21] | **10.34%** [9.23, 11.44] |
| of which **added, at most**: unfilled IOCs and takers that rested | 0.80% [0.64, 0.96] | 1.04% [0.78, 1.30] | 1.33% [1.02, 1.65] | **0.92%** [0.80, 1.04] |
| Same share without unfilled IOCs | 11.04% [9.77, 12.31] | 9.67% [8.54, 10.80] | 9.07% [7.76, 10.38] | 10.44% [9.33, 11.55] |
| Markout gap at 1 s, bps | -0.33 [-0.49, -0.17] | -0.75 [-0.95, -0.55] | -0.79 [-1.04, -0.54] | **-0.49** [-0.63, -0.36] |
| Gap at 10 s | -0.28 [-0.59, +0.02] | -0.62 [-0.95, -0.30] | -0.73 [-1.05, -0.42] | -0.42 [-0.60, -0.23] |
| Gap at 60 s | -0.50 [-0.87, -0.14] | -0.83 [-1.56, -0.11] | -0.81 [-1.55, -0.08] | -0.63 [-0.97, -0.30] |

Holm-adjusted p-values of the 9 primary tests: 1 s 0.0009 for each coin; 10 s BTC 0.093, ETH 0.013, SOL 0.0009; 60 s BTC 0.042, ETH 0.081, SOL 0.081. Square brackets are 95% intervals; shares weigh coins by notional when pooled.

**What it means.**

- **Against 0.3.0.** The share rises from 9.35% to 11.26%, the joint arm without IOCs from 8.48% to 10.44%. The 1 s gap widens from -0.38 to -0.49 bps. The fix gives more fills to canceled quotes, and those fills mark worse.
- **The rule mostly decides who trades, not how much.** 10.34 of the 11.26 points are prints that other makers had in the data. Under takers before cancels these fills move from those makers to the quotes that canceled, and total volume does not change. At most 0.92% of maker notional is added, from IOCs that got nothing and takers that rested. For the resting takers this is only an upper bound, because the study does not follow what those orders did later. They are 0.10 points of the 0.92; IOCs are the other 0.82.
- **What the rule protects makers from.** The fills it keeps from canceled quotes mark worse than the fills makers did get, by about half a basis point at 1 s, significantly for every coin. At 10 s and 60 s the gap stays negative for every coin, but it is significant after Holm only for ETH and SOL at 10 s and for BTC at 60 s.
- **Still a ceiling, not a value.** As in 0.3.0, takers before cancels is the opposite extreme of the rule, not arrival order (see below and DESIGN.md D6). The labels of issue 30 are not corrected here (ROADMAP M21).

The corrected per-hour sums are `study/m9/m9_sums_040.tar.gz` (with the run manifest) and the pooled results `docs/m9-results-0.4.0.json`; `scripts/m9_reproduce.sh sums /tmp/m9` reproduces the table. The 0.3.0 sums stay in `study/m9/m9_sums.tar.gz` and still reproduce the 0.3.0 numbers (`scripts/m9_reproduce.sh sums-0.3.0 /tmp/m9old`).

Hyperliquid sorts the actions in each block. Actions that place no GTC or IOC order, post-only orders among them, run first, then cancels, then GTC and IOC orders (DESIGN.md S2). A maker's cancel that lands in the same block as a taker therefore runs first. This study measures what that ordering keeps from trading. It uses the Oxford L4 data (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data doi:10.5281/zenodo.18184441, CC BY 4.0).

The comparison is **takers before cancels**: every cancel runs after the takers it ran ahead of. That is the opposite extreme, and it is the only counterfactual this data supports. The data does not record the order in which actions reached the chain, so "what would have happened without the rule" cannot be computed from it (DESIGN.md D6). In arrival order some of these cancels would still have run first. The figures below are therefore a ceiling on what the rule keeps from trading. They are not what the rule is worth.

The other in-block rule, post-only placements before takers, and how both rules scale when blocks are merged, are in [priority-rules.md](priority-rules.md).

The analysis was fixed in advance in [m9-analysis-plan.md](m9-analysis-plan.md), committed before any of these hours was run. Where this document departs from that plan, it says so under "Deviations from the plan".

## Headline

BTC, ETH and SOL, every hour of 10 days of December 2025 drawn by a fixed hash: 681 coin-hours, all reconciled. 39 coin-hours could not be used because Oxford's own files are broken there; they are listed below. Square brackets are 95% intervals. Markouts are side-balanced bps against the mid.

| | BTC | ETH | SOL | pooled |
|---|---:|---:|---:|---:|
| **Size that takers before cancels would add, as a share of traded size** | **9.60%** [8.53, 10.66] | **9.03%** [8.25, 9.81] | **8.90%** [7.50, 10.29] | **9.35%** [8.42, 10.29] |
| The same without unfilled IOC takers (the 0.1.2 arm) | 8.83% [7.88, 9.78] | 8.05% [7.17, 8.92] | 7.65% [6.50, 8.79] | 8.48% [7.63, 9.33] |
| Markout of those fills 1 s later | -0.29 | -0.56 | -0.97 | -0.43 |
| Markout of the maker fills that happened, 1 s | -0.08 | +0.07 | -0.27 | -0.04 |
| **Gap at 1 s** | **-0.21** [-0.30, -0.13] | **-0.63** [-0.82, -0.44] | **-0.70** [-0.95, -0.45] | **-0.38** [-0.46, -0.31] |
| Gap at 10 s | -0.12 [-0.45, +0.22] | -0.42 [-0.72, -0.12] | -0.64 [-0.99, -0.28] | -0.25 [-0.44, -0.06] |
| Gap at 60 s | -0.26 [-0.57, +0.04] | -0.59 [-1.23, +0.04] | -0.65 [-1.27, -0.03] | -0.40 [-0.70, -0.10] |
| Holm-adjusted p of the gap, 1 / 10 / 60 s | 0.001 / 0.67 / 0.20 | 0.001 / 0.07 / 0.20 | 0.001 / 0.002 / 0.18 | not tested |

The gap is the markout of the fills that takers before cancels would add, minus the markout of the maker fills that happened. Pooled figures weigh each fill by its notional.

What the sample supports:

- **About 9% more volume would trade.** If every taker ran before the cancels in its block, makers would have filled 8.4% to 10.3% more notional than they did, all of it on quotes that were being pulled. The figure is close for the three coins. Leaving out any one day moves the pooled share by less than 0.4 points.
- **Those fills are worse for the maker than the fills makers did get.** The gap at 1 s is negative and significant for each coin after Holm correction (p ≤ 0.0014). It is negative on every one of the 30 coin-days. It is largest for SOL and smallest for BTC.
- **Beyond 1 s the evidence is weaker.** All twelve gap estimates are negative, at the end of the block and at 1, 10 and 60 s, for all three coins. After correction across the nine primary tests, only SOL at 10 s joins the three 1 s results. No 60 s gap survives correction.
- **The dollar sums are small.** At 1 s the added fills lose $172 k against the mid over the 681 coin-hours, about $250 per coin-hour on $5.9 M of added notional, before fees and rebates.
- **The two Dec 1 hours overstated both numbers.** They gave a 13.4% to 13.75% share in the arm without unfilled IOCs (8.48% here; with IOCs they gave 15.53% and 14.21% against 9.35%, docs/m19-split-blocks.json) and a 1 s gap of -1.17 and -0.53 bps. The two hours were not part of this sample and are kept below as seen data.

The question "is there a difference?" has an answer at 1 s. How large the gap is at 60 s is not settled by 10 days: the smallest pooled gap the test could detect at 60 s is 0.36 bps, about the size of the estimate.

## Method

1. **Sample** (plan section 2). The coins are BTC, ETH and SOL, the three coins with book diffs and order statuses. The days are the 10 dates of December 2025 with the lowest SHA-256 of `hl-replay-m9-sample:YYYYMMDD`: the 2nd, 9th, 11th, 12th, 14th, 18th, 21st, 26th, 30th and 31st. December 1 is not drawn. Every hour of each day runs from HH:00:00 for 3,590 s. That makes 720 coin-hours.
2. **Verified replay only.** Each hour is reconciled first. 28 named checks tie the book diffs, the order statuses and the trade file to each other at every block (DESIGN.md section 6). An hour with any violation produces no numbers. Across the 681 hours: 24,396,397 blocks, 1,026,052,775 book events and 6,688,189 fills.
3. **The queue model is checked against what happened.** For every historical order that traded, a virtual twin takes its exact queue position and size. It must have filled exactly as much as the order by the end of every block (`sim::validate_queue_model`). Across the 681 hours, 4,826,667 orders and 6,667,970 trades were checked, with **0 mismatches** and 0 queue anomalies. Orders that the matching engine resized or canceled are left out, because a hypothetical order in their place would not be: 680,794 orders, by coin 6% of the checked count for BTC, 22% for ETH and 29% for SOL.
4. **Which cancels count.** User cancels of orders with size left, in a block that also has a taker. Not counted: the cancel half of a modify (it runs with the order that replaces it), scheduled cancels (the exchange runs them at the head of the block), and cancels by the matching engine.
5. **The twin.** At each counted cancel, a virtual twin takes the order's queue position and size and stays on the book through the taker phase of its batch. It collects what the order would have received: trades on orders behind it once the queue ahead is gone, trades that print through its price, and the size of a taker order that came to rest through its price.
6. **Arms** (plan section 3). Both arms are joint: every counted cancel in the batch moves at once, and each trade is shared among the twins in price-time priority, so the total cannot exceed what the takers brought.
   - *Primary: joint plus unfilled IOCs.* An IOC order that ended as `iocCancelRejected` having filled nothing is replayed as a taker in its own block, after the cancels it ran behind, at its own price and size. 0.1.2 left these out. Takers before cancels means all takers, so they belong in the counterfactual. They add 0.9 points to the pooled share.
   - *Secondary: joint without them,* the 0.1.2 arm, for comparison with the old numbers.
   - *Comparison: the maker fills that happened,* marked the same way.
7. **Markouts.** Each fill is marked to the mid after its block, and to the mid after the first block at or past 1, 10 and 60 s later. Maker profit is `size * (mid - px)` for a bid and `size * (px - mid)` for an ask. Each figure is a ratio of sums over all fills of a coin, `1e4 * profit / notional`, so busy hours weigh more. Each figure is side-balanced, the mean of the bid figure and the ask figure, which removes drift to first order.
8. **Inference** (plan section 5). Hours in one day share a market regime, so days are the clusters: 10 per coin. Intervals and p-values come from a wild cluster bootstrap-t with Webb's six-point weights, the null imposed and 9,999 draws (seed 20251201). It is applied to the delete-one-day pseudo-values of each statistic. The p-values of the nine primary tests (three coins, at 1, 10 and 60 s) are Holm-adjusted at family-wise α = 0.05. Other figures get intervals but no tests. The plan wrote down the expected sign (negative) in advance; the tests stay two-sided.

### Coverage check of the interval method

Before any real hour was run, three interval methods were tried on simulated samples of 10 days of 24 hours (plan section 6, [m9-coverage.json](m9-coverage.json)). The simulated hours were resampled from the per-minute sums of the two Dec 1 hours, which keeps their heavy tail. A shared day effect was added, explaining 0%, 30% or 60% of the variance between hours. Each design ran 20,000 replications. The worst coverage across the three designs, for a nominal 95%:

| method | 1 s | 10 s | 60 s |
|---|---:|---:|---:|
| delete-one-day jackknife, Student's t, 9 df | 94.7% | 94.7% | 94.9% |
| percentile bootstrap over days | 89.7% | 89.6% | 89.8% |
| **wild cluster bootstrap-t** | **94.5%** | **94.6%** | **94.6%** |

The rule was to use a method with at least 94.0% coverage in every design, and the shortest median interval among those. The jackknife and the wild bootstrap-t both qualify. The bootstrap-t is about 1% shorter, so it was used. The percentile bootstrap, the obvious default, would have claimed 95% and delivered 90%.

## Results by coin

Notional is in $ billions over the coin's 227 hours. Markouts are side-balanced bps. The last column is profit against the mid at 1 s, before fees.

| coin | fills | notional ($ bn) | block end | 1 s | 10 s | 60 s | profit at 1 s ($) |
|---|---|---:|---:|---:|---:|---:|---:|
| BTC | that happened | 25.59 | +0.21 | -0.08 | -0.42 | -0.49 | -195 k |
| BTC | joint, 0.1.2 arm | 2.26 | +0.15 | -0.18 | -0.44 | -0.71 | -42 k |
| BTC | joint plus unfilled IOCs | 2.46 | +0.13 | -0.29 | -0.54 | -0.76 | -71 k |
| ETH | that happened | 14.28 | +0.35 | +0.07 | -0.65 | -0.34 | +105 k |
| ETH | joint, 0.1.2 arm | 1.15 | +0.04 | -0.37 | -0.84 | -0.71 | -42 k |
| ETH | joint plus unfilled IOCs | 1.29 | +0.00 | -0.56 | -1.07 | -0.94 | -72 k |
| SOL | that happened | 3.37 | +0.54 | -0.27 | -0.62 | -0.49 | -90 k |
| SOL | joint, 0.1.2 arm | 0.26 | +0.27 | -0.66 | -0.96 | -0.77 | -17 k |
| SOL | joint plus unfilled IOCs | 0.30 | +0.16 | -0.97 | -1.26 | -1.13 | -29 k |
| pooled | that happened | 43.24 | +0.28 | -0.04 | -0.51 | -0.44 | -181 k |
| pooled | joint, 0.1.2 arm | 3.67 | +0.12 | -0.28 | -0.61 | -0.72 | -101 k |
| pooled | joint plus unfilled IOCs | 4.04 | +0.09 | -0.43 | -0.76 | -0.84 | -172 k |

On average the maker fills that happened are themselves at or below the mid by 10 s, for every coin, before rebates. The fills that takers before cancels would add are worse at every horizon.

Gap of the primary arm, all four horizons:

| | block end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|
| BTC | -0.08 [-0.15, -0.02] | -0.21 [-0.30, -0.13] | -0.12 [-0.45, +0.22] | -0.26 [-0.57, +0.04] |
| ETH | -0.35 [-0.49, -0.20] | -0.63 [-0.82, -0.44] | -0.42 [-0.72, -0.12] | -0.59 [-1.23, +0.04] |
| SOL | -0.38 [-0.50, -0.25] | -0.70 [-0.95, -0.45] | -0.64 [-0.99, -0.28] | -0.65 [-1.27, -0.03] |
| pooled | -0.19 [-0.26, -0.12] | -0.38 [-0.46, -0.31] | -0.25 [-0.44, -0.06] | -0.40 [-0.70, -0.10] |

Gap of the secondary arm, without unfilled IOCs:

| | block end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|
| BTC | -0.06 [-0.13, +0.01] | -0.11 [-0.18, -0.04] | -0.02 [-0.37, +0.34] | -0.22 [-0.55, +0.12] |
| ETH | -0.31 [-0.46, -0.15] | -0.44 [-0.61, -0.27] | -0.20 [-0.52, +0.12] | -0.37 [-1.04, +0.30] |
| SOL | -0.27 [-0.39, -0.16] | -0.39 [-0.54, -0.23] | -0.33 [-0.78, +0.12] | -0.28 [-1.04, +0.48] |
| pooled | -0.16 [-0.24, -0.08] | -0.23 [-0.30, -0.17] | -0.09 [-0.32, +0.14] | -0.27 [-0.59, +0.05] |

The unfilled IOCs make the gap about 1.5 to 2 times larger at 1 s. Those takers found nothing to hit because the quote they aimed at had been pulled in the same block. That fits the reading that these cancels were pulled ahead of informed flow.

The smallest gap each primary test could detect with 80% power (2.8 standard errors), in bps:

| | 1 s | 10 s | 60 s |
|---|---:|---:|---:|
| BTC | 0.11 | 0.54 | 0.37 |
| ETH | 0.24 | 0.36 | 0.80 |
| SOL | 0.31 | 0.45 | 0.77 |
| pooled | 0.09 | 0.28 | 0.36 |

## Concentration

In 0.1.2, one minute carried 43% of an hour's 1 s profit, and the first hour's markouts hung on it. That is checked here in four ways (plan section 7).

**Top minute.** For each hour: the 1 s profit of its largest minute by absolute value, divided by the hour's 1 s profit, both on the maker fills that happened. The hour's profit is a net figure close to zero, so this ratio is often above 1.

| | hours | median | 90th percentile | max |
|---|---:|---:|---:|---:|
| BTC | 227 | 0.48 | 1.16 | 13.9 |
| ETH | 227 | 0.58 | 1.27 | 53.7 |
| SOL | 227 | 0.68 | 1.77 | 48.3 |
| pooled | 681 | 0.58 | 1.47 | 53.7 |

Single minutes routinely dominate an hour's markout of the fills that happened. Hour-level markouts are noise. The gap is not, as the next table shows.

**Without the top minutes.** The gap is recomputed after dropping from each hour its top minute, and again after dropping the top 1% of all minutes in the sample. The table gives the 1 s gap with its interval, and the 10 s and 60 s values.

| | as reported, 1 / 10 / 60 s | top minute of each hour dropped, 1 s | top 1% of minutes dropped, 1 s |
|---|---|---:|---:|
| BTC | -0.21 / -0.12 / -0.26 | -0.27 [-0.35, -0.20] | -0.25 [-0.31, -0.20] |
| ETH | -0.63 / -0.42 / -0.59 | -0.58 [-0.64, -0.51] | -0.48 [-0.63, -0.33] |
| SOL | -0.70 / -0.64 / -0.65 | -0.85 [-1.04, -0.67] | -0.82 [-1.01, -0.64] |
| pooled | -0.38 / -0.25 / -0.40 | -0.41 [-0.47, -0.36] | -0.38 [-0.46, -0.31] |

Dropping the top minutes leaves the 1 s gap where it was, or makes it more negative. At 10 s and 60 s dropping them helps: with each hour's top minute gone, the pooled gap is -0.33 [-0.50, -0.17] at 10 s and -0.48 [-0.71, -0.25] at 60 s. The full values are in [m9-results.json](m9-results.json).

**One day left out.** The lowest and the highest value with any one day left out:

| | share | gap 1 s | gap 10 s | gap 60 s |
|---|---:|---:|---:|---:|
| BTC | 9.24% to 9.79% | -0.24 to -0.19 | -0.30 to -0.05 | -0.33 to -0.18 |
| ETH | 8.61% to 9.13% | -0.67 to -0.57 | -0.48 to -0.35 | -0.71 to -0.39 |
| SOL | 8.52% to 9.18% | -0.73 to -0.62 | -0.70 to -0.52 | -0.81 to -0.48 |
| pooled | 8.99% to 9.52% | -0.40 to -0.37 | -0.34 to -0.22 | -0.48 to -0.35 |

No day changes a sign.

**Per day.** The primary arm's share and 1 s gap (bps) for each coin and day:

| day | BTC share | BTC gap | ETH share | ETH gap | SOL share | SOL gap |
|---|---:|---:|---:|---:|---:|---:|
| 2025-12-02 | 10.2% | -0.21 | 9.3% | -0.47 | 9.7% | -1.10 |
| 2025-12-09 | 9.7% | -0.06 | 9.2% | -0.48 | 11.2% | -0.86 |
| 2025-12-11 | 10.0% | -0.34 | 8.8% | -0.47 | 8.9% | -0.49 |
| 2025-12-12 | 10.9% | -0.31 | 8.8% | -0.83 | 9.3% | -0.61 |
| 2025-12-14 | 8.2% | -0.26 | 7.8% | -0.74 | 7.9% | -1.10 |
| 2025-12-18 | 11.8% | -0.31 | 11.9% | -0.88 | 11.4% | -1.06 |
| 2025-12-21 | 5.6% | -0.03 | 6.4% | -0.59 | 4.8% | -0.03 |
| 2025-12-26 | 8.1% | -0.10 | 8.4% | -1.17 | 8.1% | -0.39 |
| 2025-12-30 | 9.1% | -0.33 | 8.3% | -0.69 | 5.6% | -0.42 |
| 2025-12-31 | 6.4% | -0.19 | 7.5% | -0.18 | 6.4% | -0.12 |

All 30 gaps are negative. For BTC and ETH the share is lowest on Sunday the 21st and on New Year's Eve, and for all three it is highest on the 18th.

## Hours that could not be used

39 coin-hours failed, all for faults in Oxford's source files, not in the replay. They are the same 13 hours for all three coins. [m9-hours.tsv](m9-hours.tsv) lists every coin-hour with its status.

| fault | hours (UTC) | coin-hours |
|---|---|---:|
| An order status file repeats a chunk of records byte for byte, so time runs backwards inside it | 12-09 12:00; 12-18 14:00, 15:00; 12-21 13:00, 14:00; 12-30 18:00, 19:00 | 21 |
| A file ends early or has a hole, at a recorder restart | 12-09 11:00 (72 s short); 12-12 17:00 (35-minute hole), 18:00; 12-21 15:00; 12-30 20:00 (a 7-minute file) | 15 |
| A chunk of book diffs is replayed from an earlier point, which leaves the book crossed | 12-18 16:00 | 3 |

The plan asked for every result with and without these hours. That is not possible: the replay stops at the first fault, so they produce no numbers. They are 5.4% of the sample. They fall on five days, which count 21 or 22 hours instead of 24.

## Deviations from the plan

Recorded 2026-12-14, after the results. None of them was chosen by looking at a result.

1. **39 coin-hours are excluded,** as above. The plan expected none.
2. **The code changed while the sample ran.** The first run failed about half of the hours. That exposed faults in the extractor, in reconciliation and in one place in the replay. The replay fault: seeded orders (resting before the window opened) were queued by a nanosecond time that only holds the millisecond, so they are now queued by order id. That bug is in the released 0.1.2. The reconciliation faults: triggered stop and take-profit orders rest at a price set by slippage from the trigger, a status price can overflow its field, and an order can open in the first block of a window. The extractor faults were all at the edge of the window. Each fix has a test (CHANGELOG, 0.2.0). The two Dec 1 hours and the fixture gave identical results after every fix. The run resumed after each fix instead of starting over, so the 681 hours were written by three successive versions. The later two cannot change an hour that had already passed: one only relaxes a check, and the other only changes an hour whose trades start before its first status, which none of the earlier hours has (all 680 were scanned for it). Nine of the earliest hours, re-extracted and rerun with the final code, are byte-identical.
3. **The pooled volume share is weighted by notional,** as section 4 of the plan says. The first pooled run summed sizes in each coin's own units. It was fixed before this report. The markouts were not affected.
4. **The coverage simulation used 999 bootstrap draws per replication,** not the 9,999 of the real intervals, to keep it under a day. Fewer draws add noise to the interval ends, which can only lower measured coverage, and the method still passed.

## Caveats

- **This is a bound, not a value.** In arrival order some of these cancels would still have run first. The share is a ceiling on the volume the rule keeps from trading. It is not what the rule is worth.
- **Behavior is held fixed.** Makers on Hyperliquid quote and cancel knowing that cancels run first. Without the rule they would quote wider, smaller or less often. The study measures the flow that exists under the rule, not the market without it.
- **No market impact.** Twins take fills in front of historical orders. The takers' sizes and prices do not change, and nothing reacts to the changed fills.
- **Twins live to the end of their batch.** In the 0.18% of blocks with more than one batch, a taker in a later batch of the same block does not reach them, which understates exposure slightly.
- **Resting orders the data never touches are invisible** (DESIGN.md section 5). They can sit ahead of a twin at its price.
- **Fees and rebates are excluded.** Markouts are against the mid.
- **One month, three coins.** December 2025, before ALO priority (around July 2026) and with no priority fees. Data after those changes would need its own study.

## Seen data: the two 0.1.2 hours

*Not part of this study's sample. These two hours were analysed, and the analysis was revised, before the plan existed. Kept for comparison only.*

BTC, 2025-12-01 00:00 and 01:00 UTC, the joint arm without unfilled IOCs, with 5-minute-span jackknife intervals (the 0.1.2 method):

| | 00:00 hour | 01:00 hour |
|---|---:|---:|
| Share of traded size | 13.40% [11.5%, 15.3%] | 13.75% [9.6%, 17.9%] |
| Markout of those fills, 1 s, bps | -0.07 [-0.89, +0.74] | -0.51 [-0.95, -0.08] |
| Gap at 1 s, bps | -1.17 [-2.59, +0.25] | -0.53 [-1.00, -0.05] |

Both hours had a higher share than any day in the sample, and the first hour's markouts hung on one minute. The full tables are in the [0.1.2 version of this document](https://github.com/justinalick/hyperghost/blob/v0.1.2/docs/cancel-first.md). Version 0.1.1 led with "about 1.2 bps worse than average, roughly $14 k per hour", which was withdrawn in 0.1.2.

## Results, committed fixture (180 s, runs in CI)

```text
cargo run --release --example cancel_first -- \
    tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
    tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz \
    tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz BTC
```

| arm | orders filled | fills | size (BTC) | block end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|---:|---:|---:|
| cancel after all takers | 388 | 2,151 | 117.86 | +0.31 | +0.09 | +1.47 | +3.10 |
| cancel at random taker position | 221 | 1,129 | 45.46 | +0.07 | -0.26 | +0.97 | +2.15 |
| joint | 181 | 503 | 20.40 | +0.24 | -0.04 | +0.90 | +2.37 |
| fills that happened | 2,245 | 3,253 | 255.54 | +0.19 | -0.56 | +2.46 | +2.37 |

The two single-cancel arms are 0.1.2's: each moves one cancel at a time with everything else held fixed, so their sizes overlap across makers. Three minutes say nothing about markouts: the joint arm's share of the traded size is 25.5%, 8.0% and 1.7% in the three. The fixture run exists to test the code, and `tests/study_fixture.rs` pins every number of this table.

## Reproduce

From the committed sums, in seconds (needs Python with numpy):

```text
scripts/m9_reproduce.sh sums /tmp/m9
```

This unpacks [`study/m9/m9_sums.tar.gz`](../study/m9/m9_sums.tar.gz), which holds the per-minute sums of every arm, side and horizon for the 681 hours plus each hour's extract manifest. It reruns `scripts/m9_pooled.py` and checks that every number matches [m9-results.json](m9-results.json). It also checks that every manifest's SHA-256s match [m9-hours.tsv](m9-hours.tsv).

From Zenodo, in hours (reads about 94 GB, keeps about 30 GB):

```text
scripts/m9_reproduce.sh full /data/m9 4
```

This mirrors the sample days (`scripts/mirror_oxford.py --plan`). It extracts, reconciles, validates and studies every coin-hour (`scripts/m9_run.sh`, `examples/study_sums`). Then it makes the same two checks: every extract has the SHA-256 listed in m9-hours.tsv, and every number matches. The sums are derived from the Oxford data (CC BY 4.0) and carry its attribution in each manifest.

Code: `src/study.rs` (study), `src/sim.rs` (queue model and its check), `examples/study_sums.rs` (per-hour sums), `scripts/m9_pooled.py` (pooling, bootstrap, Holm), `scripts/m9_coverage_sim.py` (coverage check).
