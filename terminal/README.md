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

## Scan markets

```sh
hl-market scan markets.db --follow
hl-market scan markets.db --rules rules.json > alerts.jsonl
```

Follow warms up on the existing tape and prints new alerts. Without follow, replay through the starting high water mark. Each JSON line has a sequence number for investigation. Example rules.json

```json
[{"name":"thin_bid","coins":["BTC","ETH"],"all":[["bid_drop_pct",">=",50],["delta_30s","<",-10000]],"cooldown":120}]
```

Conditions use numeric comparisons and must all pass. A rule fires only on an update to a referenced field. Other inputs expire after five seconds. Cooldowns are per market and rule in seconds. Session boundaries clear all state. The selected clock controls windows. See METRICS and DEFAULT in scanner.py for available fields and illustrative thresholds. Customize per instrument. The defaults are descriptive, not trading signals.

Bid and ask depth use **visible** USD notional within 10 bp of each snapshot's own mid. Drops compare adjacent valid snapshots up to 30 seconds apart. Movement of the band and feed truncation also change depth. Do not infer canceled orders. Volume and signed buy-minus-sell notional cover the last 30 seconds including partial warmup. Volume multiple compares a partial UTC 30-second bucket with the prior 20 completed buckets' median, after warmup. OI change compares a minute ago within five seconds. Premium is mark versus oracle in bp. A missing metric cannot trigger a rule.

Use `--forward 30` offline to add the unsigned-direction market return (positive means price rose) in bp from a fresh midpoint at signal time to the first book at or after 30 seconds. A gap, missing mid or over five seconds of delay gives null. Future prices are never inputs to the scanner.

## Live terminal

Run `hl-market live markets.db` alongside the recorder. Open http://127.0.0.1:8765. This is a local, unauthenticated monitor. Do not expose it publicly. The server only reads the tape. Use one recorder for all monitored markets and restart the viewer if adding symbols.

Hover to inspect a past book, footprint and tape. Bubbles show USD trade size. Bands encode square-root displayed USD relative to the visible peak and expire after five seconds. Blank regions mean insufficient observations. Stale prices are orange. Cumulative flow resets at a session break and spans the buffered portion of the selected window. Footprint totals and signed flow use the same receipt clock. The first load reads up to 4,000 events, then retains 12,000 in the browser. The default scanner catches up in batches on requests. Click an alert to change markets.

Use `--clock auto` (default) for exchange time on native tapes and receipt time on public tapes. Override with `--clock receipt` or `--clock exchange`. Exchange mode skips untimestamped context and out-of-order packets. Alert `recv` retains receipt time and `time_ms` is the evaluation clock used for windows, cooldowns and forward marks. Node arrivals over five seconds behind the block timestamp carry `catchup: true`. Use `--suppress-catchup` to warm state without emitting those alerts or consuming cooldowns. Empty rule arrays disable all alerts. Rules require unique names, finite numeric thresholds, nonnegative cooldowns and distinct nonempty symbols if filtered.
