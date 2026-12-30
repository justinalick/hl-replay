# hyperghost design

Status: approved by the maintainer on 2026-12-13, then revised the same day for 0.1.2 after an audit (ROADMAP.md M5): Oxford's trade file is a third input (2.4 and section 5), reconciliation checks each stream against the other two (section 6), and the block is the replay's unit of time (section 7, D3). M1 implements sections 2 to 6; M2 implements the batch replay of section 7 and the hot path of section 8. M3 implements hypothetical orders (rest of section 7), the hftbacktest export and the cancel-first study ([docs/cancel-first.md](docs/cancel-first.md)). Measured results: [docs/benchmarks.md](docs/benchmarks.md).

Every claim about Hyperliquid or the data is tagged with its source:

- **[HL-OB]** Hyperliquid docs, "Order book": <https://hyperliquid.gitbook.io/hyperliquid-docs/hypercore/order-book> (read 2026-12-13). Also the Internet Archive capture of 2025-11-06: <https://web.archive.org/web/20251106212619/https://hyperliquid.gitbook.io/hyperliquid-docs/hypercore/order-book>.
- **[HL-PRIO]** Hyperliquid docs, "Priority fees": <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees> (read 2026-12-13).
- **[HL-L1]** Hyperliquid docs, "L1 data schemas": <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/nodes/l1-data-schemas> (read 2026-12-13).
- **[HL-TICK]** Hyperliquid docs, "Tick and lot size": <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/tick-and-lot-size>.
- **[HL-NODE]** `hyperliquid-dex/node` README: <https://github.com/hyperliquid-dex/node>.
- **[OBS]** `hyperliquid-dex/order_book_server` source at commit of 2026-07-15: <https://github.com/hyperliquid-dex/order_book_server>.
- **[OX-README]**, **[OX-SCHEMA]**, **[OX-READER]** `README.md`, `SCHEMA.md` and `read_data.py` from Zenodo record 18184441 (doi:10.5281/zenodo.18184441, CC BY 4.0).
- **[HL-HIST]** Hyperliquid docs, "Historical data": <https://hyperliquid.gitbook.io/hyperliquid-docs/historical-data> (read 2026-12-13).
- **[HL-BUCKET]** Hyperliquid's public requester-pays bucket `s3://hl-mainnet-node-data`, objects `node_fills_by_block/hourly/20251201/0.lz4` (80,868,440 bytes) and `1.lz4` (38,069,045 bytes), storage class STANDARD, fetched 2026-12-13 for about $0.014 in transfer. One JSON line per block: `local_time`, `block_time` (ns), `block_number`, and `events`, a list of [user, fill] pairs (fill `time` in ms). No redistribution terms are stated, so no slice is committed; the check needs the files locally.
- **[HL-REPLICA]** The same bucket, `replica_cmds/`: 11 objects of ordered node actions covering block times 2025-11-30 23:51:17 to 2025-12-01 02:16:03 UTC (23,574,764,695 bytes, about $2.12 in transfer), fetched 2026-12-14 with the maintainer's OK. Each line is one block: its time and the signed action bundles in order, with one response per action; oids appear only in the responses. Not committed; only counts are (`docs/m19-split-blocks.json`).
- **[HL-FNODE]** Hyperliquid docs, "Foundation non-validating node": <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/nodes/foundation-non-validating-node> (read 2026-12-16).
- **[PF-LAUNCH]** Secondary reports of the priority fee launch: RootData news 607484 (<https://www.rootdata.com/news/607484>, 2026-04-13) and Hyperdash, "Hyperliquid priority fees explained" (<https://hyperdash.com/learn/hyperliquid-priority-fees-explained>). Not primary sources.
- **[FIX]** Observed in the committed fixture `tests/fixtures/oxford/` (BTC, 2025-11-30T23:59:59.867Z to 2025-12-01T00:02:59.867Z). Three minutes of one coin on one day: an observation, not a law.

Anything not tagged with a source is a design decision of this project. Questions raised in the first draft are answered in [Decisions on the open questions](#decisions-on-the-open-questions); each answer says whether it rests on a source, on fixture data, or on a judgment call.

## 1. Prior art: oxarchive

**What was reviewed.** The `oxarchive` crate, version 1.20.0 (published 2026-12-10), downloaded from crates.io, with focus on `src/l4_reconstructor.rs` (463 lines) and `src/resources/l4_orderbook.rs`. Repository: <https://github.com/0xArchiveIO/sdk-rust>.

**License.** MIT (`Cargo.toml` `license = "MIT"`, `LICENSE` file "Copyright (c) 2026 0xArchive"). MIT would permit vendoring with the notice kept.

**What it is.** The official Rust client SDK for 0xArchive, a commercial market-data vendor. The reconstructor exists to rebuild books from 0xArchive's own API payloads (`L4OrderBookResource` fetches checkpoints and paginated diffs from the vendor's endpoints).

**What its reconstructor does.**

- Loads a checkpoint of resting orders into a `HashMap<u64, L4Order>` plus per-side `HashMap<price_bits, HashSet<oid>>`.
- Applies `new`, `update` and `remove` diffs by order ID. A `new` diff whose oid is in a caller-supplied "non-resting" set (IOC and similar orders that never rest) is skipped.
- On a crossing `new` order it deletes every opposite-side order at every crossing price level outright, without size accounting, so the book is never left crossed.
- Derives L2 levels and best bid/ask by scanning and sorting all orders on every call.

**What it does not do.**

| Capability | oxarchive 1.20.0 |
|---|---|
| Time priority within a level | No. A level is a `HashSet` of oids, which has no order. Queue position cannot be computed. |
| Block-batch semantics (in-block sorting of cancels, ALO, GTC/IOC) | No. Diffs are applied one at a time; `block_number` is carried in `L4Diff` but never read. |
| Exact arithmetic | No. Prices and sizes are `f64`; levels are keyed by `f64::to_bits`, so `0.1 + 0.2` style drift would split a level. |
| Partial fills on crossing | No. Crossed levels are deleted whole, which is a repair heuristic, not matching. |
| Latency model | No. |
| Hypothetical (simulated) orders and fills | No. |
| Reconciliation against a snapshot | No. The only check is `is_crossed()`. |
| Oxford data format | No. It reads 0xArchive payloads only. |
| Hot path performance | Not a goal: `best_bid()` is O(n log n) per call. |

**Recommendation: write our own. Do not depend on it, do not vendor it.**

1. It solves a different problem. Its value is "fetch vendor data and get a plausible L2 view". Ours is exact queue position and fill simulation, which needs ordered levels and exact sizes, the two things its data model lacks.
2. Nothing in it survives contact with our requirements. The FIFO level, fixed-point prices and block batching would each replace the corresponding part. Vendoring 463 lines to rewrite all of them buys nothing, and wrapping it would add an HTTP client dependency to a replay library.
3. Its input is 0xArchive data, which this project may not redistribute (project rule). Any test that exercises it end to end would need vendor data.

No oxarchive code was copied into this repository. Backlog item B2 (cross-validation against oxarchive) is still possible after v0.1, but note point 3: it would need either vendor data or an adapter that feeds Oxford diffs into its public API.

**Also reviewed: `hyperliquid-dex/order_book_server` [OBS].** It maintains an L4 book from node output and periodically compares it to node snapshots, exiting on mismatch. Its levels are ordered linked lists, and since 2026-07-14 it honors an `insertBefore` anchor on `new` diffs for priority ALO orders. The repository has no license file, so its code cannot be reused. It is read here only as a description of node semantics.

## 2. Data formats

### 2.1 Oxford dataset layout [OX-README]

| Archive | Size (bytes) | Content |
|---|---|---|
| `btc_orders_202512.tar.xz` | 19,268,354,932 | BTC order statuses, accepted, Dec 2025, 744 hourly gzip members |
| `btc_rejected_202512.tar.xz` | 46,038,646,232 | BTC rejected order statuses |
| `eth_orders_202512.tar.xz`, `sol_orders_202512.tar.xz` | 12.1 GB, 6.3 GB | ETH, SOL accepted |
| `eth_rejected_202512.tar.xz`, `sol_rejected_202512.tar.xz` | 24.1 GB, 8.5 GB | ETH, SOL rejected |
| `book_diffs_202512.tar` | 49,555,435,520 | Raw book diffs, all three coins, uncompressed tar of 744 gzip members `<date>/ex<H>.gz` |
| `trades_2025_{10,11,12}.tar`, `trades_2026_01.tar` | 3.8 to 10.0 GB each | Trades, all coins |
| `mapdir.tar.xz` | 10 MB | Lookup CSVs (`statuses`, `order_types`, `tifs`, `users`) |

Total 195 GB. The record contains **no order book snapshots** (checked against the Zenodo file list). That fact drives section 6.

Tar members are not in hour order. In `book_diffs_202512.tar` the first members are `20251201/ex22.gz`, `ex4.gz`, `ex13.gz`, `ex8.gz`, `ex17.gz`, `ex0.gz` [FIX, from the extraction run]. The extraction script walks tar headers with range requests instead of assuming an order.

### 2.2 Order statuses: 54-byte binary records [OX-SCHEMA], [OX-READER]

Files: `<date>/<coin>_<HH>.data.gz` (accepted) and `<coin>_<HH>_rejected.data.gz`. Each gzip member decompresses to a packed array of little-endian 54-byte records with no header or delimiter.

| Offset | Field | Type | Meaning |
|---|---|---|---|
| 0 | `ts` | u64 | Event time, ns since Unix epoch. "Nanosecond precision, reflecting the L1 block timestamp" is stated for trades; for statuses it is treated as block time, see D3. |
| 8 | `userId` | u32 | Pseudonymous user index into `users.csv` (address per id). |
| 12 | `isBuilder` | bool (u8) | A builder field was present on the order. |
| 13 | `statusId` | u8 | Status, see table below. |
| 14 | `isAsk` | bool (u8) | 1 = ask/sell, 0 = bid/buy. |
| 15 | `limitPx` | u32 | Limit price, fixed-point encoded (below). |
| 19 | `sz` | u32 | Size at this event, encoded. |
| 23 | `oid` | u64 | Order ID, shared with the book diffs. |
| 31 | `timestampDiff` | u32 | `ts` minus order creation time, milliseconds. |
| 35 | `triggerCondition` | i32 | Trigger condition, signed encoding (below). |
| 39 | `triggered` | bool | Trigger condition met. |
| 40 | `isTrigger` | bool | Trigger (conditional) order. |
| 41 | `hasChildren` | bool | Has child TP/SL orders. |
| 42 | `isPositionTpsl` | bool | Position-level TP/SL. |
| 43 | `reduceOnly` | bool | Reduce-only. |
| 44 | `orderTypeId` | u8 | 0 Limit, 1 Market, 2 Stop Market, 3 Take Profit Market, 4 Take Profit Limit, 5 Stop Limit, 6 Vault Close. |
| 45 | `tifId` | u8 | 0 Alo, 1 Gtc, 2 Ioc, 3 null (untriggered trigger orders), 4 FrontendMarket, 5 LiquidationMarket. |
| 46 | `triggerPx` | u32 | Trigger price, encoded. |
| 50 | `origSz` | u32 | Size at submission, encoded. |

`statusId`: 0 badAloPxRejected, 1 open, 2 canceled, 3 perpMarginRejected, 4 iocCancelRejected, 5 filled, 6 minTradeNtlRejected, 7 reduceOnlyCanceled, 8 reduceOnlyRejected, 9 triggered, 10 scheduledCancel, 11 siblingFilledCanceled, 12 selfTradeCanceled, 13 marginCanceled, 14 vaultWithdrawalCanceled, 15 perpMaxPositionRejected, 16 liquidatedCanceled, 17 oracleRejected.

**Fixed-point encoding.** `decimals = enc >> 29` (3 bits), `mantissa = enc & 0x1FFF_FFFF` (29 bits), value = `mantissa / 10^decimals`. The signed variant for `triggerCondition` uses bit 28 as sign and bits 0 to 27 as mantissa. The reference reader decodes into `float32`, which is lossy; hyperghost will decode to exact integers (section 4).

**Observed semantics [FIX]:**

- Records are sorted by `ts`. The first record of `btc_00` is at 2025-11-30T23:59:59.867Z, so hourly files are split by block time, not wall clock.
- All 175,345 BTC records have price `decimals = 1`. Size decimals range from 0 to 5.
- The "accepted" file is not only accepted orders: it contains `perpMarginRejected` (status 3) in bulk, 1,084,935 of the 2,821,818 records in the hour's first 20 minutes. Only `badAloPxRejected` appears to be split into the `_rejected` file (consistent with [OX-SCHEMA], "Rejected orders appear exactly once with status badAloPxRejected").
- `sz` is the size left at the event, not the size of a fill. On `canceled`, `sz == origSz` for 1,995 of 2,000 orders that were opened inside the window. On `filled` it is 0 for 3,160 of the fixture's 3,326 records: 1,933 are a resting order emptied by a fill, and 1,227 an order that took and was filled completely.
- A resting order has a `filled` record only for the fill that empties it. Of 3,262 `update` diffs, the 1,933 that take an order to zero have one. The other 1,329 (1,320 fills that leave size and 9 size cuts that are not trades) have none. The remaining 166 `filled` records carry size left, and every one belongs to the order that took a trade at that time without being filled completely (152 IOC, 12 market and 2 GTC orders); none is a resting order's. The two full hours agree: 4,225 and 2,119 such records, all the aggressor's. So the book diff `update` is the only record of a resting order's partial fill, and the trade file dates it (2.4).
- A triggered stop-limit order appears as `open` (untriggered, `tifId` 3) and then `triggered` (status 9). It enters the book at trigger time with its original, older oid. This is why `new` diffs are not strictly oid-monotone (3 cases in the fixture).

### 2.3 Raw book diffs: JSON lines [OX-SCHEMA], [OX-READER]

Files: `<date>/ex<H>.gz`, hour not zero-padded, all coins interleaved, one JSON object per line.

| Field | Type | Meaning |
|---|---|---|
| `user` | string | Order owner's address. **Stripped in our fixture.** |
| `oid` | integer | Order ID (joins to statuses). |
| `coin` | string | `"BTC"`, `"ETH"`, `"SOL"`. |
| `side` | string | `"A"` ask, `"B"` bid. |
| `px` | string | Decimal price of the order. |
| `raw_book_diff` | string or object | One of the three forms below. |

| `raw_book_diff` | Meaning |
|---|---|
| `{"new": {"sz": "<dec>"}}` | Order placed on the book with this size. |
| `{"update": {"origSz": "<dec>", "newSz": "<dec>"}}` | Partial fill. `origSz` is the size **before this fill** (not the submission size), `newSz` the remaining size. |
| `"remove"` | Order left the book (cancel or full fill). Carries no size and no reason. |

What the diffs do **not** carry: no timestamp, no block number, no sequence number, no reason for `remove`, no order type or TIF. All of that has to come from joining to the status stream by `oid` (section 5).

Observed [FIX]: 173,367 BTC diffs in three minutes (85,093 new, 85,012 remove, 3,262 update). Every `new` diff has a matching `open` (or `triggered`) status with the same price. 97.2% of `new` diffs (82,740) are ALO orders, 2.8% (2,350) GTC.

### 2.4 Trades: JSON lines [OX-SCHEMA]

Files: members `<date>/<H>.gz` of `trades_YYYY_MM.tar`, hour not zero-padded, all coins interleaved, one JSON object per line, in time order.

| Field | Type | Meaning |
|---|---|---|
| `coin` | string | `"BTC"`, `"ETH"`, `"SOL"` and others. |
| `side` | string | Side of the aggressor: `"B"` a buy that lifts a resting ask, `"A"` a sell that hits a resting bid. |
| `time` | string | Block time, UTC, `YYYY-MM-DDTHH:MM:SS` with up to nine fractional digits and no zone suffix. |
| `px`, `sz` | string | Decimal price (the resting order's price) and size. |
| `side_info` | array of two objects | The buyer first, then the seller. Each has `user` (address), `start_pos`, `oid`, `twap_id` (null unless the order is a slice of a TWAP) and `cloid`. |
| `hash`, `trade_dir_override` | string | Not used. |

hyperghost reads `coin`, `side`, `time`, `px`, `sz` and, per counterparty, `oid` and `twap_id`. **Our fixture keeps only those fields**: addresses, positions, client order ids and hashes are removed.

Observed [FIX]: 3,253 BTC trades in the window, in the same order as the `update` diffs they belong to (section 5). In 175 of them the aggressor is a TWAP slice, which has no order status. In the other 3,078 the trade's time is exactly the time of the status with which the aggressor arrives (`open`, or `triggered` for a trigger order): the aggressor of a trade is the order that has just arrived.

### 2.5 Hyperliquid node output vs Oxford (design notes for backlog B1, built since as M26 to M31)

Node flags `--write-order-statuses` and `--write-raw-book-diffs` write to `~/hl/data/node_order_statuses/hourly/{date}/{hour}` and `~/hl/data/node_raw_book_diffs/hourly/{date}/{hour}` [HL-NODE].

| Aspect | Oxford | Node output |
|---|---|---|
| Status encoding | 54-byte binary, fixed-point numbers, ids into lookup CSVs | JSON: `{time, user, status, order: {coin, side, limitPx, sz, oid, timestamp, triggerCondition, isTrigger, triggerPx, children, isPositionTpsl, reduceOnly, orderType, origSz, tif, cloid}}` [HL-L1] |
| Status time | `ts` in ns | `time` as an ISO string with ms precision; `order.timestamp` creation time in ms [HL-L1] |
| User | integer `userId` | full address |
| `cloid`, `children` | absent | present [HL-L1] |
| `isBuilder` | present | not in the documented order object [HL-L1] |
| Book diff fields | `user, oid, coin, side, px, raw_book_diff` | same names [HL-L1]; the docs example spells side `"Bid"`/`"Ask"` while [OBS] deserializes `"A"`/`"B"`. See D8. |
| Block metadata | none | with `--batch-by-block` or `--stream-with-block-info`: `{local_time, block_time, block_number, events}` per line [HL-NODE] |
| ALO queue placement | not present (Dec 2025) | `new` may carry `insertBefore: <oid>` placing the order ahead of a resting order at the level, for priority ALO orders [HL-PRIO], [OBS] (added to [OBS] 2026-07-14) |
| Snapshots | none | node can compute a full L4 snapshot from an ABCI state; orders sorted in time order within each level [HL-L1] |
| Rejections | separate `_rejected` files | same stream |

Consequences for the design: the event type must allow an optional block number, an optional `insert_before`, and a user key of either kind. Node data is strictly better for reconciliation because it has block numbers and snapshots.

## 3. Data model

**Numbers.** Prices and sizes are exact integers, never floats.

- `Px(i64)`: price in units of `10^-px_decimals`. For perps, prices have at most `6 - szDecimals` decimals [HL-TICK]. BTC `szDecimals` is 5, so BTC prices have at most 1 decimal, which matches every record in [FIX].
- `Sz(u64)`: size in units of `10^-szDecimals` (lots) [HL-TICK].
- Per-coin scales come from a small static table for the Oxford coins (BTC, ETH, SOL), validated at parse time: any input with more decimals than the scale allows is an ingest error, not a rounding.

**Book.** One `Book` per coin.

- `orders`: map from `oid` to a slot index in an order slab. A slot holds `oid, side, px, sz, level handle, prev, next, created_ts, flags (seeded, hypothetical)`.
- Levels per side, each an intrusive doubly linked FIFO list through the slab (`head`, `tail`, `total_sz`, `count`). Append is O(1) at the tail; cancel is O(1) by unlinking via the oid lookup; `insert_before` (node data, post-2026) is O(1) given the anchor's slot.
- Side index: ordered map from `Px` to level, best price first. Section 8 covers the concrete structure.
- Time priority is the order in which `new` events are applied, which is the order of the diff stream. That is exact for Oxford data only if the diff stream is in execution order; verified on the fixture, see D4.

**Queue position** of an order is the sum of `sz` of the orders ahead of it in its level. Computed by walking from the head; an order-statistic structure is only added if the M3 benchmarks show the walk matters.

## 4. Ingest

A single format-agnostic event type that every parser maps into (`src/event.rs`):

```text
Event {
    ts_ns:   u64            // block time (section 5)
    block:   Option<u64>    // node data only; Oxford has none
    seq:     u64            // position in the source stream, for determinism and error messages
    oid:     u64
    side:    Side           // Bid | Ask
    px:      Px
    kind:    Add { sz, insert_before: Option<u64> }
           | Fill { before: Sz, after: Sz }       // diff "update" that is a trade
           | Resize { before: Sz, after: Sz }     // diff "update" that is not a trade
           | Remove { reason: RemoveReason }      // Fill | Cancel | SystemCancel(statusId) | Unknown
    class:   Class          // Lead | Maker | Cancel | Taker: where the action runs in its batch (section 7)
}
```

- The Oxford parser reads the 54-byte records with a fixed-offset decoder (no `unsafe`, no `transmute`: `u64::from_le_bytes` on slices) and the JSON diffs with a minimal hand-rolled scanner or `serde_json` with borrowed strings; choice decided by the M1 benchmark.
- Parsing of decimal strings into `Px`/`Sz` is exact and rejects excess precision.
- Parsers produce events into a caller-provided buffer; no per-event allocation.
- `user` is not part of the event. The join reads the Oxford `userId` of a status for one purpose, to see that a cancel and the order placed right after it belong to the same user (a modify, section 7). It compares ids for equality and stores none.

## 5. Joining the three Oxford streams, and seeding

**Why join.** The diffs define the book but carry no time and no reason for a removal. The statuses carry time, order type, TIF and the reason an order ended, but a resting order's partial fill has no status (2.2). The trades carry the time of every fill and name both orders (2.4). A replay needs all three: time to group events into blocks, reasons to tell a fill from a cancel, and the aggressor of each trade to place it in its block's sort order (section 7).

**Join rule.** Walk the diff stream in order. Each diff takes its time from the record that matches it:

- `new` takes the `ts` of the `open` status, or of `triggered` for a trigger order.
- `remove` takes the `ts` and the reason of the **first** terminal status of its order. A `filled` with `sz == 0` is a fill. `canceled` and `scheduledCancel` are cancels the owner asked for. Any other terminal status is a cancel by the exchange and keeps its status id. (A `filled` with `sz > 0` is not terminal: it belongs to an order that took part of its size, 2.2.)
- `update` is a trade when the next unclaimed trade of the trade file names its order, price and size. It then takes that trade's time. Trades and fills come in the same order, so one cursor walks the trade file, and a trade left over at the end is an error.
- An `update` that the next trade does not match is a size cut that is not a trade (`Resize`): a reduce-only order clipped to its position. It takes the time of the event before it. It is applied to the book like a fill but never fills a hypothetical order.

Versions 0.1.0 and 0.1.1 had no trade input. They gave an `update` the time of the diff before it unless the order had a `filled` status for it, which is one block early whenever the fill is the first event of its block: 218 of the fixture's 3,253 fills, and 5,001 of the 101,114 fills of the hour from 2025-12-01 00:00 UTC. They also told trades from resizes by price priority. The trade file now decides that, and price priority is a reconciliation check (section 6).

On the fixture the join dates all 170,105 `new` and `remove` diffs from statuses and all 3,253 fills from trades. Every one of the 85,012 removes has a terminal status, 9 updates are resizes, and joined time never goes backwards [FIX].

**Classes.** The join also gives each event the class of the action behind it (lead, maker, cancel or taker), from the TIF of the order, the aggressor of the trade, and the user of a cancel and of the order placed right after it. The rules are in section 7.

**Seeding.** The Oxford data starts mid-stream. In the fixture, 1,982 orders are removed or updated without a preceding `new` [FIX]. Their side and price are known from the diff; their size is known from the update's `origSz` or the status `sz`; their creation time is `ts - timestampDiff` (ms precision) [OX-SCHEMA]. Of those 1,982 orders, 1,981 have a status record inside the window, with ages at first event from 0.2 s to 80 hours (median 108 s).

Seed method (two passes):

1. Pre-scan the replay horizon, collecting every oid touched before its `new`, with side, px, size at first event, and creation time.
2. Before the first event, insert those orders into their levels in oid order. Oids are handed out in sequence (D5), so this is the order they were placed in. Creation time is not used: `timestampDiff` is whole milliseconds, so `ts - timestampDiff` carries the sub-millisecond part of whichever status the order has in the data, and an order with no status in the window has no creation time at all. Up to 0.1.2 the sort was by (creation time in ns, oid), with no time counted as 0. That put a later order of the same millisecond first, and put an order with no status at the front of its level; on the first run of the M9 sample the time-priority check failed on both (11 hours of the first 38, then 7 of 235 BTC hours). The fixture and the two hours of 2025-12-01 give the same results either way. A trigger order joins its queue when it triggers, not when its oid is handed out, so a seed whose status says it has triggered is placed by that time (`ts - timestampDiff`, which for such a status counts from the trigger), after every plain seed placed before that millisecond; each plain seed is dated by the latest creation time known up to its oid.

3. In data with `insertBefore` (July 2026, from the 18th), a post-only order may have paid for a place ahead of orders placed up to 400 ms before it. Of orders placed before the window no such record exists, so oid order can be wrong: a trade then takes a seed while an older one at its level still rests. That seed is moved ahead of the ones it was traded before, if it is post-only and each of them was placed at most 400 ms before it (1 ms is allowed for `timestampDiff`'s rounding); otherwise the time-priority check fails the run. `seeds_moved_ahead` counts the moves. Trigger orders that triggered in the same millisecond have no recorded order at all, so the first trade that takes one ahead of the other settles it the same way (BTC, 2026-07-22 15:00 and 20:00 UTC). Both rules act only where the time-priority check would otherwise fail, so they change nothing in a window that passes without them.

Orders that rest through the whole horizon untouched are invisible to all three streams. They cannot affect fills of other orders at their level before they are touched, but they do affect the queue position of a hypothetical order placed behind them. The replay reports their count as unknown and the README must state the residual. On the full month the residual is expected to be small; on the three-minute fixture it is large. This is the honest limit of a dataset without snapshots.

## 6. Reconciliation

**The gap.** The project rule is "every book state must reconcile with a snapshot or the run fails". The Oxford record contains no snapshots (2.1). As written, the rule cannot be met on Oxford data, and the M1 acceptance criterion "rebuilt book reconciles with every snapshot in the fixture" is vacuous because the fixture has none. Decided in D1: the replacement has three levels, all fatal on failure:

1. **Book invariants, checked after every block.** No order of size zero is left resting. Best bid < best ask. Every `remove` and `update` refers to a live order (seeded or added), and every `update.origSz` equals the order's tracked size. The book's own bookkeeping holds: every level's total size and order count equal the sums over its orders, each queue is linked in order, the index of orders points where the orders are, and no empty level stays in the index.

   *How much of the book the bookkeeping check reads.* After 0.14.0 it reads, after every block, the price levels the block's events named, and it reads the whole book after the first block, after every 64th and after the last. Up to 0.14.0 it read the whole book after every block; `HYPERGHOST_FULL_BOOK_CHECK=1` (or `reconcile::BookCheck::EveryBlock`) still does, and loading then takes about half again as long ([benchmarks](docs/benchmarks.md#loading-an-hour-2026-12-28)). `Report::whole_book_checks` says how often the whole book was read. The other invariants of this level, and all of levels 2 and 3, run exactly as before.

   *What the lighter reading gives up.* A fault of the book's own code that damages a level no event of the block named, or that leaves the index and the levels holding different orders, is found when a later block names that level or at the next whole-book check, up to 64 blocks after it happened, and by the end of the window at the latest. Before, it was found in its own block. A fault that something undid again before the next whole-book check would not be found at all. It gives up nothing against bad input: the bookkeeping holds for any sequence of operations unless the book's code is wrong, so no input error can break it alone, and in the fault injection below it catches none of the 8,675 errors under either setting (the two outputs are the same byte for byte). The count of emptied orders stays exact after every block: none rested at the last boundary and an operation changes only the level it names, so any emptied order sits at a level the block named, and the count found there must equal the book's own.
2. **Cross-stream consistency, checked per event and at the end of the run.** Each of the three streams is checked against the other two.
   - **Adds.** Every `new` has an `open` or `triggered` status with its side and price. Its size is the status size minus what the order took as the aggressor of its own trades, exactly. A reduce-only order may rest with less (clipped to its position), and a position TP/SL of size zero is not checked. Adds arrive in the order of their oids, which the exchange hands out in sequence, so the queue order of the book is the exchange's (trigger orders, which join when they activate, are exempt).
   - **Fills.** Every fill is the next trade of the trade file (order, price, size), and no trade is left over. The fill's time is the trade's, and two more records must agree with it: the `filled` status of the resting order, when it has one for that remaining size, and the status with which the aggressor arrives (`open`, or `triggered` for a trigger order), which is in the trade's block (a TWAP slice has no status). A fill takes the first live order of the best level: nothing rests at a better price or ahead of it in its queue, except orders the matching engine skips and cancels in the same block.
   - **Takers.** The trades an order took add up to the size its statuses report. For an order that then rests, that is the status size minus the add. For one that never rests, it is the size the order arrived with minus the size left in its last status. A reduce-only order may take less. An order with a `filled` status that never rested must have taken a trade.
   - **Other size cuts.** An `update` that is not a trade is on a reduce-only order.
   - **Removes.** Every `remove` has a terminal status. A cancel removes exactly the size its status reports. An order removed as filled was emptied by a trade.
   - **Coverage.** No seeded order has an `open` status in the window after its first block: Oxford cuts the status and diff files of an hour at the same moment, but not always between the same two orders of that block, so an order can open in the first block with its `new` at the end of the previous diff file (ETH, 2025-12-12 22:00 UTC). Every `open` of an order that rests has a `new`. A limit order placed before the window that ends inside it was touched by a diff. Joined time never goes backwards. No order outlives its terminal status.
3. **Snapshot comparison, when a snapshot exists.** Full equality of the L4 book (oid set, sizes, and order within each level) against a node L4 snapshot [HL-L1]. Available for node data (B1) and for any external snapshot source (none for Oxford in v0.1, see D2).

**What counts as a failure.** Any violation of levels 1 to 3, with the event `seq`, the oid, the expected and the actual value, and the surrounding level printed. There is no tolerance: sizes are integers. Each check has a name (`reconcile::CHECKS` lists all 28), and a unit test feeds each one an input that fails it. Benchmarks are only reported from runs that pass levels 1 and 2 (and 3 where available).

**What the checks cannot see.** An order that rests untouched through the whole window (section 5). The size of a seeded order before its first event. The last partial fill of an order that is still resting when the data ends. The size of a reduce-only order until a cancel or a fill pins it. A trade missing from the diffs and the trade file alike is caught by its aggressor's statuses, unless the aggressor is a TWAP slice or a reduce-only order. The time of a trade taken by a TWAP slice that leaves the resting order on the book has no second record: the trade file alone dates it. The run reports both counts. On the fixture, 3,193 of the 3,253 fills have their time confirmed by a second record (3,078 by the aggressor's status and 115 by the resting order's `filled` status), which leaves 60 on the trade file alone, and 2,504 have their size confirmed by the aggressor's statuses [FIX]. On the two full hours the trade file alone dates 1,843 of 101,114 fills and 1,947 of 40,820.

**Fault injection.** `examples/inject_errors.rs` measures what gets past the checks. Each trial corrupts one record of the fixture and runs the join, the reconciliation and the queue-model check on the result; a trial is missed when all three pass. The errors come in three groups: in the diff stream alone, in the diff stream and the trade file together (the two then agree, so only the statuses and the book invariants can notice), and in the trade file alone. With 400 trials per kind of error, or every site where there are fewer, drawn from a fixed seed [FIX]:

| Error, one per trial | Sites | Missed by 0.1.1 | Missed now |
|---|---|---|---|
| Diffs: drop the add of a post-only order | 82,740 | 0 of 200 | 0 of 400 |
| Diffs: drop the add of an order that is not post-only | 2,353 | 185 of 200 | 0 of 400 |
| Diffs: halve the add of a post-only order | 82,740 | 0 of 200 | 0 of 400 |
| Diffs: halve the add of an order that is not post-only | 2,353 | 196 of 200 | 14 of 400 |
| Diffs: halve the add of such an order that never trades | 1,336 | 200 of 200 | 0 of 400 |
| Diffs: move the add of a post-only order by one price unit | 82,740 | 0 of 200 | 0 of 400 |
| Diffs: drop the remove of a cancel | 83,079 | 6 of 200 | 0 of 400 |
| Diffs: drop the remove of a filled order | 1,933 | 0 of 200 | 0 of 400 |
| Diffs: drop a fill that is not its order's last | 1,008 | 2 of 200 | 0 of 400 |
| Diffs: drop the fill that empties an order | 1,933 | 178 of 200 | 0 of 400 |
| Diffs: drop an order's last partial fill | 312 | 200 of 200 | 0 of 312 |
| Diffs: make a fill one unit smaller | 3,247 | 23 of 200 | 0 of 400 |
| Diffs: make a fill one unit bigger | 1,320 | 51 of 200 | 0 of 400 |
| Diffs: swap two adds of one queue and block | 47,426 | 200 of 200 | 0 of 400 |
| Diffs: swap two fills of one queue and block | 1,144 | 200 of 200 | 0 of 400 |
| Diffs and trades: drop a fill that is not its order's last | 1,008 | | 0 of 400 |
| Diffs and trades: drop the fill that empties an order | 1,933 | | 0 of 400 |
| Diffs and trades: drop an order's last partial fill | 312 | | 2 of 312 |
| Diffs and trades: make a fill one unit smaller | 3,247 | | 0 of 400 |
| Diffs and trades: make a fill one unit bigger | 1,320 | | 0 of 400 |
| Diffs and trades: swap two fills of one queue and block | 1,144 | | 0 of 400 |
| Trades: drop a trade | 3,253 | | 0 of 400 |
| Trades: date the first trade of a block one block early | 51 | | 27 of 51 |

The 0.1.1 column is the audit's run of the same errors against that version (issue 8), which had no trade input, so the last two groups do not apply to it. The three kinds that still get through are the limits named above, and the example prints what each missed error sat on. The 14 halved adds are all reduce-only orders with no other event in the window, so no cancel or fill pins their size. The 2 dropped fills were each the first event of an order placed before the data, whose size before that event nothing shows, and were taken by a reduce-only order, which may take less than its size. The 27 misdated trades were all taken by TWAP slices and left the order resting.

**Mutation testing.** `cargo-mutants` 27.1.0 makes versions of the library with one change each (an operator, a constant, what a function returns) and runs the whole test suite on each. It makes 1,208 such versions of the library as it stood on 13 December 2026, and 1,095 of them build. The tests fail on 1,085. On 17 of those a test runs out of memory or stack, on 6 of them with no check failing first. Two used up the machine's memory, so the rest of the run capped each test binary at 3 GB of address space (`CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="prlimit --as=3221225472"`, `MALLOC_ARENA_MAX=2`). On one more the tests never finish, because the change makes a loop in the simulator endless (`--timeout 240` stops the suite). The other nine pass, and none of them can change a result:

- three in `hftbacktest::convert` and one in the study replace `|` with `^` between flags that share no bits;
- one turns off a shortcut in `SortedLevels::find`, and the binary search behind it finds the same level;
- four in `Queue::on_event` turn `>` into `>=` or `<` into `<=`: two where the two prices are never equal at that point, and two where the added case fills a size of zero.

The first full run, on the library code of 0.1.2 with the tests as they stood before these additions, made 1,161 versions and had 33 pass and 7 hang. Of the 33, 24 were gaps in the tests, and each now has a test. Five of the seven hangs came from a test helper that kept stepping a replay after an error, and one from hftbacktest reading a file that was never written; those six now fail a test. The viewer's clip module and `Replay::position` came after 0.1.2 and make the other 47 versions. On their first run 4 passed and 4 hung, and all eight now fail a test. The versions outside the study that had passed or hung (39 and these 8) were run again with the new tests. The others were not, because the library's code is the same and tests were only added. The audit's run on 0.1.1 had the tests fail on 492 of the 697 versions that built, and pass on 203 (issue 8).

The unfilled-IOC arm of the study and the ETH and SOL scales came after that run. `cargo mutants --in-diff` on the change from `0a2b82e` makes 98 versions in the lines they touch, and 95 build. The tests fail on 90 and never finish on 2, where `+=` becomes `*=` in `State::fill_iocs` and a fill loop never ends. On the first run 15 passed in `Span::share_ioc` and `Span::gap_ioc_bps`, whose tests landed during the run; all 15 fail a test now. The other three pass and cannot change a result: `|` becomes `^` between the disjoint arm flags `JOINT` and `JOINT_IOC`, and two changes (`ioc_at` always true, and `takers > 0` becoming `>= 0` on an unsigned count) make a twin for every cancel, where the extra twins sit in blocks with no taker and no unfilled IOC and so can never fill. The fixes to seed order and to triggered market orders (section 5, CHANGELOG) make 20 more versions; on the first run 2 passed, both in the bound for a triggered ask, which now has a test, and the tests fail on all 20.

**History.** Versions 0.1.0 and 0.1.1 checked less than this section then said: add sizes were exact only for post-only orders, a cancel was not compared with its status size, time priority inside a level was not checked, and no test fed any check a failing input (audit finding 3).

## 7. Hyperliquid matching semantics to model

| # | Claim | Source | Status |
|---|---|---|---|
| S1 | Orders match in price-time priority. Prices are multiples of the tick, sizes of the lot. | [HL-OB] | Documented |
| S2 | Within a block, actions are sorted: (1) actions that send no GTC or IOC order to any book, (2) cancels, (3) actions that send at least one GTC or IOC. Within a category, proposer order. Modifies are categorized by the new order they place. | [HL-OB], same text in the 2025-11-06 capture | Documented, in force in Dec 2025 |
| S3 | Category (1) includes ALO-only order actions, so post-only placements execute **before** cancels in the same batch, and both execute before takers. The roadmap phrase "cancel and post-only priority" is right that both precede takers, but the documented order between them is ALO first, then cancels. | Reading of S2 | Inference from documented text; see D6 |
| S4 | The sort applies "within each consensus batch (there are usually 1-2 consensus batches of actions in a block)". The 2025-11-06 capture says "within a block" without mentioning batches. | [HL-OB] current vs capture | Unclear which unit applied in Dec 2025; see D3 |
| S5 | An ALO order that would cross is rejected (`badAloPxRejected`) rather than matched. | [OX-SCHEMA] status table; tif table | Documented |
| S6 | IOC and ALO priority fees exist now. Prioritized IOC orders are sorted within ~70 ms buckets; prioritized ALO orders can jump ahead of orders placed less than 400 ms earlier at the same level, which node diffs express via `insertBefore`. All cancels still precede all immediately executable orders. | [HL-PRIO], [OBS] | Documented for 2026; Oxford Dec 2025 diffs have no `insertBefore` field, and priority fees launched in 2026 [PF-LAUNCH], so plain FIFO holds for Oxford data (D7). The IOC half of this row is corrected in section 10, "Priority-fee rules": only rates of 8 bps and more are bucketed |
| S7 | The fixture has 1,776 block times in 180 s; 97.7% of the gaps between them are 40 ms or more (mode 50 to 70 ms, median 87 ms). In the diff stream, which is execution order, 1,770 of those blocks are a single run in S2's order: exchange-run events (scheduled cancels, TWAP slices), then post-only placements, then cancels, then GTC and IOC orders with their fills. That holds once a modify is sorted by the order it places, as S2 says: of the 896 owner cancels directly followed in their block by a post-only add, 889 are the same user placing again on the same side. The other 6 blocks hold one more run. On two full hours (2025-12-01 00:00 and 01:00 UTC) 422 of 37,577 blocks and 177 of 37,942 are not a single run. | [FIX]; hours extracted with `scripts/extract_oxford_fixture.py`; counts from `tests/oxford_fixture.rs` and `examples/cancel_first.rs` | Observed. One block time is one sorted run in about 99% of blocks, which fits S2 and the "usually 1-2 consensus batches" of S4. Versions 0.1.0 and 0.1.1 miscounted the modifies (8 of 1,027 pairs) and concluded the opposite. See D3 |
| S8 | Hyperliquid's `node_fills_by_block` for 2025-12-01 hours 0 and 1 (blocks 813,866,559 to 813,957,917) has a line for every one of the 91,359 blocks, block numbers and times strictly increase, and no two blocks share a time (closest pair 0.6 ms apart, median gap 73 ms). Every BTC, ETH and SOL trade in Oxford's trade files for those hours (265,294) joins to a node fill by coin, price, size and both order ids, and its time equals that block's `block_time` to the nanosecond. 42,440 Oxford trade times map one to one onto 42,440 blocks. | [HL-BUCKET]; `scripts/check_node_blocks.py` | Observed. An Oxford block time is one block. Only blocks with a trade in these coins are joined; the rest are covered by the uniqueness of block times. See D3 |
| S9 | On the same two hours, each event of the 599 blocks that are not one sorted run was matched to the node action behind it [HL-REPLICA]: 117,960 of 120,133 events by their own oid, 73 lead events by rule, 2,097 side effects and unmatched events by the position of the event before them, 3 not at all. Sorted by each action's own S2 category (1 post-only only, 2 cancel, 3 sends a GTC, IOC or trigger order; a modify by the orders it places), 592 of the 599 blocks are one run (415 of 422 and 177 of 177); in 316 of them every non-lead event matched by its own oid. 795 events carry an Oxford class other than their action's category: 398 are the cancel half of a modify or batchModify, labeled cancel but sorted with the modify (mostly post-only, category 1), and 375 are post-only adds inside an `order` action that also sends a GTC or IOC, labeled maker but sorted with the takers (category 3). 7 blocks, all in hour 00, are not explained: in 6 a cancelByCloid (2) is followed by a post-only order (1), 5 in the same bundle and 1 in the next; in 1 the cancel half of a GTC batchModify (3) is followed by a cancel (2). | [HL-REPLICA]; `scripts/m19_explain.py`, `examples/split_blocks.rs`; counts in `docs/m19-split-blocks.json` | Observed. The second sorted runs are the join's labels, not consensus batches. See D3 and [docs/sorted-labels.md](docs/sorted-labels.md) |
| S8 | Margin is checked at placement and again for the resting side at each match. | [HL-OB] | Documented; out of scope for v0.1 (no margin model) |

**What the replay does with this.**

- Historical events are applied in diff-stream order. The replay never re-sorts history (D4). The sort rules matter for **hypothetical** orders.
- The replay's time unit is the **block**: every joined event that carries one block time. Nothing outside the chain acts between two events of a block, so the replay stops only between blocks and latency is counted in blocks (D3).
- Each event carries the **class** of the action behind it, which says where it runs inside a batch: lead (exchange-run events: scheduled cancels and TWAP slices), maker (post-only placements), cancel, or taker (GTC and IOC orders and their fills). A modify is one action; the data shows it as a user cancel directly followed in the same block by the same user's new order on the same side, either its add or, when it trades on arrival, its first fill. Both halves take the class of the new order (S2). A side effect has no category of its own: the removal of a filled order takes the class of the fill that emptied it, and an order the matching engine cancels or clips takes the class of the event before it in the block.
- A **batch** is a maximal run of a block's events whose class does not decrease. On Oxford data almost every block is one batch (S7); on node data without order statuses about a quarter are several (2,138 of 8,259 on the public fixture, after modify halves are paired, issue 60). The class drops inside the others. Checked against the node's ordered actions on two hours, nearly all of those drops are events whose class the join cannot know from this data, not second consensus batches (S9, D3).
- A hypothetical action submitted after block `t` with latency `k` (at least 1) takes effect in block `t + k`. `k` is one constant, or differs by kind of action and is drawn from measured delays (`src/delays.rs`, docs/random-delays.md). The data only has the blocks that touch the coin, so `k` of them are at least `k` blocks of the chain. Inside its block the action joins the **last** batch, so it is never placed ahead of an event it could have been behind, and is placed according to S2: an ALO after the batch's historical post-only placements (proposer order is unknown, so this is the back of the phase), a cancel in the cancel phase, and an IOC or GTC ahead of the batch's historical takers.
- Hypothetical orders do not change historical flow (no market impact). A resting hypothetical order fills in three cases: when historical fills at its level consume the queue ahead of it and then reach orders behind it (fills, not cancels, consume queue; this is why the join in section 5 needs removal reasons), when historical trades print through its price, and when an order that could take liquidity comes to rest on the other side at a price that crosses it, because that order would have traded with it first (it fills for the size that rests). A post-only order that rests at such a price fills nothing: Hyperliquid would have rejected it, and history stays as it was. Resizes (section 5) shrink the queue ahead but never fill. A hypothetical IOC or GTC takes from the visible opposite levels at the start of the taker phase without depleting them, so two hypothetical takers in one batch see the same depth.
- **Several hypothetical orders share the flow** (M37, `SimConfig::flow`, Python `simulate(..., flow=)`). Each lot of historical flow (a trade, or the resting size of a crossing taker) fills at most one hypothetical resting order, taken in price then time priority, and size owed to an order waiting on a match-time skip (next point) is set aside from that flow when it is owed. So over any block, the hypothetical bids at a price or below fill no more than what traded, or arrived as a crossing taker, at that price or below; asks likewise. Among hypothetical orders at one price, a post-only order that pays for priority goes ahead of a cheaper one still in its 400 ms window by the rule for historical orders. The rule holds both ways: an older hypothetical order that the new one cannot pass ends the tail for it, so it jumps no historical order standing ahead of that one, and one that it passed locks its place once that order's window is over, for as long as that order rests. A strategy with one order per side is unaffected. `Flow::PerOrder` offers the whole flow to every order, as if it were the only one: the default up to 0.13.0, and what the held-out tests and `own-orders` use, whose twins are separate questions. Takers don't share: with at most one order open, a taker would otherwise change what a later one finds, which is impact mode's job. Live mode follows the same rule per market.
- Match-time skips: when a trade hits an order behind a hypothetical order while size is still ahead, the trade is held as owed. If cancels by the matching engine (reduce-only, self-trade, margin) of the orders ahead clear the queue before the block ends, the owed size fills the hypothetical order, because the matching engine skipped those orders. What is still owed when the block ends is dropped and counted as an anomaly. (0.1.1 waited up to 2 s for such a cancel. Only its misdated fills made that necessary: with fills dated by their trades the cancel is always in the block of the trade.) Implemented in `src/sim.rs`.
- Validation: a virtual order put in the queue position of each of the 2,241 historical orders that traded (excluding 36 resized or match-time-canceled orders) fills exactly as much as the historical order by the end of every block: 3,246 trades, zero mismatches, zero anomalies (`tests/sim_fixture.rs`). On the two full hours of S7: 75,748 orders with 100,971 trades and 30,992 orders with 40,717 trades, zero mismatches and zero anomalies.
- Cross-check: the hftbacktest export (`src/hftbacktest.rs`) runs inside hftbacktest 0.9.4 itself (`tests/hftbacktest_crate.rs`). hftbacktest rebuilds the same 2,063 resting orders from it. Of 627 post-only test orders of one lot sent to both simulators, 587 fill in both, 473 of them at the same block time, and 38 fill in neither [FIX]. The rest fall under three differences between the fill rules, each checked order by order. hftbacktest passes over an order that rests alone inside the spread of its depth when a trade prints through its price (15 orders; this replay fills them at that trade). hftbacktest matches a post-only order that crosses the test order, which Hyperliquid would reject (S5): 98 orders, plus 2 that this replay rejects itself because the post-only order is placed in the block where they go live. And a TWAP slice at the head of the block where the order goes live trades with it in hftbacktest, which has no blocks (1 order). Versions up to 0.1.1 wrote each depth change right after its fill; in that order hftbacktest agrees on 290 of the same 587 (audit finding 5).
- A hypothetical **modify** (`Simulator::modify`) is one action that cancels an order and places a post-only replacement on the same side. Hyperliquid's default modify (`always_place` false, exchange endpoint doc, "Modify an order", read 2026-12-18) requires the new order to be ALO, or GTC that would not execute, which it overrides to ALO; a replacement that would execute is rejected after the original is canceled (also described by NautilusTrader's Hyperliquid adapter docs; until 0.5.4 the simulator let a GTC replacement take liquidity, issue 82). `always_place` true is not modeled. It is sorted by the replacement, as S2 sorts a modify (so it runs with the ALOs, before the batch's cancels, also under the after-takers counterfactual), and the replacement joins the back of its level, as an observed modify does: the data shows one as a cancel and a new order. So a modify and a cancel plus a new order submitted after the same block end at the same queue place (`sim::tests::a_modify_queues_like_a_cancel_and_a_new_order`). A modify that finds its order no longer resting places nothing; the replacement ends as `NotModified`.
- **Market-impact mode** (M18, opt-in: `SimConfig::impact`, Python `simulate(..., impact=True)`). Off by default, and the default is unchanged (golden digest). With it on: (1) a hypothetical GTC or IOC takes size from the historical orders it hits, in queue order, and every later event, in its block and after, sees what is left: later hypothetical takers, post-only cross checks, the size ahead of hypothetical resting orders, and historical fills, which trade only what is left of their order. A historical fill that finds less than it took in history loses the difference; it is not passed to deeper levels, because the taker's limit price is not in the data. (2) Resting orders always share what is left of the flow, as above. When an incoming historical taker crosses simulated makers, only its unfilled remainder joins the effective book. Limits: first-order effect only; no trader reacts to the hypothetical orders; an order behind a hypothetical one is spared the size the hypothetical order took, but that spare is not carried forward; a hypothetical taker never trades with a hypothetical resting order; and the strategy reads the historical book. The executable spec covers all three modes.
- **Executable spec** (M13). `tests/spec/reference.rs` restates the rules above as a plain matcher: the whole book is one `Vec` in arrival order, with hypothetical orders in it, and each block is an explicit list of steps in S2's order. `tests/spec.rs` runs random blocks (every event kind and class, split blocks, match-time skips) with random hypothetical orders, cancels and modifies, at latency 1 to 3, under both cancel timings, with shared flow, per-order flow and impact mode, and requires the engine and the reference to agree after every block. Its first run found two engine bugs, both fixed in v0.3: a second cancel of one order was dropped when the first ran, and `queue_position` answered for orders that had left. `scripts/spec_mutants.sh` seeds fourteen bugs into `src/sim.rs` (cancel timing, post-only placement, queue advance, match-time skips, joining the level, crossing adds, taker walk, repeated cancels, flow not shared, time before price, and four in impact mode: flow not shared, takers that do not deplete, history that ignores depletion, depletion that keeps the queue place); the spec fails on each.
- **Strategy runner** (`src/strategy.rs`, M12). A `Strategy` is called once before the first block and once after every block, with the book, the block, its orders and its new fills, and acts by submit, cancel and modify, each landing `k` blocks later as above. The runner adds nothing to the simulator: with a strategy that never acts the replay reproduces the golden digest, and a strategy's fills equal those of the same calls made by hand (`tests/strategy_fixture.rs`). With a no-op strategy the hot path stays allocation-free (`tests/alloc.rs`). Python strategies run through the same runner (`OxfordReplay.simulate`).
- **Fees.** Maker and taker rates are fractions of notional, a negative maker rate being a rebate. There is no default schedule, because Hyperliquid's rates depend on tier, staking and referral. `Pnl` reports cash, inventory at the mid, fees, and profit gross and net; the study's markouts give `net_bps` for a maker rate.
- The cancel-first study (M3) measures what trades, and at what markout, when every user cancel runs after the takers of its batch instead of before them: takers before cancels (D6). The data does not hold the order in which actions arrived, so an arrival-order counterfactual cannot be built from it.

## 8. Hot path plan

Goal: allocation-free steady state, then measure. Correctness gates every number (section 6).

- **Order lookup (implemented).** `oid -> slot` in an `FxHashMap` (`rustc-hash`, deterministic), pre-sized to twice the most orders that rest at once, which a pre-scan counts, so removals never force a reallocation. Versions up to 0.1.1 sized it for every order the input adds, and on a full hour the index outgrew the processor's cache ([docs/benchmarks.md](docs/benchmarks.md)). Oids are near-monotone, so a direct-mapped ring indexed by `oid - base` is a candidate if the hash map shows up in profiles.
- **Order slab.** `Vec<OrderNode>` with a free list; `u32` indices for `prev`, `next`, level. Pre-sized; freed slots are reused, so the slab never reallocates in steady state.
- **Price index (implemented in M2).** A `Vec` of levels per side, sorted with the best price last (`src/levels.rs`). Near-touch inserts and removals move only the few better levels; lookups check the best level, then binary search. It replaced `BTreeMap`, which allocates a node for new levels and so ruled out an allocation-free hot path. A tick ladder remains an option if profiles show the binary search.
- **Parsing.** Fixed-offset decoding for the binary format. For JSON, avoid building a `Value`; parse the six known keys directly.
- **Allocation check.** A test installs a counting `GlobalAlloc` and asserts zero allocations while replaying the fixture after warm-up. "Allocation-free" is a test result, not an assertion in prose.
- **Benchmarks (implemented).** `criterion` for throughput per stage (parse, join, reconcile, replay), on the fixture and on a full hour. `criterion` reports distributions of batch means, not per-event tail latency, so p50/p99 per update come from a separate harness that times each apply and sorts the samples (`benches/latency.rs`). Both are reported with CPU model and `rustc` version.
- **No `unsafe`** unless a benchmark shows a gain worth the review cost, per project rules.

## 9. Non-goals for v0.1

Matching ROADMAP.md:

- Live trading or order submission to Hyperliquid.
- Any vendor data redistributed in the repo.
- Wallet-level attribution or labeling of participants. (The fixture holds no addresses. Its order statuses keep the dataset's numeric user ids, which the join compares for equality to recognize a modify and never stores.)
- Platforms other than Linux and macOS.

Also out of scope until approved from the backlog: node output ingest (B1), HIP-3 and multi-coin replay in one run (B5), margin and liquidation modeling, trigger order activation logic beyond replaying the recorded `triggered` events, and ALO priority (`insertBefore`) semantics, which postdate the Oxford data.

## 10. 2026 data through 0xArchive (M25 desk answers)

Answers to M25's four questions from 0xArchive's public documentation, fetched 2026-12-16. None of this was tested against 0xArchive data: no vendor hour was fetched, and section 10.1 tested the node route instead. Sources: [L4 routes](https://docs.0xarchive.io/rest-api/order-books-l4) [OXA-L4], [Order history](https://docs.0xarchive.io/rest-api/order-history) [OXA-ORD], [Export schemas](https://docs.0xarchive.io/export-schemas) [OXA-EXP], [Pricing](https://0xarchive.io/pricing) [OXA-PRICE], [Data rights](https://docs.0xarchive.io/data-rights) (last modified 2026-10-16; the binding text is the Data License it links) [OXA-RIGHTS], and [HL-PRIO] read again on 2026-12-16 (page last modified 2026-11-10).

**(a) Order statuses: yes, documented.** Order history (`/v1/hyperliquid/orders/{symbol}/history`, WebSocket `l4_orders`, export schema `l4_orders`) gives one row per lifecycle event with `block_time`, `block_number`, `seq`, `oid`, `user_address`, `status`, `side`, `limit_price`, `size`, `orig_size`, `order_type`, `tif`, trigger and reduce-only flags [OXA-ORD]. That is close to Oxford's status record. Unverified: whether every status Oxford has (rejections, `triggered`, the self-trade and margin cancels) appears, and whether `seq` orders events within a block. Core coverage starts 2026-03-10/11.

**(b) Bulk export: yes, but not at hour grain.** Data Catalog exports are Parquet with zstd, ordered by date range, priced on uncompressed size: `l4_orderbook` (diffs plus checkpoints) and `l4_orders` $4/GB with a $12.50 minimum per line, `trades` $4/GB with $7.50 minimum, order subtotal at least $10 [OXA-EXP]. An `l4_orderbook` export carries one checkpoint per seven days of range, so rebuilding a chosen hour from an export means rolling forward from a checkpoint up to a week earlier. The API is the practical route for one hour: diffs and order events page at up to 10,000 rows (the 1,000 in the review is the default) [OXA-L4]. API credits pay for returned rows [OXA-PRICE]; the per-row rate is not stated on the pages read. Free gives 50k credits a month and only the last 30 days, far short of an hour of BTC (about 5 M diffs in December 2025, plus as many order events); Build is $49 for one month (80 M credits, full archive, $50 export credits). Cost per coin-hour is therefore a plan month, not a metered price, until the per-row rate is known.

**(c) Snapshots and blocks.** Every L4 snapshot carries `last_block_number`, `checkpoint_timestamp` and `diffs_applied`; `diffs_applied: 0` is a clean checkpoint, anything higher is 0xArchive's own roll-forward from one, and a historical book can carry `is_crossed` [OXA-L4]. So a snapshot names its block. But a snapshot at an arbitrary time is 0xArchive's reconstruction from the same diffs hyperghost would replay. Matching it tests agreement with their reconstructor (as M8 did with oxarchive), not with the exchange. Only a clean checkpoint is independent, and whether a clean checkpoint is itself a node snapshot is not documented.

**(d) Terms.** Research, backtesting, storage and transformation are permitted. Written permission is required for raw redistribution, bulk copies, a substitute feed, benchmarks and indices, and "an output that exposes original records or allows them to be reasonably reconstructed" [OXA-RIGHTS]. For hyperghost: the ingest code is ours to publish; vendor records never enter the repository (rule 12, D5); a published 2026 example or test fixture built from vendor rows would need permission. Whether a README benchmark table on a vendor hour counts as a "benchmark" in their sense (an index-like product) is unclear; ask before publishing one. **Read again on 2026-12-27** ([Data License](https://0xarchive.io/policies/data-license), [Terms](https://0xarchive.io/terms)): the same rules, plus three points. An output is fine without permission when it "materially transforms the source data" and does not expose records or let them be reconstructed. Accuracy, completeness and latency results you measure against their service may be published on the same condition. Data your own node receives, also over their peering, is outside the license. hyperghost ships none of their data and calls none of their services: `xval/` uses only their MIT-licensed crate, on our own data.

**Priority-fee rules, corrected** [HL-PRIO]. ALO: the tail of each level holding orders placed within the past 400 ms is sorted by priority rate; the window is continuous. IOC: below 8 bps the fee moves effective arrival time (about 45 ms per bp); at 8 bps and above, orders in the same 70 ms unix-time bucket are sorted by fee. Cancels precede all immediately executable orders in either case. In a replay both are already in the recorded order and in `insert_before`; the model matters only for hypothetical orders. 0xArchive fills `insert_before` from 2026-07-21 only [OXA-L4], so 2026-03-11 to 2026-07-20 data cannot show ALO priority even where it applied.

### 10.1 The node route, measured (2026-12-16)

The 0xArchive hour was not fetched. M25 tested the node's own output instead. On the maintainer's typed OK ("Proceed", after an itemized estimate), we ran a non-validator node once in Tokyo (AWS spot r7i.4xlarge, 500 GB gp3, about 5.4 hours, about $2.60 in total) with `--write-raw-book-diffs --write-order-statuses --write-fills --write-misc-events --serve-info` [HL-NODE]. Then we deleted the instance. The recording stays local and is never committed (rule 12): it holds trader addresses, and the review's scope excludes committing node data.

- **Getting a node to sync is the hard part.** It took 50 minutes. Most peers answered `Peer full` or cut the state download short. It worked once the README's seed peers were combined with the API's gossip root IPs and peer discovery was turned on. The same failure keeps a Tokyo node stuck for days in [hyperliquid-dex/node#179](https://github.com/hyperliquid-dex/node/issues/179) (open). The Foundation's peer that avoids it needs 10,000 staked HYPE and maker tier 1 [HL-FNODE]. A user can record their own data, but not reliably on demand.
- **What was recorded.** 19:00 to 21:00 UTC: blocks 1260135890 to 1260238002, 102,113 consecutive blocks with no gap, one JSON line per block. Each line holds the block number, block time and events. Each event holds user, oid, coin, side, px and the raw book diff:
  - `new` carries `sz` and, when the order was placed ahead of others, `insertBefore` (the oid it was placed in front of);
  - `update` carries `origSz` and `newSz`;
  - `remove` is a bare string.

  The all-coin output was about 10 GB of diffs and 39 GB of order statuses per hour, uncompressed. Kept for BTC, ETH and SOL and zstd-compressed, two hours came to 93 MB of diffs, 557 MB of statuses and 8 MB of fills. About 68 M diff events per hour across all coins carried `insertBefore` 2.69 M times in the first hour and 2.52 M in the second.
- **Checkpoints that name their block.** `hl-node compute-l4-snapshots` turns the node's state snapshot (taken every 10,000 blocks, about 2.2 GB) into a full L4 book in about 20 seconds. The result is per coin, bids and asks, with oid, px, sz and timestamp. A second kind, from the info server's `fileSnapshot` with `l4Snapshots`, adds users and trigger orders and gives its height. Both are the exchange's own state, not a reconstruction from the diffs, so they settle question (c) for node data: block-exact and independent.
- **The rebuild matches exactly.** Seeded once from the checkpoint at 1260140000 and replayed without reseeding through 13.7 M BTC, ETH and SOL events, the book matched every later checkpoint (1260150000 to 1260230000, nine per coin) exactly:
  - the same set of oids, with the same side, px and sz for each;
  - the right queue order in 100% of price levels;
  - no remove or update of an unknown oid, no `insertBefore` naming an absent order, and every `origSz` equal to the replayed size.

  Seeding from the info-server snapshot at 19:00 and checking at 20:00 (blocks 1260135896 and 1260187087) was also exact. A checkpoint at height H is the book after block H. Assuming "before block H" instead gives 113 to 228 wrong orders per coin. A checkpoint's order within a level is the queue order: a few levels are not in timestamp order, as `insertBefore` predicts.
- **`insertBefore` matters, but only for queue order.** Replaying the same window with every new order appended at the back of its level still gets every order and size right. Queue order is then wrong in 69, 87 and 37 levels across the nine checks for BTC, ETH and SOL, 0.03% to 0.1% of all levels. Most levels hold one order, so the error per contested queue is larger; that was not measured.
- **The invisible queue goes away.** A checkpoint lists every resting order, including the ones that never trade or cancel inside the window. On node data the size ahead is exact, not a lower bound (`docs/fidelity.md`).

The throwaway check (Python, 673 s, 913 MB peak memory) stays with the data and was not committed.


## Decisions on the open questions

The first draft listed eight open questions. Each is now decided. "Verified" means checked against a source or the fixture. "Decision" means a judgment call that the code must make visible and testable.

- **D1 (was Q1). Reconciliation without snapshots: decision.** The three levels in section 6 replace "reconcile with every snapshot in the fixture" as the M1 criterion; ROADMAP.md M1 is updated to match. Levels 1 and 2 run on every event and are fatal. Level 3 (snapshot equality) runs whenever a snapshot exists, which in v0.1 means synthetic tests, and node data later (B1). The project rule "every book state reconciles or the run fails" still holds: "reconciles" now means levels 1 and 2 on Oxford data. A run that leaves seeded orders untouched reports the count; it does not pass silently. Since 0.1.2 level 2 checks three streams against each other, and every check has a name and a test input that fails it (section 6).
- **D2 (was Q2). External snapshot source: decision, not used in v0.1.** Hyperliquid's `hyperliquid-archive` S3 bucket has hourly L2 snapshots (`market_data/[date]/[hour]/l2Book/[coin].lz4`), uploaded "approximately once a month" with "no guarantee", requester pays, and no license stated [HL-HIST]. They are L2 (aggregated), not L4, so at best they check level totals. They cannot go into the repo (no license) or CI (needs an AWS account). An optional local-only L2 cross-check against them is noted for after v0.1. Not a dependency.
- **D3 (was Q3). Unit of time and sort unit: decision, revised in 0.1.2.** The block is the unit of time, and inside a block the replay cuts a batch wherever the class drops (section 7). On the fixture 1,770 of 1,776 blocks are one batch; on two full hours 98.9% and 99.5% are (S7). On those hours 64% and 72% of the remaining class drops follow a lone user cancel that sits between post-only placements; the rest follow a run of six or more cancels or a taker event, as the start of a second sorted run would. A cancel whose replacement was rejected does not explain the first kind: with the rejected statuses kept, 4 of 321 such cancels have one from the same user in the block. So a block with several batches is either several consensus batches (S4) or an action the join cannot recognize from this data, and a hypothetical action joins the last batch to stay on the safe side. Versions 0.1.0 and 0.1.1 took the batch as the unit of time on the strength of a wrong count (S7), which let a delayed order act inside the block it had reacted to: 36% of consecutive steps on the full hour shared a block time. Checked against block heights in 0.2 (S8): an Oxford block time is exactly one chain block, so the unit is right. Why 1% of blocks hold a second sorted run was checked in v0.3 against the node's ordered actions (S9, ROADMAP.md M19): sorted by what each action was, 592 of the 599 such blocks on the two hours are one run. The drops come from the class the join gives an event, not from a second consensus batch: the cancel half of a modify is labeled cancel but runs with the modify, and a post-only order sent in the same action as a GTC or IOC is labeled maker but runs with the takers. 7 blocks stay unexplained (S9); a cancelByCloid running before a post-only order in 6 of them contradicts S2 as written, unless the cloid-to-oid join is wrong there, which this data cannot settle. The replay still cuts batches where the Oxford class drops, so in those blocks it splits one sorted run in two. Labeling events by their action needs the node actions for every hour, which the Oxford data does not carry (ROADMAP.md B29); the sort rule itself recovers nearly all of those labels, and since 2026-12-27 the two studies use them (`relabel::one_run`, [docs/sorted-labels.md](docs/sorted-labels.md)). The replay and the simulator still take the labels as the join gives them. On the two hours that have them, relabeling the 795 events (`examples/relabeled_study`) merges the false batches (hour 01: 37,942 batches for 37,942 blocks; hour 00: 37,585 for 37,577, the 7 unexplained blocks) and moves the cancel-first study little: the share of traded size that takers before cancels would add goes from 15.53% to 15.84% in hour 00 and from 14.21% to 14.22% in hour 01, and the 1 s gap does not change (-1.49 and -0.57 bps). The labels make the published share slightly low, not high, on these hours; the sample days were not checked then; they were rerun with labels from the sort rule on 2026-12-27 ([docs/sorted-labels.md](docs/sorted-labels.md)). Rerun on 0.4.0 code (allocator fix, 894943a, same inputs): the cancel-first share with unfilled IOCs goes from 18.33% to 18.66% in hour 00 and from 17.03% to 17.04% in hour 01 (1 s gap -1.53 and -1.54, -0.69 and -0.69 bps), so the label effect is the same size as before the fix. The post-only arm of docs/priority-rules.md, rerun the same way, goes from 18.87% to 19.36% of traded size in hour 00 and from 18.11% to 18.16% in hour 01; its 1 s gap moves from -0.29 to -0.28 and stays at +0.42 bps. On these two BTC hours neither shift reaches half the 681-hour interval's half-width. The replay counts only blocks that touch the coin, and the chain has more: on the two hours 45,878 and 45,481 chain blocks against 37,577 and 37,942 BTC block times, so one BTC block is about 1.2 chain blocks on average, and latency `k` means at least `k` chain blocks (section 7).
- **D4 (was Q4). Diff stream is in execution order: verified on the fixture, and checked on every run.** Joined timestamps never decrease (section 5), every `new` matches an `open` or `triggered`, and every `remove` matches a terminal status. M1 property tests assert monotone joined time on any input and fail if it breaks. Since 0.1.2 reconciliation also fails when adds do not arrive in oid order (D5), when a fill does not take the first live order of the best level, or when a trade is not in the block where its aggressor arrived (section 6).
- **D5 (was Q5). Oids increase in execution order: verified on the fixture.** All 86,601 `open` statuses have strictly increasing oids in stream order. The only out-of-order `new` diffs are triggered orders, which keep their original oid (3 cases). Seeding uses (creation time, oid), and an M1 test asserts the property. Since 0.1.2 reconciliation enforces it on every add of an order that is not a trigger order: it holds for all 2,452,163 and 1,937,768 such adds of the two full hours of S7.
- **D6 (was Q6). What the cancel-first study measures: decision.** S2 places ALO-only actions before cancels, and both before takers. The study keeps its name but defines it precisely: what a resting maker's cancels running before takers in the same batch keep from trading. The counterfactual was first written as cancels and takers interleaved in arrival order. The data does not hold arrival order inside a block, so the study measures the opposite extreme, takers before cancels: every user cancel runs after every taker of its batch (revised for 0.1.2, issue 9). One arm draws each cancel's place among the takers at random as a proxy for arrival order. ALO-before-cancel ordering is held fixed in every arm, so it is not counted. Since 0.4.0 (outside audit, ROADMAP.md M22) every hypothetical fill carries its source (`study::Source`): a print that another maker had in the data moves to the twin and adds no volume; a taker that rested in the data, or an IOC that got no fill, can add volume, the resting taker only as an upper bound because the study does not follow what that order did later. The headline share counts all three and must never be called added volume. The writeup must call the rule "cancels before takers" and the counterfactual "takers before cancels", never "cancels first" and never "without the rule".
- **D7 (was Q7). Priority fees postdate the data: verified, secondary sources.** Order priority launched on mainnet on 2026-04-13, initially for IOC orders [PF-LAUNCH]. ALO priority followed around July 2026 ([PF-LAUNCH]; `insertBefore` support landed in [OBS] on 2026-07-14). The Oxford data is December 2025, so plain FIFO within a level is correct for it. `insert_before` stays in the event type for node data. Since M26 the simulator applies the rules to hypothetical orders, which pay no fee: from block time 2026-04-13 00:00 UTC (`sim::PRIORITY_FEES_LIVE_NS`) GTC and IOC orders run after the historical takers of any block where a taker paid a fee (node fills carry `priorityGas`; without that list, after every block's takers, a bound) and ahead of them elsewhere, since zero-fee arrival order is not in the data; and for 400 ms after a hypothetical order rests (`sim::ALO_PRIORITY_WINDOW_NS`), every add at its level that carries `insertBefore`, so paid a fee, goes ahead of it, together with the orders behind it that the add skipped (younger than the hypothetical order, so in the window, and paid at least as much; 0.5.2, issue 57). A fee-paying add that met no lower-fee order and was never skipped shows no `insertBefore`, so this is a lower bound on what goes ahead; `Simulator::assume_window_adds_paid` takes every add in the window as paid, the upper bound. On the node fixture's 3,755 one-lot test orders the two bounds fill 3,513 and 3,509 orders, and total wait to fill differs by 1.3%. Since M33, `Simulator::with_alo_priority` replaces both bounds with the rates real post-only orders paid (read from `replica_cmds`) and lets a hypothetical post-only order pay one ([docs/priority-fees.md](docs/priority-fees.md)); an add the data shows jumping whose rate was not read is placed by the lower bound. Since issue 41, `Simulator::with_taker_priority` lets a hypothetical IOC order pay too: it arrives sooner by 45 ms per bp (at most 8 bps, whole blocks only) and runs right after the last historical taker of its block that paid at least as much, a ranking that assumes they were sent together ([docs/priority-fees.md](docs/priority-fees.md#taker-priority-ioc-orders)). Live mode applies both rules.
- **D8 (was Q8). Node diff side spelling: decision.** The B1 parser will accept both `"A"`/`"B"` (what [OBS] deserializes from real node output) and `"Bid"`/`"Ask"` (the [HL-L1] example). Anything else is an ingest error. Only relevant to B1.
