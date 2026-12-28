# Fidelity: how well the simulator predicts orders it has not seen

> The newest and largest run of this test is on ten days of July 2026, in ten coins: **64.1% [60.1, 68.1]** for BTC, ETH and SOL ([fidelity-july.md](fidelity-july.md)). This page has the method and the December 2025 result.

**Answer.** On real resting orders held out of Oxford replays (December 2025, before priority fees), the simulator recovers **61.2% [55.3, 67.1]** of the real maker fill notional. It errs on the side of fewer fills, not more. Both recall figures are floors for an order you add yourself: most of the miss is taker size the test deletes by hiding the real order ([why](#why-the-held-out-test-is-a-floor)). **0 of 2,382,411** orders that never traded got a predicted fill, but read that as a consistency check, not a measure of invented fills: 99.7% of twins sit at or behind the real order's place, and there a twin can fill only on a trade that would have reached the real order too, so only a simulator bug could fill it (see [False fills](#false-fills-a-consistency-check)). On 2026 node data under the priority-fee rules the same test gives **60.5% [52.1, 68.8]** (BTC, ETH, SOL, one evening, with order statuses; rerun on 2026-12-25 after the node reader's class fix, unchanged, and the interval widened from [54.6, 65.6] on 2026-12-28: [corrections](corrections.md)), without the post-only orders that paid to go ahead, which took 23.3% of maker fills there ([fidelity-node.md](fidelity-node.md)); with them, and each twin paying what its order paid, it gives 64.0% [59.5, 67.8] ([fidelity-paid.md](fidelity-paid.md)). Resting orders that sit before an Oxford window and are never touched inside it change the queue the simulator reports, never its fills (**0 of 1,155,257** orders changed).

Plan committed before any sample hour ran: [fidelity-plan.md](fidelity-plan.md) (commit 3bc1539). Full tables: [fidelity-results.md](fidelity-results.md). Data: Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, doi:10.5281/zenodo.18184441, CC BY 4.0), 120 coin-hours of BTC, ETH and SOL on 10 days of December 2025, 20,000 orders drawn per hour. Intervals are 95%, wild cluster bootstrap-t with days as clusters.

## Why this test

The older check (`validate_queue_model`, "0 mismatches") puts a twin at the queue place of each order that traded, and the twin reads that order's own trades. It shows the queue model agrees with the data. It says nothing about predicting an order the simulator has not seen. Here each sampled order is hidden, a twin with the same side, price and size is submitted through the public API one block ahead (`Simulator::submit_replacing`), and the twin's fills are compared with what the real order got, until the real order was filled or canceled. Orders that never traded and orders that were canceled are in the sample, so missed fills show up; false fills can show up only where the twin sits ahead of the real order (below).

## Results

| | P1 fill recall (USD) | Exact-place recall | Order recall | False-fill rate |
|---|---|---|---|---|
| BTC | 61.1% [51.5, 70.7] | 68.5% [59.0, 78.0] | 78.0% [76.2, 79.8] | 0.0% |
| ETH | 60.2% [51.1, 69.4] | 66.5% [57.9, 75.1] | 56.6% [52.4, 60.7] | 0.0% |
| SOL | 63.2% [57.3, 69.1] | 67.8% [62.4, 73.1] | 52.6% [49.3, 55.8] | 0.0% |
| **Pooled** | **61.2% [55.3, 67.1]** | **67.6% [61.7, 73.5]** | **63.3% [61.7, 64.8]** | **0.0%** |

Order-level disagreement, the Brier score of a yes/no prediction, is 0.3%, but that's mostly because 99% of resting orders never trade. Recall is the number that matters.

**Where the missing 39% goes.**

- **Placement: 6.4 points** (67.6 − 61.2). Within its block, the simulator puts a new order after that batch's historical post-only adds. Half the twins (50.8%) end up behind more queue than the real order had, and 48.9% sit exactly where it was. Twins ahead of the real place: 0.3%.
- **Flow the data cannot show: 32.4 points** (100 − 67.6). Even at the exact place, a twin can only fill on trades it can see: trades on orders behind it, or through its price. A taker that stopped inside the real order leaves no trace once that order is hidden. This is a limit of the test, not of the simulator: hiding the order deletes the taker size that hit it, while an order you add to a recorded market deletes nothing ([why the held-out test is a floor](#why-the-held-out-test-is-a-floor)). Through 0.11.0 this page said a hypothetical order meets the same limit. That was wrong ([corrections](corrections.md)). An exploratory follow-up puts 22.1 of these points on fills that left no trace at all ([below](#exploratory-how-much-of-the-real-fill-left-a-trace)).

**By queue ahead at add (reliability).** Recall rises from **35.0%** for orders with nothing ahead of them to **69.8%** for those behind more than $1M. Orders at the front of a new level are where flow most often stops in the order itself.

**By fate.** For orders that ended filled, recall is **71.1%** [65.0, 77.2] of notional and 84.9% of orders. Orders canceled after a partial fill (4,463) get **0%**. That's structural: a partial fill means the taker stopped inside the order, which leaves nothing behind it to see.

**By time in force.** Post-only: **64.3%**. GTC orders that came to rest: **19.5%** [8.5, 30.4] of notional but 82.7% of orders. The twin fills most of the same GTC orders, but much less of their size. On the run machine, for the 1,321 GTC orders that traded, no twin sat behind more queue than the real order. So this is not placement. The follow-up below shows it is mostly flow that left no trace.

**Timing.** Among the 11,102 orders that both the real order and its twin filled, **93.9%** first filled in the same block. The twin filled earlier in 4 (0.04%). All 4 were GTC orders whose twin sat at the same queue place or further forward.

**Invisible queue.** An Oxford window starts with only the orders some event in it touches. Under price-time priority, an untouched order can't make a resting order fill: a trade behind it or through it would have touched it. `tests/invisible_queue.rs` checks this on 512 random histories. On the data, restarting at HH:30 from the book a later window would seed changed the predicted fills of **0 of 1,155,257** orders, and that window saw **99.8%** [99.7, 99.9] of the true queue ahead. So the old README line "fill rates are an upper bound" was wrong for resting orders ([corrections](corrections.md)). The missing orders shift the queue position the simulator reports, and they can matter for hypothetical takers and for post-only rejection on the other side.

**Out of reach.** Orders added and removed inside one block take **6.4%** [4.6, 8.3] of maker fill notional. A hypothetical action joins the last batch of its block, so no simulated order can stand in for them.

## False fills: a consistency check

A twin at or behind its real order's place fills only on a trade that reached past the real order's place or through its price, and either would have filled the real order. So for an order that never traded, such a twin cannot fill unless the simulator has a bug (a print-through or an ordering error), and the 0 of 2,382,411 says there was none. Only the 0.3% of twins placed ahead of the real order can fill where it did not, and their false fills were not reported separately in this run; that count needs a rerun on the per-order outputs. The same holds for `own-orders`' "0 false fills", which uses the same design.

## Why the held-out test is a floor

The test hides a real order and asks the simulator to find its fills in what is left. What is left no longer holds the taker size that order absorbed. Take three bids at one price, in queue order A (2), X (3), D (5), and a taker that sells 4. A fills 2 and X fills 2. Hide X: the record now shows one trade, 2 on A, and nothing behind X's place. A twin at X's exact place fills 0 of the real 2, and no simulator could do better from that record.

Now the case the simulator is for. X was never there. The record shows A fill 2 and D fill 2. Add a hypothetical order H behind A: 2 traded on an order behind H, so H fills 2. That is what the exchange would have done with H in the book. The taker's 4 is all in the record, because it traded on someone.

So at its exact place a twin of a hidden order gets what an order directly behind the real one would have got, which is only the size that went past it. An added order gets the size that reached its place.

- **Checked on a small matching engine** (`tests/conserved_flow.rs`): random books and flow are run twice, with an order X and without it. A hypothetical order added to the run without X fills, block by block, exactly what X filled in the run with it, whenever no taker was cut off at a limit at X's price or better. Where one was, the hypothetical fills less, by no more than the size cut off. The held-out twin of X in the run with X gets exactly the size that traded past X. On the 512 seeded cases: X really filled 9,451 lots, the hypothetical order 9,330 (98.7%), the held-out twin 5,193 (54.9%). It also passed 200,000 random cases.
- **On the node data**, the miss splits the same way ([order by order](fidelity-node.md#where-the-missing-395-points-go)): 36.3 of the 39.5 points are size that did not go past the real order, and 3.2 are placement. Of the 63.7% that did go past, the simulator's twin gets 60.5, which is 95%. An independent replay of the exact-place number in plain Python agrees on all 32,429 orders that traded.

What still makes a simulated order fill less than a real one would have:

- **Placement in its block.** A simulated order goes after its block's recorded post-only adds. That is the 3.2 points (node) and 6.4 points (Oxford) above. `Simulator::assume_first_in_block` gives the other bound: on node data it lifts recall from 60.5% to 62.4% and fills 0.074% of orders that never traded, where the default fills none ([the bracket](fidelity-node.md#the-placement-bracket)). On the two hours where fee rates are known and every twin pays its own order's fee, the default is 1.3 points under the real place and first in block 1.0 point over it ([with real fee rates](fidelity-node.md#the-bracket-with-real-fee-rates)). That gap is not general: on the July 2026 data, which has no fee rates, the default is 3.9 points under the real place ([fidelity-july.md](fidelity-july.md)).
- **Takers cut off at their limit.** An IOC that ran out of book at its limit shows only what it traded. With your order there it would have traded more. How much that is on real data is not measured here.
- **Behavior is held fixed**, as everywhere in a replay.

This is not a new headline number. Real data has no record of what an order that was never sent would have filled, so the conserved-flow case can be checked only on a synthetic engine. Two designs that could measure it on real orders, one with live orders sent at random and one on the orders the exchange rejected, are written down in [unsent-order-plan.md](unsent-order-plan.md). The second has been run on July 2026 and does not settle it, because the exchange does not reject at random ([unsent-rejected.md](unsent-rejected.md)). The first has not been run. A test that credited the hidden order's own fills back to its twin would score near 100% at the exact place by construction, so it is not run. The held-out numbers stay as reported.

## What this means for a user

- The simulator showed no fill-ordering bug on 2.4 M held-out Oxford orders. That is not evidence that it cannot invent fills ahead of the real queue, which this test barely exercised.
- The 61.2% and 60.5% are floors for the order you simulate, not estimates of its error. Most of the miss is taker size the test deletes by hiding the real order ([next section](#why-the-held-out-test-is-a-floor)). Your order is not in the recording, so nothing is deleted for it. What does carry over is the in-block placement rule (3.2 points on node data, 6.4 on Oxford) and takers the recording cut off at their limit price.
- One simulated order leans low for those two reasons. Several open at once share what traded, so together they never fill more than that ([limits](limits.md#no_reaction)). The held-out test compares orders one by one (`Flow::PerOrder`) and says nothing about how well a ladder's share is split. Up to 0.13.0 the default filled each order on its own, so a ladder could lean **high**; until 2026-12-27 this line said "never high".
- Behavior is held fixed. How others would react to your order is not tested here.

## Deviations from the plan

- **Per-hour outputs.** The plan says the per-hour outputs go under `study/fidelity/`. The raw per-order outputs (about 78 MB, with Oxford order ids) stay on the run machine. The repo has the per-hour sums that the report is built from (`study/fidelity/fidelity_sums.json.gz`, 120 hours, with the run manifest), so every number here can be rebuilt from the repo.
- **Exploratory follow-up**, added after the results were seen: the trace measure below (`fidelity::visible_fills`, `examples/holdout_visibility`, first run at a8588d8, rerun at 14e29ec after a fix to the measure, on the same 120 hours and orders, 0 failed). It has no interval and is labeled exploratory wherever it appears.

## Exploratory: how much of the real fill left a trace

Not preregistered. For each real fill of a sampled order, it asks whether the same block also traded, on the same side, an order queued behind it or at a worse price. If not, the taker stopped inside the order, and nothing in the market without the order shows that fill. "With a trace" is generous in total: it counts the whole fill once any trade went past the order, while a twin can only fill on the size that went past. It is not a ceiling order by order. A twin keeps its full size after a fill the real order took with no trace, so it can catch up on later trades.

| Real fill notional (pooled, USD) | Real | With a trace | Twin | Exact place |
|---|---:|---:|---:|---:|
| Post-only, filled (11,788 orders) | 93.5 M | 94.1% | 75.5% | 83.6% |
| GTC, filled (1,292) | 8.0 M | 48.3% | 19.8% | 19.8% |
| Post-only, canceled after partial fills | 16.3 M | 0.0% | 0.0% | 0.0% |
| All | 118.0 M | **77.9%** | **61.2%** | **67.6%** |

The twin and exact-place columns match P1 and S3 above, which serves as a check that the two runs agree.

Through 0.11.0 the trace column read 77.8% (94.0% and 48.2% in the first two rows). The measure took "queued behind" from the order of adds, missed takers that rest through the order's price, and counted trades from before the order was added in its block. Fixed with a failing test for each, it moves by 0.1 point here ([corrections](corrections.md)). On node data, where priority adds reorder the queue, it moves more: the old reading gives 76.5% and the fixed one 74.9% ([fidelity-node.md](fidelity-node.md#where-the-missing-395-points-go)).

- **22.1 points of the 38.8-point miss left no trace at all.** No simulator that sees the market without the order can recover them. An order that was never in the market loses nothing this way ([above](#why-the-held-out-test-is-a-floor)). The rest (16.7 points) had a trace: 6.4 points are placement, and the remainder is size that a trace shows only in part.
- **GTC orders:** about half their fill notional left no trace (all coins: BTC 67%, ETH 37%, SOL 45% with a trace). At the exact place the twin recovers no more than the simulator's own twin, so placement plays no part. GTC orders that came to rest are few (1,292 filled) and lumpy: on 2025-12-30, the twin recovered $79k of $1.18 M with a trace.
- **Partial fills before a cancel** ($16.3 M) almost never leave a trace ($390), as section "By fate" predicts.

What this does not show: why takers stop inside GTC orders more often. One reading is that a GTC order improving the price often sits alone at a new level and gets hit by a taker sized to it. That is untested.

## Rebuild

```text
python3 scripts/fidelity.py report study/fidelity/fidelity_sums.json.gz --out docs/fidelity-results.json > docs/fidelity-results.md
```

To rerun from the data (Oxford mirror from `scripts/mirror_oxford.py`, about 20 minutes on 4 cores): `scripts/fidelity_run.sh <mirror> <out>`, then `python3 scripts/fidelity.py sums <out> study/fidelity/fidelity_sums.json.gz`.
