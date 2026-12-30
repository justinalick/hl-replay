# Strategy research kit

Who it is for: someone testing a quoting or execution strategy who wants a fair comparison: against simple baselines, across parameters, with the PnL split into where it came from, and judged on data the parameters were not chosen on. What they do today: write a `Strategy`, run `simulate` once, and read one net number. What it does not do: optimize for you, model other traders reacting to your orders, or close the gap to real fills (in the held-out test it recovers 64.1% of real fill notional on BTC, ETH and SOL, [fidelity-july.md](fidelity-july.md)).

## Baselines

| Baseline | What it does | Parameters |
|---|---|---|
| `kit.JoinTouch` | Rests `size` at the best bid and best ask and moves with them | `size`, `requote` (blocks between updates) |
| `kit.InventorySkew` | `JoinTouch` that moves both quotes by `skew` price units per unit held, against the position (the linear skew of Avellaneda and Stoikov 2008, without the volatility term), and stops adding past `max_position`. The quote that reduces the position steps inside the spread, never closer than one `tick` to the other side. With latency that quote can reach the other side by the time it lands, and a post-only order that would cross is rejected, so expect more rejected orders than `JoinTouch` (on the SOL fixture at latency 2 and size 0.3: 226, 231 and 237 at `skew` 0.002, 0.005 and 0.05, against 88) | `size`, `skew`, `max_position`, `tick` (the market's price step: the default 0.001 suits SOL, and a price off the market's grid raises), `requote` |
| `kit.PassiveThenCross` | Rests the whole order at the touch for `patience` blocks, cancels it, and once the cancel has landed (`latency` blocks later) sends what is left as one IOC at `limit` | `side`, `size`, `limit`, `patience` |

`PassiveThenCross` is the `fallback` arm of `hyperghost.policies.compare`, written as a `Strategy` so it can be swept. For a paired comparison of execution arms (IOC, slices, passive, fallback) on the same intent, use `policies.compare` and `policies.paired` ([execution-tools.md](execution-tools.md)).

## Where the PnL came from

```python
import hyperghost
from hyperghost import kit

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
sim = r.simulate(kit.JoinTouch(size=0.5), latency=2, maker_fee=0.00015, taker_fee=0.00045)
kit.decompose(r, sim, horizon_blocks=10)
# {'spread': 0.0055, 'markout': -0.2364, 'inventory': 0.9211, 'fees': 0.4478, 'net': 0.2424, ...}
```

For each fill of size q at price p (s = +1 for a buy, -1 for a sell), m0 the mid before the fill's block, mh the mid `horizon_blocks` blocks later and M the final mark:

- **spread** = Σ s (m0 − p) q: what the fills earned against the mid;
- **markout** = Σ s (mh − m0) q: how the mid moved against them soon after (adverse selection);
- **inventory** = Σ s (M − mh) q: what holding the position did after that;
- **fees**: maker, taker and post-only priority fees (a rebate is negative).

spread + markout + inventory − fees is `sim.pnl["net"]` exactly (`check` is the difference). Blocks are those that touch the coin, as in `sim.fills["block"]`. A fill fewer than `horizon_blocks` blocks before the end is marked at the last block instead, a shorter horizon; `horizon_truncated` counts those fills (0 in this example). On the fixture, `JoinTouch` earns almost nothing from the spread (it joins the queue at the touch), loses on markout and ends up long: its net is mostly inventory, which is luck, not edge. That is what the split is for.

## The range from random delays

`kit.delay_range(r, lambda: kit.JoinTouch(size=0.5), delays, runs=200)` simulates a strategy many times, each order's delay drawn from ones you measured, and returns the net PnL's mean and range, the share of losing runs, and what single runs at the median and 90th percentile delay would have said. The range is delay luck on one window, not a confidence interval: [random-delays.md](random-delays.md).

## Sweeps

```python
result = kit.sweep({
    "strategy": "inventory_skew",                      # a baseline name, or "module:Class"
    "grid": {"size": [0.3, 0.6], "skew": [0, 0.002]},
    "simulate": {"latency": 2, "maker_fee": 0.00015},
    "select": "net",
    "train": [{"label": "SOL 19:05-20:00", "archive": "hl-data/sol-2026-12-16", "blocks": [1260140001, 1260190000]}],
    "test":  [{"label": "SOL 20:00-20:51", "archive": "hl-data/sol-2026-12-16", "blocks": [1260190001, 1260230000]}],
}, out="sweep.json")
result["variants_tried"], result["chosen"], result["test"]
```

Sweeps and walk-forward tests count each distinct JSON value in a grid dimension once, in first-seen order. Repeating a value gives it no extra weight. The saved config keeps the original grid.

- Every variant runs on every training window, in parallel (one process each, `workers=` to cap them). The variant with the best total `select` on the training windows is chosen, and only it is run on the test windows.
- **Window weights.** Training scores sum each window once. Within each of `train` and `test`, windows of the same market must cover disjoint blocks. Consecutive windows can share their boundary checkpoint, and different markets can cover the same period.
- **Held out:** `sweep` refuses a config without test windows, or with a test window that starts before any training window ends, in any market. Block heights are one clock for every market, so a BTC test window in the same hours as an ETH training window, or a test day before the training day, is refused: the variant would be chosen on data from the test's own period. Split one archive by `blocks` as above, or use archives from different days when there are several ([dataset.md](dataset.md)).
- **Report `variants_tried`.** The best of many variants is biased upward on the data it was chosen on; the result says how many were tried, and its caveats say so.
- **Reproduce:** the result holds the config and its SHA-256. `kit.sweep(json.load(open("sweep.json"))["config"])` gives the same rows: the simulator is deterministic. Relative paths in the config are read from the working directory, so run it from the same directory, or use absolute paths.
- A window is `{"fixture": "SOL"}`, `{"paths": <NodeReplay arguments>}`, `{"archive": <a fetch_node directory>}` or `{"july_2026": "SOL", "start": "2026-07-22T00:00Z", "hours": 24, "dir": "july"}`. The last is hours of the free July 2026 dataset, run as one where they can be joined ([data.md](data.md#many-hours-of-july-2026)); its rows also hold `market`, `stretches` (each run, with its net PnL and why it ended), `left_out` (hours in no result) and `early` (hours before paid queue places were recorded). All variants share one pass over such a window. An archive window uses only the intervals on disk, so a `fetch_node(..., blocks=...)` fetch covers just what it fetched. Add `"blocks": [from, to]` to use only the intervals that overlap those blocks. Archives are streamed one checkpoint interval at a time (`simulate_segments`), so a window can be many hours.
- **The result:** `config`, `config_sha256`, `variants_tried`, `windows` (for each window: its market, the checkpoint it starts from, its last block and, for an archive, `files_sha256` over the manifest SHA-256s of the files it read; compare these before calling two results reruns of one another), `chosen` (the parameters), `train` (one row per variant and window), `test` (one row per test window, for the chosen variant) and `caveats`. Each row holds:
  - `window`, `params`, `blocks`, `fills`, `position`
  - `spread`, `markout`, `inventory`, `fees` and `net`, as `decompose` defines them
  - `horizon_truncated`, the fills whose markout ran to the end of the window instead of the full horizon. Read it against `fills` before comparing `markout` across rows: in a short held-out window most fills can be cut short, and such a fill's markout runs to the last block, so it holds what would otherwise be that fill's inventory term
  - `gross`

  `select` names the row field to maximize on the training windows: `net` by default, or another numeric field such as `spread` or `gross`. The config is checked before anything runs: an empty `train` list or a `select` that is not a numeric row field raises. With `out`, so does a config that holds `inf` or NaN: the result is saved with its config as strict JSON, which has neither. Leave that setting out for its default, or give a large number.
- Workers are started with `spawn`: in a script, call `sweep` under `if __name__ == "__main__":`. A custom strategy must be importable (`"mypackage.module:Class"`).

## Limits

- Fills lean conservative: in the held-out test on BTC, ETH and SOL the simulator recovers 64.1% of real fill notional, 94% of what is left to find once the real order is hidden, and makes almost no false fills ([fidelity-july.md](fidelity-july.md)). It is not the share of your own fills it finds ([why](fidelity.md#why-the-held-out-test-is-a-floor), [limits.md](limits.md)). Several orders open at once share what traded, each traded lot filling at most one of them ([limits.md](limits.md#no_reaction)); the kit's own strategies rest at most one per side. Priority-fee orders are tested on two hours of one evening ([fidelity-paid.md](fidelity-paid.md)). Other traders do not react to yours.
- Each row is one window. With a few days of data, the test rows are anecdotes, not estimates of a distribution: show every row. [backtest.md](backtest.md) puts an interval on a result, repeats the split over several steps, and corrects the winner for the number of variants tried.
- PnL leaves out funding payments. `backtest.funding` adds them ([backtest.md](backtest.md#funding)).
