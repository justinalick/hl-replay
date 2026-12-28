# Fidelity on public 2026 data: ten days, ten coins

**Answer.** On 39 hours from ten days (2026-07-22 to 07-31; four a day were drawn and one failed its checks for every coin), the simulator recovers **64.1% [60.1, 68.1]** of the real maker fill notional of held-out resting orders in BTC, ETH and SOL. The interval has days as clusters. Single days run from **55.3% to 70.7%**. On seven other perps it recovers less: **56.8% [53.3, 60.4]**. If every same-level add in the 400 ms post-only window goes ahead, BTC, ETH and SOL come to 59.8% [55.6, 64.0].

**The simulator is not free of false fills.** 17 of 82,454,303 held-out orders that never traded got a predicted fill. The Oxford test and the node test without fees had found none; the node test where each copy pays its order's fee found 22 in 5.3 million ([fidelity-paid.md](fidelity-paid.md)). All 17 are GTC orders, and the cause is known ([below](#the-17-false-fills)).

This is the first 2026 result that shows how much a day matters, and the first that anyone can rebuild from the raw data. Like the other held-out numbers it is a floor for an order you add yourself, not an estimate of its error ([why](fidelity.md#why-the-held-out-test-is-a-floor)).

Full tables: [fidelity-july-results.md](fidelity-july-results.md). The plan, with days, hours, coins and rules, was public before the first sample hour was run: [fidelity-july-plan.md](fidelity-july-plan.md).

## What was run

- **Data:** D. Zhai, *Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset* (2026), [doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234), CC BY 4.0. Changes made: hours cut out and split by coin, trader addresses dropped, results reduced to sums.
- **Sample:** four hours a day drawn by hash, ten coins, every order the test can hold out. 388 of 400 coin-hours verified. That is 83,242,243 orders, of which 787,940 traded.
- **Test:** the same as [on node data](fidelity-node.md#what-was-run). Hide a real resting order, submit a copy into the same block, compare fills.

## Results

| | Fill recall (USD) | Exact-place recall | 400 ms window, worst case | Traded orders | False fills |
|---|---|---|---|---:|---:|
| **BTC+ETH+SOL** | **64.1% [60.1, 68.1]** | 68.0% [64.2, 71.8] | 59.8% [55.6, 64.0] | 358,545 | 8 of 48,475,546 |
| BTC | 65.0% [59.6, 70.3] | 68.5% | 61.1% | 180,312 | 4 of 25,974,259 |
| ETH | 63.6% [58.6, 68.6] | 68.6% | 58.1% | 119,426 | 3 of 13,831,030 |
| SOL (too thin) | 57.1% [46.0, 68.1] | 59.0% | 53.9% | 58,807 | 1 of 8,670,257 |
| **Seven other perps** | **56.8% [53.3, 60.4]** | 57.7% [54.2, 61.2] | 55.0% [51.4, 58.6] | 429,395 | 9 of 33,978,757 |

By coin, the other seven run from 49.0% [41.6, 56.5] (NEAR) to 59.7% [55.0, 64.3] (LIT). SOL is marked too thin by the plan's rule: its interval is over 20 points wide, because single days run from 37.9% to 75.9%.

| | 07-22 | 07-23 | 07-24 | 07-25 | 07-26 | 07-27 | 07-28 | 07-29 | 07-30 | 07-31 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| BTC+ETH+SOL | 63.1% | 57.4% | 66.0% | 61.8% | 55.3% | 56.0% | 67.3% | 67.5% | 65.7% | 70.7% |
| Seven other perps | 58.6% | 54.4% | 63.0% | 52.9% | 57.9% | 51.3% | 56.5% | 51.3% | 63.4% | 55.9% |

- **Placement costs 3.9 points** (68.0 less 64.1) in BTC, ETH and SOL and 0.9 in the other seven. The rest of the miss is flow the test deletes when it hides the order.
- **Post-only 69.0% [66.3, 71.7], GTC 22.9% [17.8, 28.0].** Both earlier tests had the same split.

**Side by side**

| BTC, ETH and SOL | Fill recall (USD) | What the interval covers |
|---|---|---|
| Oxford, 10 days, December 2025 (before priority fees) | 61.2% [55.3, 67.1] | days |
| **This test, 10 days, July 2026** | **64.1% [60.1, 68.1]** | days |
| [Our node, 2 days, December 2026](fidelity-node-days-results.md) | 60.3% [54.0, 66.4] | minutes of those two days |

The intervals overlap. Nothing here says the simulator is better in July than in December.

## The 17 false fills

A copy can fill where the real order did not only if it comes before the real order: in the queue, or inside its first block. Each of the 17 was traced to the raw records:

- **8 were run before a taker that really came first.** The real GTC order arrived after a taker in its own block had swept the price. The copy ran before that taker and was hit by it.
- **9 were put ahead of a GTC order of the same block** at the same price. They filled in a later trade that stopped at the real order.

The data does not say in what order a block's takers and GTC orders arrive, so the simulator has to assume one. It runs a hypothetical GTC order before the block's historical takers unless told otherwise. The other setting puts it after them in every block: `holdout_node --takers-first`, or in Rust `Simulator` without `with_paid_takers`. With it, **all 17 disappear**. Its cost differs by market-hour. In the 13 coin-hours that had a false fill, recall falls by 0 to 4.8 points. This check was made after the results were seen, on those coin-hours only.

## What went wrong on the way

- **12 coin-hours failed and were not replaced.** All ten coins on 07-30 14h, where 6,400 blocks are missing from the recording, and two hours of PUMP, where the dataset lost sizes above 536,870,911.
- **44 coin-hours failed at first through faults of our script or reader** and were run again after the fix. The four causes were written into the [plan](fidelity-july-plan.md#addendum) before any result was read. With only the coin-hours that passed at first, the main number is 62.6% [57.1, 68.1].
- **The whole sample was run twice.** After the first run, the code this ships with began to count the 400 ms window in whole milliseconds, so all 40 hours were run again on it. The same coin-hours passed and failed, the same number of orders got a false fill, and no rate moved by more than 0.1 point. The numbers here are from the second run.

## What this does not show

- **Orders that paid a priority fee.** They took 11.3% [9.9, 12.7] of maker fills in BTC, ETH and SOL, against 23.3% and 29.1% on the two December days. Orders the test can hold out took 80.7% of maker fills. The rates are measured on 78.5%: 2,203 GTC orders with $86 M of fills are left out, because their copy took liquidity on arrival (on the seven other perps 1,030 orders with $20 M, so 82.6% of 85.9%). The dataset has no fee rates, so a copy cannot pay what its order paid. On two hours of node data where the rates are known, the simulator recovers 68.2% of those orders' fills ([fidelity-paid.md](fidelity-paid.md)).
- **HIP-3 markets.** The dataset has none. xyz:GOLD is known only from [our node](fidelity-node.md#a-second-day-2026-12-24), and too thinly.
- **Other months.** These are ten days in a row.
- **The book against the exchange's.** The dataset has no checkpoints. Each hour is checked against its own order statuses and trades.
- **Which takers paid.** The data does not say, so a GTC copy is never put behind them. This can only make it early.

## Rebuild

```text
python3 scripts/fidelity_july.py report study/fidelity-july/july_sums.json.gz study/fidelity-july/runs.json --out docs/fidelity-july-results.json > docs/fidelity-july-results.md
```

From the raw data, 3.3 GB of downloads, one hour at a time: `scripts/fidelity_july.py run <work dir> <holdout_node binary>`, then `scripts/fidelity_node.py sums <work dir>/out <sums.json.gz> --relative-buckets` (reproduces the published input bins; the July analysis clusters by day).
