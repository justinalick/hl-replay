# M16 analysis plan: what each in-block priority rule is worth

Committed before any hour has been run for this study. Anything done differently later is listed in the report under "Deviations from the plan", with the reason. Nothing in this file is edited after the first hour is run; corrections go in a dated addendum at the end.

Data: Albers, Cucuringu, Howison, Shestopaloff, Oxford L4 dataset, doi:10.5281/zenodo.18184441, CC BY 4.0. Sample: the 681 coin-hours of M9 (`docs/m9-hours.tsv`, status `ok`), each reconciled and passing `sim::validate_queue_model` first. Inference: M9's (wild cluster bootstrap-t, Webb weights, null imposed, delete-one-day pseudo-values, days as clusters, 9,999 draws), Holm across each family of tests, two-sided, nulls reported as "no detectable difference at this sample size" with the smallest detectable difference.

Hyperliquid sorts each batch: post-only placements, then cancels, then takers (DESIGN.md S2, S3). M9 measured the cancel rule. This study measures the other one, and how both scale with the length of a batch.

## Arm 1: takers before post-only placements

**Measure.** Fills that happened to orders placed by a post-only add earlier in the same batch (`study::Report::post_only`). A modify that places a post-only order counts, as S2 sorts it. Under the counterfactual "takers before post-only placements", none of those fills reaches those orders, since the takers have run before the orders exist. So the measure is what the rule hands to fresh post-only orders. It is an upper bound on what they lose without it: some of that flow might have reached them later anyway. Where the flow would go instead (deeper in the book, or to orders behind) is not estimated.

**Outcomes per coin c:** the share `S_po(c)` of traded size that these fills are (interval, no test); and the primary outcome **D_po(c, h)** = side-balanced markout of these fills minus that of all maker fills that happened, at h = 1, 10 and 60 s (M9's markout rule): 9 tests, Holm-adjusted. Positive D_po means the rule hands fresh post-only orders better-than-average fills.

## Arm 2: block length (sensitivity)

**Construction.** Every n consecutive blocks that touch the coin are treated as one batch, n = 2, 4 and 8 (`study::priority_rules` with `window = n`). For the cancel rule, a twin of each counted cancel (M9's definition) stays through every taker of the rest of its window, with M9's joint allocation and unfilled IOCs. For the post-only rule, the measure counts fills of orders placed post-only earlier in the same window. History is not reordered.

**Outcomes per coin and n:** the cancel arm's share of traded size and its 1 s gap (as M9's primary arm), and `S_po` and `D_po` at 1 s, each with an interval and as a ratio to n = 1. No tests.

**What this is.** A sensitivity, not a forecast of a chain with longer blocks. In a real merged batch, cancels and post-only orders of a later block would also run ahead of the takers of an earlier block, which history cannot show, so both arms count less than a merged batch would give: each figure is a lower bound for its n. Budish, Cramton and Shim ("The High-Frequency Trading Arms Race: Frequent Batch Auctions as a Market Design Response", Quarterly Journal of Economics 130(4), 2015) argue for batching orders in discrete time; this arm only shows how the two in-batch rules scale with batch length on this data.

## Report

`docs/priority-rules.md`, or a section linked from `docs/cancel-first.md`: both arms with intervals, the Holm-adjusted tests of arm 1, deviations, caveats and reproduction. Per-hour sums are committed and one script computes every number from them.
