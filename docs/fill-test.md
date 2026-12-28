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

New since 0.13.0. Until the next release, install from the repository instead: `pip install "hyperghost @ git+https://github.com/justinalick/hyperghost#subdirectory=python"` (needs Rust).

This uses the 12 minutes of SOL that come with the package. For a longer test, give `make` a directory of your own node's files, the market and its size decimals. The recording needs a checkpoint before its first block, because the test needs every order that was already resting: hours in the Oxford format don't have that and are refused.

[`scripts/fill_test_reference.py`](../scripts/fill_test_reference.py) reads the files and answers a test in about 100 lines of plain Python. Start from it.

## How the answers are kept out

A held-out test that only deletes a real order has a known flaw: the trades that hit the order vanish with it, so even a perfect simulator misses them ([where the missing points go](fidelity-node.md)). Here the trades stay in. The market file says "a taker sold 12 at 141.20", never which orders bought, and your simulator has to work out who did.

The answers are in the directory too, in `answers.json`. This is a check you run on yourself, not a competition.

## The files

`market.jsonl` is one JSON array or object per line. Prices and sizes are decimal strings. The first line is the book before the first block, best price first and in queue order:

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
| `["resize",oid,"3"]` | Its size becomes 3, same queue place |
| `["take","bid","141.2","12"]` | Takers traded 12 against resting bids at 141.2 |
| `["take","bid","141.2","12","scheduled"]` | The same, by a TWAP slice, which runs before the block's cancels |

`orders.jsonl` is the list of orders to simulate, one per line. All are post-only:

```
{"id":1,"side":"bid","px":"141.2","sz":"5","place":[7,3],"cancel":19}
```

`place` is the block and how many of that block's events run before the order arrives. `cancel` is the block its cancel arrives in, with no position: when it takes effect inside the block is part of the test. `null` means that no cancel was seen. That is a hint (many of those orders filled), so a simulator must not read anything into it.

These orders are not in `market.jsonl`. Put all of them in one run: nothing trades at a price while two of them rest there, so they never compete for a trade.

## What you write

One line of JSON per order, for every order, fills as block and size:

```
{"id":1,"fills":[[12,"2"],[15,"3"]]}
{"id":2,"fills":[]}
```

## Which orders are asked

Post-only orders from the recording that were added once, outlived the block they arrived in, were never resized or removed by the exchange, were not placed in front of another order, and had no order placed directly in front of them. Orders canceled after a trade at their price in the same block are left out, because the block number alone can't say which came first; `answers.json` has their count. They come in three groups:

1. **Filled**: it traded.
2. **Passed over**: others traded at its side and price while it rested, and it got nothing. This is where the queue matters.
3. **Untouched**: nothing traded at its side and price while it rested.

All of group 1 is taken first, then group 2, then group 3, each in a fixed random order and up to a limit, skipping any order that would share a trade's side, price and block with one already taken. The groups are in `answers.json`. **The mix is chosen, so the share of orders that filled says nothing about the market.**

## How it is scored

These rules were committed before any simulator was scored:

- Each group is reported on its own. There is no single grade: thousands of easy orders would hide the ones that matter.
- **Filled:** how many your simulator filled at all, how many with the exact size, how many starting in the right block, and how much of the traded size it matched (for each order the smaller of yours and the real one).
- **Passed over** and **untouched:** how many your simulator filled anyway, and how much size.
- Fills after the block in which the real order ended are counted apart, as late, and don't count as filled.
- A missing order, an unknown or repeated id, a fill larger than the order, or a block that isn't in the file is an error, not a low score.

Before it writes anything, `make` replays the recording and checks it against the recording's own checkpoints. Then it solves the test from the two public files alone, with plain price-time priority, and refuses to write a test whose real answers can't be reached that way.

Two rules for picking orders changed after the first run. Orders canceled after a trade in the same block are now left out, because the first SOL test could not be solved with them in. Orders may now share a price while nothing trades there; before, they could not share it at all.

## Results on the two public recordings

| SOL, 10,000 blocks | Filled: found, of 293 | exact size | right block | traded size matched | Passed over: wrongly filled, of 102 | Untouched: wrongly filled, of 500 |
|---|---:|---:|---:|---:|---:|---:|
| Price-time priority (`queue` in the reference script) | 293 | 293 | 293 | 100% | 0 | 0 |
| Fill on any trade at the price (`touch`) | 290 | 272 | 281 | 99.9% | 100 | 0 |
| hyperghost, last in its block (the default) | 274 | 270 | 273 | 96.0% | 1 | 1 |
| hyperghost, first in its block | 282 | 281 | 281 | 98.6% | 4 | 1 |

| xyz:GOLD, 10,000 blocks | Filled: found, of 36 | exact size | right block | traded size matched | Passed over: wrongly filled, of 13 | Untouched: wrongly filled, of 500 |
|---|---:|---:|---:|---:|---:|---:|
| Price-time priority | 36 | 36 | 36 | 100% | 0 | 0 |
| Fill on any trade at the price | 36 | 34 | 32 | 100% | 13 | 0 |
| hyperghost, last in its block (the default) | 22 | 21 | 21 | 33.7% | 0 | 0 |
| hyperghost, first in its block | 35 | 34 | 33 | 98.6% | 0 | 0 |

**Ignoring the queue is easy to miss.** The `touch` rule finds nearly every real fill, so it looks right if you only check orders that filled. It also fills 100 of the 102 SOL orders that got nothing.

**What hyperghost gets wrong is the place in the queue, not the matching.** It is not told an order's place inside its block, because nobody knows that for an order that was never sent. It assumes last, or first if asked. Every filled order it missed had another order join its price behind it, either later in the same block or by paying to go in front. hyperghost puts those ahead of an order that paid nothing. The default gives up a lot on GOLD: 14 of the 36 filled orders, against 1 with the other assumption.

These are two windows of 12 minutes, eight hours apart, and 36 filled orders is few. Read the scores as a check of mechanics, not as how often a simulator is right in general.

Run hyperghost yourself with `hyperghost fill-test run sol-test`, or with `--first-in-block`. The simulator reads books and fills rather than trades, so `run` first works out whom each trade would have hit had the listed orders never existed.

## hftbacktest on the same test

[hftbacktest](https://github.com/nkaz001/hftbacktest) 0.9.4, the Rust crate, through [`examples/fill_test_hftbacktest.rs`](../examples/fill_test_hftbacktest.rs). The example reads the two public files and nothing else. These settings and limits were written down before the first score.

**Settings.** Its order-by-order (L3) feed with `L3FIFOQueueModel`, `NoPartialFillExchange` (the only exchange model it has for L3), zero latency, no fees, post-only (`GTX`) orders. It runs twice:

- *Exact place*: every event gets its own time, and each order arrives between the two events it really arrived between. Cancels arrive just before the block's first unscheduled trade. This is all that the test says, so it is the fairest score of its matching.
- *Before the block*: each order and cancel arrives just before its block's first event. This is what you get from a feed that has block times only, such as the one `hyperghost export hftbacktest` writes. Compare it with hyperghost's "first in its block".

**What its feed can't express**, so these are not errors in its code:

- A trade needs the id of the order it hit. The test doesn't give one, so the example works out whom each trade would have hit had the listed orders never existed, as hyperghost's own run does. Size that finds nobody trades with a made-up order at the back.
- A paid place in the queue. The feed adds every order at the back, so an order that paid to go ahead stays behind the simulated order.
- A partial fill. The first trade that reaches an order fills all of it, so an order that really got part of its size can't have the exact size.

## What a good score doesn't show

- **That your fills are right for an order you never sent.** The recorded trades include size that traded at a price only because the real order was there. Without it, that taker might have paid the next price. The [held-out tests](fidelity-node.md) look at the problem from the other side.
- **Latency.** Your simulator is told the block each order and cancel lands in.
- **How others react**, fees, or whether a strategy makes money.
- **Orders that take.** Only post-only orders are asked.
- **That you didn't peek.** The answers are next to the questions.
