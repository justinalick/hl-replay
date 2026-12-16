# What each of Hyperliquid's in-block priority rules hands to makers

> **Correction notice (2026-12-16).** The cancel arm's figures below are 0.3.0's and are being recomputed. An outside audit found two problems, both confirmed: (1) the joint arm used up the size of a canceled quote that lost a claim to a better-priced one, so it missed later trades it should have taken (fixed on main; on the three-minute fixture the share with unfilled IOCs rises 2.5% and the joint arm's 1 s markout moves from -0.04 to -0.57 bps); (2) the share counts fills that would mostly have been taken from other makers, so it is not added volume, and phrases below such as "more volume would trade" are wrong. The post-only arm is not affected by (1) but uses the labels issue 30 questions. The corrected 681-hour run will be added beside these numbers, which stay as the record of 0.3.0.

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
- Batches are cut where Oxford's event class drops. On two checked hours, the node's own actions show that almost all such cuts inside a block come from the class the join assigns, not from the chain (DESIGN.md S9; issue 30). Relabeled by node action on those two hours, the cancel-first share with unfilled IOCs (the arm cancel-first.md reports as 9.35% pooled) moves from 15.53% to 15.84% and from 14.21% to 14.22%, with the same 1 s gap (DESIGN.md D3). With 0.4.0 code the post-only arm was rerun the same way: 18.87% to 19.36% of traded size in hour 00 and 18.11% to 18.16% in hour 01, 1 s gap -0.29 to -0.28 and +0.42 to +0.42 bps. Relative to the arm's size that is a shift of up to 2.6%, about 0.3 points on the pooled 10.5%, inside half its interval half-width (0.6 points). Two BTC hours outside the sample bound only those hours; ETH, SOL and the sample days were not relabeled (issue 30).

## Reproduce

```
mkdir m16 && tar -xzf study/m16/m16_sums.tar.gz -C m16
python3 scripts/priority_rules.py m16 --hours docs/m9-hours.tsv --out docs/priority-rules-results.json > docs/priority-rules-results.md
```

From the data: `scripts/priority_run.sh <mirror dir> <out dir> 4`, then the command above on the output directory. Code: `src/study.rs` (`priority_rules`), `examples/priority_sums.rs`, `scripts/priority_run.sh`, `scripts/priority_rules.py`, `scripts/m9_pooled.py`.
