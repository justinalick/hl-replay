# M14 analysis plan: what a place in the queue is worth

Committed before any hour has been run for this study. Anything done differently later is listed in the report under "Deviations from the plan", with the reason. Nothing in this file is edited after the first hour is run; corrections go in a dated addendum at the end.

Data: Albers, Cucuringu, Howison, Shestopaloff, Oxford L4 dataset, doi:10.5281/zenodo.18184441, CC BY 4.0.

Theory: Moallemi and Yuan, "A Model for Queue Position Valuation in a Limit Order Book", Columbia Business School Research Paper 17-70, 2017, doi:10.2139/ssrn.2996221. Their model says an order near the front of its queue is worth more than one at the back, because it earns the spread on more fills and bears less adverse selection on the fills it gets. This study measures that on Hyperliquid's book. It makes no claim to be the first to do so; no source on that has been checked.

## 1. Question

For an order resting at the best price, how do its chance of a fill and the value of holding it depend on its place in the queue?

## 2. Sample

- **Hours:** the 681 coin-hours of the M9 study (BTC, ETH and SOL; 10 hash-drawn days of December 2025; `docs/m9-hours.tsv`, rows with status `ok`). The 39 coin-hours M9 could not use are not used here either. The extracts must match the SHA-256 that file records.
- **Instants:** in each hour, every 10 s from 0 s to 3,520 s after the hour's start: 353 instants. The last one's 60 s horizon ends at 3,580 s, inside the 3,590 s window, so every instant has every horizon.
- **The book at an instant** is the book after the first block whose time is at or past the instant.
- **Queue positions:** at each instant, on each side, the level at the best price (the best level with size). For every historical order resting there with size above zero, one **twin**: a hypothetical order of one lot placed directly in front of it (`sim::Queue::in_place_of`). One more twin joins the back of the level (`Queue::join_back`), the place a new order gets. A level of n orders gives n + 1 twins.
- **Checks:** each hour is reconciled (DESIGN.md section 6) and passes `sim::validate_queue_model` before any twin runs, as in M9. A failure blocks the milestone until it is explained; it is never dropped silently.

## 3. How early cancels are handled

A twin is never canceled and never modified. It is held from its instant to the horizon and fills only by the queue model of DESIGN.md section 7, which `tests/sim_fixture.rs`, M9's 6.67 M trades and the M13 spec check. So the real order's later cancel, which is a choice its owner made on information, does not remove the twin from the sample. What the study measures is the value of **holding** a place, not the value of a place under any particular cancel policy.

Two selections remain and are stated, not removed:

- The sample is the queue as it stands at the instant: orders that have survived until then. That is the set a maker deciding whether to keep a place faces.
- Place in the queue goes with other state. A place at the front is usually older, and the level has held the touch longer. The study reports what a place is worth given the book at that instant, an association; it does not separate place from the state that comes with it. Section 7 reports the result within bands of level depth to show how much depth explains.

A twin is one lot, has no market impact (DESIGN.md section 7), and does not see the other twins.

## 4. Measures and outcomes

- **Place:** `share = ahead / total`, where `ahead` is the historical size in front of the twin and `total` the size of its level at the instant. 0 is the front. Six bands: five for the historical places, [0, 0.2), [0.2, 0.4), [0.4, 0.6), [0.6, 0.8), [0.8, 1), and the back twin on its own (share 1). The **front** band is the first: it always holds the twin with nothing ahead. The **back** band is the back twin, the place every new order gets.
- **Weights:** each instant and side weighs 1 in every band it has, shared equally among that band's twins. A deep queue adds twins, not weight, so the front and back bands compare the same instants. (Weighting each twin equally would let instants with deep queues dominate the historical bands, but not the back band, which has one twin per instant.)
- **Horizons:** H = 1 s, 10 s and 60 s after the instant.
- **Fill:** `F = 1` if the twin has filled by the instant plus H, else 0.
- **Value:** `V = F * 1e4 * signed(mid_H - px) / px` in bps, where `px` is the twin's price, `signed` is + for a bid and - for an ask, and `mid_H` is the mid after the first block at or past the instant plus H (the M9 rule). An unfilled twin has V = 0. V is what holding the place for H earned against the mid, before fees.
- **Per band, side and coin:** `P(fill) = sum w F / sum w`, `value = sum w V / sum w` (bps per place held), and `markout given a fill = sum w V / sum w F`, with `w` the weight above. Ratios of sums over every twin of the band in the sample. Side-balanced figures are the mean of the bid and the ask figure.
- **Primary outcome, D(c, H):** side-balanced value of the front band minus that of the back band, for coin c and horizon H. 3 coins x 3 horizons = 9 tests.
- **Secondary outcomes** (intervals, no tests): P(fill) and markout given a fill per band; value per band; all of these pooled across coins with each twin weighted equally; value by band of `ahead` in dollars ([0, 10 k), [10 k, 100 k), [100 k, 1 M), 1 M and over), each twin weighing 1.
- **Fees** are left out, as in M9. A maker rate r changes a band's value by about `-r * 1e4 * P(fill)` bps, which the report shows for one stated rate.

## 5. Inference

- **Unit and clusters:** the hour is the unit; days are the clusters (10 per coin), as in M9.
- **Method:** M9's, chosen there by simulation: a wild cluster bootstrap-t with Webb's six-point weights and the null imposed, on the delete-one-day pseudo-values of each statistic, 9,999 draws (`scripts/m9_pooled.py`, `wild_t`).
- **Coverage check:** before the sample is run, the method is checked on this study's statistics the way M9 checked it on its own: simulated days built by resampling the per-minute sums of the two 2025-12-01 hours (00:00 and 01:00 UTC, outside the sample), with a day effect explaining 0%, 30% or 60% of the variance between hours, 20,000 replications per design. If coverage of D falls below 94.0% in any design, every interval in the report prints the measured coverage beside it.
- **Tests:** H0: D(c, H) = 0, two-sided, for each of the 9. p-values are Holm-adjusted across the 9 at family-wise alpha = 0.05.
- **Null result:** if no adjusted p-value is below 0.05, the report says there is no detectable difference at this sample size, not that there is no effect, and gives each interval and the smallest difference the test could detect (2.8 standard errors, for 80% power at alpha = 0.05).
- **Expected direction:** Moallemi and Yuan's model predicts D > 0. That does not change the tests, which stay two-sided.

## 6. Anomalies

Every twin's queue anomalies (a trade behind it while size was ahead, with no match-time cancel to explain it, DESIGN.md section 7) are counted and reported. Above zero in any hour, the cause is found before results are reported.

## 7. Robustness

Reported; none replaces the primary result.

- **Depth bands:** D(c, H) within terciles of level size at the instant (terciles per coin over the sample).
- **Leave one day out:** the range of each primary outcome, from the jackknife.
- **Per day:** D(c, 10 s) per day, in a table.
- **Historical back:** D with the front band against the [0.8, 1) band of historical places in place of the back twin, which is a place no historical order held.

## 8. Report

`docs/queue-value.md`: the headline (D per coin and horizon with intervals and Holm p-values), the band tables (P(fill), value, markout given a fill), the coverage check, the section 6 and 7 results, deviations from the plan, and how to reproduce. The README quotes the headline with its interval.

## 9. Reproduction

`examples/queue_value_sums` writes one hour's per-minute sums as JSON; `scripts/queue_value_run.sh` runs it over the sample from the M9 mirror; `scripts/queue_value_pooled.py` computes every number in the report from the sums, which are committed.
