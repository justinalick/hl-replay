# Orders the exchange rejected: a test for orders that were never on the book

**Answer.** The test ran and does not give a number that can be trusted as the simulator's bias for an order that was never sent. Pooled over ten coins and ten days of July 2026 it reads **0.30 [0.26, 0.35]**: the simulator fills the rejected orders at 30% of the rate at which their paired accepted orders really filled. But a check made after that result shows the two groups of orders are not alike, which the plan named as the condition for reading the ratio as bias. So it is reported as a failed comparison, with what it does and does not show.

The plan, with its rules, was public before the first run: [unsent-order-plan.md](unsent-order-plan.md), section 4. Full tables: [unsent-rejected-results.md](unsent-rejected-results.md).

## What was run

- **Data:** D. Zhai, *Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset* (2026), [doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234), CC BY 4.0. Changes made: hours cut out and split by coin, trader addresses dropped, results reduced to sums by coin-hour and rejection reason.
- **Sample:** the coin-hours of the [July held-out test](fidelity-july.md) that verified there, less one used while the test was written: 387 coin-hours, none failed.
- **Rejected arm:** 19,222,406 post-only orders rejected for margin (`perpMarginRejected`, 97%) or for too many open orders (`tooManyOpenOrdersRejected`). None was rejected for a position limit. Each is an order someone sent that never reached the book, so nothing has to be hidden to simulate it.
- **Accepted arm:** for each, the nearest accepted post-only order of the same wallet and side within 20 blocks, at the same distance from the best price. 6,437,470 rejected orders found one; 12,784,928 did not and are left out.
- **Simulation:** each rejected order is placed in the block that rejected it, on its own (`Flow::PerOrder`: two that rest at once do not compete for a trade), with otherwise default settings, and canceled after its pair's time on the book (1.1 s on average).

## What it gave

| | Paired | Simulated fill rate | Real fill rate of the pairs | Ratio |
|---|---:|---:|---:|---|
| All ten coins | 6,437,470 | 0.34% | 1.13% | 0.30 [0.26, 0.35] |
| BTC+ETH+SOL | 5,450,768 | 0.32% | 1.08% | 0.29 [0.24, 0.34] |
| Seven other perps | 986,702 | 0.82% | 1.87% | 0.44 [0.36, 0.51] |
| Rejected for margin | 6,071,428 | 0.34% | 1.15% | 0.30 [0.26, 0.34] |
| Rejected for too many open orders | 366,042 | 0.28% | 0.44% | 0.65 [0.27, 1.04] |

Fill rates are fill notional over order notional. Intervals are 95%, with days as clusters. Keeping only the first rejected order of each wallet, side, price and pair gives 0.31 [0.27, 0.36]. With the first-in-block bound the pooled ratio is 0.37 [0.31, 0.42].

The balance rule of the plan (order size within 10% between the arms) passes pooled, at 8%, and fails for ETH, at 39%.

## Why it is not the simulator's bias

After the first result, every sum was split by whether the pair was added before, in or after the block that rejected. If rejection were as good as random among a wallet's orders, the three would agree. They do not:

| Pair was added | Paired | Simulated fill rate | Real fill rate of the pairs | Ratio |
|---|---:|---:|---:|---|
| before the rejection | 3,010,907 | 0.41% | 0.80% | 0.51 [0.41, 0.61] |
| in the same block | 1,499,484 | 0.37% | 1.20% | 0.30 [0.27, 0.34] |
| after the rejection | 1,927,079 | 0.24% | 1.54% | 0.15 [0.10, 0.21] |

- **An order accepted just after a rejection fills at twice the rate of one accepted just before** (1.54% against 0.80%), and the simulated orders move the other way. A rejection marks a moment when the wallet's account, and so the market around it, was changing. The orders on either side of that moment are not the same kind of order.
- **The guess that prompted the split was wrong.** It was that a wallet is rejected because an order of its own just filled, so that pairs from before the rejection would be picked for having filled. They fill least. The split still shows what the guess was about: the arms differ.
- **The cleanest case is too thin to settle it.** Rejections for too many open orders depend on an order count, not on margin. With pairs from before the rejection the ratio is 0.95 [0.42, 1.49], on 174,666 pairs. That subgroup was chosen after the results and its interval runs from 0.4 to 1.5.

This split was not in the plan. It is why the pooled number is not offered as a measurement.

## What it does show

- **Where most of the orders are, the simulator fills less than the paired orders, not more.** That holds pooled, in both coin groups, and in BTC, ETH, SOL, HYPE and XRP. In four small coins it fills more (ZEC 1.6, WLD 1.4, NEAR 1.3, LIT 1.1 times); only ZEC has enough for an interval, [0.95, 2.27]. Given the section above, neither direction is evidence of bias.
- **These orders are hard for the held-out test too.** On the paired orders the held-out test admits (2,402,136), it recovers 38.1% of real fill notional, and 55.1% at the exact queue place, against 64.1% (BTC, ETH and SOL) and 56.8% (the other seven) for all held-out orders in the same hours. They are orders that live about a second at or near the best price.
- **IOC orders that found nothing at their limit are large.** 6,264,667 of them in these coin-hours, for $12.1 billion at their limit prices, against $4.5 billion of maker fills. The record shows none of that size trading. How much of it would have reached a resting order one tick better is not known from this count, so it is an upper bound on the taker size the record cuts off, and a loose one.

## What this leaves

The question of [section 1 of the plan](unsent-order-plan.md) is still open. A recording cannot answer it with held-out orders, which delete their own flow, and this test shows that rejected orders do not answer it either, because the exchange does not reject at random. The design that would is the one where a coin decides whether an order is sent ([section 3](unsent-order-plan.md)). It needs real orders from a funded account and has not been run.

## Rebuild

```text
python3 scripts/unsent_rejected.py report study/fidelity-july/rejected_sums.json.gz --out docs/unsent-rejected-results.json > docs/unsent-rejected-results.md
```

From the raw data, one hour at a time: build `examples/rejected_hour`, then `scripts/unsent_rejected.py run <work dir> <rejected_hour binary> study/fidelity-july/july_sums.json.gz` and `sums <work dir> <sums.json.gz>`. The extracts hold the dataset's wallet numbers, which the pairing needs, and are deleted after each hour. The run was made twice, the second time with the split; the sums of the first are reproduced exactly by the second.
