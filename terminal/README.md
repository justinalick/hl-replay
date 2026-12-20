# hl-market

Local companion for hl-replay. Install with Python 3.10 or later from the repository root.

```sh
pip install ./terminal
hl-market record markets.db --coins BTC,ETH,SOL,HYPE,xyz:GOLD
# In another shell
hl-market status markets.db
hl-market export markets.db new-directory
```

Use one writer per SQLite file. Ctrl+C stops it. Choose explicit symbols, `--dex xyz` or `--all` for perp discovery at startup. Standard mode subscribes to public l2Book, trades and activeAssetCtx. Lite mode (`--lite`) skips depth. Over 1,000 subscriptions fails before connecting. Budget other connections on your IP separately. The recorder retains no wallet fields. No node, signing or keys. Use `hl-market snapshot snapshot.db --coins BTC` for an isolated HTTP book.

The tape uses SQLite WAL. seq is arrival order, recv is local UTC milliseconds clamped against clock regression and exchange_ms is the source timestamp when provided. Keep the computer clock synchronized. Earlier trades received at startup are tagged bootstrap. Deduplication uses market, exchange time and trade ID. Session markers invalidate continuity. A public feed cannot prove completeness or attribute cancellations. Monitor status by stream. Reconnects back off up to 90 seconds. Normal shutdown records a disconnect. A crash leaves the last event visible until the next session marker.

Optional `--retention-days 30` deletes older rows in the specified database hourly. Use only on a dedicated recording. SQLite reuses free pages. Export writes a consistent snapshot as Zstd Parquet grouped by hex-encoded UTF-8 coin and UTC receipt day. Sort by seq, decode payload as JSON. Keep the SQLite file for playback. Treat exports and copies as sensitive. To test, install pytest and run `python -m pytest -q terminal/tests`.
