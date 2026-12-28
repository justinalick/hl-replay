# Node fixture: SOL, blocks 1260150001 to 1260160000

Ten thousand consecutive Hyperliquid mainnet blocks of SOL (block times 2026-12-16 19:16:30.97 to 19:28:19.42 UTC, about 12 minutes), with the two node checkpoints that bound them. It is the only node data committed to this repository (ROADMAP M26).

## Source

Our own non-validator node on mainnet, recorded on 2026-12-16 from 19:00 to 21:00 UTC with `--write-raw-book-diffs --write-order-statuses --write-fills --write-misc-events --batch-by-block --serve-info` (DESIGN.md 10.1). Nothing here comes from a vendor.

## Files

| File | Content | Size (gzip -9) |
|---|---|---|
| `sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz` | Raw book diffs, 10,000 lines, 264,238 SOL events (16,451 `new` diffs carry `insertBefore`) | 2,545,541 B |
| `sol_1260150001_1260160000_node_fills.jsonl.gz` | Fills, 10,000 lines, 1,862 SOL fills | 246,183 B |
| `sol_1260150000_l4_checkpoint.json.gz` | L4 book at block 1260150000, 11,891 orders | 220,233 B |
| `sol_1260160000_l4_checkpoint.json.gz` | L4 book at block 1260160000, 11,939 orders | 221,646 B |

SHA-256:

```
c6ec3e6b2f4b8d065763a26de5a0075b0e546d84b76256e7d0c23cdae4e08e89  sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz
dc5fdb34d6a518ccd840af5776416d2dd1e52b9bcc1487272052fbdf42728efd  sol_1260150001_1260160000_node_fills.jsonl.gz
32643b605a0ea22803a7800265fc6eeb664c2a3d933b3036b3abd461edc7552d  sol_1260150000_l4_checkpoint.json.gz
cc983b7ccd3ceeb8ba2b2d1a74f4c338329dab3fdd602b5a8a81c460cbd1f8bf  sol_1260160000_l4_checkpoint.json.gz
```

gzip is written with no file name and mtime 0.

## Format

The diffs and fills keep the node's `--batch-by-block` line format: one compact JSON object per block, `{"local_time", "block_time", "block_number", "events"}`, every block from 1260150001 to 1260160000 present once and in order, including blocks with no SOL event (`"events": []`). Field names and their order are the node's.

- Diff event: `{"user", "oid", "coin", "side", "px", "raw_book_diff"}`, where `raw_book_diff` is `{"new": {"sz", "insertBefore"?}}`, `{"update": {"origSz", "newSz"}}` or the string `"remove"`. `side` is `"A"` or `"B"`.
- Fill event: `[user, {"coin", "px", "sz", "side", "time", "startPosition", "dir", "closedPnl", "oid", "crossed", "fee", "tid", "feeToken", "twapId", ...}]`.
- Checkpoint: the output of `hl-node compute-l4-snapshots`, kept to SOL: `[["SOL", [bids, asks]]]`, best price first, and within a price level in queue order. Each order is the node's order object (`coin`, `side`, `limitPx`, `sz`, `oid`, `timestamp`, `origSz`, `tif`, ...), with no user.

**Checkpoint H is the book after block H.** The diffs therefore start at block 1260150001.

## Changes made

- Kept only events and book entries with `coin == "SOL"`.
- Every user address became a pseudonym `0x` + 40 hex digits holding a sequence number in order of first appearance (`0x0000000000000000000000000000000000000001` to `0x0000000000000000000000000000000000000192`, 402 in all), the same address getting the same pseudonym in every file.
- Removed every `hash` (transaction hash), `cloid` (client order id) and `builder` field, wherever it occurs.
- Oids, prices, sizes, times, trade ids and block numbers are unchanged.
- After the cut, the files contain no `0x` + 40-hex string that is not a pseudonym and no 64-hex string.
- Pseudonymized, not anonymized: every trade here is public on chain, so matching the fills to Hyperliquid's public trade feed can link a pseudonym back to its address.
- Order statuses are not included: for this window they come to 5.3 MB gzipped (335,614 events), over the fixture's size budget.

## Rebuild check

Seeded from `sol_1260150000_l4_checkpoint.json.gz`, applying the diffs block by block (`new` at the back of its level, or just before `insertBefore` when present; `update` sets `newSz` after checking `origSz`; `remove` deletes), the book at block 1260160000 equals `sol_1260160000_l4_checkpoint.json.gz` exactly: the same 11,939 orders with the same side, price and size, and all 9,255 price levels in the same queue order. No remove or update named an unknown order, no `insertBefore` named an order absent from its level, and every `origSz` matched. The same check over the whole two-hour recording matched all nine checkpoints for BTC, ETH and SOL (DESIGN.md 10.1).
