# Plan: the held-out fill test on ten days of public July 2026 data

Committed on 2026-12-27, before the test was run on any of the 40 sample hours. Nothing above the addendum line is edited after the first sample hour is run. Anything done differently is listed with its reason in the report.

## Question

How much of the real maker fill notional does the simulator recover under the 2026 rules, and **how much does that move from day to day and from coin to coin?** The node result (60.5%, [fidelity-node.md](fidelity-node.md)) is one evening of three coins. The Oxford result (61.2%, [fidelity.md](fidelity.md)) has ten days, but from before priority fees.

## Data

Zhai, Daojing (2026), *Hyperliquid Level-4 Order Flow Data, July 2026: Ten Perpetual Markets*, [doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234), CC BY 4.0. Anyone can download it, so anyone can repeat this test. It was recorded by someone else's node, has order statuses, and has no full-book checkpoints: each hour is checked against its own statuses and trades, as the Oxford hours are.

- **Days:** 2026-07-22 to 2026-07-31. Adds that paid for a place in the queue (`insertBefore`) are in the data from 2026-07-21 on, so these are the days that lie wholly under today's rules.
- **Hours:** on each day, the 4 hours with the lowest SHA-256 of `hl-replay-july-hours:YYYYMMDD:HH`, out of the hours that qualify. Left out before drawing:
  - hours that the dataset's `census.json` lists as missing or truncated;
  - the partial hours beside a gap in the recording (07-28 06h, 07-29 04h, 07-31 06h);
  - four hours used while the reader and this test were written (07-22 13h, 07-25 07h, 07-25 14h, 07-30 04h).

| Day | Hours (UTC) |
|---|---|
| 07-22 | 02, 03, 15, 20 |
| 07-23 | 04, 13, 14, 18 |
| 07-24 | 00, 03, 22, 23 |
| 07-25 | 02, 03, 12, 18 |
| 07-26 | 01, 17, 18, 21 |
| 07-27 | 02, 05, 07, 08 |
| 07-28 | 00, 01, 03, 04 |
| 07-29 | 10, 11, 22, 23 |
| 07-30 | 06, 11, 14, 16 |
| 07-31 | 00, 01, 03, 04 |

- **Coins:** all ten in the dataset. BTC, ETH and SOL together are the primary sample, as in both earlier tests. HYPE, ZEC, LIT, WLD, XRP, NEAR and PUMP are secondary. That makes 400 coin-hours.
- **Orders:** every eligible order of each hour (`fidelity::candidates_with`), not a sample.
- **Failures:** a coin-hour that does not reconcile is reported with its error and not replaced. A time jump of 10 s or more counts as a hole in the data and fails the hour, unless at most 20 block numbers lie inside it: then the chain itself stood still, and nothing is missing.

## Method

The test itself is unchanged: hide a real resting order, submit a twin through the public API into the order's own block, compare fills until the real order was filled or canceled. Second run: every same-level add in the 400 ms window goes ahead of the twin. `examples/holdout_node.rs --hour`, run by `scripts/fidelity_july.py`, at the commit that adds this plan. On the Oxford fixture this mode gives the same rows as `examples/holdout_sums.rs` for all 75,452 orders.

Differences from the node test, known now:

1. **Paid takers are not marked** in this data, so a GTC twin is never put behind them. This can only make a GTC twin early. Post-only twins are not touched by it.
2. **The starting book holds only the orders that something in the hour touches.** That does not change the fills of a resting twin ([fidelity.md](fidelity.md), "invisible queue").
3. **A paid order placed just before the hour** can start in the wrong place. The reader corrects one only when a trade shows it.

## What is reported

1. **Primary:** fill recall by notional, BTC, ETH and SOL together, all ten days, with a 95% interval that has **days as clusters** (wild cluster bootstrap-t, `scripts/m9_pooled.py`, 9,999 draws, seed 20260722).
2. The same number for each of the ten days, and the lowest and highest.
3. Each coin, and the seven other perps together.
4. For all of these: exact-place recall, the pessimistic window, order recall, false fills. Post-only and GTC apart. The share of maker fills that paid a priority fee, which this test still cannot hold out.
5. How many coin-hours failed, and why.

## Rules fixed now

- **This becomes the 2026 headline whichever way it goes**, because it is the only 2026 sample with an interval over days, and the only one a reader can rebuild. The node numbers stay beside it.
- If the day-clustered interval is wider than the published one, the wider one is what the README shows.
- **Per-coin numbers** with under 1,000 traded orders or an interval wider than 20 points are marked as too thin to rely on.
- **Any false fill** is looked into order by order before anything is published.
- More hours are not added after the result is seen. A larger sample would be a new plan.

## What was already seen

Fill results on some of the four development hours, while the scripts were tested. They are not in the sample and are not reported as findings. On the 40 sample hours: nothing but the event counts in `census.json`.

## Addendum

**2026-12-27, during the run, before any fill result was looked at.** Four causes of failed coin-hours turned up. All four are faults of the script or the reader, not holes in the data. The coin-hours that failed for these reasons are run again after the fix. No coin-hour that passed is run again or changed.

1. **The script** took times since midnight, so every hour-00 file, whose first block can carry the previous day's date, failed as "block follows block". It now uses the full date.
2. **The script** passed the 10 s limit on to each coin. A quiet coin (PUMP) can go 10 s without a book change while the chain runs on. Holes are now looked for only in the block numbers of all ten coins together.
3. **The reader** ordered two resting take-profit orders that triggered in the same millisecond by order id, and a trade showed the other order. The data does not record more than the millisecond. The reader now lets that trade settle it (`move_seeds_ahead` in `src/oxford/join.rs`, e1fae0a). It acts only where the hour would otherwise fail.
4. **The reader** refused trades that never touch the book, such as a transfer between vaults ("Net Child Vaults"), because they have no order status. One hour of LIT has them. They are now left out, as in the node reader (c59dfac).

The report gives the primary number both ways: with these coin-hours, and with only those that passed at first.

Two kinds of failure are real and stay failed: 2026-07-30 14h, where 6,400 blocks (461 s) are missing from the recording, for all ten coins; and two hours of PUMP, where the dataset stores sizes above 536,870,911 as `0xFFFFFFFF`, so they are lost.

The dataset's title is wrong above. It is *Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset*; the DOI is right.

**2026-12-27, after the results were read.** All 40 hours were run a second time, including the coin-hours that had passed, because the simulator's 400 ms post-only window is now counted between block times cut to whole milliseconds. The report uses the second run. No rate differs from the first by more than 0.1 point.
