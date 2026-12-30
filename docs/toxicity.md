# Which takers are expensive for Hyperliquid makers

Every maker fill that happened is split by what the data says about the order that took it, and the maker's markout is compared across the splits. The data is the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; doi:10.5281/zenodo.18184441, CC BY 4.0).

The analysis was fixed in advance in [toxicity-plan.md](toxicity-plan.md), committed before any hour was run. Every number below comes from [toxicity-results.md](toxicity-results.md) and [toxicity-results.json](toxicity-results.json), which `scripts/toxicity.py` writes from the committed per-hour sums.

The sample and inference are the cancel-first study's: 681 coin-hours (BTC, ETH, SOL; 10 days of December 2025), each reconciled and passing the queue-model check, with the wild cluster bootstrap-t (days as clusters, 9,999 draws). All 27 primary tests are Holm-adjusted together. Markouts are side-balanced bps of maker profit against the mid, before fees. Square brackets are 95% intervals.

**No wallet labels.** The splits use only trade fields the parser already reads: price, size, block time, maker side, taker oid, and whether the taker carries a `twap_id`. A **taker execution** is every trade of one taker oid in one block. Each maker fill takes three tags from its execution:
- whether it is a TWAP slice;
- its executed notional, in four buckets;
- how many distinct prices it traded at.

The size and level splits use non-TWAP fills only.

**Correction to the size calculation.** The published run converted each fill to dollars before summing. Rounding can put an execution exactly at $1,000, $10,000 or $100,000 into the next smaller bucket. New runs sum price ticks times lots before converting to dollars. The stored per-hour sums do not identify individual executions, so the effect on the size split across all 681 hours is unknown. The TWAP and level splits are independent of this calculation.

## Headline

**TWAP slices are the cheap flow.** Makers do better against TWAP slices than against other takers, at every coin and horizon (point estimates). The difference is significant after Holm for 5 of 9 tests:

| D = TWAP minus not TWAP | 1 s | 10 s | 60 s |
|---|---:|---:|---:|
| BTC | **+0.22** [+0.10, +0.33], p 0.035 | **+0.79** [+0.50, +1.08], p 0.003 | +1.20 [+0.22, +2.18], p 0.33 |
| ETH | +0.16 [-0.16, +0.47], p 1.0 | **+1.21** [+0.53, +1.89], p 0.003 | +0.71 [+0.00, +1.42], p 0.72 |
| SOL | **+0.72** [+0.49, +0.95], p 0.003 | **+1.41** [+1.05, +1.78], p 0.003 | +1.35 [+0.01, +2.68], p 0.72 |

p is Holm-adjusted over all 27 tests. 0.0027 is the smallest p this bootstrap can give for 27 tests. Pooled, a maker fill against a TWAP slice marks +0.44 bps at 10 s [+0.21, +0.67], against -0.53 [-0.78, -0.28] for the other 98% of maker notional. TWAP slices are small: 1.9% of maker notional [1.2, 2.5].

**Size and sweep depth: no detectable difference at this sample size.** None of the 18 size and level tests survives Holm. The closest are ETH at 1 s: large minus small +0.70 bps (p 0.059), and two or more prices minus one +0.70 (p 0.051). Their sign is the opposite of the usual intuition. At 1 s, in BTC and ETH, maker fills against $100k-plus and three-or-more-price executions mark *better* than fills against small or single-price ones, though the intervals overlap zero after adjustment. At 10 and 60 s the point estimates mostly turn negative (large and sweeping takers worse for makers), but none is significant. The smallest differences these tests could detect range from 0.16 to 1.5 bps (results file).

## Every bucket, pooled

| bucket | share of maker notional | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|
| all maker fills | 100% | -0.04 [-0.18, +0.09] | -0.51 [-0.76, -0.27] | -0.44 [-0.88, -0.00] |
| TWAP slice | 1.9% | +0.19 [+0.11, +0.26] | +0.44 [+0.21, +0.67] | +0.60 [-0.05, +1.26] |
| not TWAP | 98.1% | -0.05 [-0.19, +0.09] | -0.53 [-0.78, -0.28] | -0.46 [-0.93, -0.00] |
| under $1k | 1.0% | -0.40 [-0.48, -0.32] | -0.47 [-0.59, -0.35] | -0.48 [-0.81, -0.14] |
| $1k to $10k | 4.5% | -0.30 [-0.34, -0.27] | -0.46 [-0.58, -0.34] | -0.45 [-0.71, -0.19] |
| $10k to $100k | 18.3% | -0.45 [-0.50, -0.40] | -0.64 [-0.79, -0.50] | -0.58 [-0.88, -0.28] |
| $100k and over | 74.3% | +0.07 [-0.10, +0.24] | -0.51 [-0.79, -0.23] | -0.44 [-0.95, +0.08] |
| 1 price | 38.4% | -0.27 [-0.37, -0.17] | -0.45 [-0.68, -0.23] | -0.51 [-0.86, -0.16] |
| 2 prices | 5.0% | -0.23 [-0.30, -0.15] | -0.31 [-0.55, -0.06] | -0.22 [-0.74, +0.30] |
| 3 or more prices | 54.7% | +0.13 [-0.10, +0.36] | -0.61 [-0.91, -0.30] | -0.46 [-1.07, +0.16] |

Per coin tables, and the mid at block end, are in the results file. Shares are of maker notional. Size and price buckets are of non-TWAP fills, as shares of all maker notional.

Most maker notional trades against large, sweeping executions: three quarters against executions of $100k or more, and over half against executions that crossed three or more prices. Those fills look fine at 1 s and pay later. A sweeping taker takes deeper levels at prices further from the mid, and the 1 s mark includes the taker's own impact. The study does not separate impact from information (plan, limits).

## Deviations from the plan

1. **The sums are committed as one tarball,** `study/m17/m17_sums.tar.gz` (681 per-hour JSON files, deterministic tar), following `study/m9/m9_sums.tar.gz`. The plan said only that one script computes every number from committed per-hour sums.

Nothing else departs from the plan.

## Limits

- A multi-level taker moves the mid by removing levels, so part of its markout is its own impact. From the maker's side that is still the cost, but it is not separated from information.
- Executed notional depends on depth at the time: a large order into a thin book is a small execution. The size split is of executions, not intentions.
- One trader splitting an order across oids is not joined; the data used here cannot.
- Before fees and rebates, no market impact of anything simulated (nothing is simulated here), three coins, one month, before Hyperliquid's priority fees.

## Reproduce

```
mkdir m17 && tar -xzf study/m17/m17_sums.tar.gz -C m17
python3 scripts/toxicity.py m17 --hours docs/m9-hours.tsv --out docs/toxicity-results.json > docs/toxicity-results.md
```

From the data: `scripts/toxicity_run.sh <mirror dir> <out dir> 4`, then the command above on the output directory. Code: `src/toxicity.rs`, `examples/toxicity_sums.rs`, `scripts/toxicity_run.sh`, `scripts/toxicity.py`, `scripts/m9_pooled.py`.
