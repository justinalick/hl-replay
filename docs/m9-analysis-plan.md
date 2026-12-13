# M9 analysis plan: the cancel-first study at scale

Committed before any hour outside 2025-12-01 00:00 to 02:00 UTC has been extracted or run. Anything done differently later is listed in the report under "Deviations from the plan", with the reason. Nothing in this file is edited after the first new hour is run; corrections go in a dated addendum at the end.

Data: Albers, Cucuringu, Howison, Shestopaloff, Oxford L4 dataset, doi:10.5281/zenodo.18184441, CC BY 4.0. The dataset README states that book diffs and order statuses cover December 2025 with no gaps, and that trades for December 2025 have no missing hours.

## 1. Question

How much traded size, and at what markout to the maker, would Hyperliquid's in-block sort have let through if every taker ran before the cancels in its block? The counterfactual is **takers before cancels**, as in 0.1.2: an upper bound on what the rule keeps from trading, never what the rule is "worth" (DESIGN.md D6). The data does not record arrival order, so no other counterfactual is estimated.

## 2. Sample

- **Coins:** BTC, ETH and SOL, the three coins with book diffs and order statuses.
- **Days:** 10 of the 31 days of December 2025, chosen by ranking each date `YYYYMMDD` by the SHA-256 of the string `hl-replay-m9-sample:YYYYMMDD` and taking the 10 lowest. This gives 2025-12-02, 09, 11, 12, 14, 18, 21, 26, 30 and 31. December 1, which holds the two hours already studied, is not drawn, so the sample is entirely out of sample.
- **Hours:** all 24 hours of every chosen day, for every coin: 720 coin-hours. Each hour runs from HH:00:00 for 3,590 s, the window the existing extraction uses so that the status member of the next hour is never needed.
- **Exclusions:** none planned. An hour that fails reconciliation (the 28 checks of DESIGN.md section 6) or `sim::validate_queue_model` blocks the milestone until the cause is found and fixed or documented. It is never dropped silently. If an hour still cannot be used after that, it is listed by name in the report with its cause, and every result is given with and without it.

## 3. Arms

Both are joint arms (every counted cancel in a batch moves at once, and each trade is shared among twins in price-time priority), as defined in `docs/cancel-first.md`, Method step 5.

- **Primary: joint plus unfilled IOCs.** Taker flow is the trades that printed, the taker orders that came to rest, and IOC orders that ended with status `iocCancelRejected` (statusId 4) having filled nothing. Each of those is replayed as a taker at its own block, after the cancels it ran behind, with its own price and size. 0.1.2 left these out; the audit put them near 220 BTC in the first 0.1.2 hour. Takers before cancels means all takers, so they belong in the counterfactual.
- **Secondary: joint without unfilled IOCs**, the 0.1.2 arm, reported so that the new numbers can be compared with the old ones.
- **Comparison: the maker fills that happened**, marked the same way.

Before the sample is run, the unfilled-IOC model is tested on the fixture. It must reproduce the 0.1.2 numbers exactly when the IOCs are switched off, and every IOC it adds must be traceable to a record in the status file.

## 4. Outcomes and estimators

For coin `c`, arm `a`, side `s` and horizon `h`, with fills marked as in `docs/cancel-first.md`, Method step 6:

`bps(c, a, s, h) = 1e4 * sum(size * signed(mid_h - px)) / sum(size * px)`, summed over every fill in every sample hour of that coin (a ratio of sums, so busy hours weigh more, as they should). The side-balanced value is the mean of the bid and the ask figures.

- **Primary outcome, D(c, h):** side-balanced bps of the primary arm minus that of the fills that happened, at h = 1 s, 10 s and 60 s. That is 3 coins × 3 horizons = 9 tests.
- **Secondary outcomes:**
  - D at the end of the block.
  - D for the secondary arm.
  - The volume share `S(c)` = size added by the primary arm / size that traded, and the same for the secondary arm.
  - Profit in dollars before fees.
  - All of these pooled across the three coins, with each fill weighted by its notional.

## 5. Inference

- **Unit and clusters:** the hour is the unit of the data, and days are the clusters, so 10 clusters per coin. Hours in a day share a market regime, so they are not independent.
- **Method:** chosen in advance by simulation (section 6), from three candidates:
  - **(a)** a delete-one-day jackknife with Student's t at 9 degrees of freedom, the 0.1.2 method with days in place of 5-minute spans;
  - **(b)** a percentile bootstrap that resamples days, with 9,999 draws;
  - **(c)** a wild cluster bootstrap-t with Webb's six-point weights and the null imposed, with 9,999 draws.
- **Intervals:** 95%, two-sided, for every number in the headline.
- **Tests:** H0: D(c, h) = 0 against a two-sided alternative, for each of the 9 primary outcomes. p-values come from the chosen method and are Holm-adjusted across the 9 at family-wise α = 0.05. Secondary outcomes get intervals but no tests.
- **Null result:** if no Holm-adjusted p-value is below 0.05, the report says that there is no detectable difference at this sample size. It does not say "no effect". It gives each interval and the smallest difference the test could have detected (2.8 standard errors, for 80% power at α = 0.05).
- **Expected direction:** both 0.1.2 hours had D < 0 at every horizon. That is written here and does not change the tests, which stay two-sided.

## 6. Coverage check of the interval method

Before any real result is computed, each candidate method is run on simulated data with 10 clusters of 24 hours.

Simulated hours are built by resampling the 120 per-minute sums of the two 0.1.2 hours (`Report::minutes`), which keeps their heavy tail, including the minute that carried 43% of an hour's 1 s profit. A day effect shared by the hours of a day is added, with three settings: it explains 0%, 30% or 60% of the variance between hours. The true D of each design is computed from 10^6 simulated days. Each design runs 20,000 replications, which gives a Monte Carlo standard error of about 0.15 percentage points on coverage.

**Decision rule.** Use the method whose coverage is at least 94.0% in all three designs, and if more than one qualifies, the one with the shortest median interval. If none qualifies, use the one with the highest worst-case coverage, and print its measured coverage beside every interval in the report.

The simulation code and its output are committed before the real run.

## 7. Concentration and robustness

All of these are reported. None of them replaces the primary result.

- **Top-minute share:** for each hour, the share of the 1 s profit on the fills that happened that comes from its single largest minute by absolute value. The report gives the median, the 90th percentile and the maximum across hours.
- **Without the top minutes:** the primary outcomes are recomputed after dropping, from each hour, the minute with the largest absolute 1 s profit on the fills that happened, and again after dropping the top 1% of all minutes in the sample.
- **Leave one day out:** the range of each primary outcome, which comes for free from the jackknife.
- **Per day:** the per-day values of S and D at 1 s for each coin, shown in a table, so a reader can see whether one day drives the result.

## 8. What the report contains

`docs/cancel-first.md` is rewritten:
- **Headline:** pooled and per-coin results, each with an interval.
- **Concentration:** the section 7 tables.
- **Coverage:** the section 6 results.
- **Deviations from the plan:** anything done differently from this file, and why.
- **Seen data:** the two 0.1.2 hours, kept as a separate, clearly marked block.

The README headline quotes an interval, not a point estimate.

## 9. Reproduction

One command rebuilds the study from Zenodo:
- **Inputs:** the list of the 720 coin-hours and the expected SHA-256 of each extract, committed with the code. The extracts themselves are not committed.
- **Outputs:** the hour-level and minute-level sums for each arm, side and horizon. Every number in the report is computed from those sums, which are small enough to commit.

## 10. Practical constraint, recorded for the record

From the cloud container, Zenodo serves one connection at about 1.8 MB/s, and parallel range requests fail with 500 and 504 errors. The order status archives are xz streams, so reaching 2025-12-31 means reading each coin's whole archive: 19, 12 and 6.3 GB. With about 16 GB of book diffs for the 10 days and the trade files, the extraction is roughly 9 hours of download. It runs on a long-lived machine, one streaming pass per archive that keeps all sampled hours. This affects when the results arrive, not what is measured.
