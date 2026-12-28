# Do fills hold up for orders that pay a priority fee?

> **Corrected 2026-12-28.** Some intervals on this page were too narrow: all orders together had [59.5, 67.8] and now have [57.6, 70.0]. The five-minute buckets they redraw were counted from each window's first block, which cut the busiest five minutes of the evening (20:40 to 20:45 UTC, 13.4% of the held-out fill notional) in two. They now follow the UTC clock and each is drawn with every coin and both parts of the recording in it, as in [the node test](fidelity-node.md). That took a rerun of the six windows, which holds the same orders as the first run. The first row barely moves, from [64.7, 71.2] to [64.2, 71.5]: orders that paid to go ahead have 6.1% of their fills in those five minutes, and post-only orders that paid nothing have 19.3%. No rate or count changed. See [corrections](corrections.md).

**Answer.** Slightly worse than for orders that pay nothing, and close to the most this test can show. On BTC, ETH and SOL (our own node, 2026-12-16, 19:00 to 21:00 UTC), the simulator recovers **68.2% [64.2, 71.5]** of the real fill notional of held-out orders that paid to go ahead in the queue. At the real order's exact place the same data gives 70.2%, so 2.1 points are the simulator's placement and the rest is trades the test deletes when it hides the order ([why](fidelity.md#why-the-held-out-test-is-a-floor)). Against that ceiling the simulator reaches **97.0% [96.1, 97.8]** for these orders and 98.8% [98.1, 99.2] for post-only orders that paid nothing. 21 of 764,578 that never traded got a predicted fill.

If the simulated orders pay nothing, the 68.2% drops to 41.3%. That is why the earlier node test ([fidelity-node.md](fidelity-node.md)) had to leave them out.

The method was committed before any of this data was run: [fidelity-paid-plan.md](fidelity-paid-plan.md). All tables: [fidelity-paid-results.md](fidelity-paid-results.md).

## What was missing, and what changed

The held-out test hides a real order and submits a twin, a simulated copy, in its place. The twin paid no fee, so it joined the back of the level and could not stand in for an order that went ahead. Those orders took 23.3% of maker fill notional. Each twin now pays **the rate its own order paid**, read from the node's `replica_cmds`. A trader chooses the rate, as they do price and size, so it gives nothing of the answer away. The twin is not told where the real order was placed, or that it went ahead of anyone.

## Queue place, without any fills

Every real order that paid was put through the simulator's placement rule at the moment it arrived.

| | Orders that paid | Same place as on the node | Of those that went ahead of someone |
|---|---:|---:|---:|
| BTC | 681,729 | 99.95% | 99.93% |
| ETH | 276,479 | 99.93% | 99.92% |
| SOL | 268,213 | 99.97% | 99.94% |
| **All** | **1,226,421** | **1,225,785 (99.95%)** | 862,953 of 863,532 (99.93%) |

The 636 misses all land too far ahead. They are not explained.

This stage settled one choice the plan had left open. The simulator took an order's age between block times as they are; cut to whole milliseconds the rule fits better in each of the six windows (1,784 misses before, 636 after), so the simulator now does that. It was decided before any fill was looked at.

## Fills

| BTC, ETH and SOL | Orders | Real fills (USD) | Fill recall | At the exact place | Twin / exact | False fills |
|---|---:|---:|---|---|---|---:|
| **Paid and went ahead** | 780,042 | 93.4 M | **68.2% [64.2, 71.5]** | 70.2% | **97.0%** [96.1, 97.8] | 21 |
| Paid, nobody to go ahead of | 332,830 | 42.3 M | 60.1% [54.7, 64.8] | 63.2% | 95.2% [91.3, 97.7] | 1 |
| Post-only, paid nothing | 4,194,015 | 191.6 M | 73.7% [66.2, 81.5] | 74.6% | 98.8% [98.1, 99.2] | 0 |
| GTC that came to rest | 16,531 | 43.6 M | 16.1% [10.3, 22.9] | 16.1% | 100.0% | 0 |
| **All** | 5,323,418 | 370.8 M | **64.0% [57.6, 70.0]** | 65.3% | 97.9% [97.1, 98.5] | 22 |

Intervals are 95% bootstrap over the evening's 23 five-minute buckets of the UTC clock, each drawn with every coin and both parts of the recording in it. They show the spread within one evening, not between days. **They depend on where the five minutes begin.** Counted from each window's first block, as first published, the same orders gave [59.5, 67.8] in the last row: the second part of the recording starts at 20:03:25, so its buckets cut the busiest five minutes at 20:43:25 ([corrections](corrections.md)).

- **Where the simulator loses.** It places a new order after its block's recorded post-only orders and then lets it go ahead by rate. 69.4% of the twins that paid to go ahead stand exactly where the real order stood, 30.5% behind it and 0.1% (608) ahead. Orders that paid nothing are much the same: 69.0% and 31.0%.
- **By coin.** BTC 68.3%, ETH 69.2%, SOL 54.5%. SOL is low because its exact place is low too (55.1%).
- **Partial fills before a cancel are lost**, as in every version of this test: $17.9 M of the $93.4 M, 0.3% recovered. On orders that filled completely, recall is 84.3%.
- **Higher payers do worse:** 71.1% up to 0.001 bp, 57.2% above 0.05 bp. The exact place falls with it (72.5% to 57.7%), so this is mostly the test's limit, not the simulator's.

**Controls.** Twins that pay nothing recover 41.3% and stand behind twice the real queue. Twins that pay 100 bp, more than anyone, overshoot: 99,891 false fills among the orders that paid. So the test does see an order placed too far ahead, and the 22 false fills at the real rates mean something.

## What it does to the earlier number

The earlier test gave 60.5% with every twin paying nothing, on orders that took 62.4% of maker fill notional (63.9% could be held out; 20 GTC orders whose copy took liquidity on arrival are left out of both tests). On that same set of orders:

| | Fill recall | Lost to placement |
|---|---:|---:|
| Published: no twin pays | 60.5% | 3.2 points |
| This run, orders that paid with nobody to go ahead of get twins that pay nothing | 60.3% | 3.3 points |
| This run, each twin pays its own order's rate | 62.6% [54.4, 70.3] | 1.1 points |

So about two thirds of what looked like placement error came from giving twins of paying orders no fee. The second row is not identical to the first, probably because real orders' rates are now known: a later order that paid goes ahead of a twin that didn't by its rate, not only where the data shows a jump. That was not isolated. With the orders that went ahead included, the test runs on orders that took **83.4%** of maker fill notional (84.9% could be held out) and gives 64.0%.

## What this does not show

- **Other days.** Two hours of one evening, three coins.
- **How others would answer your fee.** Priority is an auction. An order that pays may be outbid by someone who would not have bid otherwise.
- **That 32% of your fills would be missed.** Recall here is a floor: hiding an order deletes the trades that stopped inside it, and an order you add deletes nothing.
- Orders rejected on arrival, and orders added and removed inside one block (2.3% of maker fill notional for those that went ahead).
- xyz:GOLD. Rates are recorded for the public fixture's 10,000 blocks only: all 999 paying orders are placed exactly, but 5 traded orders that went ahead say nothing about fills.

## Deviations from the plan

- The placement check skips the first 400 ms of each window, where the ages of resting orders are not known. That leaves out 129 orders that went ahead.
- In the published sums, five-minute rows with fewer than 5 traded orders are joined to a neighbor so that no row is one trader's fill (13 rows: 9 of GTC orders, 2 of orders that went ahead, 2 of post-only orders that paid nothing), and table rows that thin are dropped. Totals do not change. With the rows joined the GTC row has [10.3, 22.9], without them [10.2, 22.8]; no other interval of the Fills table differs at one decimal. In the full tables SOL's row and one control differ, by at most 0.2 points.
- Added after the results were seen: the section on the earlier number.
- Changed after the results were seen, on 2026-12-28: which five minutes are one bucket. The plan said five-minute buckets as in the earlier node test, which counted them from each window's first block and drew each window's on their own. That test was corrected the same day, and this one with it (the note at the top).

## Rerun it

```sh
# per window, about 4 minutes and 2 GB for 50,000 blocks of BTC
cargo run --release --example holdout_paid -- <node dir> <checkpoints dir> BTC <label> 0 \
    <replica_cmds files...> --from <block> --to <block> > out/<label>.json
scripts/fidelity_paid.py sums out paid_sums_utc.json.gz
scripts/fidelity_paid.py report paid_sums_utc.json.gz > results.md
```

The recordings are private. The sums behind every number here are in `study/fidelity-paid/paid_sums_utc.json.gz` (no order ids, addresses or single orders), and `scripts/fidelity_paid.py report` rebuilds the tables from them. The first run's sums are kept as `paid_sums.json.gz`. Their buckets are counted from each window's first block, which `holdout_paid --relative-buckets` still does, and `report` gives the intervals published before 2026-12-28 from them. Placement and twins on the public xyz:GOLD fixture are tests: `tests/priority_fixture.rs`.
