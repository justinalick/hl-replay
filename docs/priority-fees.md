# What makers pay for post-only priority (`hl-replay priority-fees`)

**Question it answers:** if I pay for post-only (ALO) priority on Hyperliquid, what are others paying, where in the book, and what does a rate buy my order's queue place? It reads the rate every post-only order paid from your node's `replica_cmds`, joins it to the book diffs by oid, and gives the simulator those rates so a hypothetical order can pay one too.

ROADMAP M33. Code: `src/priority.rs`, `Simulator::with_alo_priority`; CLI `hl-replay priority-fees`; Python `hl_replay.read_replica`, `NodeReplay.priority_fees`, `simulate(alo_rate_bps=..., alo_rates=...)`; probe `examples/priority_effect.rs`.

## The rule, from Hyperliquid's docs

From [Priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees), "ALO priority":

- An order action carries a grouping `{"p": N}`; the rate is `N / 10^8` of the order's **resting notional** (so `p = 10000` is 1 bp). Grouping is only supported on order actions whose orders are all IOC or all non-reduce-only ALO. Modifies carry none.
- At each level, the tail made of orders placed in the last 400 ms is sorted by rate, highest first. A new order compares against that tail when it is placed; the window is continuous, not bucketed.
- **ALO priority fees are deducted when the order is placed, whether or not it fills.** The docs give the USDC value as `order_price * order_sz * rate`.
- The rates are in the `replica_cmds` files nodes record. The node's raw book diffs show where a paid add went (`insertBefore`), not what it paid.

## Run it

You need your node's by-block output and checkpoints (as for every command; run [`hl-replay check`](check.md) first), and the node's `replica_cmds` files for the same blocks (written by default, under `~/hl/data/replica_cmds/`). Hyperliquid also archives them in the requester-pays bucket `s3://hl-mainnet-node-data/replica_cmds/<start>/<date>/<height>.lz4`, about 2 GB per 10,000 blocks in December 2026 (about $0.18 in transfer each); decompress them first (`lz4 -d`, or `zstd -dc --format=lz4`).

```sh
hl-replay priority-fees ~/hl/data --checkpoints ~/l4_checkpoints --market BTC \
    --replica ~/hl/data/replica_cmds/2026-12-12T08:03:58Z/20261216/1260130000 ...
```

`--market COIN=szDecimals` with `--asset`, or `--markets <dir>`, for coins other than BTC (asset 0), ETH (1) and SOL (5); HIP-3 asset ids are `100000 + 10000 * dex index + coin index` (see [multi-market.md](multi-market.md)). `--json` for scripts. Only orders that rested are read: their oid is in the response's `resting` status. Only verified blocks are reported.

In Python:

```python
import hl_replay

rates = hl_replay.read_replica(replica_files, 0)          # BTC
replay = hl_replay.NodeReplay.from_node_dir("~/hl/data", "~/l4_checkpoints", "BTC", 5)
report = replay.priority_fees(rates)                      # same as --json
sim = replay.simulate(MyStrategy(), alo_rate_bps=0.08, alo_rates=rates)
sim.orders.select("priority_jumped", "priority_passed")   # size outbid / size that outbid you
sim.alo_priority_fees                                     # USDC, charged filled or not
sim.pnl["fees"], sim.pnl["net"]                           # both include it
```

## How the simulator uses the rates

With `with_alo_priority(own_rate, rates)` the simulator knows what every real post-only order paid. A hypothetical post-only order paying `own_rate`:

1. goes ahead of the orders at the back of its level that were placed less than 400 ms before it (counted between block times cut to whole milliseconds, which is what matches the node) and paid less (`priority_jumped`);
2. while its own 400 ms window is open, falls behind any later add at its level that paid more (`priority_passed`); an equal rate keeps time order;
3. is fixed in place once its window closes, or once the window of an older order it went ahead of closes, if that order still rests behind it.

An oid missing from `rates` counts as unpaid, so `rates` must cover the replayed blocks; the exception is an add the data shows jumping (`insertBefore`), which did pay something, so it is placed as it would be without rates (the lower bound below) rather than as unpaid. Without rates, the simulator falls back to the bounds it had before: adds the data shows jumping (`insertBefore`) go ahead (a lower bound), or every add in the window does (`assume_window_adds_paid`, the upper one).

## Results: BTC, ETH and SOL, 2026-12-16 19:00 to 21:00 UTC

Our own node's recording (blocks 1260135890 to 1260238002, verified against every checkpoint), and Hyperliquid's archived `replica_cmds` for the same blocks (11 objects, 23.8 GB). The data is private: it carries trader addresses. Only these aggregates are published.

**Check against the node's own placements.** Every add the node placed in front of a resting order (`insertBefore`) whose order was read from `replica_cmds` had paid a rate, and every time the order it went in front of had a known rate, that rate was lower. How many `insertBefore` adds had no order read was not counted in this run; the report now gives it (`insert_before_unjoined`), and it is 0 of 372 on the GOLD fixture:

| | adds with `insertBefore`, order read | of which unpaid | anchor's rate known | of which anchor paid as much or more |
|---|---:|---:|---:|---:|
| BTC | 502,775 | 0 | 500,311 | 0 |
| ETH | 214,397 | 0 | 213,488 | 0 |
| SOL | 146,489 | 0 | 144,462 | 0 |

That is the docs' sort rule, seen in 860,000 placements, and a check that rates and oids are joined right. The committed GOLD fixture repeats the check in CI (`tests/priority_fixture.rs`).

**Who pays, by distance from the best price** (share of resting post-only orders that paid; rates of the payers in bp of resting notional):

| BTC | adds | paid | p50 | p90 | p99 | max | fees, USDC |
|---|---:|---:|---:|---:|---:|---:|---:|
| new best price | 7,429 | 95.7% | 0.01 | 0.06 | 0.06 | 0.10 | 203 |
| at the best | 447,610 | 59.3% | 0.00 | 0.03 | 0.10 | 0.11 | 1,820 |
| 1 level behind | 172,247 | 55.0% | 0.00 | 0.01 | 0.06 | 0.11 | 358 |
| 2-4 behind | 420,757 | 38.3% | 0.00 | 0.00 | 0.06 | 0.11 | 363 |
| 5-9 behind | 502,849 | 16.6% | 0.00 | 0.00 | 0.04 | 0.11 | 152 |
| 10+ behind | 1,836,639 | 3.8% | 0.00 | 0.00 | 0.01 | 0.10 | 82 |
| all | 3,387,531 | 20.1% | 0.0008 | 0.011 | 0.077 | 0.11 | 2,978 |

| all levels | adds | paid | p50 | p90 | p99 | max | fees, USDC |
|---|---:|---:|---:|---:|---:|---:|---:|
| BTC | 3,387,531 | 20.1% | 0.0008 | 0.0111 | 0.0774 | 0.112 | 2,978 |
| ETH | 1,421,433 | 19.5% | 0.0010 | 0.0186 | 0.0606 | 0.080 | 814 |
| SOL | 1,132,159 | 23.7% | 0.0002 | 0.0017 | 0.0178 | 0.100 | 104 |

The two hours differ by under 2 points in the share that paid. Rates are small: the median payer on BTC pays 0.0008 bp, and nobody paid more than 0.12 bp. Paying is concentrated at the touch.

> **Awaiting a rerun:** the paid rows of the next table were computed before a fix to `Simulator::with_alo_priority` (see the [changelog](../CHANGELOG.md)): an order that had outbid an older one could still be passed after its place was locked. The fix can only lower "size that outbid it later" and raise fills. The unpaid row is not affected.

**What a rate buys** (`examples/priority_effect.rs`; rerun on 2026-12-25 after the node reader's class fix of 2026-12-24, every number unchanged: [corrections](corrections.md)): one lot bid at the BTC best bid every 100 blocks, canceled 100 blocks later, 770 that rested, latency 1 block:

| rate, bp | size it outbid at placement | size that outbid it later | size ahead after placement | probes with any fill |
|---:|---:|---:|---:|---:|
| 0 | 0 | 2.37 BTC | 14.00 BTC | 62.5% |
| 0.0008 (p50) | 3.33 BTC | 0.93 BTC | 10.83 BTC | 63.5% |
| 0.0111 (p90) | 4.40 BTC | 0.13 BTC | 9.80 BTC | 64.2% |
| 0.0774 (p99) | 4.71 BTC | 0.0014 BTC | 9.50 BTC | 66.5% |
| 1 | 4.71 BTC | 0 | 9.49 BTC | 67.1% |

Paying the p99 rate takes about a third off the size ahead and stops almost all later queue jumping; for this probe it raised the share of orders that filled by 4 points. On a one-lot order the fee is negligible (0.08 bp of about $0.44); on a real size it is still a fraction of a basis point.

## Limits

- **Two hours of one day, three coins.** The rates moved over the year the fees have been live (from 2026-04-13) and will move again; rerun on your own blocks.
- **Orders that never rested are not counted.** A post-only order rejected for crossing names no oid in its response. On BTC, 11.8 M post-only orders (paying or not) were rejected that way in these two hours, close to three for every one that rested. Whether a rejected order is charged is not in the data or the docs.
- **Modifies pay nothing.** They carry no grouping, so the orders a `batchModify` places are counted as unpaid. A single `modify` names no oid in its response; its placements are counted apart (`replica_modifies_unread`, 9,245 on BTC) and the joined counts leave them out.
- **The probe is a probe.** One lot, 100-block lifetime, at the best bid only, first order (nobody reacts to it). It shows the queue effect of a rate, not what a strategy earns: whether the fills a better place adds are good fills is not measured here.
- **The size ahead is from the data.** On node data the checkpoint lists every resting order, so the queue at placement is exact; whether a later add outbids the simulated order is exact too when `rates` cover the blocks.
