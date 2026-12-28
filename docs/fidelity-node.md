# Fidelity on node data: held-out orders under the 2026 rules

> **Rerun on 2026-12-25** with hyperghost 0.11.0 plus the commits to 6c7e6a2 (now in 0.12.0), after the node reader's class fix of 2026-12-24 ([corrections](corrections.md)). No rate or interval on this page moved. Eight orders that `scheduledCancel` removed are now held out as canceled orders (2 on BTC, 4 on ETH, 2 on SOL); before, their removal was unexplained and they were left out. Four of the seven windows gave byte-identical output.

> **Corrected 2026-12-28.** The first day's intervals were too narrow: BTC, ETH and SOL together had [54.6, 65.6], now [52.1, 68.8]. Their five-minute buckets were counted from each window's first block, which cut the busiest five minutes of the evening (20:40 to 20:45 UTC, 15.9% of the fill notional) in two. They now follow the UTC clock and are drawn with every coin in them, as in [the two-day report](#a-second-day-2026-12-24), so this table and that report give the day one interval. A note here had put the difference down to drawing each coin's buckets separately; that is worth about half a point. Earlier on 2026-12-28 this page said [51.8, 68.3], from the same clock buckets with each coin and each part of the recording drawn separately. No rate or count changed. See [corrections](corrections.md).

**Answer.** On BTC, ETH and SOL from our own mainnet node (2026-12-16, 19:00 to 21:00 UTC, with order statuses), the simulator recovers **60.5% [52.1, 68.8]** of the real maker fill notional of held-out resting orders. The Oxford test (December 2025, before priority fees) gave 61.2% [55.3, 67.1] ([fidelity.md](fidelity.md)). Under the pessimistic reading of the 400 ms post-only window (every same-level add in the window goes ahead) it is **58.1%** [49.4, 66.7]. **0 of 4,510,947** held-out orders that never traded got a predicted fill, including the 379 twins placed ahead of the real order's place, the only ones that could have.

**Since then:** a second day (2026-12-24) gave 59.7% [53.2, 65.3], and both days together 60.3% [54.0, 66.4] ([below](#a-second-day-2026-12-24)). A larger test on ten days of public data gave 64.1% [60.1, 68.1] and is now the main 2026 number ([fidelity-july.md](fidelity-july.md)).

The big caveat: **23.3% of all maker fill notional went to post-only orders that paid a priority fee** (`insertBefore`), and this test cannot hold those out. Orders the test can hold out took 63.9% of maker fill notional, and the 60.5% is measured on 62.4%: 20 GTC orders with $6.9 M of fills are left out, because their copy took liquidity on arrival. Whether the simulator is right about orders that pay to jump the queue is not tested here. **Since 2026-12-27 it is, in [fidelity-paid.md](fidelity-paid.md):** 68.2% for those orders and 64.0% [57.6, 70.0] for all orders together, which took 83.4% of maker fill notional (84.9% with the same 20 orders). It also shows that about 2 of the 3.2 points of placement cost below come from twins that paid nothing for orders that did.

Full tables: [fidelity-node-results.md](fidelity-node-results.md). Sums every number is built from: `study/fidelity-node/node_sums_utc.json.gz` (no order ids, prices of single orders or addresses).

## What was run

The same test as [fidelity.md](fidelity.md): hide a real resting order, submit a twin with the same side, price, size and time in force through the public API so it reaches the book in the order's own block (`Simulator::submit_replacing`), and compare the twin's fills with the real order's until the real order was filled or canceled. What is new on node data:

- **The 2026 rules are on.** A hypothetical GTC order runs after the historical takers of blocks where a taker paid a priority fee (`Simulator::with_paid_takers`, from the fills' `priorityGas`). Post-only adds that paid to jump appear in the data with `insertBefore` and jump the twin as they jumped the real order. The second run takes every add in a twin's 400 ms window as paid (`assume_window_adds_paid`).
- **Order types are real**, from the node's order statuses (1,180 of 5.98 M adds had no status and were taken as post-only; the 8 removes with no cancel status are `scheduledCancel` removals and count as cancels).
- **Every eligible order is held out**, not a sample: 4.54 M orders in six one-hour-ish windows (two per coin, 50,000 and 40,000 blocks), each window verified against every node checkpoint in it (every 10,000 blocks) before anything ran.
- **No invisible queue.** A node window starts from a full checkpoint, so the Oxford invisible-queue part does not apply.

Code: `fidelity::holdout_with`, `fidelity::candidates_with`, `examples/holdout_node.rs`, `scripts/fidelity_node.py`. Data: 2 hours of our own node output for three perps, and 70 minutes of xyz:GOLD (2026-12-17), kept off the repo.

## Results

| | Fill recall (USD) | Exact-place recall | Pessimistic window | Order recall | False fills |
|---|---|---|---|---|---|
| BTC | 60.1% [49.3, 69.2] | 63.2% | 57.8% | 75.7% | 0 of 2,507,714 |
| ETH | 55.7% [47.5, 62.9] | 60.5% | 50.4% | 61.0% | 0 of 1,091,804 |
| SOL | 78.8% [57.3, 84.6] | 79.8% | 78.2% | 58.5% | 0 of 911,429 |
| **BTC+ETH+SOL** | **60.5% [52.1, 68.8]** | **63.7% [55.8, 71.2]** | **58.1% [49.4, 66.7]** | **71.3%** | **0 of 4,510,947** |
| xyz:GOLD | 23.9% [5.4, 40.8] | 26.2% | 21.3% | 25.0% | 0 of 80,911 |

Intervals are 95% percentile bootstrap over five-minute buckets of add time on the UTC clock. A bucket is drawn with every coin in it, since the coins share the same minutes, and once where two parts of a recording meet inside it. These are the first-day intervals of [the two-day report](#a-second-day-2026-12-24). Where the buckets start is what matters: counted from each window's first block, the same orders give [54.6, 65.6], which is what this page said until 2026-12-28. How they are drawn matters little: each coin's and each part's buckets drawn separately give [51.8, 68.3] on the clock, and drawing the coins together gives [54.8, 65.2] on the old buckets, as [the plan for the second day](fidelity-node-days-plan.md) said. Another set of 2,000 random draws moves either end as far: over 20 sets the low end ran from 51.9 to 52.5 and the high end from 67.9 to 68.9. There are 23 buckets and one holds 15.9% of the fill notional, so read these intervals as rough. They show the spread within one evening, not from day to day; the Oxford intervals, over 10 days, are the better guide to that.

The rates are measured on a little less than every eligible order: 20 GTC orders with $6.9 M of real fills are left out, because their copy took liquidity on arrival and the data shows only the part of an order that came to rest (`HeldOut::excluded`). The windows with no such order lose nothing.

**Side by side with Oxford (pooled perps).**

| | Oxford, Dec 2025 | Node, Dec 2026 |
|---|---:|---:|
| Fill recall | 61.2% | 60.5% |
| Exact-place recall | 67.6% | 63.7% |
| Placement cost (difference) | 6.4 pts | 3.2 pts |
| Post-only | 64.3% | 68.8% |
| GTC that came to rest | 19.5% | 16.1% |
| Nothing ahead at add | 35.0% | 38.0% |
| Same first-fill block, both filled | 93.9% | 93.5% |
| Added and removed in one block (share of maker fills) | 6.4% | 4.3% |
| Paid-priority adds (share of maker fills) | none (before fees) | **23.3%** |

The miss has the same shape as on Oxford: most of it is flow at the exact place that the data does not show once the order is hidden, not placement. The next section takes it apart order by order.

- **Partial fills before a cancel** ($31.2 M of the $277.4 M real fill notional) get 0%, as on Oxford: a partial fill means a taker stopped inside the order, which leaves nothing behind it. Orders still resting and partly filled at the end of a window ($0.9 M) get 0% for the same reason.
- **The 400 ms window** is worth at most 2.5 points (60.51% default, 58.06% pessimistic): only proven payers jump the twin by default, every in-window add does in the bound.
- **GOLD** is thin: 224 traded orders and $257k of fills in 70 minutes, and the interval runs from 5% to 41%. It shows the test runs on a HIP-3 market; it does not show the simulator is as good there.

## Where the missing 39.5 points go

Added 2026-12-25, exploratory: not in the plan, and run after the results were seen. **36.3 of the 39.5 points are trades the test removed when it hid the order. 3.2 are the simulator's placement.** No fill-model defect turned up.

Hiding an order hides the trades that hit it. At the order's exact queue place a twin can fill only on size that traded *past* the order: behind it at its price, at a worse price, or left over in a taker that came to rest through its price. That is all the data without the order holds, and it comes to 63.7% of the real fill notional. The simulator's twin gets 60.5%, which is 95% of it.

| Pooled BTC, ETH, SOL | Orders | Real fills (USD) | With a trace | Exact place | Twin | No trace (pts) | Trace, in part (pts) | Placement (pts) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **All** | 32,429 | 277.4 M | 74.9% | 63.7% | 60.5% | **25.1** | **11.3** | **3.2** |
| BTC | 23,383 | 238.9 M | 74.5% | 63.2% | 60.1% | 21.9 | 9.8 | 2.7 |
| ETH | 5,052 | 26.1 M | 74.3% | 60.5% | 55.7% | 2.4 | 1.3 | 0.4 |
| SOL | 3,994 | 12.5 M | 83.8% | 79.8% | 78.8% | 0.7 | 0.2 | 0.0 |
| Post-only, filled | 23,967 | 202.9 M | 93.4% | 83.6% | 79.3% | 4.9 | 7.1 | 3.2 |
| Post-only, canceled after partial fills | 6,019 | 31.0 M | 0.1% | 0.0% | 0.0% | 11.2 | 0.0 | 0.0 |
| GTC that came to rest, filled | 2,418 | 42.5 M | 43.4% | 16.5% | 16.5% | 8.7 | 4.1 | 0.0 |
| Nothing ahead at add | 3,667 | 20.1 M | 61.1% | 44.5% | 38.0% | 2.8 | 1.2 | 0.5 |
| Queue ahead at add | 28,762 | 257.3 M | 76.0% | 65.2% | 62.3% | 22.2 | 10.0 | 2.7 |

"With a trace" is the share of real fill notional that traded in a block where a taker went on past the order (`fidelity::visible_fills`). The three columns of points split each row's miss and are in points of the pooled real fill notional, so each column adds up over coins, and over order type and fate once the two small groups left out of the table are counted (GTC orders canceled or still resting, 0.4 points).

- **No trace, 25.1 points.** The taker stopped inside the order or exactly at its end. Nothing else in the book moved because of that size, so with the order hidden the size is gone. Every fill of an order that was later canceled is of this kind (11.2 points).
- **A trace, in part, 11.3 points.** A taker went past the order, but by less than the order had filled. The twin gets the size that went past, not the order's own fill.
- **Placement, 3.2 points.** The simulator puts a new post-only order behind every post-only add of its block. 1,371 twins stood behind queue that their real order was ahead of and filled less (3.07 points); 46 stood at the same place or ahead and still filled less (0.08 points), by paid adds that went ahead of a twin that pays no fee.
- **GTC orders are a few very large orders.** 34 GTC orders with $250,000 or more of real fills hold $31.5 M of the $43.6 M GTC fill notional and 10.3 points of the miss. Their twins get 9.1%. The largest were eaten over many blocks by takers much smaller than the order, each of which stopped inside it.
- **The miss is concentrated.** The 10 orders with the largest miss make 7.5 points of it, the 100 largest 17.1 and the 1,000 largest 31.3. 20,674 of the 32,429 orders that traded have no miss at all.

**Is the exact-place number right?** It is the ceiling everything above rests on, so it was rebuilt without this crate. `scripts/fidelity_node_trace.py check` keeps its own book in plain Python (one list per price level) from the raw events and counts the size that traded past each order. It agrees with `holdout_node` on all 32,429 traded orders (0 differ).

**What this means for a hypothetical order.** It does not lose this size. An order that was never in the market took nothing out of the data: the takers that would have hit it traded with the orders behind it or at worse prices, and the simulator reads those fills. `tests/conserved_flow.rs` checks that against a matching engine ([fidelity.md](fidelity.md#why-the-held-out-test-is-a-floor)). So 60.5% is a floor for the test, not the share of your fills the simulator finds. What carries over to a hypothetical order is placement (the 3.2 points), takers dropped at their limit price, and how others would have reacted.

"With a trace" is not a ceiling order by order. A twin that missed early fills still has its size when a later taker goes far past, so on some orders the exact place fills more than the trace. The 27 orders where the Python check and `visible_fills` disagree about a trace all traded in the block that canceled them, where the twin is already cut off.

Sums: `study/fidelity-node/trace_sums.json` (no order ids, prices or addresses). From node data: `cargo run --release --example holdout_trace_node -- <node dir> <checkpoints dir> <COIN> <LABEL> --from <block> --to <block> [--dump FILE.gz]` per window (2 to 3 minutes for 50,000 blocks of BTC), then `scripts/fidelity_node_trace.py sums <holdout_node outputs> <trace outputs> <sums.json>` and `report <sums.json>`.

## The placement bracket

The 3.2 placement points are about where in its block an order ran. The simulator puts a post-only order in the last batch of its block, behind that batch's recorded post-only adds. Read from the event dumps, that put 1,417 twins behind the exact place:

- **1.89 points (827 twins):** other post-only adds at the same price came after the real order in its batch, and the twin is behind all of them.
- **1.20 points (553 twins):** the block ran in more than one batch and the real order was in an earlier one.
- 0.07 points (37 twins): neither.

That split says how the twin fell behind, not why the real order ran earlier. There are two reasons, and only one is out of the data's reach. An order that paid a priority fee runs ahead of the orders in its block that paid less, and this test's twins pay nothing, including the twins of orders that paid but had nobody to go ahead of (those carry no `insertBefore` and are held out here). A separate test that gives each twin its own order's rate, from the node's `replica_cmds`, finds 62.6% on these same orders and 1.1 points left to placement ([fidelity-paid.md](fidelity-paid.md#what-it-does-to-the-earlier-number)). So about two of the 3.2 points are the missing fee, which `Simulator::with_alo_priority` models when the rates are known, and about one is when the order arrived inside its block, which no recording shows for an order that was never sent.

For that last part, placing the twin at the real order's own rank would be the exact-place column, which uses the answer. So the simulator now has the other bound, `Simulator::assume_first_in_block`: a post-only order runs in the first batch of its block, ahead of the recorded post-only adds (and in the last batch, as by default, if it would cross the book at the start of the block). The definition was fixed before this run. Same six windows and orders, at 7ed6d2a, which is before the 400 ms window was counted in whole milliseconds; the default columns are identical, row for row, to the run above.

| | Orders | Real fills (USD) | Last in block (default) | Exact place | First in block | First: filled beyond the real order |
|---|---:|---:|---:|---:|---:|---:|
| All | 32,429 | 277.4 M | 60.5% | 63.7% | 62.4% | 0.5% |
| BTC | 23,383 | 238.9 M | 60.1% | 63.2% | 61.8% | 0.5% |
| ETH | 5,052 | 26.1 M | 55.7% | 60.5% | 60.0% | 0.7% |
| SOL | 3,994 | 12.5 M | 78.8% | 79.8% | 79.5% | 0.2% |

- **Recall moves from 60.5% to 62.4%.** First in block recovers 1.9 of the 3.2 points. It stays under the exact place because a twin that would cross at the start of its block falls back to the last batch.
- **First in block invents fills; the default does not.** Of 4,510,947 held-out orders that never traded, the default twin filled 0 and the first-in-block twin filled 3,328 (0.074%), for $14.1 M, which is 5.1% of real fill notional. On orders that did trade it fills another 0.5% beyond what the real order got. A twin placed first can sit ahead of where the real order was.
- **So the two settings bracket placement**, and the default is the side that never fills where the real order did not. No interval is given: this is a sensitivity on the same orders, not a new estimate. For your own order, run both. The gap between them is what in-block arrival is worth to that order.
- **This run's twins pay no fee**, so the 1.9 points first-in-block recovers overlap with the two points the missing fee explains. The bracket with each twin paying its own order's rate is defined next.

### The bracket with real fee rates

Definition, fixed before the run:

- **Orders and data.** The eligible orders of the fee test ([fidelity-paid.md](fidelity-paid.md)), the same six windows and the same `replica_cmds` files. Historical orders are placed by the rate they paid.
- **Two passes.** Each twin pays its own order's rate. One pass places it last in its block (the default, the fee test's own pass), the other first (`assume_first_in_block`). Nothing else differs.
- **Reported.** Fill recall for both and for the exact place, pooled and by what the order paid, with the fee test's bootstrap over five-minute buckets. For first in block also the fill beyond the real order's on orders that traded, and the count and notional of fills on orders that never traded.
- **Check.** The default pass must reproduce the fee test's published sums. If it does not, the run is rejected.
- **Reading.** First minus default is the most that in-block arrival can be worth once fees are right. It is a bound, not an estimate: first in block can fill where the real order did not. The fee test left 1.1 points between the default and the exact place, so a gain well above that would mean the bound mostly invents fills, and would be reported as that.

Result, at e844ae9, all six windows. The default pass reproduces the fee test's sums. Recall counts a twin's fill up to the real order's own, as in the table above; what it fills beyond that is in the last two columns. **Intervals corrected 2026-12-28.** They counted their buckets from each window's first block and were too narrow, as the first table's were: all held-out orders had [59.4, 67.8] for the default and now have [57.6, 70.0]. Both passes were run again with buckets on the UTC clock, at f5e144f plus that change, and hold the same orders as the first run ([corrections](corrections.md)). On the orders of the table above the exact place now has that table's own interval, [55.8, 71.2].

| | Orders | Real fills (USD) | Last in block (default) | Exact place | First in block | First minus default | First: filled beyond the real order | First: fills on orders that never traded |
|---|---:|---:|---|---|---|---|---:|---:|
| Paid and went ahead (`insertBefore`) | 780,042 | 93.4 M | 68.1% [64.2, 71.4] | 70.2% [66.5, 73.4] | 71.7% [68.1, 74.8] | 3.7 [2.9, 4.5] | 1.0% | 1,706, $7.4 M (7.9% of real) |
| Paid, nothing to go ahead of | 332,830 | 42.3 M | 60.1% [54.7, 64.8] | 63.2% [57.9, 67.9] | 64.6% [59.1, 69.6] | 4.4 [2.4, 7.5] | 0.9% | 970, $6.4 M (15.0%) |
| Post-only, paid nothing | 4,194,015 | 191.6 M | 73.7% [66.2, 81.5] | 74.6% [67.4, 82.1] | 75.5% [68.5, 82.7] | 1.8 [1.2, 2.7] | 0.5% | 889, $6.1 M (3.2%) |
| GTC that came to rest | 16,531 | 43.6 M | 16.1% [10.3, 22.9] | 16.1% | 16.1% | 0.0 | 0.0% | 0 |
| **All held-out orders** | 5,323,418 | 370.8 M | 64.0% [57.6, 70.0] | 65.3% [59.2, 71.2] | 66.3% [60.3, 72.0] | 2.4 [1.8, 3.1] | 0.6% | 3,565, $19.8 M (5.3%) |
| The orders of the table above (all but the first row) | 4,543,376 | 277.4 M | 62.6% [54.4, 70.3] | 63.7% [55.8, 71.2] | 64.5% [56.7, 71.9] | 1.9 [1.3, 2.8] | 0.5% | 1,859, $12.4 M (4.5%) |
| BTC | 2,983,145 | 318.2 M | 63.7% [55.4, 70.5] | 64.9% [57.1, 71.7] | 65.9% [58.3, 72.5] | 2.3 [1.6, 3.1] | 0.6% | 2,630, $17.8 M (5.6%) |
| ETH | 1,296,027 | 38.7 M | 61.9% [55.3, 67.4] | 64.2% [57.5, 69.8] | 65.8% [59.1, 71.5] | 3.9 [2.6, 5.8] | 0.7% | 621, $1.7 M (4.5%) |
| SOL | 1,044,246 | 14.0 M | 76.7% [57.8, 82.6] | 77.1% [58.5, 82.9] | 77.4% [59.4, 83.0] | 0.7 [0.3, 1.8] | 0.1% | 314, $0.3 M (1.8%) |

- **With fees right, the two settings sit on either side of the real place.** Last in block is 1.3 points under the exact place and first in block is 1.0 point over it (64.0%, 65.3%, 66.3%). Without fees first in block stayed under the exact place, because the missing fee held every paying twin back.
- **First in block is a bound, not a better default.** Its gain of 2.4 points is nearly twice the 1.3 points that placement costs, and it fills orders that never traded for another 5.3% of real fill notional. The default's fills on such orders are 22 orders and $0.04 M. Orders that paid are where the bound is loosest: a paying order placed first in its block goes ahead of everything in the 400 ms tail that paid less.
- **On these two hours, with fees known, in-block arrival is worth about one point of fill recall.** That is one day and three coins, not a general figure: where fee rates are not in the data the gap between the default and the real place is wider (3.9 points on the July 2026 data, [fidelity-july.md](fidelity-july.md)), because it then holds the missing fee too. The default is the side that errs by missing fills, not by inventing them. The rest of the gap to 100% is the taker size the test deletes by hiding the order, which no placement rule returns.

The first version of the report script divided all of a first-in-block twin's fills, invented ones included, by the real fills (72.3% pooled). That is not recall, and it was replaced with the definition of the table above before any of this was written. Sums: `study/fidelity-paid/bracket_sums_utc.json.gz`, from `examples/holdout_paid --first-in-block` and `scripts/fidelity_paid.py sums` and `bracket`. The first run's, with buckets from each window's first block, are kept as `bracket_sums.json.gz`.

## By order size

A split of the same test, with the buckets (order notional at placement) fixed before the numbers were read. It is not a different test: hiding an order deletes its own fills whatever its size.

| Order size | Orders | Real fills (USD) | With a trace | Exact place | Twin |
|---|---:|---:|---:|---:|---:|
| under $1k | 15,671 | 2.2 M | 85.5% | 82.9% | 79.5% |
| $1k to $10k | 10,296 | 37.9 M | 83.0% | 78.0% | 72.9% |
| $10k to $100k | 5,679 | 105.7 M | 81.1% | 74.2% | 68.1% |
| $100k and up | 783 | 131.6 M | 67.5% | 50.8% | 50.6% |

Small orders are traded through more often, so more of their fill leaves a trace. The 783 orders of $100k and up hold 47% of the fill notional and pull the pooled number down. What would measure an order that was never sent is a different design, written down in [unsent-order-plan.md](unsent-order-plan.md).

Sums: `study/fidelity-node/bracket_sums.json`, from `scripts/fidelity_node_trace.py bracket <holdout_node outputs> <trace outputs> <dump dir> <bracket.json>` and `bracket-report <bracket.json>`.

## A second day, 2026-12-24

Added 2026-12-27. The plan was public before the test ran on this day: [fidelity-node-days-plan.md](fidelity-node-days-plan.md). 1 hour 47 minutes (08:01 to 09:49 UTC) of our own node output, kept off the repo, in the same four markets. All seven windows matched every checkpoint.

> **Corrected 2026-12-28.** The intervals first published here were too narrow: both days together had [55.8, 64.0], now [54.0, 66.4]. Their five-minute buckets started at each window's first block, and that split the busiest five minutes of the first day in two. Recall and counts did not change. See [corrections](corrections.md).

| | First day | 2026-12-24 | Both |
|---|---|---|---|
| **BTC+ETH+SOL** | 60.5% [52.1, 68.8] | **59.7% [53.2, 65.3]** | 60.3% [54.0, 66.4] |
| BTC | 60.1% | 57.6% [49.7, 65.1] | 59.4% |
| ETH | 55.7% | 64.4% [48.8, 74.0] | 60.2% |
| SOL | 78.8% | 65.6% [48.8, 75.1] | 74.0% |
| xyz:GOLD (first day is 2026-12-17) | 23.9% [5.4, 40.8] | 77.0% [61.6, 82.7] | 71.9% [52.2, 79.0] |

- **The difference between the days is -0.8 points [-11.3, +9.6].** A real gap of up to about 10 points could hide in that.
- **No false fills** in 2,844,565 BTC, ETH and SOL orders that never traded, nor in 82,875 of xyz:GOLD.
- **xyz:GOLD is still not measured.** The plan asked for 1,000 traded orders and an interval of at most 20 points. The two days have 721 orders and 27 points, and one five-minute stretch holds 34% of the second day's fills. The 23.9% said more about 70 thin minutes than about the simulator.
- **Orders that paid a priority fee took 29.1%** of maker fills in BTC, ETH and SOL, up from 23.3%.
- **Orders left out.** On the second day 21 GTC orders with $10.6 M of real fills had a copy that took liquidity on arrival and are not in the rates (20 with $6.9 M on the first day). The orders that are took 52.4% of the second day's maker fill notional and 62.4% of the first day's.
- **Changes from the plan.** The runs used a faster build of the same test (69f8183, not bdce74e). On two windows its output was byte-identical to bdce74e's.

The intervals here draw five-minute UTC stretches shared by all coins, as [the first table](#results) does since 2026-12-28, so the first-day column repeats that table's. Full tables: [fidelity-node-days-results.md](fidelity-node-days-results.md).

## What this does not show

- Anything about orders that pay a priority fee: 23.3% of maker fills. The twins here pay nothing. Tested since in [fidelity-paid.md](fidelity-paid.md).
- Day-to-day variation: this is one evening of one day, and the second day below makes two. For ten days see [fidelity-july.md](fidelity-july.md).
- How others would react to your order (behavior is held fixed, as on Oxford).
- Not preregistered. It reruns the Oxford plan's metrics ([fidelity-plan.md](fidelity-plan.md)) on node data, with the deviations listed under "What was run".

## Rebuild

```text
python3 scripts/fidelity_node.py report study/fidelity-node/node_sums_utc.json.gz --out docs/fidelity-node-results.json > docs/fidelity-node-results.md
```

Both days:

```sh
python3 scripts/fidelity_node_days.py study/fidelity-node/node_sums_utc.json.gz study/fidelity-node/node_sums_20261224_utc.json.gz > docs/fidelity-node-days-results.md
```

The intervals published before 2026-12-28 come from the same orders in the older sums, whose buckets start at each window's first block: `python3 scripts/fidelity_node.py report study/fidelity-node/node_sums.json.gz` for the first day and `python3 scripts/fidelity_node_days.py --legacy-relative study/fidelity-node/node_sums.json.gz study/fidelity-node/node_sums_20261224.json.gz` for both.

From node data: `cargo run --release --example holdout_node -- <node dir> <checkpoints dir> <COIN> <LABEL> 10000000 --from <block> --to <block>` per window (BTC took 51 to 59 minutes and about 3 GB for 50,000 blocks), then `scripts/fidelity_node.py sums <out dir> <sums.json.gz>` (UTC bins by default; add `--relative-buckets` to reproduce the original single-day method).
