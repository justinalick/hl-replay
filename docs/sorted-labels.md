# The two in-block studies with corrected labels

**Result.** Correcting the in-block labels that [issue 30](https://github.com/justinalick/hyperghost/issues/30) reported wrong moves none of the four headline figures by more than 6% of the published interval's half-width. The post-only figure is no longer provisional. Two per-coin tests that sat near the 5% line change sides:

- **BTC, cancel-first gap at 60 s: no longer significant** after Holm correction (adjusted p 0.042, now 0.063). The gap goes from -0.504 to -0.495 bps.
- **SOL, post-only gap at 10 s: now significant** (adjusted p 0.053, now 0.038). The gap goes from +0.728 to +0.764 bps.

All other tests give the same answer at 5% as before.

| pooled, 681 coin-hours | published (0.4.0) | corrected labels | shift | shift / half-width | below half |
|---|---:|---:|---:|---:|---|
| Fills to canceled quotes, share of maker notional | 11.26% [10.06, 12.45] | 11.30% [10.10, 12.49] | +0.038 points | 0.032 | yes |
| Their markout gap at 1 s, bps | -0.49 [-0.63, -0.36] | -0.50 [-0.63, -0.36] | -0.0040 | 0.030 | yes |
| Fills to fresh post-only orders, share of traded size | 10.54% [9.33, 11.76] | 10.61% [9.39, 11.84] | +0.069 points | 0.057 | yes |
| Their markout gap at 1 s, bps | +0.55 [+0.39, +0.71] | +0.55 [+0.39, +0.71] | +0.0024 | 0.015 | yes |

Per coin, at every horizon, and what was relabeled: [sorted-labels-results.md](sorted-labels-results.md). The new figures replace the old ones in [cancel-first.md](cancel-first.md) and [priority-rules.md](priority-rules.md). The rule for judging them was fixed first, in [sorted-labels-plan.md](sorted-labels-plan.md).

## What was wrong

Both studies need to know in which part of a block's sort an event ran: post-only placements, then cancels, then takers. The Oxford files do not name the action behind an event, so the join guesses, and two guesses can be wrong. The cancel half of a modify is labeled a cancel but runs with the order the modify places. A post-only order sent in one action with a GTC or IOC order is labeled post-only but runs with the takers. On the two hours with the node's own actions, that is behind nearly every block that does not look sorted (DESIGN.md S9).

## The correction

Hyperliquid runs a block as one sorted pass. So a block whose labels are not sorted has a wrong label in it, and `relabel::one_run` changes the fewest labels that make it sorted. It needs no node data and no money: the alternative was to buy the node's actions, about $210 for all hours. Only labels change; no event moves, and every book is the same.

The hours hold 24,396,397 blocks, of which 42,774 (0.18%) were not one sorted run. All of them became one, by relabeling 56,718 events: 29,063 from cancel to post-only, 27,287 from post-only to taker, 368 from cancel to taker.

"Every block became one run" is close to automatic, because that is what the method does; only an event the exchange runs itself, sitting after a sorted one, could prevent it. It shows that the labels are consistent, not that they are right. The next section tests that.

## How good are the new labels

**Where the truth is known.** The node's own actions are held for two hours (BTC, 2025-12-01 00:00 and 01:00 UTC, outside the 681). All 75,519 blocks of those hours were matched to them, not only the ones that looked unsorted. Of 8,923,517 events, 8,761,869 have a node action:

| | wrong labels | share of matched events |
|---|---:|---:|
| Oxford join | 828 | 0.009% |
| after `one_run` | 63 | 0.0007% |

Of the 63, 55 sit in blocks that already looked sorted, which this method cannot see; 2 were not fixed and 6 were changed wrongly. The studies on those hours:

| hour, labels | cancel-first share | post-only share | cancel-first gap at 1 / 10 / 60 s, bps | post-only gap at 1 / 10 / 60 s, bps |
|---|---:|---:|---|---|
| 00, Oxford | 18.330% | 18.868% | -1.525 / -1.049 / -0.951 | -0.290 / -0.081 / +0.022 |
| 00, sort rule | 18.663% | 19.370% | -1.544 / -0.939 / -0.792 | -0.280 / +0.030 / +0.147 |
| 00, node actions | 18.663% | 19.362% | -1.544 / -0.939 / -0.792 | -0.280 / +0.020 / +0.142 |
| 01, Oxford | 17.031% | 18.115% | -0.687 / -1.424 / -2.145 | +0.419 / +0.680 / +1.324 |
| 01, sort rule | 17.045% | 18.164% | -0.690 / -1.425 / -2.138 | +0.424 / +0.693 / +1.297 |
| 01, node actions | 17.045% | 18.163% | -0.690 / -1.425 / -2.138 | +0.424 / +0.693 / +1.297 |

"Node actions" keeps Oxford's label for the events without one.

**The planned check on sorted blocks.** The plan asked for every 40th block that already looks sorted, and a rate of wrong labels below 0.1%. `scripts/m19_explain.py` reports 124 of 217,031 events, 0.057%, so it passes. That count is too high: the script gives an event it cannot match the category of the event before it, and counts the difference as a wrong label. Most of the 124 are such guesses. The table above replaces it, and counts matched events only.

**What is not known.**

- 43,421 cancels in the two hours, 1% of all cancels, have no node action behind them. At most 1,170 of them could be the first half of a modify. Relabeling all 1,170 is too harsh, because it breaks the sort in hundreds of blocks. It gives 18.60% and 16.89% for cancel-first and 18.84% and 17.72% for post-only, up to 0.5 points lower, and moves no gap by more than 0.09 bps.
- The truth is known for two BTC hours only. ETH, SOL and the sample days are corrected by the same rule, but no node actions were read for them.

## How it was run

The same 681 coin-hours, from the same Oxford files, with `scripts/sorted_labels_run.py` at commit 889e24e. An hour was used only if its three extracts had the SHA-256 values in [m9-hours.tsv](m9-hours.tsv). The BTC hours were run twice, on two machines with different extraction programs, and gave the same files byte for byte. Without `--one-run` the same programs give the published sums. `scripts/m9_pooled.py` and `scripts/priority_rules.py` are unchanged, with the draws and seeds of 0.4.0.

The sums in the repository are from a second run of all 681 hours on 2026-12-28, at commit 20988cf, after [a fix](#a-fix-after-the-run).

Reproduce the pooled figures from the committed sums, in about ten seconds:

```text
scripts/m9_reproduce.sh sorted /tmp/sorted
```

## A fix after the run

Found in an audit on 2026-12-28. The sort rule labels a post-only order that ran with the takers a taker. The study then read it as a taker's order that came to rest, and let a canceled quote it crossed trade with it. Hyperliquid would have rejected that order: a post-only order never takes. `relabel::one_run_listing` now lists those orders and `study::priority_rules_relabeled` keeps them from taking; `study_sums --one-run` and `priority_sums --one-run` use both.

**All 681 hours were run again with the fix on 2026-12-28. No figure of the 681 hours on this page changes, and one row of the priority-rule tables changes in its last digit.** The same Oxford files, with `scripts/sorted_labels_run.py` at commit 20988cf, and every hour's three extracts held to the SHA-256 values in [m9-hours.tsv](m9-hours.tsv) as before.

- **Cancel-first: 12 wrong fills, worth $2,757.** A canceled quote fills from three sources: trades that printed (10.36% of maker notional), unfilled IOC orders (0.84%) and orders that came to rest (0.10%). The wrong fills were of the third kind, which goes from 3,190 fills and $43,789,442 to 3,178 fills and $43,786,684. Part of the size they had used now fills from the other two, $144 more from prints and $872 more from IOC orders. So canceled quotes get $1,741 less, of $4.88 bn, and the share stays 11.30% [10.10, 12.49]: it is 0.000004 points lower. 672 of the 681 hours give the same sums byte for byte. [m9-results-sorted.md](m9-results-sorted.md) and [sorted-labels-results.md](sorted-labels-results.md) are the same in every digit they print, and no value in [m9-results-sorted.json](m9-results-sorted.json) moves by more than 0.03% of itself.
- **Priority rules: 12, 20, 31 and 80 fills fewer** to canceled quotes with windows of 1, 2, 4 and 8 blocks, of 973,344 to 3,767,260. 50 of the 681 hours change. One row of [priority-rules-results-sorted.md](priority-rules-results-sorted.md) changes, SOL with windows of eight blocks: the cancel arm's share goes from +73.717% [+65.104, +82.330] to +73.716% [+65.104, +82.329], and the interval of its 1 s gap from [-3.064, -2.112] to [-3.065, -2.112].
- **The post-only figures, and the fills that really happened, are the same in every hour** of both studies. They do not read these fills.
- **The fix alone makes the difference.** The 50 hours that change were also run with the code just before the fix (commit bd79f61) and with the fix's own commit (3800a82). The first gives the first run's sums and the second the second run's, byte for byte, in both studies. The other 631 hours are the same in the two runs.
- **On the two hours with the node's actions, no row that was run again changes.** They are outside the 681, and were run with the code before the fix and after it. With Oxford's labels and with the sort rule's, the rows of the table under [How good are the new labels](#how-good-are-the-new-labels) come out as printed both times, and the sort rule's sums behind them are the same byte for byte. Its rows with the node's own labels, and the figures for the 1,170 cancels below it, are from before the fix and were not run again: their label files were not kept. With the labels kept from 2026-12-14, which cover the 599 blocks that are not one sorted run, the fix changes nothing; those give the node-action rows but for three post-only figures in the last digit (19.363% for 19.362%, +0.141 for +0.142, 18.164% for 18.163%). With windows of eight blocks and the sort rule's labels, the fix takes one fill of 67,592 from canceled quotes in hour 00; no figure for these hours uses such windows.

Before the rerun this section gave a bound in its place: the share could only be lower, by at most 0.10 points, which is the whole third source. The 12 fills are 0.4% of that source's 3,190.

`study/m9/m9_sums_sorted.tar.gz` and `study/m16/m16_sums_sorted.tar.gz` now hold the second run. The first run's files for the hours that changed are kept beside them, in `m9_sums_sorted_before_fix.tar.gz` (9 hours) and `m16_sums_sorted_before_fix.tar.gz` (50 hours); put over the second run's, they give the first run back, file for file the two archives at tag v0.15.0. `python/tests/test_sorted_labels_rerun.py` holds this section's figures for the 681 hours to the two sets.

## What still uses the old labels

The replay, the simulator, the Python package and the other studies take the labels as the join gives them. For them a wrong label matters less: it can only change where, inside one block, a hypothetical order acts. `relabel::one_run` is public in the Rust crate for anyone who wants the corrected ones. With the in-block studies, use `relabel::one_run_listing` and `study::priority_rules_relabeled` ([why](#a-fix-after-the-run)).

Data: Albers, Cucuringu, Howison, Shestopaloff, Oxford L4 dataset, [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441), CC BY 4.0. The sums are derived from it.
