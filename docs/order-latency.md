# Measure your order latency in blocks (`hyperghost order-latency`)

**Question it answers:** what should I set the simulator's `latency` to? The simulator takes it as an assumption: an order sent after block `t` lands in block `t + k`, or one drawn from the delays measured here ([random-delays.md](random-delays.md)). This command measures `k` from your own orders: for each one, the blocks between the last block your node had written when you sent it and the block it landed in.

ROADMAP backlog B8. Code: `src/order_latency.rs`; CLI `hyperghost order-latency`; Python `hyperghost.order_latency`.

**Not validated on a real order log.** No such log is public, and this project places no orders. The tests take a pseudonym in the public fixture as "the user" and build send times from the fixture's own clocks, which checks the counting and the clock handling, not that a real bot's log behaves as assumed here. Treat your first run as a test of the tool.

## The clock trap

Each line of node output carries two times:

- `block_time` is the chain's stamp for the block.
- `local_time` is your node's clock when it wrote the line.

Your strategy can react to a block only once it can read it. So the block you "sent after" is the last one your node had **written** when you sent, not the last one **stamped**. On the bundled SOL fixture (10,000 blocks from our own non-validator node), the node wrote a block a median 245 ms after its stamp (99th percentile 2.3 s), and blocks came 67 ms apart. When the node finished writing a block, about three later ones were already stamped.

Counting from block stamps treats those unseen blocks as seen and reports a latency that is too short. The same made-up orders read as follows. They are the 702 orders of pseudonym `0x…0f` in the fixture, each given a send time 30 ms before the stamp of the block it landed in; `tests/order_latency.rs` builds the log and pins these numbers.

| Counted from | median | 90th percentile | mean |
|---|---:|---:|---:|
| the node's write time (default) | 4 | 15 | 6.49 |
| block stamps | 1 | 1 | 1.00 |

Lags are in replay blocks. A backtest run at latency 1 on the strength of the second row would be acting on blocks its node had not yet received.

`own-orders --sent` counts the same way since 0.11.0 (before, it counted from block stamps over the coin's blocks and read short). It has none of the clock checks below, so use this command for the latency itself, and `own-orders` for whether the fill model reproduces your fills.

## Run it

You need your node's raw book diffs (`--write-raw-book-diffs --batch-by-block`) over the time you traded, and a log of your orders. No checkpoint is needed: nothing is replayed.

```sh
hyperghost order-latency ~/hl/data --market SOL --sent orders.csv --from 1260150001 --to 1260160000
# or name the files
hyperghost order-latency --diffs diffs.jsonl.gz --fills fills.jsonl.gz --market SOL --sent orders.csv
```

The hour file your node is still writing can end in a line cut off mid-write. That last line is skipped, in the diffs and in the fills, as the replay does. The skip also applies to a complete `.gz` whose text ends in a cut-off line (the replay, and so `own-orders`, refuses that file), while a damaged gzip stream is still an error.

The log is CSV with a header. Times are ns since the Unix epoch on your clock.

| Column | Needed | Meaning |
|---|---|---|
| `oid` | yes | The oid from the exchange's answer (`resting.oid` or `filled.oid`) |
| `sent_ns` | yes | When you sent the order |
| `ack_ns` | no | When the answer arrived. Lets the report check your clock against the chain's |
| `cancel_sent_ns` | no | When you sent its cancel. Measured only with the fills |
| `cancel_ack_ns` | no | Read, not used yet |
| `tif` | no | `Alo`, `Gtc` or `Ioc`. Splits the report by kind of action; Hyperliquid lets post-only orders and cancels run ahead of the others. Without it, an order with a taker fill counts as a taker and any other as post-only |

A file with no header is read as `oid,sent_ns,cancel_sent_ns`, the file `own-orders --sent` takes. A byte-order mark at the start of the file, which spreadsheets write when they save as "CSV UTF-8", is passed over, here and by `own-orders --sent`. Times in seconds, milliseconds or microseconds are not converted: every order then falls before the data, and the report says which unit it thinks it saw.

Options: `--fills` adds orders that only took liquidity (they leave no book diff; their first taker fill marks the block) and makes cancels measurable. `--clock-offset-ms x` is your clock minus the node's, if you know it. `--feed-delay-ms x` is the time from the node writing a line to your strategy having read it. `--basis block-time` counts from block stamps. `--json` prints the report with `sim_latency`; `--per-order` adds one row per order, with oids, so keep that output private. The text and the default JSON hold no oid, price or address.

Python:

```python
r = hyperghost.order_latency(["diffs.jsonl.gz"], "SOL", "orders.csv", fills=["fills.jsonl.gz"])
r["place"]["replay_blocks"]      # {lag: orders}
r["sim_latency"]                 # {"p50": 4, "p90": 15, "p99": 23}
r["warnings"], r["sensitivity"], r["clock"]
```

## Use it in the simulator

`place.replay_blocks` is the distribution in the simulator's unit: blocks that touch the coin. A lag of `k` there is `latency = k`: a simulated order sent after the same block lands in the same block.

With one constant latency, run your backtest at the median and again at the 90th percentile, and trust a result only if it holds at both. Rust: `report.sim_config(0.5)` and `report.sim_config(0.9)` give the two `SimConfig`s. Python: `simulate(..., latency=r["sim_latency"]["p50"])`.

To use the whole distribution, draw each order's delay from it: `Delays.from_report(r)` with a report made with `per_order=True`, then `kit.delay_range` for the range of PnL ([random-delays.md](random-delays.md)).

`chain_blocks` is the same lag in chain blocks, the unit [live mode](live.md)'s `place(latency=...)` takes. It is also the one to set beside wall-clock time. On a quiet coin few blocks touch it, so the replay lag sits at 1 or 2 whatever your delay: an order that took five chain blocks to land has replay lag 1 if none of the four before it touched the coin. That is right for the simulator, which only steps on blocks that touch the coin, and says little about how fast you are.

## Reading the report

```
SOL: 10000 chain blocks, 8259 touch the coin
basis: node write time (local_time)
clock offset 0.0 ms, feed delay 0.0 ms (both as given, not measured)
the node wrote a block 245 ms after its stamp (p99 2312 ms); blocks come 67 ms apart
by then later blocks were stamped: no order sent on reading a block can beat 4 replay blocks (p90 13), if the node's clock agrees with the chain's

orders: 701 measured of 702
  not measured, sent before the data starts: 1
  ...
  replay blocks p50 4 p90 15 p99 23 mean 6.49; chain blocks p50 5 p90 17 p99 26

on block time instead the orders would read p50 1 p90 1 mean 1.00: too short, do not use

if your clock is off (orders, replay blocks):
  shift ms  measured  landed-before-sent  p50  p90   mean
      -100       701                   0    3   14   5.36
       -20       701                   0    4   15   6.30
       +20       701                   0    5   15   6.74
      +100       701                   0    6   17   7.71

clock checks (they can show a clock is wrong, not that it is right):
  smallest send-to-landing time: 210.9 ms (negative: an order landed before its send time)
  send to answer, your clock only (702 orders): p50 70 ms, p90 70, p99 70, max 70
  your clock minus block time lies in [-30, 40] ms

simulator latency: 4 blocks (median), 15 (90th percentile). Run both.
```

(The made-up log above, on the SOL fixture. The long tail comes from the moments this node fell seconds behind, when an order sent on its newest block was many blocks late.)

- **The floor line** needs no order log. It counts how many blocks were already stamped each time the node wrote one. An order sent the instant you read a block can't land in a block stamped earlier, so on this node no strategy that reads the node's files can have latency under about 4. The simulator's default of 1 is not reachable from a node like this one.
- **If your clock is off** reruns the measurement with your clock moved. Here 20 ms moves the median by a block. Blocks come about 70 ms apart, so a clock error of tens of ms is a whole block of latency.
- **Clock checks** use only facts that must hold: an order can't land before it was sent, and its answer can't arrive before its block was stamped. With `ack_ns` they bound your clock against the chain's from both sides. The bounds are printed as logged; the warnings apply `--clock-offset-ms` first. A crossed or one-sided bound is printed as a `WARNING`.
- **Warnings** are printed first and are in `warnings` in the JSON. Read them before any number.

## What it can't tell you

- **Whether your clock agrees with the node's.** Everything rests on that, and the data can't confirm it. A clock that runs **ahead** of the node's shows up once it is far enough ahead that orders "land before they were sent". A clock that runs **behind** leaves no trace without answer times: every lag just reads longer. Run the bot on the node's host, or keep both on the same time source, and read the shift table as your error bar.
- **What the chain's block stamp means.** The check "your clock minus block time" assumes a block is stamped after its orders were sent and before they are answered. That is how a block proposer's clock would behave, but we have not verified it against Hyperliquid's implementation. It is printed as a check and never used to correct a lag.
- **A node that is not at the chain's head.** If the node wrote blocks a median of more than 2 s after their stamps, it was catching up or the files were written later, and its write time is no clock. The command then counts from block stamps and warns that the result reads short. The bundled `xyz:GOLD` fixture is such a recording (written minutes behind), so it can't be used to try this command.
- **Orders that never reached the book or traded.** A rejected order (a post-only order that would have crossed, a bad price) and an IOC that did not trade leave no book diff and no fill. They are counted as `order not in the data`, not measured. If your slowest orders are the ones rejected, the distribution is too kind. Reading the order statuses would fix this; it is not done.
- **Cancels that lost a race.** A cancel is measured only when the order was removed and did not trade in that block. Without order statuses, a removal by the exchange (margin, self-trade) is taken as your cancel. `cancel_ack_ns` is read but not used.
- **Why an order was slow.** The lag mixes your network path, the API server, the proposer and your node's own delay in writing blocks. It is the right number for a backtest that reads the same node, and it does not split into parts.
- **Latency you would have at another time, size or venue path.** The sample is the orders you sent. Latency is worst when the chain is busiest, which is when it matters most, and neither one constant `k` nor [random draws](random-delays.md) from the sample carry that.
- **Modifies.** A modify lands as a new oid; log that oid with the modify's send time to measure it as a placement.
- **Which copy of a block is right.** A node restart can write a block twice. A repeat is skipped; if its stamp or events differ from the first copy, the report counts it and warns, and still uses the first. `own-orders` refuses such files. Run `hyperghost check`.
- **Gaps.** No lag is measured across a break in block heights; such orders are counted under `gap in the data`. Run [`hyperghost check`](check.md) first.

## Orders not measured

| Reason | Why |
|---|---|
| order not in the data | No `new` diff and no taker fill for the oid: another coin, outside the files, rejected, or never rested or traded. |
| order added twice | The same oid was added more than once. |
| sent before the data starts | No block had been written by the send time. Start the files earlier. |
| landed in a block already seen at its send time | Impossible if the clocks agree: your clock is ahead, the offset is wrong, or the oid is not yours. One such order puts a `WARNING` on the whole report. |
| gap in the data between send and landing | Block heights skip in between. |
| cancel not measured without the fills | A removal can't be told from a fill. |
| canceled order not removed in the data | Still resting at the end of the files, or removed outside them. |
| order traded in the block that removed it | The fill may have removed it. |
