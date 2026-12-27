# Node fixture: xyz:GOLD (HIP-3), blocks 1260580001 to 1260590000

Ten thousand consecutive Hyperliquid mainnet blocks of `xyz:GOLD`, a HIP-3 perp on the `xyz` dex (block times 2026-12-17 03:43:06.87 to 03:54:49.41 UTC, about 12 minutes), with the two node checkpoints that bound them. It is the first HIP-3 data committed to this repository (ROADMAP M30). `szDecimals` is 4 (from the exchange's `meta` request with `"dex": "xyz"`).

## Source

Our own non-validator node on mainnet, recorded on 2026-12-17 from block 1260570001 to 1260630000 (03:32 to 04:43 UTC) with `--write-raw-book-diffs --write-order-statuses --write-fills --batch-by-block --serve-info`. Nothing here comes from a vendor.

## Files

| File | Content | Size (gzip -9) |
|---|---|---|
| `xyzGOLD_1260580001_1260590000_node_raw_book_diffs.jsonl.gz` | Raw book diffs, 10,000 lines, 30,590 events (372 `new` diffs carry `insertBefore`) | 439,730 B |
| `xyzGOLD_1260580001_1260590000_node_fills.jsonl.gz` | Fills, 10,000 lines, 174 fill events (87 trades, both sides) | 186,950 B |
| `xyzGOLD_1260580001_1260590000_node_order_statuses.jsonl.gz` | Order statuses, 10,000 lines, 42,658 events | 825,702 B |
| `xyzGOLD_1260580000_l4_checkpoint.json.gz` | L4 book at block 1260580000, 3,668 orders | 70,415 B |
| `xyzGOLD_1260590000_l4_checkpoint.json.gz` | L4 book at block 1260590000, 3,695 orders | 70,869 B |

SHA-256:

```
480aec87048985a5aebc11aab52d07c6211476875357cc1df94f09d3a1ca9c47  xyzGOLD_1260580001_1260590000_node_raw_book_diffs.jsonl.gz
e62adad12520daefeff643e12cc7c80b45509bb26c3c0de57851c17f27643279  xyzGOLD_1260580001_1260590000_node_fills.jsonl.gz
443a0deddf5898609f4198fa48fe1fa101012a77e5b41f72df9aef4283472002  xyzGOLD_1260580001_1260590000_node_order_statuses.jsonl.gz
e3434b856a22499ddbf2f6c2fb8e639b17cf2fa8c1953a7ba1500e6e3b482334  xyzGOLD_1260580000_l4_checkpoint.json.gz
f22dfc2445ac052b2b3f6075d2395b8845eb2cbe0da73eba48b1bfe01396b079  xyzGOLD_1260590000_l4_checkpoint.json.gz
```

gzip is written with no file name and mtime 0.

## Format

Same as `tests/fixtures/node/README.md`: the node's `--batch-by-block` lines, one compact JSON object per block, `{"local_time", "block_time", "block_number", "events"}`, every block from 1260580001 to 1260590000 present once and in order, including blocks with no `xyz:GOLD` event. HIP-3 coins carry their dex prefix in `coin` (`"xyz:GOLD"`) in diffs, fills, statuses and checkpoints alike.

- Diff event: `{"user", "oid", "coin", "side", "px", "raw_book_diff"}`.
- Fill event: `[user, {"coin", "px", "sz", "side", "time", ...}]`.
- Status event: `{"time", "user", "status", "order": {"coin", "side", "limitPx", "sz", "oid", "timestamp", "orderType", "tif", ...}}`.
- Checkpoint: the output of `hl-node compute-l4-snapshots`, kept to this coin: `[["xyz:GOLD", [bids, asks]]]`, best price first, queue order within a level, no user.

**Checkpoint H is the book after block H.** The diffs therefore start at block 1260580001.

## Changes made

- Kept only events and book entries with `coin == "xyz:GOLD"`.
- Every user address became a pseudonym `0x` + 40 hex digits holding a sequence number in order of first appearance (`0x0000000000000000000000000000000000000001` to `0x000000000000000000000000000000000000005b`, 91 in all), the same address getting the same pseudonym in every file.
- Removed every `hash` (transaction hash), `cloid` (client order id) and `builder` field, wherever it occurs.
- Oids, prices, sizes, times, trade ids and block numbers are unchanged.
- After the cut, the files contain no `0x` + 40-hex string that is not a pseudonym and no 64-hex string.
- Pseudonymized, not anonymized: every trade here is public on chain, so matching the fills to Hyperliquid's public trade feed can link a pseudonym back to its address.

## Rebuild check

`hyperghost.NodeReplay` seeded from `xyzGOLD_1260580000_l4_checkpoint.json.gz` (`sz_decimals=4`, with the statuses) replays all 30,590 diffs and reproduces `xyzGOLD_1260590000_l4_checkpoint.json.gz` exactly, queue order included (`checkpoints_checked` 1, 3,695 orders on 2,633 price levels, `fills_unmatched` 0, `removes_unexplained` 0). The same check over the whole recording (blocks 1260570001 to 1260630000) matched all six later checkpoints for both `xyz:GOLD` and `xyz:SP500`.
