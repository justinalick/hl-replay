# M15 analysis plan: latency in blocks, measured then priced

Committed before any hour has been run for this study. Anything done differently later is listed in the report under "Deviations from the plan", with the reason. Nothing in this file is edited after the first hour is run; corrections go in a dated addendum at the end.

Data: Albers, Cucuringu, Howison, Shestopaloff, Oxford L4 dataset, doi:10.5281/zenodo.18184441, CC BY 4.0. Sample: the 681 coin-hours of M9 (`docs/m9-hours.tsv`, status `ok`), each reconciled and passing `sim::validate_queue_model` before anything runs, as in M9 and M14.

The block is the unit of time (DESIGN.md D3). Blocks here are the blocks that touch the coin; one is at least one chain block (about 1.2 on average for BTC, DESIGN.md D3).

## Part 1. Measured: how fast the book reacts to a sweep

**Sweep.** A block in which fills (removals with reason `Fill`) empty every order of at least one price level on side S that rested at the start of the block. The **swept prices** are those levels.

**Reaction.** The first later block holding an owner action on side S at a swept price or at the best price of side S after the sweep block: an owner cancel (`RemoveReason::Cancel`) or a post-only add. The **reaction delay** is that block's index minus the sweep block's: 1 means the next block that touches the coin. A sweep with no reaction within 50 blocks, or before the hour's data ends, counts as "over 50".

**Placebo.** The same statistic from the blocks with no fill on side S, with the best level of side S at the block's end standing in for the swept prices. A reaction that is only background activity shows up in the placebo too, so the report sets the two distributions side by side.

**Outcomes, per coin:** the distribution of the delay (1, 2, 3, 4, 5, 6 to 10, 11 to 50, over 50), for sweeps and for the placebo; P(delay = 1) for each and their difference; the median delay in blocks and in milliseconds.

The data has no account of who reacts, so this measures how fast the book's makers as a whole act after a sweep, not any one maker's latency.

## Part 2. Priced: what each extra block costs a fixed quoter

**The quoter** (parameters fixed here, before any run). It runs through the M12 runner (`strategy::Runner`) with latency `1 + k` blocks, k = 0 to 5 extra blocks, and acts after every block:

- **Size:** Q lots per side, Q = the lot count nearest to $1,000 at the first mid of the hour, at least 1.
- **Inventory:** I = position divided by Q, rounded toward zero.
- **Target price, bid:** none if I >= 3; the second-best bid level if I is 1 or 2 (the best if there is no second level); the best bid otherwise. The ask mirrors it with -I.
- **Actions, per side:** with no target, cancel its order. With no order, submit a post-only order of Q at the target. With an order resting at another price, modify it to the target. A pending order (submitted, not yet live) is left alone. A rejected or filled order is replaced the next block.

**Outcomes, per coin-hour and k:** number of fills, maker notional, gross profit (cash plus the final position at the last mid), net profit at an illustrative maker fee of 1.5 bps, and the side-balanced 1 s markout of the quoter's fills in bps (each fill marked to the mid after the first block at or past 1 s later, the M9 rule; a ratio of sums over fills, as in M9).

**Primary outcome, M(c, k):** the 1 s markout of the quoter's fills at k extra blocks minus that at k = 0, for coin c and k = 1 to 5: 15 tests.

**Secondary outcomes:** gross and net profit per coin-hour, and maker notional, at each k and as differences from k = 0; the same pooled over coins.

**What this is.** A bound: the quoter's orders have no market impact (DESIGN.md section 7), so other traders never react to it, and its fills come only from flow that happened. It prices latency for one fixed rule, not for market making in general.

## Inference (both parts)

As M9 and M14: the hour is the unit, days are the clusters (10 per coin), a wild cluster bootstrap-t with Webb's six-point weights and the null imposed on delete-one-day pseudo-values, 9,999 draws, 95% two-sided intervals for every number in the headline. The 15 primary tests are Holm-adjusted at family-wise alpha = 0.05; Part 1 has intervals but no tests. A null result is reported as no detectable difference at this sample size, with each interval and the smallest detectable difference (2.8 standard errors). Expected direction for Part 2: M(c, k) < 0, which does not change the two-sided tests.

## Report

`docs/latency.md`: both parts with intervals, the quoter's parameters, deviations from the plan, the bound caveat, and reproduction. Sums are committed; one script recomputes every number from them.
