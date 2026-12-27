# Adding a data source or strategy

## A strategy

A strategy is a subclass of `hyperghost.Strategy` with one or two methods.
`simulate` calls them with a `Context`:

```python
import hyperghost

class JoinBid(hyperghost.Strategy):
    """Rest one bid at the best bid; move it when the touch moves away."""
    def __init__(self, size):
        self.size, self.oid = size, None

    def on_start(self, ctx):
        self.oid = ctx.submit("bid", ctx.best_bid, self.size, "alo")

    def on_block(self, ctx):
        mine = ctx.resting.get(self.oid)          # (side, px, remaining, ahead)
        if mine and mine[1] != ctx.best_bid:
            ctx.cancel(self.oid)
            self.oid = ctx.submit("bid", ctx.best_bid, self.size, "alo")
        elif self.oid not in ctx.open:          # filled or rejected: quote again
            self.oid = ctx.submit("bid", ctx.best_bid, self.size, "alo")

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
sim = r.simulate(JoinBid(0.5), latency=2)
print(len(sim.fills), "fills")
```

```text
81 fills
```

The `Context` gives you:

- the top of the book (`best_bid`, `best_ask`, `bid_size`, `ask_size`)
- the fills since the last call, as `(id, px, sz, liquidity)`
- `open`, which maps each id to `"pending"` or `"resting"`
- `resting`, which maps each id to `(side, px, remaining, ahead)`, where
  `ahead` is the size in front of you in the queue
- `ts_ns`, and `block`, which is a block *index* in the replay, not a chain
  height

Actions take effect `latency` blocks later.

To make the strategy sweepable:

1. Put it in an importable module, not a notebook cell.
2. Take its parameters as keyword arguments.
3. Name it in a sweep config as `"module:Class"`.

See [the research kit](kit.md). Its three baselines in
`hyperghost/kit.py` are about forty lines each and are worth reading first.

If you want to contribute a strategy as a baseline, it must:

- have a hand-computed test in `python/tests/test_kit.py`
- be documented in `docs/kit.md`
- beat none of the existing baselines by construction. A baseline is a
  reference point, not a tuned result.

## A data source

The simulator consumes one thing: a verified replay. There are three ways to
produce one. Pick the first that fits.

1. **Node files in the node's own layout.** If your source can write the
   files a Hyperliquid node writes, nothing needs to change:
   - `node_raw_book_diffs`, `node_fills` and optionally
     `node_order_statuses`, as by-block JSONL
   - L4 checkpoints

   `NodeReplay(diffs, fills, checkpoints, coin, sz_decimals, statuses=...)`
   loads them. `hyperghost check` verifies them. `scripts/build_dataset.py` cuts and pseudonymizes node output into that
   layout ([build and share an archive](build-an-archive.md)).
2. **A downloadable archive.** Add a fetcher to `hyperghost/data.py` next to
   `fetch_oxford` and `fetch_node`. A fetcher must:
   - check every file's sha256 and size against a manifest
   - write through `.part` files and resume
   - refuse unsafe paths
   - return the keyword arguments for a replay class

   It must raise `FetchError` with an instruction that says how to fix the
   problem. Add a `coverage()` entry so `data.coverage()` lists it, and add a
   test that serves a local mirror, as in `python/tests/test_fetch_node.py`.
3. **A new format.** Write a Rust loader in `src/source.rs` that yields
   `Event`s, then expose it in `python/src/lib.rs`. A new format must:
   - verify against a checkpoint, or say plainly in `report()` that it
     cannot (`blocks_unchecked`)
   - get a fixture under `tests/fixtures/` small enough for git
   - be listed in [data sources](data.md) with its limits

Never commit raw recordings or anything that identifies a wallet. The
[dataset privacy note](dataset.md#privacy) explains why pseudonyms are not
anonymity.
