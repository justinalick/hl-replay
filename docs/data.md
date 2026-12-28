# Data without a node

hyperghost needs order-by-order (L4) data. This page lists what you can get without running a Hyperliquid node, what it costs to fetch, and what you cannot get without a node.

## What exists

| Source | Coins | Time (UTC, inclusive) | Matching rules | How to get it |
|---|---|---|---|---|
| July 2026 dataset (Zhai) | BTC, ETH, SOL, HYPE, ZEC, LIT, WLD, XRP, NEAR, PUMP | 2026-07-01 00:00 to 2026-07-31 06:59:59, 706 hours | July 2026: priority fees, paid queue places | `hyperghost.data.fetch_july_2026`, one hour or less from the start of an hour; `fetch_july_2026_hours`, any number of hours |
| Oxford L4 dataset | BTC, ETH, SOL | 2025-12-01 00:00 to 2025-12-31 23:59:59 | December 2025: no priority fees, no ALO priority | `hyperghost.data.fetch_oxford`, one window of up to 3,590 s from the start of an hour |
| Bundled Oxford fixture | BTC | 2025-11-30 23:59:59.867476878 to 2025-12-01 00:02:59.857930023 (first and last order status) | December 2025 | `hyperghost.fixture_paths()` |
| Bundled node fixture | SOL | 2026-12-16 19:16:30.97 to 19:28:19.42 (blocks 1260150001 to 1260160000) | Current, priority placements included | `hyperghost.node_fixture_paths()` |
| Bundled node fixture | xyz:GOLD (HIP-3) | 2026-12-17 03:43 to 03:54 (blocks 1260580001 to 1260590000) | Current, with order statuses | `hyperghost.node_fixture_paths("xyz:GOLD")` |
| Your own node | Any perp or HIP-3 market | From when you start it | Current | [usage.md](usage.md#from-your-node), [live.md](live.md), [extract.md](extract.md) |

The same table is available in code, as JSON-safe dicts. Each carries `"schema": 1`; keys may be added, and a key's meaning changes only with the schema number.

```python
from hyperghost import data

for source in data.coverage():
    print(source["source"], source["name"], source["coins"], source["start"], source["end"])
```

The July 2026 dataset is: D. Zhai, "Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset", Zenodo record 24563234, [doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234) (paper: arXiv:2608.04373), licensed [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

The Oxford dataset is: J. Albers, M. Cucuringu, S. Howison, A. Y. Shestopaloff, "An Open Book: Level 4 Order Book Data from the Hyperliquid Exchange", Zenodo record 18184441, [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441) (paper: SSRN 6465720), licensed [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Its archives hold every hour of December 2025. Some hours have faults in the dataset's files. The cancel-first study found 39 among the 720 coin-hours it sampled (10 days), the same 13 hours for all three coins ([m9-hours.tsv](m9-hours.tsv), status `excluded:...`; [cancel-first.md](cancel-first.md)). `fetch_oxford` refuses these hours before any network request (`hyperghost.data.KNOWN_BAD_HOURS`, and `known_bad_hours` in `coverage()`):

| Date | Hours (UTC) | Fault |
|---|---|---|
| 2025-12-09 | 11 | member ends early |
| 2025-12-09 | 12 | statuses out of order |
| 2025-12-12 | 17, 18 | member ends early |
| 2025-12-18 | 14, 15 | statuses out of order |
| 2025-12-18 | 16 | crossed book |
| 2025-12-21 | 13, 14 | statuses out of order |
| 2025-12-21 | 15 | member ends early |
| 2025-12-30 | 18, 19 | statuses out of order |
| 2025-12-30 | 20 | member ends early |

The other 21 days were never checked hour by hour, so they may hold more faulty hours. Those fail during the fetch (statuses out of order, a member that ends early) or when `OxfordReplay` loads them (a crossed book).

## An hour of July 2026

```py
from hyperghost import data
import hyperghost

paths = data.fetch_july_2026("SOL", "2026-07-25T07:00Z", dest="july")
r = hyperghost.OxfordReplay(*paths, coin="SOL")   # same three inputs as the Oxford data
print(r.report)
```

(This block is not run in CI, because it downloads from Zenodo.)

No account, key or node. The dataset stores each hour as its own compressed file, so a fetch is three range requests (the coin's order statuses, and the book diffs and trades of all ten coins), or six to nine where the window sits in two or three files. SOL at 2026-07-01 00:00 was 72 MB and 46 seconds. `minutes=10` stops early and downloads less; `max_bytes` caps a fetch. The files are published, checked and reused as described for `fetch_oxford` below.

**Use hours from 2026-07-18 08:00 UTC on.** 20 hours drawn at random from those the fetcher accepts, all ten coins, 200 market-hours, loaded with every check of `OxfordReplay`:

| Hours | Loaded | Failed a check |
|---|---:|---:|
| 7 before July 18, 08:00 | 55 | 15 |
| 13 from then on | 129 | 1 (PUMP, see "PUMP sizes") |

**What to know before you use it:**

- **No checkpoints.** Nothing compares the book with the exchange's own. The checks are those of the Oxford data: each stream against the other two ([correctness.md](correctness.md)). An order that rests untouched through the window is not seen, so the queue ahead is a lower bound ([limits.md](limits.md#queue_ahead_incomplete)).
- **Paid queue places.** From 2026-07-18 07:19:34 UTC (block 1,076,892,548) the book diffs name the order that a paid post-only order goes in front of (`insertBefore`), and the replay applies it. Earlier diffs do not, although priority fees were live. That is why those hours fail, and an earlier hour that loads can still have wrong queue places that no check sees. The fetcher warns about them. The rate paid is not in the data.
- **Orders placed before the window** have no such record in it. One is moved ahead only when a trade shows it was, and only past orders placed at most 400 ms before it, or past an order that triggered in the same millisecond. `report["seeds_moved_ahead"]` counts them; they occur in about 1 market-hour in 9. One that never trades keeps its place by order id.
- **Who paid as a taker** is not in the trades, so simulated takers go after the real ones in every block ([limits.md](limits.md#priority_fees_unpaid)).
- **Hours refused before a download** (`unavailable_hours` in `coverage()`): 22 with no files (July 28 07:00 to July 29 04:59; the data ends July 31 at about 06:20) and 27 whose source file ends early.
- **Files are named by when the author's node wrote them**, not by block time. On busy days the node was behind, by 81 minutes at worst: the file named 22:00 on July 29 starts at 20:38. The fetcher picks and cuts files by block time.
- **Lost blocks.** Where the node was restarted, blocks are missing: 33 minutes on July 27 from 15:05, and more at 17:00 that day. A restart can also write blocks twice, out of order. The fetch then fails and says why. They were not searched for over the whole month.
- **A pause of the chain is not lost data.** On July 25 at 07:34:43 no block came for 62 seconds, and the block numbers run on. Loaded alone, that hour raises a time gap in `simulate`; in a run over many hours (below), where the numbers were checked, it does not.
- **Trades that are not on the book.** Transfers between vaults are in the trade files with order ids that no order has (LIT, July 22 20:00). They are left out and counted in `report["trades_off_book"]`.
- **PUMP sizes.** The status files store a size above 536,870,911 as `0xFFFFFFFF`, so a PUMP hour with an order that large fails.
- **Rejected orders** are separate files in the dataset. `data.fetch_july_2026_rejected(coin, start, dest=...)` fetches an hour of them (post-only orders that would have crossed, IOC orders with nothing to match, margin and limit rejections). No replay reads them.

## Many hours of July 2026

```py
from hyperghost import backtest, data
import hyperghost

data.fetch_july_2026_hours("SOL", "2026-07-22", 48, dest="july", progress=print)

for stretch in data.july_2026_stretches("SOL", "2026-07-22", 48, dest="july"):
    sim = hyperghost.simulate_segments(stretch, MyQuoter(), latency=4, maker_fee=0.00015)

days = data.july_2026_days("SOL", "2026-07-22", "2026-07-23", dest="july")   # one window per UTC day
backtest.break_even({"strategy": "join_touch", "params": {"size": 1}, "latencies": [1, 4, 16], "windows": days})
```

**The fetch** can be stopped and called again: hours on disk are kept, a connection that fails is tried again, and an hour the dataset does not have, or has with lost blocks, is reported in `left_out` instead of failing the rest. The book diffs and trades hold all ten coins and are most of the download, so name every coin you want in one call. How long a day takes depends on Zenodo: 5 to 25 minutes here.

**The run** keeps position, open orders and queue places from hour to hour with one hour in memory. The dataset has no snapshots to check that against, so two hours are joined only if

1. no block between them is missing,
2. every older order the second hour touches is on the book the first one ended with, at the same price and size, and
3. the second hour passes every check of `OxfordReplay` on that book, so each fill takes the first order in the queue.

Orders that rest from before the first hour and are first touched in a later one are in the book from the start, in the queue order that the later trades show. The result is the one you would get with all the hours loaded at once: a day of SOL (2026-07-19), five hours of BTC and six of ETH gave identical fills, orders and PnL both ways, for two strategies each.

Where hours can't be joined, the run ends and a new one starts flat with a fresh strategy. `stretches.runs` and `stretches.left_out` say where and why, and so do the rows and caveats of `kit.sweep`, `break_even` and `walk_forward`. What no check can see: an order that nothing touches in the whole stretch.

[Ten days of SOL](july-days.md) is a worked example, with what it cost to run.

## The three Oxford inputs

`OxfordReplay` takes three files for the same coin and window. `fetch_oxford` writes them into one directory per window, `<dest>/<coin>_<yyyymmdd>_<hh>_<seconds>s/`, under the names the repository's extractor uses (`<coin>_<yyyymmdd>_<hh>_...`):

- **Book diffs** (`..._book_diffs.jsonl.gz`): every change to the book, in execution order: `new` (an order rests, with its size), `update` (a partial fill: size before and after) and `remove`. One JSON object per line. They carry no time and no block number, so they are dated by joining them to the statuses.
- **Order statuses** (`..._order_statuses.bin.gz`): the dataset's 54-byte binary records, one per status change (open, filled, canceled, triggered, ...), with block time, price, size and order id. The layout is in [DESIGN.md](../DESIGN.md#22-order-statuses-54-byte-binary-records-ox-schema-ox-reader).
- **Trades** (`..._trades.jsonl.gz`): one JSON object per trade, with time, price, size, the aggressor's side, and the order ids of both sides. They date the partial fills and name the resting order of each fill.

On load, every diff is checked against its order status and every fill against its trade. Files that do not reconcile raise `RuntimeError` instead of returning frames.

## Fetch a window

```py
from hyperghost import data
import hyperghost

paths = data.fetch_oxford("ETH", "2025-12-09T14:00Z", minutes=10, dest="oxford")
r = hyperghost.OxfordReplay(*paths, coin="ETH")   # pass the coin: the default is BTC
print(r.report)
```

(This block is not run in CI, because it downloads from Zenodo.)

- `start` is the start of a UTC hour, as an ISO 8601 string or a `datetime`. A naive `datetime` or a string with no zone is taken as UTC; an aware one is converted. The book diffs carry no time, so a window cannot start in the middle of an hour.
- The window starts at the hour file's first order status (block time; the 00:00 file of 2025-12-01 starts at 23:59:59.867 the day before) and lasts `minutes`, 1 to 60. It is capped at 3,590 s, because the hour's status file must hold a status past the window's end. `minutes=60` therefore gives 59 minutes 50 seconds.
- Checked before any network request: the coin, `minutes`, `max_bytes`, that `start` is the start of an hour inside the coverage above, and that it is not a known-bad hour (each raises `ValueError` naming what is available or why); whether this window is already in `dest`; and, only when a download is needed, that this Python has the `lzma` module (`FetchError` if not; `import hyperghost` and reusing a set on disk work without it). Not checked in advance: whether the hour's data is complete, and free disk space.
- A window already fetched into `dest` is returned as it is, with no download, if its manifest is schema 1, written by `fetch_oxford`, for the same coin, hour, window length and source URLs (so the same `base_url`), and its files match their SHA-256. Otherwise `FetchError` asks you to remove the directory; nothing is overwritten.
- The files are written into a temporary directory inside `dest` and published with one directory rename, next to `<coin>_<yyyymmdd>_<hh>_manifest.json` (`"schema": 1`): source URLs, DOI, license, attribution, the changes made, the window, record counts, bytes and requests used and the SHA-256 of each file. A server that ignores the `Range` header, a body cut short, a truncated or malformed archive member, `max_bytes` exceeded, or a window the data does not cover raises `hyperghost.data.FetchError`, removes the temporary directory and leaves earlier fetches untouched. Two fetches of the same window at once publish one set; the loser returns the winner's files.
- `max_bytes=N` stops the fetch with `FetchError` once more than `N` bytes have been downloaded (at most 64 KiB past `N`). There is no resume: a failed or stopped fetch starts again from the beginning.
- Only the standard library is used (`urllib`), so HTTP proxies are taken from the usual environment variables. `base_url` points it at a mirror with Zenodo's layout (`<base_url><archive>/content`).

The repository's `scripts/extract_oxford_fixture.py` does the same with curl, and its `--mirror` option reads from a local copy made by `scripts/mirror_oxford.py`. For the same window the two give the same bytes (tested offline in `python/tests/test_data.py`).

## What a fetch downloads

Nothing is downloaded whole, but the order statuses are xz streams, which cannot be read from the middle. The sizes below are estimates from the archive sizes in [DESIGN.md](../DESIGN.md#21-oxford-dataset-layout-ox-readme) and the bundled fixture's manifest, not measurements of `fetch_oxford`:

| Input | What is read | Estimate |
|---|---|---|
| Book diffs (`book_diffs_202512.tar`, 49.6 GB, all three coins) | Tar headers with 512-byte range requests until the hour's member is found (members are not in hour order; up to about 750 requests), then the member from its start to the window's end | Average member 67 MB per hour (2025-12-01 00:00 is 179 MB); about `minutes / 60` of it |
| Trades (`trades_2025_12.tar`, all coins) | Header walk as above, then the member to 30 s past the window's end | A few MB to a few tens of MB |
| Order statuses (`<coin>_orders_202512.tar.xz`) | One stream from the start of the archive to the hour's member, closed once the window is covered | Up to the whole archive: BTC 19.3 GB, ETH 12.1 GB, SOL 6.3 GB. Hours late in the month cost the most: reaching 2025-12-31 means reading the whole archive ([m9-analysis-plan.md](m9-analysis-plan.md)). Averaged over the month, roughly 26 MB (BTC), 16 MB (ETH) or 8.5 MB (SOL) per hour between 2025-12-01 00:00 and the hour you want |

Each header read is one round trip, so a walk deep into a tar can itself take minutes. `fetch_oxford` prints no progress; the manifest records the bytes and requests it used.

So a BTC window in the first hours of 2025-12-01 reads a few hundred MB, while a BTC hour on 2025-12-31 reads about 19 GB of order statuses alone. Zenodo served one connection at 0.4 to 2 MB/s in this project's runs (`scripts/mirror_oxford.py`, [m9-analysis-plan.md](m9-analysis-plan.md)): 19 GB at those speeds is about 3 to 13 hours, and a connection that drops means starting over. Pass `max_bytes` to cap a fetch. For late-month hours or many hours, use the scripts below from a clone instead. The three-minute bundled fixture took about 30 s to extract. Downloads from Zenodo are free of charge; the cost is time and bandwidth. The written files are small: the three-minute fixture is 2.9 MB, and an hour of BTC about 90 MB ([benchmarks.md](benchmarks.md)). Loading an hour of BTC needs about 2 GB of memory.

To fetch many hours, `scripts/mirror_oxford.py` (from a clone) downloads the archives once with many connections and keeps the members, and `scripts/extract_oxford_fixture.py --mirror` cuts windows from that copy.

## Known limitations

- **Quiet end of window.** The book diffs carry no time, so the fetcher finds the window's end by the first diff with no status inside the window. If the last order that rests in the window was placed more than 10 s before the window's end, it takes that as data missing from the hour and refuses the window (`FetchError`, "taken as data missing"). This fails safe, never returning a short window as complete, but a genuinely quiet stretch at the end of a window is refused too; try another `minutes`. The rule comes from `scripts/extract_oxford_fixture.py`.
- **Window edge to within a block.** The end of the diffs is exact to within one block, not to the nanosecond (`hyperghost/fixture/ATTRIBUTION.md`).
- **Known-bad hours** are known only for the 10 sampled days (above).

## License and attribution

Both datasets are CC BY 4.0. The files `fetch_july_2026` writes are a modified extract too: one coin and window, addresses, client ids and transaction hashes removed, the dataset's numeric `userId` kept. The files `fetch_oxford` writes are a modified extract: only one coin and window are kept, rejected order statuses are dropped, and every field that identifies a trader is removed (the book diffs' `user`; the trades' `user`, `start_pos`, `cloid`, `hash` and `trade_dir_override`). The order statuses keep the dataset's numeric `userId`. The manifest lists every change under `transformations`. If you share the files or results built on them:

- credit the authors and the DOI (the manifest's `source.attribution` is ready to paste),
- link the license,
- say the data was modified, and how (the manifest's `transformations`, or this section),
- do not suggest that the authors endorse your work.

The bundled Oxford fixture's own notes are in `hyperghost/fixture/ATTRIBUTION.md` in the package. The node fixtures were recorded by this project's own node; what was changed is in the `README.md` next to them.

## What you cannot get without a node

- **Any month but December 2025 and July 2026**, apart from the two bundled 12-minute node fixtures of December 2026.
- **Any coin outside those datasets**, including HIP-3 markets (apart from the bundled `xyz:GOLD` fixture).
- **Node-verified replays.** Node data is checked against the node's own L4 checkpoints; neither dataset has book snapshots, so both are checked for internal consistency only ([correctness.md](correctness.md)).
- **Live books.** `hyperghost.Live` follows a running node's files ([live.md](live.md)).
- **The past from a new node.** A node records from when you start it.

**Hyperliquid's own buckets do not fill the gap.** `hyperliquid-archive` holds L2 snapshots and asset contexts; `hl-mainnet-node-data` holds fills, trades, blocks and the submitted actions (`replica_cmds`) ([Hyperliquid docs](https://hyperliquid.gitbook.io/hyperliquid-docs/historical-data), read 2026-12-27). Neither has book diffs, order statuses or L4 checkpoints, so neither can be replayed on its own. Vendors sell L4 history; hyperghost reads it when it is in the node's own format.

To record your own data, run a non-validator node with `--write-raw-book-diffs --write-fills --write-order-statuses --batch-by-block` ([usage.md](usage.md#from-your-node)), make checkpoints ([usage.md](usage.md#making-checkpoints)), check the files with `hyperghost check` ([check.md](check.md)) and keep only the coins you replay with `hyperghost extract` ([extract.md](extract.md)). [Record a short node window](record-a-node-window.md) walks through it: what to rent, what to run, roughly what it costs and how to check the result. hyperghost hosts no node data ([2026 data](dataset.md)); the two bundled fixtures are all it ships from 2026.
