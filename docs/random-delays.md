# Random order delays

**Question it answers:** how much of a backtest's PnL is luck in how fast your orders landed? With one constant `latency` every order is equally slow, and the run gives one number. With `Delays` each simulated order draws its delay from the ones you measured, and many runs give a range.

Code: `src/delays.rs`, `Simulator::with_delays`; Python `hyperghost.Delays`, `hyperghost.kit.delay_range`.

```python
import hyperghost
from hyperghost import Delays, kit

report = hyperghost.order_latency(["diffs.jsonl.gz"], "SOL", "orders.csv",
                                  fills=["fills.jsonl.gz"], per_order=True)
delays = Delays.from_report(report)           # read report["warnings"] first

sim = r.simulate(kit.JoinTouch(size=0.5), latency=delays, seed=7)   # one run; the same seed repeats it
out = kit.delay_range(r, lambda: kit.JoinTouch(size=0.5), delays, runs=200, maker_fee=0.00015)
out["net"], out["losing"], out["constant"]
```

The order log and its columns are described in [order-latency.md](order-latency.md). An integer `latency` means what it always did.

## Three kinds of action

| Kind | Actions |
|---|---|
| `cancel` | Cancels |
| `alo` | Post-only orders, and modifies |
| `taker` | IOC and GTC orders |

They are kept apart because Hyperliquid [says](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/optimizing-latency) that cancels and post-only orders sent at a time almost always execute before IOC and GTC orders sent at the same time, across several blocks. Put `tif` in your order log so that the report can tell them apart.

A kind you did not measure needs a constant, for example `Delays.from_report(report, taker=9)`. Without one it is an error: nothing is filled in from another kind. `Delays(cancel=3, alo=3, taker=7)` holds constants only and draws nothing.

## How a delay is drawn

Slow moments last. On the bundled SOL fixture, how far the node was behind is correlated 0.97 with itself 0.7 s later, 0.65 at 5 s, 0.24 at 11 s and not at all at 21 s. Drawing every order on its own would scatter those spells.

So the simulated window is cut into stretches of `run_ms` (default 30 s). Each stretch starts at a random point of your log, and an action sent some way into the stretch gets the delay of the sample of its kind nearest to the same distance past that point. A slow spell in the log stays a slow spell, for cancels and orders together. This is a block bootstrap in time.

A draw depends only on the seed and the block time, not on what the strategy did before. Two strategies run with the same seed face the same moments, so compare them seed by seed.

## What it shows on the bundled fixture

**The delays here are made up from the fixture's own clocks, because no real order log is public.** At each block the node wrote, a cancel or post-only order gets the shortest delay it could have had (median 4 blocks, 90th percentile 13), and a taker four blocks more. 200 runs, order size 0.5 SOL, fees of 1.5 bp maker and 4.5 bp taker, about 12 minutes of market. Reproduce with `python scripts/random_delays_demo.py`.

| Strategy | At the median delay | At the 90th percentile | Mean of the runs | 5% to 95% of runs | Runs that lose |
|---|---:|---:|---:|---:|---:|
| `JoinTouch` | $0.49 | −$0.00 | $0.18 | −$0.10 to $0.48 | 14% |
| `InventorySkew` (skew 0.002, limit 5) | −$0.25 | −$0.30 | −$0.19 | −$0.36 to −$0.01 | 95% |

- For `JoinTouch`, the one run at the median delay beats about 95% of the runs with drawn delays. A single backtest there would have reported a lucky number.
- Two runs at constant delays do not bracket the answer: for `InventorySkew` both are worse than the mean.
- **Keeping slow spells together did not widen the range here.** With every block drawn on its own the standard deviation is $0.207 against $0.181 for `JoinTouch`, and $0.106 against $0.104 for `InventorySkew`. We keep the stretches because they are how delays behave, not because they changed this result.

The dollar amounts are tiny and the window is 12 minutes. They show how the tool works, not whether either strategy makes money.

## What it can't tell you

- **The range is not a confidence interval for profit.** Every run sees the same market. Another day would move the result too, and nothing here says by how much.
- **Busy moments.** Real delays are worst when the chain is busiest. The draws do not know when the replayed window was busy, so a slow spell lands on a quiet minute as often as on a crash. For a strategy that is hurt most in busy moments the range is too kind.
- **Orders that were never measured.** Rejected orders and IOCs that did not trade have no landing block in the report. If those were your slow ones, the draws are too fast.
- **Your clock.** Delays are only as good as the send times: 20 ms moves the median by a block on SOL.
- **The unit travels badly.** Delays count blocks that touch the coin. Ones measured on a busy hour or on another coin are too long for a quiet one, in time.
- **Short logs.** Every stretch replays a piece of your log. Give it a log many times longer than `run_ms`: with one slow spell in it, that spell is the only one you will see.
- **Priority fees.** If your logged takers paid to go faster, that is already in their delays.
- **Orders of one kind sent after the same block share a delay.** Real ones can land in different blocks.

## What a strategy sees

An order's landing block is not shown to the strategy until it lands; no bot knows its own delay in advance. In `sim.orders`, `live_block` is null for an order that never landed.

A cancel can land before the order it cancels when the order drew the longer delay. It is then lost, as a cancel for an unknown order would be, and the order rests (`SimOrder::cancel_missed` in Rust; in Python `ctx.resting` still shows the order). A strategy that sends one cancel and assumes it worked can be left with an open order. `kit.PassiveThenCross` sends it again.

## Reproducing a run

`sim.assumptions["options"]["delays"]` records the seed, the number of samples, quantiles per kind and a SHA-256 of the samples, never the samples or an order id. `delays.to_dict()` is plain JSON, holds the delays with times counted from your first order, and can stand in for `latency` in `simulate` or in the config of `kit.sweep`, `backtest.break_even` or `backtest.walk_forward`. There every run draws with the one `seed`, so variants face the same moments, but each number is a single draw, and the result's caveats say so. It is still a trace of your trading activity, so keep it private.

Rust: `report.delays(run_ns, fixed)` builds a `Delays`, and `Simulator::new(...).with_delays(delays, seed)` uses it.
