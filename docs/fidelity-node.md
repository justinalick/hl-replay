# Fidelity on node data: held-out orders under the 2026 rules

> **Rerun on 2026-12-25** with hl-replay 0.11.0 plus the unreleased commits to 6c7e6a2, after the node reader's class fix of 2026-12-24 ([corrections](corrections.md)). No rate or interval on this page moved. Eight orders that `scheduledCancel` removed are now held out as canceled orders (2 on BTC, 4 on ETH, 2 on SOL); before, their removal was unexplained and they were left out. Four of the seven windows gave byte-identical output.

**Answer.** On BTC, ETH and SOL from our own mainnet node (2026-12-16, 19:00 to 21:00 UTC, with order statuses), the simulator recovers **60.5% [54.6, 65.6]** of the real maker fill notional of held-out resting orders. The Oxford test (December 2025, before priority fees) gave 61.2% [55.3, 67.1] ([fidelity.md](fidelity.md)). Under the pessimistic reading of the 400 ms post-only window (every same-level add in the window goes ahead) it is **58.1%** [51.7, 63.5]. **0 of 4,510,947** held-out orders that never traded got a predicted fill, including the 379 twins placed ahead of the real order's place, the only ones that could have.

The big caveat: **23.3% of all maker fill notional went to post-only orders that paid a priority fee** (`insertBefore`), and this test cannot hold those out. The 60.5% covers orders that took 63.9% of maker fill notional. Whether the simulator is right about orders that pay to jump the queue is not tested here.

Full tables: [fidelity-node-results.md](fidelity-node-results.md). Sums every number is built from: `study/fidelity-node/node_sums.json.gz` (no order ids, prices of single orders or addresses).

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
| BTC | 60.1% [53.1, 65.6] | 63.2% | 57.8% | 75.7% | 0 of 2,507,714 |
| ETH | 55.7% [48.0, 62.2] | 60.5% | 50.4% | 61.0% | 0 of 1,091,804 |
| SOL | 78.8% [58.2, 85.4] | 79.8% | 78.2% | 58.5% | 0 of 911,429 |
| **BTC+ETH+SOL** | **60.5% [54.6, 65.6]** | **63.7% [58.2, 68.3]** | **58.1% [51.7, 63.5]** | **71.3%** | **0 of 4,510,947** |
| xyz:GOLD | 23.9% [5.4, 43.7] | 26.2% | 21.3% | 25.0% | 0 of 80,911 |

Intervals are 95% percentile bootstrap over five-minute buckets of add time. They show the spread within one evening, not from day to day; the Oxford intervals, over 10 days, are the better guide to that.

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

The miss has the same shape as on Oxford: most of it is flow at the exact place that the data does not show once the order is hidden, not placement.

- **Partial fills before a cancel** ($31.2 M of the $277.4 M real fill notional) get 0%, as on Oxford: a partial fill means a taker stopped inside the order, which leaves nothing behind it. Orders still resting and partly filled at the end of a window ($0.9 M) get 0% for the same reason.
- **The 400 ms window** is worth at most 2.4 points (60.5% default, 58.1% pessimistic): only proven payers jump the twin by default, every in-window add does in the bound.
- **GOLD** is thin: 224 traded orders and $257k of fills in 70 minutes, and the interval runs from 5% to 44%. It shows the test runs on a HIP-3 market; it does not show the simulator is as good there.

## What this does not show

- Anything about orders that pay a priority fee: 23.3% of maker fills. The test cannot submit a twin that pays to jump.
- Day-to-day variation: one evening of one day.
- How others would react to your order (behavior is held fixed, as on Oxford).
- Not preregistered. It reruns the Oxford plan's metrics ([fidelity-plan.md](fidelity-plan.md)) on node data, with the deviations listed under "What was run".

## Rebuild

```text
python3 scripts/fidelity_node.py report study/fidelity-node/node_sums.json.gz --out docs/fidelity-node-results.json > docs/fidelity-node-results.md
```

From node data: `cargo run --release --example holdout_node -- <node dir> <checkpoints dir> <COIN> <LABEL> 10000000 --from <block> --to <block>` per window (BTC took 51 to 59 minutes and about 3 GB for 50,000 blocks), then `scripts/fidelity_node.py sums <out dir> <sums.json.gz>`.
