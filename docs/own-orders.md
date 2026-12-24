# Replay your own orders (`hl-replay own-orders`)

**Question it answers:** if I backtest with hl-replay, how far can I trust its fills? It takes the orders you really sent, replays each one through the simulator as a hypothetical twin, and compares the twin's fills with the fills you really got. It is the most direct test of the fill model on your own flow.

ROADMAP M29. Code: `src/own.rs`; CLI `hl-replay own-orders`; Python `NodeReplay.own_orders`.

## What it does

For each of your orders that came to rest inside the replayed window:

1. The real order is hidden from the simulator (`Simulator::submit_replacing`). Its own fills, cancels and size changes never move or fill the twin. Everything else in the book is history as recorded.
2. A twin with the same side, price, size and time in force (post-only or GTC) is submitted, and lands at a block set by `k` (see Latency below). Like every hypothetical order, it is placed by Hyperliquid's batch sort: post-only after the batch's real post-only adds, then cancels, then GTC.
3. If you canceled the real order, the twin is canceled with the same delay. If the real order filled, the twin's fills are counted through the block the real order filled in (later, if the twin landed later).
4. The twin's fills are set beside the real ones.

The real fills come from the node's own data. No API call is made and nothing leaves your machine.

## Run it

You need your node's by-block output (`--write-raw-book-diffs --write-fills --batch-by-block`; add `--write-order-statuses` to get the real cancel reasons) and two or more L4 checkpoints. Run [`hl-replay check`](check.md) first and pick a clean window.

```sh
# Keep your address out of shell history and out of the repo:
echo 0xYOUR_ADDRESS > ~/.hl-replay-me     # one address per line; '#' comments

hl-replay own-orders ~/hl/data --checkpoints ~/l4_checkpoints \
    --market SOL --users-file ~/.hl-replay-me --from 1260150001 --to 1260160000
```

There are three ways to say whose orders to use. You can combine them.

| Option | Picks | Notes |
|---|---|---|
| `--user 0x…`, `--users-file f` | every order of those addresses in the book diffs | Best choice. Covers canceled orders too. |
| `--orders export.json` | every `oid` of `--coin` in a Hyperliquid info export | `historicalOrders` (latest 2,000 orders, canceled included) works. **`userFills` alone selects only orders that traded**, so it can't measure false fills. |
| Python `oids=[…]` | those oids | |

To get an export: `curl -s https://api.hyperliquid.xyz/info -H 'Content-Type: application/json' -d '{"type":"historicalOrders","user":"0x…"}' > export.json`. Limits are in the [info endpoint docs](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint): `userFills` returns the latest 2,000 fills and `historicalOrders` the latest 2,000 orders.

Other options: `--sent file.csv` (below), `--market COIN=szDecimals` (`--market xyz:GOLD=4`) or `--markets dir` for coins other than BTC, ETH and SOL (`--coin` with `--sz-decimals n` still works); checkpoints are read from the data directory unless `--checkpoints` names another (HIP-3 included, via [`docs/multi-market.md`](multi-market.md)), `--max-k n` (default 6) and `--json`. The text and the default JSON contain no oid, price or address. `--json --per-order` adds one row per order, with oids and prices. Treat that output as private.

Python:

```python
r = hl_replay.NodeReplay.from_node_dir("/data/hl", "/data/l4_checkpoints", "SOL", 2,
                                       from_block=1260150001, to_block=1260160000)
own = r.own_orders(users=[my_address], sent="sent.csv")   # or orders=..., oids=...
own.summary        # one row per k
own.orders         # one row per order and k (private)
own.best_k, own.tied_k, own.excluded, own.lag_blocks
```

## Reading the report

On the public fixture (`tests/fixtures/node`, SOL, 10,000 blocks), with pseudonym `0x…0f` as "the user":

```
hl-replay own-orders tests/fixtures/node --checkpoints tests/fixtures/node --coin SOL \
  --user 0x000000000000000000000000000000000000000f
```

```
orders given: 704  compared: 702  (no send times: k = 1 is the real timing, larger k delays the twin)
  compared with no order status for their cancel (taken as yours): 680
  not compared, resting at start: 2
traded 291.8900 in the data; 196.7500 at the orders' exact queue places (...)

  k  recall  false fills  agree  both  real-only  twin-only  neither  twin size  size err  first-fill err
  1   46.3%         0.0%   96.9%    19         22          0      661   196.7500     32.6%        0.00 blk
  2   46.3%         0.8%   96.2%    19         22          5      656   230.5800     44.2%        0.00 blk
  3   34.1%         1.1%   95.2%    14         27          7      654   175.0700     63.5%        0.00 blk
  ...
best k: 1
```

- **recall**: of the orders that really traded, the share whose twin traded. **false fills**: of the orders that did not trade, the share whose twin did. Read these two, not **agree**. At `k = 1` the twin sits at or behind the real order's place, where it can fill only on trades that would have filled the real order too, so 0% there is a consistency check, not evidence that the model never invents fills ([fidelity.md](fidelity.md#false-fills-a-consistency-check)); at larger `k` the twin lands later and can fill where the real order did not. A quoting strategy cancels most of its orders unfilled, so agreement is mostly "neither filled" and looks good whatever the model does.
- **size err** is `sum |twin − real|` of traded size over the real traded size. **best k** has the smallest size error. **tied** lists every `k` that scores the same, because the data can't tell them apart.
- **exact queue places** is what the orders would have filled at their real place in the queue, with the order itself hidden. If the twins at `k = 1` match it (as above: 196.75 and 196.75), the simulator's placement of a new order costs nothing here. The gap to the real 291.89 is flow that history shows only because your order was there: a taker that stopped inside your order leaves no trace behind it once your order is hidden. The simulator can't predict that flow, so it under-predicts your fills rather than inventing them. That matches the held-out test in [`fidelity-plan.md`](fidelity-plan.md).

## Latency: what `k` means

Node data records the block your order reached the book. It does not record when you sent it.

- **Without send times**, `k` is a delay. At `k = 1` the twin lands in the real order's block, and at `k` it lands `k − 1` blocks later (its cancel too). `k = 1` should match best. If a larger `k` matches better, the fill model is biased. It does not mean you are slow.
- **With send times** (`--sent`), `k` is a latency. The twin is sent when you sent the order and lands `k` blocks later, and the report gives your **measured** lag per order, in replay blocks and in chain blocks. Best `k` is then a fit: the constant latency to use in your backtests to reproduce your fills. File format: `oid,sent_ns[,cancel_sent_ns]`, ns since the epoch on your clock, one order per line, header optional. Your bot gets each `oid` back in the order response (`resting.oid`), so log it beside the send time. An order whose send time falls after its add block, or before the window, is set apart as `send time does not fit`. That usually points to clock skew or a mismatched oid.

`k` counts **replay blocks**, the blocks that touch the coin, as everywhere in the simulator. `lag_heights` gives the measured lag in chain blocks. On a busy coin the two are close. On a quiet one, one replay block can span many chain blocks.

**The measured lag here reads short, and `lag_heights` can read long.** This command works on replayed events, which carry the chain's block stamp, not the time your node wrote the block. A block is stamped before any node can read it (a median 245 ms, about three blocks, on the SOL fixture), so "the last block before you sent" includes blocks you had not seen, and the lag and the fitted `k` come out too short for a strategy that reads a node. `lag_heights` counts from the last block that touches the coin, not the last block, so on a quiet coin it is longer than the true chain lag. To measure latency for the simulator, use [`hl-replay order-latency`](order-latency.md), which counts from your node's write time over every block and needs no checkpoint. Use `own-orders` for what it is for: whether the fill model reproduces your fills.

## Orders not compared

Every order given is either compared or counted under one reason:

| Reason | Why |
|---|---|
| not in window | Its events are outside the replayed blocks, or it never rested (an IOC, or a GTC filled in full on arrival). |
| resting at start | Already on the book at the seeding checkpoint. Its add is not in the data. |
| paid priority fee | Placed with `insertBefore`. A twin pays no fee and would be placed differently. |
| placed by the exchange | TWAP slices and the like. You didn't send them. |
| resized | Cut without a trade (reduce-only clip). |
| removed by the exchange | Order statuses say the matching engine canceled it (margin, self-trade and so on). |
| added twice | The same oid was added more than once. |
| lived inside one block | Added and removed in one block. A twin joins the last batch of its block, so it can't stand in for it. |
| crossed on arrival | It took liquidity on arrival (in the data or as a twin). Only the resting part is in the book data. |
| too close to the end of the data | At the largest `k` its twin would land after the last block. |
| send time does not fit | See above. |

Without order statuses, every removal that isn't a fill is taken as your cancel. The report counts these (`cancel_reason_unknown`). Record statuses to split out the exchange's cancels.

## Still can't do

- Taker orders (IOC, or GTC that crossed) aren't compared. The book data shows only the resting part, and a twin's taker fills would need the book you actually hit, impact included.
- Orders that paid a priority fee aren't compared. The simulator's orders never pay one.
- Without send times there is no latency to fit. The best `k` only says whether the model is biased. With them, the lag is counted from block stamps and reads short ([order-latency.md](order-latency.md) measures it properly).
- One window at a time. An order that outlives the window is compared as "live" up to its end. Use windows that start before and end after the orders you care about.
- First order only. Nobody in history reacts to the twin, as with every hypothetical order (DESIGN.md section 7).
- Send times are matched by `oid`. Matching by `cloid` would need the order statuses' `cloid` field, which isn't read yet.
