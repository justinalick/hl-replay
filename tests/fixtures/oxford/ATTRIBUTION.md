# Attribution

The files in this directory are a small extract of:

> J. Albers, M. Cucuringu, S. Howison, A. Y. Shestopaloff, "An Open Book: Level 4 Order Book Data from the Hyperliquid Exchange," Zenodo, 2026. [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441). Accompanying paper: SSRN 6465720.

The dataset is licensed under [Creative Commons Attribution 4.0 International (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/). This extract is redistributed under the same license. The authors do not endorse hyperghost.

## What was extracted

One contiguous three-minute BTC window at the very start of the dataset, from 2025-11-30T23:59:59.867Z to 2025-12-01T00:02:59.867Z (block time of the order-status stream).

| File | Source member | Content |
|---|---|---|
| `btc_20251201_00_order_statuses.bin.gz` | `btc_orders_202512.tar.xz` : `20251201/btc_00.data.gz` | 175,345 original 54-byte order-status records, gzip-compressed |
| `btc_20251201_00_book_diffs.jsonl.gz` | `book_diffs_202512.tar` : `20251201/ex0.gz` | 173,367 BTC raw book diffs (85,093 new, 85,012 remove, 3,262 update), JSON lines, gzip-compressed |
| `btc_20251201_00_trades.jsonl.gz` | `trades_2025_12.tar` : `20251201/0.gz` | 3,253 BTC trades (175 of them TWAP slices), JSON lines, gzip-compressed |
| `btc_20251201_00_manifest.json` | (generated) | Window bounds, record counts, SHA-256 of each file, source offsets |

## Changes made (CC BY 4.0 section 3(a)(1)(B))

- **Order statuses:** kept only records with `ts` inside the window. Dropped records whose status never touches the book: `statusId` 0, 3, 6, 8, 15, 17 (rejections). Kept records are byte-identical to the source. They keep the dataset's numeric `userId` (708 distinct values in this window). The dataset's `users.csv`, which maps those ids to addresses, is not included.
- **Book diffs:** kept only `coin == "BTC"`. Removed the `user` field (an Ethereum address) from every record. Other fields keep their original values and key order. The window ends just before the first BTC `new` diff whose `oid` is greater than the largest `oid` opened in the status window. Book diffs carry no timestamp or block number, so this end boundary is exact to within one block, not to the nanosecond.
- **Trades:** kept only `coin == "BTC"` with `time` inside the window. Removed every field that identifies a trader: `user` (an Ethereum address), `start_pos` and `cloid` from both `side_info` entries, and the transaction `hash`. Also removed `trade_dir_override`, which nothing reads. The kept fields (`coin`, `side`, `time`, `px`, `sz`, and the `oid` and `twap_id` of both sides) keep their original values and key order.
- No other data from the record is included: no rejected-order files, no `users.csv`.

## How to reproduce

```bash
python3 scripts/extract_oxford_fixture.py --coin BTC --date 20251201 --hour 0 --seconds 180
```

The script streams the archives over HTTP (range requests on the two uncompressed tars, an early-terminated xz stream for the order statuses), writes only the output files above, and refuses to run with less than 2 GB free. Output is byte-reproducible: gzip is written with `mtime=0`, and the SHA-256 values in the manifest must match. A run takes about 30 seconds and reads only the leading part of each source member.

## Seed state

The window does not start from an empty book. 1,982 BTC orders are removed or updated in the window without a preceding `new` diff: they were resting before the dataset begins. See `DESIGN.md`, section "Seeding", for how the replay handles them.

## User ids

The fixture keeps the dataset's numeric user ids as published. It is not anonymized.
