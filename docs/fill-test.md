# Test your own fill simulator

You wrote a simulator, or you use someone else's. When it says your resting order filled, would the exchange have filled it? This gives you a recorded market, a list of real orders with the answers removed, and a scorer. Your simulator can be in any language: it reads two text files and writes one.

It tests one thing: **given everything that happened in the market, who got the trade?** That covers price-time priority, paid queue places, cancels ahead of you, partial fills, and cancels running before trades inside a block. It does not test latency, how others react to your order, or whether a strategy makes money.

```sh
pip install hyperghost
node=$(python -c "import hyperghost; print(hyperghost.node_fixture_dir())")
hyperghost fill-test make "$node" SOL 2 sol-test
your-simulator sol-test > fills.jsonl
hyperghost fill-test score sol-test fills.jsonl
```

New in 0.14.0.

This uses the 12 minutes of SOL that come with the package. For a longer test, give `make` a directory of your own node's files, the market and its size decimals. The recording needs a checkpoint before its first block, because the test needs every order that was already resting: hours in the Oxford format don't have that and are refused.

[`scripts/fill_test_reference.py`](../scripts/fill_test_reference.py) reads the files and answers a test in about 100 lines of plain Python. Start from it.

## How the answers are kept out

A held-out test that only deletes a real order has a known flaw: the trades that hit the order vanish with it, so even a perfect simulator misses them ([where the missing points go](fidelity-node.md)). Here the trades stay in. The market file says "a taker sold 12 at 141.20", never which orders bought, and your simulator has to work out who did.

The answers are in the directory too, in `answers.json`. This is a check you run on yourself, not a competition.

## The files

`market.jsonl` is one JSON array or object per line. Prices and sizes in all four files are decimal strings in multiples of 0.000001. Extra trailing zeros are allowed. The first line is the book before the first block, best price first and in queue order:

```
{"bids":[[oid,"px","sz"],...],"asks":[[oid,"px","sz"],...]}
```

Every other line is one block. `i` counts the blocks in the file, `height` is the chain's block number (`null` if the recording has none), `time_ns` is the block time:

```
{"i":7,"height":1260150010,"time_ns":1797535000123000000,"events":[...]}
```

Events come in the order the exchange ran them:

| Event | Meaning |
|---|---|
| `["add",oid,"bid","141.2","5"]` | A new order rests at the back of its price |
| `["add",oid,"bid","141.2","5",other]` | It rests directly in front of order `other` (a paid queue place) |
| `["cancel",oid]` | The order leaves with whatever it has left |
| `["cancel",oid,"skipped"]` | The same, by the exchange: the trade in the next `take` went past the order (its owner's own order came against it, say) and the exchange canceled it |
| `["resize",oid,"3"]` | Its size becomes 3, same queue place |
| `["take","bid","141.2","12"]` | Takers traded 12 against resting bids at 141.2 |
| `["take","bid","141.2","12","scheduled"]` | The same, by a TWAP slice, which runs before the block's cancels |

`orders.jsonl` is the list of orders to simulate, one per line. All are post-only:

```
{"id":1,"side":"bid","px":"141.2","sz":"5","place":[7,3],"cancel":19}
```

`place` is the block and how many of that block's events run before the order arrives. `cancel` is the block its cancel arrives in, with no position: when it takes effect inside the block is part of the test. `null` means that no cancel was seen. That is a hint (many of those orders filled), so a simulator must not read anything into it.

These orders are not in `market.jsonl`. They are unrelated real orders, not one trader's, and each one's answer comes from a market in which the others rested like anybody's. Nothing trades at a price while two of them rest there, so they never compete for a trade.

How to run them depends on your simulator:

- **It keeps one book and rests your orders in it like any others**, as the reference script does. Put all of them in one run: that is the real market again. Don't let two of them trade with each other or reject each other: a listed ask can arrive in the block where a listed bid at or above its price is canceled.
- **It simulates your orders beside a recorded market**, as hyperghost and hftbacktest do. Then each order has to be asked in a market that has the other listed orders in it. Ask in groups, and put the listed orders outside a group back into the market, where the list says they arrived and left. `fill-test run` and the hftbacktest example do that.

## What you write

One line of JSON per order, for every order, fills as block and size:

```
{"id":1,"fills":[[12,"2"],[15,"3"]]}
{"id":2,"fills":[]}
```

## Which orders are asked

Post-only orders from the recording that were added once, outlived the block they arrived in, were never resized or removed by the exchange, were not placed in front of another order, and had no order placed directly in front of them. Three kinds of order are left out, and `answers.json` has their count. An order canceled after a trade at its price in the same block, because the block number alone can't say which came first. An order canceled just before a TWAP slice that reaches its price (a scheduled cancel runs at the head of its block too), because here every scheduled trade runs ahead of its block's cancels. And an order that a trade went past, because the exchange skipped it and nothing here can say so. They come in three groups:

1. **Filled**: it traded.
2. **Passed over**: others traded at its side and price while it rested, and it got nothing. This is where the queue matters.
3. **Untouched**: nothing traded at its side and price while it rested.

All of group 1 is taken first, then group 2, then group 3, each in a fixed random order and up to a limit, skipping any order that would share a trade's side, price and block with one already taken. The groups are in `answers.json`. **The mix is chosen, so the share of orders that filled says nothing about the market.**

## How it is scored

These rules were committed before any simulator was scored, except one added on 2026-12-28: a fill before the placement block is an error.

- Each group is reported on its own. There is no single grade: thousands of easy orders would hide the ones that matter.
- **Filled:** how many your simulator filled at all, how many with the exact size, how many starting in the right block, and how much of the traded size it matched (for each order the smaller of yours and the real one).
- **Passed over** and **untouched:** how many your simulator filled anyway, and how much size.
- Fills after the block in which the real order ended are counted apart, as late, and don't count as filled.
- A missing order, an unknown or repeated id, a fill larger than the order, a fill before the placement block, or a block that isn't in the file is an error, not a low score.

Before it writes anything, `make` replays the recording and checks it against the recording's own checkpoints. Then it solves the test from the two public files alone, with plain price-time priority, and refuses to write a test whose real answers can't be reached that way.

Two rules for picking orders changed after the first run. Orders canceled after a trade in the same block are now left out, because the first SOL test could not be solved with them in. Orders may now share a price while nothing trades there; before, they could not share it at all.

On 2026-12-28 `make` learned about orders the exchange skips while matching. Its recording has such an order's cancel after the trade that went past it, and the test now has it before, marked `"skipped"`. Before, any recording with one was refused with "is not on the book": about one trade in a hundred goes past an order in the Oxford BTC sample. The last two kinds of order above are left out since then; one of either among the listed orders had the whole recording refused. Neither public recording has any of this, so both tests are the same files as before.

## Results on the two public recordings

| SOL, 10,000 blocks | Filled: found, of 293 | exact size | right block | traded size matched | Passed over: wrongly filled, of 102 | Untouched: wrongly filled, of 500 |
|---|---:|---:|---:|---:|---:|---:|
| Price-time priority (`queue` in the reference script) | 293 | 293 | 293 | 100% | 0 | 0 |
| Fill on any trade at the price (`touch`) | 290 | 272 | 281 | 99.9% | 100 | 0 |
| hyperghost, last in its block (the default) | 273 | 269 | 272 | 95.8% | 0 | 0 |
| hyperghost, first in its block | 282 | 281 | 281 | 98.6% | 4 | 0 |

| xyz:GOLD, 10,000 blocks | Filled: found, of 36 | exact size | right block | traded size matched | Passed over: wrongly filled, of 13 | Untouched: wrongly filled, of 500 |
|---|---:|---:|---:|---:|---:|---:|
| Price-time priority | 36 | 36 | 36 | 100% | 0 | 0 |
| Fill on any trade at the price | 36 | 34 | 32 | 100% | 13 | 0 |
| hyperghost, last in its block (the default) | 21 | 21 | 21 | 33.4% | 0 | 0 |
| hyperghost, first in its block | 34 | 34 | 33 | 98.3% | 0 | 0 |

**Ignoring the queue is easy to miss.** The `touch` rule finds nearly every real fill, so it looks right if you only check orders that filled. It also fills 100 of the 102 SOL orders that got nothing.

**What hyperghost gets wrong is the place in the queue, not the matching.** It is not told an order's place inside its block, because nobody knows that for an order that was never sent. It assumes last, or first if asked. Every filled order it missed but one had another order join its price behind it, either later in the same block or by paying to go in front. hyperghost puts those ahead of an order that paid nothing. The one other, on SOL, traded in the block it arrived in: that block ran more than one batch of orders, cancels and trades, the trade was in an early one, and the default puts the order in the last. The default gives up a lot on GOLD: 15 of the 36 filled orders, against 2 with the other assumption.

These are two windows of 12 minutes, eight hours apart, and 36 filled orders is few. Read the scores as a check of mechanics, not as how often a simulator is right in general.

Run hyperghost yourself with `hyperghost fill-test run sol-test`, or with `--first-in-block`. Each listed order is simulated on its own (`flow="per_order"`), because the list is a set of unrelated orders and not one trader's. The simulator reads books and fills rather than trades, so `run` first works out whom each trade would have hit without the orders it is asking about. It asks in rounds, and puts the listed orders outside a round back into the market as the ordinary orders they were, so that no answer depends on what else is in the list.

The simulator places an order by the batches of its block, which the files don't have, so `run` tells them from the kind of each event. One case it gets wrong: an order that arrived alone after its block's last trade is run ahead of that trade. No listed order of either recording is in that case.

The rows for hyperghost changed on 2026-12-28 ([corrections](corrections.md)). The mistakes were in how `run` set up the market for the simulator, not in the simulator.

## hftbacktest on the same test

[hftbacktest](https://github.com/nkaz001/hftbacktest) 0.9.4, the Rust crate, through [`examples/fill_test_hftbacktest.rs`](../examples/fill_test_hftbacktest.rs). The example reads the two public files and nothing else. These settings and limits were written down before the first score.

**Settings.** Its order-by-order (L3) feed with `L3FIFOQueueModel`, `NoPartialFillExchange`, zero latency, no fees, post-only (`GTX`) orders. It runs twice:

- *Exact place*: every event gets its own time, and each order arrives between the two events it really arrived between. A cancel arrives at the start of its block, or right after the last scheduled trade that can reach its order, if one runs before the block's first other trade. This is all that the test says, so it is the fairest score of its matching.
- *Before the block*: each order and cancel arrives just before its block's first event. This is what you get from a feed that has block times only, such as the one `hyperghost export hftbacktest` writes. Compare it with hyperghost's "first in its block".

**What its order-by-order feed and exchange model can't express**, so these are not errors in its code:

- A trade needs the id of the order it hit. The test doesn't give one, so the example works out whom each trade would have hit without the orders it is asking about, as hyperghost's own run does. Size that finds nobody trades with a made-up order at the back.
- Its own orders fill beside the feed's and take no size from them, and a post-only order of its own is rejected by the feed's prices alone. So the example asks in rounds, like hyperghost's run, with the listed orders outside a round put back into the feed.
- A paid place in the queue. The feed adds every order at the back, so an order that paid to go ahead stays behind the simulated order.
- A partial fill. hftbacktest has an exchange model with partial fills, but only for feeds of price levels (L2). For order-by-order feeds its Rust builder [stops at `unimplemented!()`](https://github.com/nkaz001/hftbacktest/blob/a244a14250b42d97fc305569c93c4117cd5e1dff/hftbacktest/src/backtest/mod.rs#L545-L547) and its Python one says ["L3PartialFillExchange is unsupported"](https://github.com/nkaz001/hftbacktest/blob/a244a14250b42d97fc305569c93c4117cd5e1dff/py-hftbacktest/src/lib.rs#L520-L526) (the same on its main branch on 2026-12-28). So here the first trade that reaches an order fills all of it, and an order that really got part of its size can't have the exact size.

**Results.** "Size it reports" is the size of its fills on the orders that really filled, next to what they really traded.

| | Filled: found | exact size | right block | size it reports | Passed over: wrongly filled | Untouched: wrongly filled |
|---|---:|---:|---:|---:|---:|---:|
| **SOL** | of 293 | | | real: 6,616 | of 102 | of 500 |
| hftbacktest, exact place | 293 | 176 | 293 | 13,232 | 15 | 0 |
| hftbacktest, before the block | 290 | 176 | 289 | 13,022 | 26 | 0 |
| hyperghost, first in its block | 282 | 281 | 281 | 6,521 | 4 | 0 |
| **xyz:GOLD** | of 36 | | | real: 2.67 | of 13 | of 500 |
| hftbacktest, exact place | 36 | 5 | 36 | 97.08 | 0 | 0 |
| hftbacktest, before the block | 35 | 5 | 34 | 97.00 | 0 | 0 |
| hyperghost, first in its block | 34 | 34 | 33 | 2.62 | 0 | 0 |

- **Its queue is right.** Told where each order arrives, it finds every real fill, in the right block. With block times only, it still finds more of them than hyperghost does.
- **Its sizes are not, on this data.** Many of these orders really got part of their size: 117 of the 293 on SOL and 31 of the 36 on GOLD. With order-by-order data it fills all of an order at the first touch, so it reports twice the size really traded on SOL and 36 times on GOLD. Orders of the smallest size can't have this error.
- **Paid places explain all 15 wrong fills at the exact place.** In each, the trade hit an order that came later and had paid to go ahead of the listed one, which the feed puts behind it. With block times only, 12 of the 26 are the same, and in the other 14 the trade hit an order that had joined earlier in the listed order's own block.
- Before the block, it misses three SOL orders that a TWAP slice filled in the block of their cancel: the slice runs before the block's cancels, but here the cancel comes first. Thirteen orders are rejected on arrival, because the last block's book still crosses them: twelve on SOL, none of which really filled, and one on GOLD that did.

This says how one version does with these settings on two short windows. It was not run on price levels (L2), where partial fills work but the queue is an estimate. Your own feed or exchange model can do better: both limits come from the feed's fields and the one L3 exchange model, not from the queue code.

One setting changed after the first run. Cancels first arrived at the end of a block that had no unscheduled trade, and one GOLD order filled wrongly against an order added in that block, after the real one was gone. That was the example's mistake, not hftbacktest's.

Three more of the example's mistakes were fixed on 2026-12-28, none of them hftbacktest's. It ran the whole list in one backtest on a feed without any listed order, so an order could rest where another listed order really stood in its way: before the block, two untouched SOL orders filled and one GOLD order was found, and all three are in fact rejected on arrival. It gave a taker's sweep one time even when a listed order arrived in the middle of it, and it sent a cancel ahead of a TWAP slice that the file lists later in the cancel's block. The last two changed no number here.

```sh
cargo run --release --example fill_test_hftbacktest -- sol-test > fills.jsonl   # or add --before-block
hyperghost fill-test score sol-test fills.jsonl
```

## What a good score doesn't show

- **That your fills are right for an order you never sent.** The recorded trades include size that traded at a price only because the real order was there. Without it, that taker might have paid the next price. The [held-out tests](fidelity-node.md) look at the problem from the other side.
- **Latency.** Your simulator is told the block each order and cancel lands in.
- **How others react**, fees, or whether a strategy makes money.
- **Orders that take.** Only post-only orders are asked.
- **That you didn't peek.** The answers are next to the questions.
