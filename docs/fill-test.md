# Test your own fill simulator

You wrote a simulator, or you use someone else's. When it says your resting order filled, would the exchange have filled it? This gives you a recorded market, a list of real orders with the answers removed, and a scorer. Your simulator can be in any language: it reads two text files and writes one.

It tests one thing: **given everything that happened in the market, who got the trade?** That covers price-time priority, paid queue places, cancels ahead of you, partial fills, and cancels running before trades inside a block. It does not test latency, how others react to your order, or whether a strategy makes money.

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

These orders are not in `market.jsonl`. Put all of them in one run: no two rest at the same side and price at the same time, so they never compete with each other.

## What you write

One line of JSON per order, for every order, fills as block and size:

```
{"id":1,"fills":[[12,"2"],[15,"3"]]}
{"id":2,"fills":[]}
```

## Which orders are asked

Post-only orders from the recording that were added once, outlived the block they arrived in, paid nothing for their place, were never resized or removed by the exchange, and that no other order was placed in front of. They come in three groups:

1. **Filled**: it traded.
2. **Passed over**: others traded at its side and price while it rested, and it got nothing. This is where the queue matters.
3. **Untouched**: nothing traded at its side and price while it rested.

All of group 1 is taken first, then group 2, then group 3, each in a fixed random order and up to a limit, leaving out any order that would rest at the same side and price at the same time as one already taken. The groups are in `answers.json`. **The mix is chosen, so the share of orders that filled says nothing about the market.**

## How it is scored

Fixed before any simulator was scored:

- Each group is reported on its own. There is no single grade: thousands of easy orders would hide the ones that matter.
- **Filled:** how many your simulator filled at all, how many with the exact size, how many starting in the right block, and how much of the traded size it matched (for each order the smaller of yours and the real one).
- **Passed over** and **untouched:** how many your simulator filled anyway, and how much size.
- Fills after the block in which the real order ended are counted apart, as late, and don't count as filled.
- A missing order, an unknown or repeated id, a fill larger than the order, or a block that isn't in the file is an error, not a low score.

Before it writes anything, `make` replays the recording and checks it against the recording's own checkpoints. Then it solves the test from the two public files alone, with plain price-time priority, and refuses to write a test whose real answers can't be reached that way.
