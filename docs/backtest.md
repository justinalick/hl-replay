# Is the profit real?

Who it is for: someone with a strategy that made money in one backtest. `hyperghost.backtest` asks four questions of it: how slow can my orders be before the profit is gone, can the profit be told apart from luck, does it hold on data it was not tuned on, and what does funding take. What it does not do: make the simulated fills more accurate. Every number here rests on `simulate` and its [limits](limits.md), and no interval below covers them.

## How slow can I be?

```python
from hyperghost import backtest

result = backtest.break_even({
    "strategy": "join_touch",                 # a kit baseline, or "module:Class"
    "params": {"size": 0.3},
    "latencies": [1, 2, 4, 8, 16],            # in blocks, fastest first
    "simulate": {"maker_fee": 0.00015},
    "windows": [{"label": "SOL", "fixture": "SOL"}],
})
result["break_even"], result["clear_to"], result["profitable_again"]
# (None, None, [2, 4, 8])
```

`break_even` and `walk_forward` start worker processes with `spawn`: in a script, call them under `if __name__ == "__main__":`, or pass `workers=1`.

On the bundled 12 minutes of SOL:

| Delay (blocks) | About | Net PnL (USDC) | 95% interval | Verdict |
|---|---|---|---|---|
| 1 | 86 ms | -0.11 | [-1.01, 0.79] | unclear |
| 2 | 172 ms | 0.15 | [-1.24, 1.53] | unclear |
| 4 | 343 ms | 0.29 | [-1.60, 2.18] | unclear |
| 8 | 686 ms | 0.14 | [-0.96, 1.25] | unclear |
| 16 | 1,372 ms | -0.08 | [-0.74, 0.57] | unclear |

Read alone, the net column says to be slower. The intervals say this window cannot rank the delays at all, so there is no break-even to report.

- **`break_even`** is the slowest delay at which net PnL is above zero there and at every faster delay tried. It is None when the fastest already loses. `reached_end` is True when no delay tried lost money: try slower ones.
- **`clear_to`** is the same, counting only delays whose whole interval is above zero. Rely on this one.
- **`profitable_again`** lists slower delays that make money after a faster one did not. That is usually noise, and a caveat says so.

A window is what [`kit.sweep`](kit.md#sweeps) takes: a fixture, `paths`, an archive, which is streamed, or hours of the free [July 2026 dataset](data.md#many-hours-of-july-2026). `data.july_2026_days` lists one window per day, and [ten days of SOL](july-days.md) shows the result. Several windows are added up, and each starts flat with a fresh strategy. For a fixed delay, `delay_ms` multiplies the block count by the average time between consecutive blocks that touch the coin. A stretch of N blocks contributes N − 1 intervals. Gaps between stretches are excluded. With no observed interval, or for a delay distribution, the estimate is null. Delays are longer when the coin is quiet ([limits](limits.md#latency_in_blocks)). To find your own delay, use [`order_latency`](order-latency.md).

## Is it luck?

```python
sim = r.simulate(MyQuoter(), latency=2, maker_fee=0.00015)
backtest.interval(r, sim)
# {'net': 0.145, 'low': -1.241, 'high': 1.531, 'verdict': 'unclear', 'buckets': 13, 'days': 1, ...}
```

The run is cut into minutes (`bucket_s`), and the PnL of each minute, marked at the mid, is one observation. The interval is Student's t on them. If neighboring minutes move together, it uses stretches of two minutes, then four, while at least 10 are left.

| Verdict | Meaning |
|---|---|
| `profit`, `loss` | The interval is all above, or all below, zero |
| `unclear` | An interval includes zero: the result cannot be told apart from luck |
| `too_short` | Fewer than 10 stretches made or lost money, or they move together at every length the window allows |
| `no_trades` | Nothing traded |

**With a few days of data, expect `unclear`.** Below five days, even a clear verdict is about the hours replayed, and the text says so.

`by_day` lists the net PnL of each UTC day. From five days up, `day_low` and `day_high` are a second interval, Student's t with whole days as the observations, and the verdict is `profit` or `loss` only when both intervals exclude zero. Minutes of one day share its trend, so an interval over minutes alone can call a few good days an edge. A day counts when it has more than half as many stretches of data as the day with the most. Short sessions of one length are days like any other. A first block stamped a moment before midnight, or a recording that runs an hour into the next day, is not a day: its PnL is counted with the nearest day that is, `days` and `by_day` leave it out, and `short_days` counts it. The rule counts stretches of `bucket_s`, so with a `bucket_s` of a whole day it cannot tell and every day counts.

How often a 95% interval holds the true value, on made-up PnL with no edge (3,000 series per cell, `scripts/backtest_coverage.py`):

| PnL per minute | 10 minutes | 20 | 60 | 240 |
|---|---|---|---|---|
| Normal | 94.8% | 94.2% | 95.2% | 94.7% |
| Heavy tails (t with 3 degrees) | 95.8% | 95.8% | 95.5% | 95.4% |
| Skewed: many small gains, few large losses | 89.6% | 91.5% | 93.2% | 93.7% |
| Volatility that clusters | 96.0% | 95.7% | 95.4% | 96.1% |
| Neighbors correlated 0.3 | 85.2% | 86.9% | 88.4% | 91.2% |
| Neighbors correlated 0.6 | 67.3% | 72.8% | 84.1% | 89.8% |

So it is too narrow when minutes carry over into one another, and on short windows of a strategy that earns little often and loses much rarely. Give a larger `bucket_s` if you expect either. Resampling the minutes at random with replacement, the usual alternative, was tried first and covers less: 89% on 10 normal minutes and 82% on 5.

## Does it hold on new data?

```python
result = backtest.walk_forward({
    "strategy": "inventory_skew",
    "grid": {"size": [0.3, 0.6], "skew": [0, 0.002]},
    "simulate": {"latency": 2, "maker_fee": 0.00015},
    "steps": backtest.split_archive("hl-data/sol-2026-12-16", 6),
    "train_steps": 2,           # tune on two steps, test on the next, move on by one
}, out="walk.json")
result["test"], result["folds"]
```

[`kit.sweep`](kit.md#sweeps) splits the data once. This does it at every step, so each stretch after the first `train_steps` is a test once. `"anchored": true` tunes on all earlier steps instead of the last few. A step can be a list of windows, for several markets over the same hours. A step that starts before the one before it ends is refused, in any market.

- **`test`** is every test step together, with an interval. This is the estimate.
- **`folds`** holds, for each test, the variant `chosen`, its `train` result and the correction for having picked it:
  - `best_by_luck`: what the best of the variants tried earns on average when none has an edge;
  - `train_net_marked_down`: the training net less that;
  - `luck_p`: how often luck alone does at least as well.

These three fields are null when training has too few active stretches or neighboring stretches still move together. Redrawing those stretches independently would discard that dependence.

The correction is White's reality check (*A Reality Check for Data Snooping*, Econometrica, 2000): each variant's average is removed, the same stretches of time are drawn for all of them, and the best total is kept, 2,000 times. Twenty variants that trade almost alike then count as about one try, not twenty, which formulas that take only the number of tries get wrong. On made-up variants with no edge, `luck_p` was 0.05 or less in 2% to 8% of 250 trials per setting, against the 5% it should be. With one variant `best_by_luck` is zero: there was nothing to pick from.

From five days of training up, whole UTC days are drawn and not the stretches inside them, for the reason the verdict has its interval over days: the stretches of one day share its trend. On made-up days where each variant has a level of its own, small enough that neighboring hours correlate only 0.11, drawing the hours gave a `luck_p` of 0.05 or less in 17% to 83% of trials with no edge. Drawing the days gave under 1% to 11%, highest for one variant over five days (`scripts/backtest_coverage.py`). So with five to ten days, read a `luck_p` near 0.05 as unclear.

It corrects for the grid it sees. If you look at `test`, change the grid and run again, `test` is a training number too, and nothing here can tell.

`out`, here and in `break_even`, writes the result with its config as strict JSON, which has no `inf` or NaN. A config that holds one is refused before any run is made: leave that setting out for its default, or give a large number.

## Funding

`Simulation.pnl` has no funding in it. Hyperliquid pays it every hour on the position held then: position × oracle price × rate, from longs to shorts when the rate is positive ([its docs](https://hyperliquid.gitbook.io/hyperliquid-docs/trading/funding)). A quoter that ends each hour flat pays nothing; a position carried for a day pays 24 times.

The rates are public:

```sh
curl -s https://api.hyperliquid.xyz/info -H 'Content-Type: application/json' \
  -d '{"type": "fundingHistory", "coin": "SOL", "startTime": 1797447600000, "endTime": 1797458400000}' > sol-funding.json
```

```python
backtest.funding(r, sim, "sol-funding.json")   # {'pnl': ..., 'net': ..., 'payments': [...]}
backtest.interval(r, sim, rates="sol-funding.json")
```

In `break_even` and `walk_forward`, give `"funding": {"SOL": "sol-funding.json"}`. An hour that found a position open and has no rate raises. Without rates, `unpaid_funding_hours` counts the payments left out, and the result's caveats say so.

The oracle price is not in node data, so the last mid before the payment stands in for it. Each payment is off by the perp's premium over the oracle, in proportion: a premium of 0.1% changes a payment by 0.1% of itself.

## Limits

- **Fills:** the simulator misses real fills and nobody reacts to your orders ([limits.md](limits.md)). The intervals are about luck in the hours replayed, not about that.
- **Delay:** one fixed delay per run. Real delays vary and bunch up; [drawn ones](random-delays.md) can be given instead, one draw per run.
- **Ending position:** marked at the mid, with no cost to close it.
- **Priority fees** are exact in total and spread over the orders that can have paid them, by notional, when PnL is cut into stretches.
- **Reproduce:** the result holds the config, its SHA-256 and the hyperghost version. The same config gives the same result, random draws included.
