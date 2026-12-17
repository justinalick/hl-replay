# Fidelity analysis plan: held-out orders and the invisible queue

Committed before any hour outside the committed fixture has been run with this code. Anything done differently later is listed in the report (`docs/fidelity.md`) under "Deviations from the plan", with the reason. Nothing in this file is edited after the first sample hour is run. Corrections go in a dated addendum at the end.

Data: Albers, Cucuringu, Howison, Shestopaloff, Oxford L4 dataset, doi:10.5281/zenodo.18184441, CC BY 4.0. Only this dataset is used. No vendor data is read, run or published.

The maintainer approved this out of the frozen-studies order on 2026-12-17 ("Let's do all of it", in reply to a proposal that put the holdout calibration ahead of further features). It is the fidelity milestone that ROADMAP.md moved to v0.6, cut to the holdout and the invisible queue. The hftbacktest L2 queue-model comparison is not part of this plan.

## 1. Question

When the simulator says a resting order would have filled, how often was it right, and how much fill does it miss? The existing check (`sim::validate_queue_model`, "0 mismatches") puts a twin at the queue position of each order that traded, and the twin reads that order's own trades. That shows the queue model agrees with the data. It cannot show how well the simulator predicts an order it has not seen. This plan tests that.

## 2. Sample

- **Coin-hours:** BTC, ETH and SOL on the 10 M9 days (2025-12-02, 09, 11, 12, 14, 18, 21, 26, 30, 31). On each day, the 4 hours that pass for all three coins in `docs/m9-hours.tsv` (status `ok`) with the lowest SHA-256 of `hl-replay-fidelity-hours:YYYYMMDD:HH`. That gives 120 coin-hours:

  | Day | Hours (UTC) |
  |---|---|
  | 2025-12-02 | 06, 12, 19, 23 |
  | 2025-12-09 | 02, 06, 07, 09 |
  | 2025-12-11 | 05, 10, 15, 19 |
  | 2025-12-12 | 03, 09, 11, 19 |
  | 2025-12-14 | 02, 06, 10, 20 |
  | 2025-12-18 | 03, 05, 06, 10 |
  | 2025-12-21 | 01, 03, 09, 21 |
  | 2025-12-26 | 03, 05, 06, 09 |
  | 2025-12-30 | 02, 04, 12, 16 |
  | 2025-12-31 | 03, 06, 11, 19 |

  Each hour is the M9 window: from HH:00:00 for 3,590 s, extracted by `scripts/extract_oxford_fixture.py` from the M9 mirror, with the SHA-256 of each extract checked against `docs/m9-hours.tsv`.
- **Orders:** in each hour, `fidelity::candidates`: orders added inside the window as post-only (`Class::Maker`) or as an order that could take and came to rest (`Class::Taker`), added once, never resized, never removed by the matching engine or for an unknown reason, and still resting at the end of their add block. From those, 20,000 are drawn without replacement (`fidelity::sample`, seed = FNV-1a of `hl-replay-fidelity:<COIN>_<YYYYMMDD>_<HH>`), or all of them if fewer.
- **Set apart, and reported:** orders added and removed inside one block. A hypothetical action joins the last batch of its block, so no hypothetical order can stand in for them. The report gives their share of all maker fills in the sample hours, as a limit of the simulator, not as an error.
- **Every hour is reconciled** (`reconcile::replay_oxford`) before anything else runs. An hour that fails, or fails the restart check in section 5, is listed with its error and never dropped silently.

## 3. The prediction

For each sampled order, one simulator per hour (latency 1 block, cancels before takers, no impact, Hyperliquid order rules off because the twin copies a real order) gets a twin through the public API, `Simulator::submit_replacing`:

- Same side, price and size as the size the order rested with. Post-only orders get `Tif::Alo`, the others `Tif::Gtc`.
- Submitted after the block before the order's add, so it reaches the book in the order's own block. The simulator places it as it places any new order: a post-only twin after that batch's historical post-only adds, a GTC twin ahead of that batch's historical takers.
- The real order is hidden from its twin: never counted ahead of it, and none of its events (its fills and its removal) move or fill it. Every other order, including other sampled orders, is history as recorded. Twins never interact (no impact), so one simulator per hour equals one run per order.
- **Cutoff.** The twin's fills count while the real order lived: through the end of the real order's last block if it was filled, before its cancel block if it was canceled (cancels run before takers), to the end of the window if it was still resting.
- A twin that takes liquidity on arrival is excluded (the data has only the real order's resting part) and counted.

**Truth** is the size the real order traded by its end, removal by fill included, and the block of its first trade.

**Exact-place twin (decomposition).** The same order is also run as a `sim::Queue` at its exact place in the queue (`Queue::in_place_of`), with the order hidden, to split the error in two: placement (where the simulator puts a new order inside its block) and flow (fills that history shows only because the order was there: a taker that stopped at or inside the order leaves no trace behind it).

## 4. Outcomes

All per coin and pooled over coins, over the evaluated orders (sampled, not excluded). Notional = size × price in USD.

**Primary**

- **P1. Fill recall by notional:** sum of predicted filled notional / sum of real filled notional. 100% means the simulator recovers all real maker fills; below 100% means it under-predicts.

**Secondary**

- **S1. Order-level confusion:** among orders that traded, the share the twin also filled (recall); among orders that did not trade, the share the twin filled (false-fill rate); disagreement rate, which is the Brier score of a prediction that is 0 or 1.
- **S2. Reliability table:** orders bucketed by the USD notional resting ahead of the real order right after its add: 0, (0, 10k], (10k, 50k], (50k, 250k], (250k, 1M], over 1M. Per bucket: number of orders, real fill rate, predicted fill rate, and P1.
- **S3. Decomposition:** P1 for the exact-place twin. P1(exact) − P1(simulator) is the cost of placement; 100% − P1(exact) is the flow the data cannot show.
- **S4. Placement:** among orders resting at the end of their add block, the share where the twin's queue ahead equals the real order's, is larger, or is smaller, and the notional-weighted mean difference.
- **S5. Fill time:** among orders that the real order and the twin both filled, the share with the same first-fill block, and the median and 90th percentile of the twin's delay in blocks.
- **S6. By fate and time in force:** P1 and S1 for orders that were filled, canceled after a partial fill, and still resting; post-only and GTC.

Intervals: 95%, wild cluster bootstrap-t with days as clusters (10 clusters), the M9 method (`scripts/m9_pooled.py`, Webb weights, 9,999 draws, jackknife pseudo-values for ratio statistics, fixed numpy seed 20251217). No hypothesis test is planned for P1 and S1 to S6: they are estimates with intervals. A null result here means P1's interval contains 100%, and it would be reported as "no detectable under-prediction".

## 5. The invisible queue

An Oxford window seeds only the orders that some event in it touches. An order that was resting before the window and is never touched in it is not in the book.

- **Claim, tested before the run:** under price-time priority, such an order cannot make a resting hypothetical order fill, because history can show a trade behind or through it only if it traded first, which would touch it. So it changes the queue the simulator reports, not its maker fills. It can change what a hypothetical taker finds and whether post-only is rejected on the other side. `tests/invisible_queue.rs` checks the claim on random histories (512 cases) and fails when the consistency condition is removed.
- **Measurement:** for the sampled orders added in the second half of each hour, the run is repeated from the first block at or after HH:30 twice: from the true book there (it must reproduce the full run's answers for every such order, or the hour fails: the restart check), and from the book a window starting there would seed (`fidelity::drop_untouched`). Reported: per coin, the sum of queue ahead at add seen by the later window over that of the full window (the share of the queue a window misses when it starts 30 minutes later), and the number of orders whose predicted fills differ (0 under the claim; any difference is reported order by order).
- **What this cannot measure:** orders resting from before HH:00 that nothing in the hour touches are missing from both runs. The 30-minute figure is how fast the hidden share grows with window age, not its size at HH:00.

## 6. What is already seen

The code was developed on the committed fixture (BTC, 2025-12-01 00:00 UTC, 180 s), with the half-window at 90 s and all eligible orders. No sample hour has been run. Fixture results are not reported as findings.

## 7. Reporting

`docs/fidelity.md` with the numbers above, the per-hour outputs (`study/fidelity/*.json.gz`), the command that rebuilds the report from them (`scripts/fidelity.py`), and the run manifest. The README's first screen states P1 with its interval, S1's recall and false-fill rate, and the invisible-queue result, within the five-minute budget. Every limit above goes in the report: hidden orders only test orders that really came to rest; one-block orders are out of reach; behavior is held fixed, so how other traders would have reacted to an order is not tested.
