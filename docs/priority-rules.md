# What each of Hyperliquid's in-block priority rules hands to makers

> **Corrected 2026-12-16 (0.4.0).** The outside audit's allocator fix changes the cancel arm, not the post-only arm. The addendum of 2026-12-16 gives the corrected figures, and the one of 2026-12-27 above it the current ones, with corrected labels. Everything after them is the 0.3.0 text and numbers, kept unchanged as the record; where they differ, the newest addendum wins.

## Addendum, 2026-12-27: corrected in-block labels

The same 681 coin-hours, rerun with the wrong in-block labels of [issue 30](https://github.com/justinalick/hyperghost/issues/30) corrected ([how, and how well](sorted-labels.md)). These are the current figures for the post-only arm. In parentheses, the ones published before.

| | BTC | ETH | SOL | pooled |
|---|---:|---:|---:|---:|
| Share of traded size | 11.12% [9.82, 12.41] (was 11.04%) | 10.24% [8.91, 11.57] (was 10.19%) | 8.33% [6.86, 9.81] (was 8.30%) | 10.61% [9.39, 11.84] (was 10.54%) |
| Gap at 1 s, bps | +0.55 [+0.41, +0.70] (was +0.55) | +0.50 [+0.27, +0.73] (was +0.49) | +0.81 [+0.60, +1.02] (was +0.81) | +0.55 [+0.39, +0.71] (was +0.55) |
| Gap at 10 s, bps | +0.82 [+0.40, +1.24] (was +0.81) | +0.66 [-0.00, +1.32] (was +0.67) | +0.76 [+0.21, +1.32] (was +0.73) | +0.77 [+0.37, +1.17] (was +0.76) |
| Gap at 60 s, bps | +0.60 [+0.02, +1.17] (was +0.58) | +0.64 [-0.57, +1.85] (was +0.66) | +0.06 [-0.77, +0.88] (was +0.00) | +0.57 [+0.24, +0.91] (was +0.57) |

Holm-adjusted p-values: 1 s 0.0009 for each coin; 10 s BTC 0.0048, ETH 0.18, SOL 0.038; 60 s BTC 0.18, ETH 0.56, SOL 0.88. The SOL gap at 10 s is now significant at 5% (adjusted p was 0.053); it was close to the line before and moved little.

The figures are no longer provisional ([why](sorted-labels.md)). Merged blocks (n = 2, 4, 8) and the cancel arm: [priority-rules-results-sorted.md](priority-rules-results-sorted.md) and [.json](priority-rules-results-sorted.json). Sums: `study/m16/m16_sums_sorted.tar.gz`; `scripts/m9_reproduce.sh sorted /tmp/m9` reproduces both studies.

## Addendum, 2026-12-16: corrected results (0.4.0)

The same 681 coin-hours rerun from the raw Oxford files at commit 43b4365 (`scripts/priority_run.sh`, fresh directory with a run manifest, 0 failures), pooled by `scripts/priority_rules.py` with the same draws and seed. Sums: `study/m16/m16_sums_040.tar.gz`; results: [priority-rules-results-0.4.0.md](priority-rules-results-0.4.0.md) and [.json](priority-rules-results-0.4.0.json).

| pooled | cancel arm share | cancel gap 1 s | post-only share | post-only gap 1 s |
|---:|---:|---:|---:|---:|
| n = 1 | 11.26% [10.06, 12.46] (was 9.35%) | -0.49 [-0.63, -0.36] (was -0.38) | 10.54% [9.31, 11.78] | +0.55 [+0.40, +0.71] |
| n = 2 | 15.45% [13.99, 16.91] (was 14.16%) | -0.59 [-0.70, -0.47] (was -0.83) | 14.45% [12.88, 16.03] | +0.54 [+0.39, +0.69] |
| n = 4 | 24.67% [22.59, 26.75] (was 30.52%) | -0.90 [-1.03, -0.77] (was -1.96) | 20.80% [18.64, 22.96] | +0.52 [+0.38, +0.66] |
| n = 8 | 56.29% [51.06, 61.52] (was 101.53%) | -1.78 [-1.95, -1.62] (was -3.38) | 29.51% [26.50, 32.51] | +0.49 [+0.36, +0.61] |

- **Consistency.** At n = 1 the cancel arm reproduces the corrected cancel-first study ([cancel-first.md](cancel-first.md), addendum) to rounding: 11.258% and -0.495 bps, from a separate code path on the same hours.
- **The post-only arm is unchanged**, to every printed digit: it never used the joint allocator. Its labels are still those of issue 30; relabeled on the two Dec 1 hours it moves by up to 2.6% of its size (DESIGN.md D3).
- **The cancel arm moved in both directions.** At n = 1 it rises, because 0.3.0 used up the size of a quote that lost a claim. At n = 4 and 8 it falls, because 0.3.0 also paid each twin its owed size outside the shared flow, so in a merged window several twins could take the same lots. The 0.3.0 n = 8 share above 100% came mostly from that double count, not from unfilled IOCs as the text below says. The corrected cancel rule still grows faster than the window (1.4, 2.2 and 5.0 times the n = 1 share at n = 2, 4, 8) and its fills still get worse as the window grows.
- **Most of the cancel arm is displaced volume.** At n = 1, 10.34 of the 11.26 points are prints other makers had in the data (cancel-first.md, addendum). The M16 sums do not carry the source split, so it is not given for n > 1.
- **Merged-block figures are mechanical**, not bounds (see "What this is not" below).

Hyperliquid sorts the actions of each block: post-only placements first, then cancels, then takers (DESIGN.md S2, S3). The cancel-first study ([cancel-first.md](cancel-first.md)) priced the cancel rule. This report prices the other rule, **post-only first**, and shows how both rules scale when blocks are merged. Data: the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; doi:10.5281/zenodo.18184441, CC BY 4.0).

The analysis was fixed in advance in [priority-rules-plan.md](priority-rules-plan.md), committed before any hour was run. Departures are listed under "Deviations from the plan". Every number below comes from [priority-rules-results.md](priority-rules-results.md) and [priority-rules-results.json](priority-rules-results.json), which `scripts/priority_rules.py` writes from the committed per-hour sums.

Sample and inference are the cancel-first study's: the same 681 coin-hours (BTC, ETH, SOL; 10 days of December 2025), each reconciled and passing the queue-model check. The hour is the unit and days are the clusters, with M9's wild cluster bootstrap-t (9,999 draws). Square brackets are 95% intervals. Markouts are side-balanced bps against the mid.

**Consistency check.** At n = 1 (no merging), this run's cancel arm reproduces the published cancel-first numbers to the printed digit: pooled 9.35% [8.42, 10.29] of traded size, gap at 1 s -0.38 bps, and per coin 9.60%, 9.03% and 8.90%. Those come from a separate code path (`examples/study_sums`) on the same hours.

## Headline: post-only first

**Measure.** Fills that happened to orders placed post-only earlier in the same batch. Under "takers before post-only placements", the takers would run before those orders existed, so none of these fills would reach them. That makes this an upper bound on what the rule hands to fresh post-only orders: some of that flow might have reached them later anyway. Where the flow would go instead is not estimated.

| | BTC | ETH | SOL | pooled |
|---|---:|---:|---:|---:|
| **Share of traded size** | **11.04%** [9.74, 12.33] | **10.19%** [8.89, 11.49] | **8.30%** [6.85, 9.76] | **10.54%** [9.33, 11.76] |
| Markout of these fills, 1 s | +0.48 | +0.56 | +0.54 | +0.51 |
| Markout of all maker fills that happened, 1 s | -0.08 | +0.07 | -0.27 | -0.04 |
| **Gap at 1 s** | **+0.55** [+0.41, +0.69] | **+0.49** [+0.26, +0.73] | **+0.81** [+0.60, +1.02] | **+0.55** [+0.39, +0.71] |
| Gap at 10 s | +0.81 [+0.40, +1.22] | +0.67 [-0.02, +1.36] | +0.73 [+0.21, +1.24] | +0.77 [+0.36, +1.17] |
| Gap at 60 s | +0.58 [+0.01, +1.14] | +0.66 [-0.55, +1.88] | +0.00 [-0.76, +0.77] | +0.57 [+0.23, +0.90] |

Holm-adjusted p of the nine gap tests:

| | 1 s | 10 s | 60 s |
|---|---:|---:|---:|
| BTC | 0.0009 | 0.0048 | 0.19 |
| ETH | 0.0009 | 0.19 | 0.53 |
| SOL | 0.0009 | 0.053 | 1.00 |

0.0009 is the smallest p this bootstrap can give for nine tests. At 1 s the gap is positive and significant for every coin. At 10 s it holds for BTC only; ETH and SOL have no detectable difference at this sample size. At 60 s none survive. The smallest differences the 60 s tests could detect are 0.69, 1.57 and 0.92 bps.

**So the two rules hand makers opposite things.** The cancel rule protects makers from about 9% of traded size whose fills would have been worse than average (gap -0.38 bps at 1 s). The post-only rule hands fresh post-only orders about 10.5% of traded size, and those fills are *better* than average by +0.55 bps at 1 s, before fees. A maker who places post-only orders into a block where a taker arrives gets fills that are, at 1 s, roughly half a bp better than the typical maker fill. The advantage fades with the horizon.

## Merged blocks (sensitivity)

Every n consecutive blocks that touch the coin are treated as one batch, n = 2, 4, 8. For the cancel rule, a twin of each counted cancel stays through every taker in the rest of its window. For the post-only rule, fills count for orders placed post-only earlier in the same window. History is not reordered.

| pooled | cancel arm share | cancel gap 1 s | post-only share | post-only gap 1 s |
|---:|---:|---:|---:|---:|
| n = 1 | 9.35% [8.42, 10.29] | -0.38 [-0.46, -0.31] | 10.54% [9.31, 11.78] | +0.55 [+0.40, +0.71] |
| n = 2 | 14.16% [12.81, 15.52] | -0.83 [-0.98, -0.68] | 14.45% [12.88, 16.03] | +0.54 [+0.39, +0.69] |
| n = 4 | 30.52% [27.57, 33.48] | -1.96 [-2.22, -1.69] | 20.80% [18.64, 22.96] | +0.52 [+0.38, +0.66] |
| n = 8 | 101.53% [89.59, 113.47] | -3.38 [-3.90, -2.86] | 29.51% [26.50, 32.51] | +0.49 [+0.36, +0.61] |

Per coin, the pattern is the same (results file). The two rules scale differently:

- **The cancel rule grows faster than the window.** Its share is 1.5, 3.3 and 10.9 times the n = 1 figure at n = 2, 4, 8. Its added fills get much worse, from -0.38 to -3.38 bps at 1 s. In a longer batch, more cancels share a batch with a taker.
- **The post-only rule grows slower than the window** (1.4, 2.0, 2.8 times), and the quality of what it hands out barely changes (+0.55 to +0.49 bps).
- **Shares above 100% are possible.** The cancel arm includes unfilled IOC takers replayed as takers (the cancel-first study's primary arm). Their size is not in traded size, so the share has no 100% ceiling. That is how the n = 8 share passes 100%; the split between historical and IOC flow is not broken out.

**What this is not.** It is not a forecast of a chain with longer blocks. In a real merged batch, cancels and post-only orders from a later block would also run ahead of an earlier block's takers, and traders would behave differently. History shows neither, and either could move the figures up or down, so each figure is the mechanical result of merging blocks with history held fixed, not a bound. The cancel share passes 100% at n = 8 because its numerator includes unfilled IOC size, which is not in its denominator, the traded size. Budish, Cramton and Shim ("The High-Frequency Trading Arms Race: Frequent Batch Auctions as a Market Design Response", QJE 130(4), 2015) make the market-design case for batching. This arm only shows how the two in-batch rules scale with batch length here.

## Deviations from the plan

1. **The pooled shares weigh fills by notional.** The plan says inference is M9's but does not say how to pool shares across coins. The first run of `scripts/priority_rules.py` summed sizes across coins, which mixes BTC, ETH and SOL units, so its pooled shares were meaningless (8.61% for post-only, 8.92% for the cancel arm at n = 1). The script now weighs pooled shares by notional, as `scripts/m9_pooled.py` does, and its n = 1 cancel share matches the published 9.35%. Per-coin numbers and every markout were unaffected. The fix was made after seeing the pooled numbers. It is reported here for that reason, though the rule it applies was fixed by M9 before this run.
2. **The sums are committed as one tarball,** `study/m16/m16_sums.tar.gz` (681 per-hour JSON files, deterministic tar), following `study/m9/m9_sums.tar.gz`.
3. **Ratios to n = 1 are in the results JSON only.** At n = 1 the ratio is 1 by construction, so it is reported as `{"value": 1.0, "status": "reference"}` with no interval or p-value. Until 2026-12-16 the JSON carried NaN intervals and a meaningless p of 0.0001 there (outside audit B1); no other figure changed when that was fixed.

## Limits

- Post-only first is an upper bound on what fresh post-only orders lose without the rule. Merged blocks give mechanical figures for each n, not bounds (corrected in 0.4.0; 0.3.0 called them lower bounds).
- Before fees, with no market impact, three coins, one month, before Hyperliquid's priority fees.
- Batches are cut where Oxford's event class drops. On two checked hours, the node's own actions show that almost all such cuts inside a block come from the class the join assigns, not from the chain (DESIGN.md S9; issue 30). Relabeled by node action on those two hours, the cancel-first share with unfilled IOCs (the arm cancel-first.md reports as 9.35% pooled) moves from 15.53% to 15.84% and from 14.21% to 14.22%, with the same 1 s gap (DESIGN.md D3). With 0.4.0 code the post-only arm was rerun the same way: 18.87% to 19.36% of traded size in hour 00 and 18.11% to 18.16% in hour 01, 1 s gap -0.29 to -0.28 and +0.42 to +0.42 bps. Relative to the arm's size that is a shift of up to 2.6%, about 0.3 points on the pooled 10.5%, inside half its interval half-width (0.6 points). Two BTC hours outside the sample bound only those hours; ETH, SOL and the sample days were not relabeled then (issue 30); they were on 2026-12-27 (addendum at the top).

## Reproduce

```
mkdir m16 && tar -xzf study/m16/m16_sums_040.tar.gz -C m16
python3 scripts/priority_rules.py m16 --hours docs/m9-hours.tsv --out docs/priority-rules-results-0.4.0.json > docs/priority-rules-results-0.4.0.md
```

The 0.3.0 numbers come from `study/m16/m16_sums.tar.gz` the same way, into `docs/priority-rules-results.json` (that file was regenerated in 0.4.0 only to drop NaN values; its numbers are 0.3.0's).

From the data: `scripts/priority_run.sh <mirror dir> <out dir> 4`, then the command above on the output directory. Code: `src/study.rs` (`priority_rules`), `examples/priority_sums.rs`, `scripts/priority_run.sh`, `scripts/priority_rules.py`, `scripts/m9_pooled.py`.
