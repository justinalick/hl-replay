# Results and tools

Detail that used to be on the README, which now keeps to what a stranger can do in five minutes.

## What the evidence does not show

- **Orders that pay a priority fee are tested on two hours of one evening.** The simulator recovers 68.2% [64.2, 71.5] of the real fill notional of those that paid to go ahead, against 70.2% at their exact place ([fidelity-paid.md](fidelity-paid.md)). Nothing shows how others would answer your fee.
- **Few false fills is a consistency check, not a result.** There were none in the Oxford test and in the node test without fees, 22 in 5.3 million in the node test where each copy pays its order's fee ([fidelity-paid.md](fidelity-paid.md)), and [17 in 82 million](fidelity-july.md#the-17-false-fills) on July 2026 data. On Oxford data 99.7% of copies sit at or behind the real order, where they can only fill on a trade that would have filled it ([why](fidelity.md#false-fills-a-consistency-check)).
- Nobody reacts to your orders (an opt-in first-order impact model aside). Files load whole: an hour of BTC needs 2 GB. Benchmarks come from shared cloud VMs: on a slower one the same hour measures 102 / 366 ns, for 0.3.0 and 0.5.4 alike ([recheck](benchmarks.md#rechecked-on-054-2026-12-18)).

## What the rules are worth

Studies on 681 Oxford coin-hours (plans committed first, day-clustered bootstrap, Holm; before priority fees):

| Question | Answer, pooled |
|---|---|
| What does Hyperliquid's cancels-before-takers rule change? | Mostly **who** trades. With takers before cancels, the opposite extreme and so a ceiling, **10.4%** of maker notional would move to quotes that canceled and **at most 0.9%** would be added; those fills mark **-0.50 bps** worse at 1 s [-0.63, -0.36] ([cancel-first.md](cancel-first.md), with [corrected labels](sorted-labels.md)). |
| What is the front of the queue worth? | **+0.125 bps** at 10 s versus the back [+0.094, +0.156], unchanged when rerun with the corrected sampling start. Both lose against the mid before fees (front -0.440 bps per place held, back -0.565), and at a 1.5 bps maker fee the front is the worse one, because it fills more often ([queue-value.md](queue-value.md)). |
| What does one block of latency cost a post-only quoter? | **-0.077 bps** of 1 s markout per fill [-0.087, -0.068] ([latency.md](latency.md)). |

## Execution tools (experimental)

Twelve offline tools ([guide](execution-tools.md)): the cost of a size on a book snapshot, shortfall from your own fills export, missed-fill markouts, take-versus-post and priority-fee comparisons. Tested on the bundled fixtures only. The wheel includes them, in Python and in its `hyperghost` command; a cargo build needs `cargo install --locked hyperghost --features tools`.

`hyperghost matching --json` runs eleven bid cases. Add `--suite v3` before `--json` for 14 ask and replacement cases. Compare [per-block traces](execution-tools.md#locate-the-first-differing-block), run seeded scenarios, [score recorded orders](execution-tools.md#check-recorded-orders), [reconstruct historical fills](execution-tools.md#reconstruct-historical-fills), or [backtest fill probabilities](execution-tools.md#forecast-maker-fills). Use [matching verification](execution-tools.md#12-compare-matching-engines) to compare another engine's fills, cancellations and queue positions offline.

## How it works

In short; the [architecture page](architecture.md) has the full charts.

```mermaid
flowchart LR
    N["node files"] --> M["read + checkpoints<br/>src/node"] --> D
    A["Oxford files"] --> B["join<br/>src/oxford"] --> C["reconcile<br/>src/reconcile"] --> D["block replay<br/>src/replay"]
    D --> E["book"]
    D --> F["simulator"]
    D --> G["studies"]
    D --> H["Python, hftbacktest"]
```

1. **Check:** node checkpoints, or 28 cross-checks of Oxford's three files; any failure stops the run.
2. **Replay by block** in Hyperliquid's order: post-only, then cancels, then GTC and IOC. Integer prices, O(1) book updates.
3. **Simulate:** a hypothetical order fills when trades consume the queue ahead of it or cross its price.

Tests: 20 of 23 injected corruption kinds always caught, a reference matcher catches 13 seeded engine bugs and targeted tests 9 seeded priority-fee bugs, 1,085 of 1,095 mutants killed (a 2026-12-13 run on 0.1.2-era code; node, live and priority code added since was never mutation-tested) ([correctness.md](correctness.md)). Every number we had to correct: [corrections.md](corrections.md). Design: [DESIGN.md](../DESIGN.md). [Watch a replay in the browser](https://justinalick.com/projects/hyperghost/viewer/).

