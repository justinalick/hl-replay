# Cross-validation against oxarchive (M8)

hl-replay's book is compared with a second, independently written L4 reconstructor, fed the same Oxford diffs, after every block of the committed fixture.

**Result:** 1,776 of 1,776 blocks agree. No order is missing on either side, and no order differs in price or size. Each price level agrees on its order count, and its size agrees to within `f64` rounding. When one diff is withheld from the second reconstructor, the comparison fails, as it should.

**How much this proves:** a little. Read [What agreement does not show](#what-agreement-does-not-show) before citing it.

## The other reconstructor

[`oxarchive`](https://crates.io/crates/oxarchive) 1.20.0 is the Rust SDK of 0xArchive, a market-data vendor. It is MIT licensed (Copyright (c) 2026 0xArchive). DESIGN.md section 1 reviews it. Its `L4OrderBookReconstructor` keeps orders in a hash map keyed by oid and each level as a hash set of oids. Prices and sizes are `f64`. When a `new` diff crosses the book, it deletes every opposite order at a crossing price.

Only its public, offline API is used: `load_checkpoint_raw`, `apply_diff`, `bids`, `asks`, `derive_l2` and `bid_count`/`ask_count`. No oxarchive code is copied. No 0xArchive endpoint is called, and no 0xArchive data is fetched, stored or committed.

## How it runs

```
cd xval
cargo run --release              # the committed fixture
cargo run --release -- DIR       # an extract written by scripts/extract_oxford_fixture.py
cargo run --release -- --inject  # also run the injection check
```

`xval/` is a separate crate with its own workspace and lock file, because oxarchive depends on reqwest, tokio and native-tls. The library, its CI and the crates.io package never build oxarchive. The command exits non-zero on any difference.

Steps:

1. The diff file is parsed twice. hl-replay's parser reads it into exact fixed-point values. The cross-check also parses it as plain JSON into `f64` values, the way a user of oxarchive would.
2. hl-replay joins diffs, statuses and trades. The replay must pass all 28 reconciliation checks before anything is compared (ROADMAP rule 6).
3. oxarchive is loaded with hl-replay's seed orders as its checkpoint. These are the 1,982 orders resting before the first diff. The Oxford data has no snapshots, so the seeds are the only possible starting point.
4. hl-replay replays the fixture block by block. After each block, oxarchive gets every raw diff line up to that block's last event, in file order, through `apply_diff`. No non-resting oid set is passed.
5. The two books are compared:
   - **Orders:** the set of resting oids per side, and each common order's price and size. Values must be bit-for-bit equal after hl-replay's fixed-point values are converted to `f64`.
   - **Levels:** oxarchive's `derive_l2` is checked against hl-replay's level totals. The set of prices and each level's order count must be equal. Each level's size may differ by at most half a lot (0.000005 BTC).

## Result on the fixture

BTC, 2025-12-01 starting at 23:59:59.867 UTC on 2025-11-30, 180 s.

| | |
|---|---:|
| Diff lines fed to both | 173,367 |
| Seed orders | 1,982 |
| Blocks compared | 1,776 |
| Blocks where the books agree | 1,776 |
| Orders on one side only (summed over blocks) | 0 |
| Orders with a different price or size | 0 |
| Levels with a different count or size | 0 |
| Largest level-size difference | 3.6e-14 to 6.4e-14 BTC |
| `new` diffs on which oxarchive's crossing rule deleted orders | 0 |

The level-size difference is `f64` rounding in oxarchive's sum. That sum runs in hash-map order, and the order changes from run to run, so the last bits vary. Five runs gave values from 3.6e-14 to 6.4e-14 BTC. One lot is 1e-5 BTC.

### Every difference, explained

There are no differences to explain on the fixture. Two parts of oxarchive's design that could have caused one never come into play:

- **The crossing rule never fires.** No `new` diff crosses the book when it is applied, so oxarchive never deletes a resting order whole. By the time a `new` arrives, the diffs before it have already filled or removed every order it would cross. That is a property of the Oxford stream's order. Whether 0xArchive's own feed has the same order is not tested here.
- **`f64` level keys never split a level.** Both sides parse the same decimal strings to `f64`, so equal prices give equal bits. The `0.1 + 0.2` drift that DESIGN.md flags would need arithmetic on prices, and neither tool does any.

## The check can fail

A comparison that cannot fail proves nothing. `--inject` withholds the first diff of each kind from oxarchive alone, then reruns:

| Withheld from oxarchive | Blocks that differ (of 1,776) |
|---|---:|
| First `new` (line 0) | 2 |
| First `update` (line 108) | 19 |
| First `remove` (line 80) | 432 |

Each is caught, and the counts make sense. A missing `new` leaves out one order until its `remove`. A missing fill leaves one order oversized until it leaves the book. A missing `remove` leaves a stale order resting for the rest of the window.

## What agreement does show

- hl-replay applies every diff exactly once, with the right side, price and size. It drops none, duplicates none and moves none to the wrong side of a block boundary, despite its join to statuses, block grouping and in-block class sorting. Two parsers and two book implementations, written separately and with different number types, end every block in the same state.
- Exact fixed-point arithmetic and the level totals agree with a naive `f64` reconstruction, down to rounding.

## What agreement does not show

- **Not ground truth.** Both tools read the same diffs and start from the same seeds. If the diffs are wrong, or a seed size is wrong, both books are wrong in the same way. Only exchange snapshots can settle that, and the Oxford data has none (DESIGN.md D1).
- **Not the seed inference.** oxarchive is loaded with hl-replay's own seeds, so that inference is shared input, not checked.
- **Not queue order.** oxarchive keeps no time priority (a level is a hash set). The queue position inside a level, which the simulator depends on, is not compared. The README's reconciliation checks it: fills against the head of the best level, and adds in oid order.
- **Not the in-block sort.** The books are compared only at block ends. Any order of the same diffs inside a block reaches the same end state, so this says nothing about Hyperliquid's in-block ordering (cancels and post-only first) or the cancel-first study.
- **Not fills, trades or the simulator.** oxarchive reads neither statuses nor trades.
- **Not oxarchive on its own data.** Only its offline reconstructor on Oxford input is exercised, not its client or 0xArchive's feed.
- **Low power beyond the existing checks.** Most bugs this could catch, such as a dropped or mis-sized diff or a stale order, are already caught by the reconciliation's book invariants and its cross-stream checks. Its value is a second opinion from separate code, not a new kind of evidence.

## Scope

Only the committed three-minute fixture is checked, as M8 requires. The same command runs on any extract written by `scripts/extract_oxford_fixture.py`, but no hour has been run. The fixture takes about 7 s, most of it in oxarchive's `bids()`, `asks()` and `derive_l2`, which scan and sort the whole book on every call.
