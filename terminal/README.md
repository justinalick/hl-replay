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

Use `--clock auto` (default) for exchange time on native tapes and receipt time on public tapes. Override with `--clock receipt` or `--clock exchange`. Exchange mode skips untimestamped context and out-of-order packets. Alert `recv` retains receipt time and `time_ms` is the evaluation clock used for windows, cooldowns and forward marks. Node arrivals over five seconds behind the block timestamp carry `catchup: true`. Use `--suppress-catchup` to warm state without emitting those alerts or consuming cooldowns. Empty rule arrays disable all alerts. Rules require unique names, finite numeric thresholds, nonnegative cooldowns and distinct nonempty symbols if filtered.

## Live terminal

Run `hl-market live markets.db` alongside the recorder. Open http://127.0.0.1:8765. This is a local, unauthenticated monitor. Do not expose it publicly. The server only reads the tape. Use one recorder for all monitored markets and restart the viewer if adding symbols.

Hover to inspect a past book, footprint and tape. Bubbles show USD trade size. Bands encode square-root displayed USD relative to the visible peak and expire after five seconds. Blank regions mean insufficient observations. Stale prices are orange. Cumulative flow resets at a session break and spans the buffered portion of the selected window. Footprint totals and signed flow use the same receipt clock. The first load reads up to 4,000 events, then retains 12,000 in the browser. The default scanner catches up in batches on requests. Click an alert to change markets.

## Historical playback

Run `hl-market replay markets.db --coin BTC` and open http://127.0.0.1:8766. Or copy the sequence number from a scanner alert and use `hl-market replay markets.db --at-seq 1657` with your own sequence number. This selects the event's market automatically. Pass the same `--rules rules.json` used for scanning.

- Scrub by arrival sequence, step one event (including equal timestamps), change speed or jump to the next non-bootstrap trade, book or alert. Playback pauses at session boundaries. Press play to continue. A gap or initial context may have no chart yet.
- Use `--start-seq` and `--end-seq` for inclusive bounds. The upper bound is fixed at launch. Use a static tape for reproducibility since recorder retention can delete earlier data. By default each market loads the first 20,000 events at most. Seeking with `--at-seq` keeps up to 10,000 earlier events within the clip. Switching markets preserves the playhead, including sequence ties. If no earlier observation exists, step forward explicitly.
- The scanner warms up from the preceding gap or earliest retained history, so opening long sessions may take time. Charts show only loaded history. The browser has the whole clip for navigation. Displayed metrics and alerts stop at the playhead. Export downloads JSON through that event within the selected time window and current session, including its opening gap and bootstrap records when in range.

This viewer consumes the recorder's SQLite schema. It does not reconstruct order queues or simulate fills.

## Native L4

Build the Python reader and terminal together from this checkout with a Rust toolchain. The published 0.5.4 wheel lacks both the bounded event API and the block stream. The live recorder checks for the new API before creating its database.

```sh
python -m pip install ./python ./terminal
```

### Oxford in one minute

Try the bundled BTC extract first. Use **Next book** to reach a block close, then **Inspect changes** to pin its order events. Change speed or seek to an alert while keeping the selected table open.

```sh
d=tests/fixtures/oxford
hl-market oxford btc.db --coin BTC --diffs "$d"/*diffs* \
  --statuses "$d"/*statuses* --trades "$d"/*trades*
hl-market scan btc.db --forward 5
hl-market replay btc.db
```

For an extracted [Oxford mirror](../scripts/mirror_oxford.py), select a UTC coin-hour. The native reader supports BTC, ETH and SOL. One import consumes a matching gzipped book diff, accepted order status and trade file. Use separate tapes for distinct hours. A full hour can require several GB of RAM because the native session holds the window. Python iterates joined events in batches of 16,384 via `event_chunks()`, avoiding a second full event frame.

```sh
hl-market oxford hour.db --mirror /data/oxford --hour 20251201-00 --coin BTC
hl-market replay hour.db --at-seq 100
```

The loader reconciles Oxford events and seeds the book from available evidence. Oxford lacks node checkpoint heights. Its block index starts at zero. Fills are joined maker-side book events, with varying evidence for time and size. The import prints native confirmation counts. Cite Albers, Cucuringu, Howison and Shestopaloff, [Oxford L4 dataset](https://doi.org/10.5281/zenodo.18184441), CC BY 4.0. See [attribution](../tests/fixtures/oxford/ATTRIBUTION.md) for the modified extract.

### Node archives

```sh
d=tests/fixtures/node
hl-market node sol.db --coin SOL --sz-decimals 2 \
  --diffs "$d"/*diffs* --fills "$d"/*fills* --checkpoints "$d"/*checkpoint*
hl-market replay sol.db
```

Supply chronological files after each flag. Include opening and closing L4 checkpoints named by height. Add matching `--statuses` files when available. The native reader verifies through the closing checkpoint. Unknown removals remain unknown. Each changed block emits its maker fills in event order followed by one post-block book. A fill on an ask is a buy. Quantity is the decrease on the fill event. A subsequent removal adds no volume. At a trade step the ladder still shows the preceding block until the next book. Historical timing uses block milliseconds, with exact nanoseconds preserved as strings. Alert forward returns use this clock.

### Live queue monitor

Start a [node writing batch-by-block files](../docs/live.md) and supply its checkpoint directory and correct market size decimals. Use two shells.

```sh
hl-market node-live live.db --root ~/hl/data --checkpoints ~/hl/l4 --markets SOL=2 xyz:GOLD=4
# In the other shell
hl-market live live.db
```

Open http://127.0.0.1:8765 and choose **Inspect queue**. Each row shows the order ID, one-based queue position and base size ahead at that price. The pinned snapshot remains labeled while the market moves. Replay a captured queue using `hl-market replay live.db`.

- Each served height produces a book for every configured market, including unchanged books. Each matched maker execution gets a separate trade row before its market’s block close. One SQLite transaction commits all markets at that height. The latest verified height can lag the head. Resync clears the displayed book and resets scanner history. Stalls retain the last observation with a stale warning. Monitor node lag as well as arrival age.
- Live charts and scanner windows use local receipt time. Catch-up can compress a long interval into a short burst. Use block time for exchange-time analysis. Hover a trade for maker order ID, size, height and block timestamp. The tape, footprint and signed flow include executions at all prices. Older snapshot-only tapes still label flow unavailable.
- The live viewer loads up to 4,000 recent events on open or market switch. It then processes new rows in sequence, presenting each new block close separately. A slow or background tab can fall behind. The recorder runs independently. For older events use replay with `--at-seq`.
- All L4 commands require a new database. Depth defaults to 20 price levels per side, adjustable with `--depth 1` through `--depth 50`. Native queue extraction is limited to selected levels. Every close stores a compressed queue update, so disk consumption can be substantial. Measure CPU and disk usage before monitoring many markets. The live tape grows until stopped.
- Keep the SQLite database. Its orders table is keyed by book sequence and is fetched on demand. JSON clips and Parquet exports include the main tape only. Order IDs are public but potentially linkable. Keep the terminal on localhost.

### Queue storage and monitoring

Live queue updates store compressed changes by price level. Full snapshots occur on the first book, after every gap and every 128 observations per market. Viewing an order queue replays at most 127 changes and preserves price-time priority. The inspector also reads older uncompressed tapes. Keep the complete SQLite database because individual changes depend on previous rows.

The terminal reports exchange age (display time minus exchange time), ingestion lag (receipt minus exchange time) and receipt-to-display lag (including polling and rendering backlog). Keep clocks synchronized. Use `--rules`, `--clock` and `--suppress-catchup` with scan, live or replay. These switches govern alerts, while chart position and live trade flow follow receipt time. For local browser tests install Playwright and Chromium or set `HL_CHROMIUM` to a Chromium executable.

For node tapes the status line shows expected, received, missing and duplicate heights separately per input including read-ahead. A fault at a later height preserves the preceding valid frames. See [stream integrity](../docs/live.md#ordered-fault-delivery-and-integrity-counters).

On live node recovery a gap clears queue history. Previously published heights are skipped until the reader advances, so repeated trades cannot stop the writer or inflate volume. A reseed does not retroactively correct old tape rows. The browser resumes a failed poll from its last displayed sequence.

## Market observatory

Run these commands against a recorder database or an imported node or Oxford tape.
Replace 1657 with a sequence from your own recording. For native execution simulations select a book close, since a trade within a block has no updated book yet.

```sh
hl-market liquidity markets.db --coin BTC --band-bps 10 --horizons 1000,5000 --follow
hl-market toxicity markets.db --fee-bps 0.5 --horizons 1000,5000
hl-market execute markets.db --coin BTC --at-seq 1657 --side buy --quantity 2 --fee-bps 2
hl-market execute markets.db --coin BTC --at-seq 1657 --side sell --quantity 5 --slices 10 --interval-ms 1000
hl-market investigate markets.db --at-seq 1657 --radius 50 --html event.html > event.json
```

In **live** or **replay**, expand **Analyze displayed book**, enter a quantity in
base units and click **Analyze snapshot**. The result stays pinned to the named
book close. It uses at most 2,000 events for that coin in the current session
through that close, subject to replay bounds. Re-run to update. The panel uses
zero fees, 1 and 5 second horizons and 500 ms tolerance. Check the timestamp
and book age before interpreting a snapshot. It may be historical or stale.

### Read the output

- **Liquidity** reports visible notional, largest level share and whether the
  outermost recorded level reaches the requested band on each side. Each
  starting book contributes its in-band USD. Overlap is the fraction still
  displayed at the same prices at the endpoint, capped at starting size.
  Prices beyond the endpoint's recorded depth are excluded and reported
  as unobserved share. Replacement orders can produce 100% overlap.
  Neither order identity nor cancellation intent can be inferred.
- **Toxicity** ranks markets by ascending USD-weighted net maker markout at
  each horizon. An aggressor sell fills a maker bid, earning
  `10000 * (future_mid / fill_px - 1) - fee_bps`. Reverse the price term
  for maker asks. Negative fees represent rebates. Side results are weighted
  by fill notional. The arithmetic mean and negative fraction count prints
  equally. Compare coverage and sample sizes before ranking markets. Public
  prints and native maker fills may have different granularity. These are
  realized tape markouts, without a model of your queue position or hedges.
- **Execute** consumes recorded levels in price order, optionally through
  `--limit` inclusive. Cost is signed slippage versus the initial mid plus
  the specified fee in bp on executed size. Positive cost is worse. A partial
  fill leaves unfilled quantity explicit. Without a sequence the decision is
  at the last observation of that coin. The latest book must be in session and
  within tolerance on tape time. Equal-sized scheduled slices use distinct
  later snapshots in their scheduled slots. Missing slices are skipped, with
  no catch-up. Gaps and invalid books stop the schedule. Later snapshots
  can contain liquidity already consumed in the simulation. No orders are
  sent. This estimate omits feedback, latency, passive fills and lot rounding.
- **Investigate** returns a sequence-ordered window bounded by session breaks.
  Radius counts same-market events per side. Signed flow counts aggressor
  buys positively. Archive change counts distinguish executions from removal
  records such as `remove_fill`. Live node books report visible order counts.
  HTML is offline and refuses to overwrite an existing path. Review trade
  identifiers and event details before sharing. This window includes future
  observations and is intended for retrospective analysis.

Liquidity and toxicity emit JSON lines by market and horizon. Omit `--coin`
to include every market. `--follow` first summarizes the existing tape,
then emits updated cumulative batches as new rows arrive. Completed samples
survive session changes. Pending samples never cross gaps or invalid books.
`--clock auto` uses public receipt time and native exchange time. Monitors
skip bootstrap prints and out-of-order or untimed observations. For each
sample, the first valid book at or after the target must arrive within
`--tolerance-ms` (default 500). Inspect mean delay, pending, interrupted and
expired counts. A null estimate means no usable denominator. Sparse books
can make short horizons unusable. Counts advance on observed market events,
even if the recorder later stops. Pending memory scales with event rate and
the requested horizons.

### Python

```python
from contextlib import closing
from hl_market import observatory, store

with closing(store.open_db("markets.db")) as db:
    batches = observatory.monitor(
        db, "toxicity", horizons=(1000, 5000), fee_bps=0.5, follow=False
    )
    for batch in batches:
        for row in batch:
            print(row["coin"], row["horizon_ms"], row["weighted_net_bps"], row["matured"])
```
