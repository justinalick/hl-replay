# Fidelity: how well the simulator predicts orders it has not seen

**Answer.** On real resting orders held out of Oxford replays (December 2025, before priority fees), the simulator recovers **61.2% [55.3, 67.1]** of the real maker fill notional. It errs on the side of fewer fills, not more. **0 of 2,382,411** orders that never traded got a predicted fill, but read that as a consistency check, not a measure of invented fills: 99.7% of twins sit at or behind the real order's place, and there a twin can fill only on a trade that would have reached the real order too, so only a simulator bug could fill it (see [False fills](#false-fills-a-consistency-check)). On 2026 node data under the priority-fee rules the same test gives **60.5% [54.6, 65.6]** (BTC, ETH, SOL, one evening, with order statuses; rerun on 2026-12-25 after the node reader's class fix, unchanged: [corrections](corrections.md)), but post-only orders that paid a priority fee took 23.3% of maker fills there and cannot be held out ([fidelity-node.md](fidelity-node.md)). Resting orders that sit before an Oxford window and are never touched inside it change the queue the simulator reports, never its fills (**0 of 1,155,257** orders changed).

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
- **Flow the data cannot show: 32.4 points** (100 − 67.6). Even at the exact place, a twin can only fill on trades it can see: trades on orders behind it, or through its price. A taker that stopped inside the real order leaves no trace once that order is hidden. A hypothetical order meets the same limit, because it is never in the history either. An exploratory follow-up puts 22.2 of these points on fills that left no trace at all ([below](#exploratory-how-much-of-the-real-fill-left-a-trace)).

**By queue ahead at add (reliability).** Recall rises from **35.0%** for orders with nothing ahead of them to **69.8%** for those behind more than $1M. Orders at the front of a new level are where flow most often stops in the order itself.

**By fate.** For orders that ended filled, recall is **71.1%** [65.0, 77.2] of notional and 84.9% of orders. Orders canceled after a partial fill (4,463) get **0%**. That's structural: a partial fill means the taker stopped inside the order, which leaves nothing behind it to see.

**By time in force.** Post-only: **64.3%**. GTC orders that came to rest: **19.5%** [8.5, 30.4] of notional but 82.7% of orders. The twin fills most of the same GTC orders, but much less of their size. On the run machine, for the 1,321 GTC orders that traded, no twin sat behind more queue than the real order. So this is not placement. The follow-up below shows it is mostly flow that left no trace.

**Timing.** Among the 11,102 orders that both the real order and its twin filled, **93.9%** first filled in the same block. The twin filled earlier in 4 (0.04%). All 4 were GTC orders whose twin sat at the same queue place or further forward.

**Invisible queue.** An Oxford window starts with only the orders some event in it touches. Under price-time priority, an untouched order can't make a resting order fill: a trade behind it or through it would have touched it. `tests/invisible_queue.rs` checks this on 512 random histories. On the data, restarting at HH:30 from the book a later window would seed changed the predicted fills of **0 of 1,155,257** orders, and that window saw **99.8%** [99.7, 99.9] of the true queue ahead. So the old README line "fill rates are an upper bound" was wrong for resting orders ([corrections](corrections.md)). The missing orders shift the queue position the simulator reports, and they can matter for hypothetical takers and for post-only rejection on the other side.

**Out of reach.** Orders added and removed inside one block take **6.4%** [4.6, 8.3] of maker fill notional. A hypothetical action joins the last batch of its block, so no simulated order can stand in for them.

## False fills: a consistency check

A twin at or behind its real order's place fills only on a trade that reached past the real order's place or through its price, and either would have filled the real order. So for an order that never traded, such a twin cannot fill unless the simulator has a bug (a print-through or an ordering error), and the 0 of 2,382,411 says there was none. Only the 0.3% of twins placed ahead of the real order can fill where it did not, and their false fills were not reported separately in this run; that count needs a rerun on the per-order outputs. The same holds for `own-orders`' "0 false fills", which uses the same design.

## What this means for a user

- The simulator showed no fill-ordering bug on 2.4 M held-out Oxford orders. That is not evidence that it cannot invent fills ahead of the real queue, which this test barely exercised.
- Predicted fill size is low by about a third overall. It's low by about two thirds at the front of a new level and for GTC orders that rest. Treat simulated fill rates as conservative, with the miss concentrated where takers stop in your order.
- Behavior is held fixed. How others would react to your order is not tested here.

## Deviations from the plan

- **Per-hour outputs.** The plan says the per-hour outputs go under `study/fidelity/`. The raw per-order outputs (about 78 MB, with Oxford order ids) stay on the run machine. The repo has the per-hour sums that the report is built from (`study/fidelity/fidelity_sums.json.gz`, 120 hours, with the run manifest), so every number here can be rebuilt from the repo.
- **Exploratory follow-up**, added after the results were seen: the trace measure below (`fidelity::visible_fills`, `examples/holdout_visibility`, run at a8588d8 on the same 120 hours and orders, 0 failed). It has no interval and is labeled exploratory wherever it appears.

## Exploratory: how much of the real fill left a trace

Not preregistered. For each real fill of a sampled order, it asks whether the same block also traded, on the same side, an order queued behind it or at a worse price. If not, the taker stopped inside the order, and nothing in the market without the order shows that fill. "With a trace" is an upper bound on what any simulator could credit: it counts the whole fill once any trade went past the order, while a twin can only fill on the size that went past.

| Real fill notional (pooled, USD) | Real | With a trace | Twin | Exact place |
|---|---:|---:|---:|---:|
| Post-only, filled (11,788 orders) | 93.5 M | 94.0% | 75.5% | 83.6% |
| GTC, filled (1,292) | 8.0 M | 48.2% | 19.8% | 19.8% |
| Post-only, canceled after partial fills | 16.3 M | 0.0% | 0.0% | 0.0% |
| All | 118.0 M | **77.8%** | **61.2%** | **67.6%** |

The twin and exact-place columns match P1 and S3 above, which serves as a check that the two runs agree.

- **22.2 points of the 38.8-point miss left no trace at all.** No simulator that sees the market without the order can recover them, and a hypothetical order meets the same limit. The rest (16.6 points) had a trace: 6.4 points are placement, and the remainder is size that a trace shows only in part.
- **GTC orders:** about half their fill notional left no trace (all coins: BTC 67%, ETH 36%, SOL 45% with a trace). At the exact place the twin recovers no more than the simulator's own twin, so placement plays no part. GTC orders that came to rest are few (1,292 filled) and lumpy: on 2025-12-30, the twin recovered $79k of $1.18 M with a trace.
- **Partial fills before a cancel** ($16.3 M) almost never leave a trace ($390), as section "By fate" predicts.

What this does not show: why takers stop inside GTC orders more often. One reading is that a GTC order improving the price often sits alone at a new level and gets hit by a taker sized to it. That is untested.

## Rebuild

```text
python3 scripts/fidelity.py report study/fidelity/fidelity_sums.json.gz --out docs/fidelity-results.json > docs/fidelity-results.md
```

To rerun from the data (Oxford mirror from `scripts/mirror_oxford.py`, about 20 minutes on 4 cores): `scripts/fidelity_run.sh <mirror> <out>`, then `python3 scripts/fidelity.py sums <out> study/fidelity/fidelity_sums.json.gz`.
