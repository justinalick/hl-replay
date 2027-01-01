# hl-market

Local companion for hyperghost. Install with Python 3.10 or later from the repository root.

```sh
pip install ./terminal
hl-market record markets.db --coins BTC,ETH,SOL,HYPE,xyz:GOLD
# In another shell
hl-market status markets.db
hl-market export markets.db new-directory
```

Use one writer per SQLite file. Ctrl+C stops it. Choose explicit symbols, `--dex xyz` or `--all` for perp discovery at startup. Standard mode subscribes to public l2Book, trades and activeAssetCtx. Lite mode (`--lite`) skips depth. Over 1,000 subscriptions fails before connecting. Budget other connections on your IP separately. The recorder retains no wallet fields. No node, signing or keys. Use `hl-market snapshot snapshot.db --coins BTC` for an isolated HTTP book.

The tape uses SQLite WAL. seq is arrival order, recv is local UTC milliseconds clamped against clock regression and exchange_ms is the source timestamp when provided. Keep the computer clock synchronized. Earlier trades received at startup are tagged bootstrap. Deduplication uses market, exchange time and trade ID. Session markers invalidate continuity. A public feed cannot prove completeness or attribute cancellations. Monitor status by stream. Reconnects back off up to 90 seconds. A malformed frame (for example `data: null`, a list where an object belongs or a null `ctx`) ends the session with a disconnect marker and reconnects. A subscription rejection or a configuration error stops the recorder. Normal shutdown records a disconnect. A crash leaves the last event visible until the next session marker.

Optional `--retention-days 30` deletes older rows in the specified database hourly. Use only on a dedicated recording. SQLite reuses free pages. Export writes a consistent snapshot as Zstd Parquet grouped by hex-encoded UTF-8 coin and UTC receipt day: one read transaction, so rows a running recorder appends meanwhile are excluded, never half included. The destination must not exist. Files are staged in a hidden sibling directory (`.NAME.partial-*`) and renamed into place only after `manifest.json` (schema, row count) is written, so a directory with `manifest.json` is a complete export. The export directory and its files get the usual umask permissions. A failed export removes its staging directory and can be retried to the same path. The next export to the same destination removes marked staging directories left by a killed process. Older unmarked directories are left intact because they may belong to another export. Read one export at a time (`pl.scan_parquet("NAME/**/*.parquet")`): a glob over the parent directory also matches hidden `.partial-` directories. Do not run two exports to the same name at once. Sort by seq, decode payload as JSON. Keep the SQLite file for playback. Treat exports and copies as sensitive. To test, install pytest and run `python -m pytest -q terminal/tests`.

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

Build the Python reader and terminal together from this checkout with a Rust toolchain. The terminal has no `l4` extra: install `./python` from the same checkout as below. The imports and the live recorder check for the new API before creating a database.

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

Supply chronological files after each flag. Include opening and closing L4 checkpoints named by height. Add matching `--statuses` files when available. The native reader verifies through the closing checkpoint. Unknown removals remain unknown. Each changed block emits its maker fills in event order followed by one post-block book. A fill on an ask is a buy. Quantity is the decrease on the fill event. A subsequent removal adds no volume. At a trade step the ladder still shows the preceding block until the next book. Historical charts show block milliseconds. The scanner uses exact block nanoseconds for alert windows, cooldowns and forward returns on the exchange clock. Alerts give both `time_ms` and a decimal string `time_ns`.

### Live queue monitor

Start a [node writing batch-by-block files](../docs/live.md) and supply its checkpoint directory and correct market size decimals. Use two shells.

```sh
hl-market node-live live.db --root ~/hl/data --checkpoints ~/hl/l4 --markets SOL=2 xyz:GOLD=4
# In the other shell
hl-market live live.db
```

Open http://127.0.0.1:8765 and choose **Inspect queue**. Each row shows the order ID, one-based queue position and base size ahead at that price. The pinned snapshot remains labeled while the market moves. Replay a captured queue using `hl-market replay live.db`.

- Each served height produces a book for every configured market, including unchanged books. Each matched maker execution gets a separate trade row before its market’s block close. One SQLite transaction commits all markets at that height. The latest verified height can lag the head. Resync clears the displayed book and resets scanner history. Stalls retain the last observation with a stale warning. Monitor node lag as well as arrival age.
- Live charts use local receipt time. The scanner uses block time on native tapes by default. Catch-up can compress a long interval into a short burst. Use block time for exchange-time analysis. Hover a trade for maker order ID, size, height and block timestamp. The tape, footprint and signed flow include executions at all prices. Older snapshot-only tapes still label flow unavailable.
- The live viewer loads up to 4,000 recent events on open or market switch. It then processes new rows in sequence, presenting each new block close separately. A slow or background tab can fall behind. The recorder runs independently. For older events use replay with `--at-seq`.
- All L4 commands require a new database. Depth defaults to 20 price levels per side, adjustable with `--depth 1` through `--depth 50`. Native queue extraction is limited to selected levels. Every close stores a compressed queue update, so disk consumption can be substantial. Measure CPU and disk usage before monitoring many markets. The live tape grows until stopped.
- Keep the SQLite database. Its orders table is keyed by book sequence and is fetched on demand. JSON clips and Parquet exports include the main tape only. Order IDs are public but potentially linkable. Keep the terminal on localhost.

### Queue storage and monitoring

Live queue updates store compressed changes by price level. Full snapshots occur on the first book, after every gap and every 128 observations per market. Viewing an order queue replays at most 127 changes and preserves price-time priority. The inspector also reads older uncompressed tapes. Keep the complete SQLite database because individual changes depend on previous rows.

The terminal reports exchange age (display time minus exchange time), ingestion lag (receipt minus exchange time) and receipt-to-display lag (including polling and rendering backlog). Keep clocks synchronized. Use `--rules`, `--clock` and `--suppress-catchup` with scan, live or replay. These switches govern alerts, while chart position and live trade flow follow receipt time. For local browser tests install Playwright and Chromium or set `HL_CHROMIUM` to a Chromium executable.

For node tapes the status line shows expected, received, missing and duplicate heights separately per input including read-ahead. A fault at a later height preserves the preceding valid frames. See [stream integrity](../docs/live.md#ordered-fault-delivery-and-integrity-counters).

On live node recovery a gap clears queue history. Previously published heights are skipped until the reader advances, so repeated trades cannot stop the writer or inflate volume. A block whose timestamp is earlier than the last published block is not written: the recorder writes a gap naming both blocks and resumes at the next block that is not late (equal timestamps are normal). A reseed or a stop clears this check, since its gap row already ends the session, so an outlier block time cannot turn every later block into a gap. A block without a positive timestamp is written untimed and does not count. Execution also refuses a native book or decision stamped (to the nanosecond) before any earlier book of its market on the tape, gaps included, which covers tapes recorded before this check. A reseed does not retroactively correct old tape rows. The browser resumes a failed poll from its last displayed sequence.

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

### Timing and inference

The defaults changed to **as-of** pricing and **conservative** depletion.
For a sensitivity check, repeat the same request with a different policy.

```sh
hl-market toxicity markets.db --horizons 100,1000 --mark-policy asof --max-quote-age-ms 100
hl-market toxicity markets.db --horizons 100,1000 --mark-policy next --tolerance-ms 100
hl-market toxicity node.db --mark-policy block --horizons 1,5,10
hl-market execute markets.db --coin BTC --at-seq 1657 --side buy --quantity 5 --slices 10 --interval-ms 1000 --latency-ms 25 --execution-policy asof --depletion conservative
```

Liquidity and toxicity emit JSON lines. Omit `--coin` to include every market.
`--follow` warms up on the existing tape and emits cumulative batches as rows
arrive. Completed samples survive session changes. Pending samples cannot
cross a gap or invalid book. Auto clock uses receipt time for public tapes
and exchange time for native tapes. Exchange mode preserves native nanoseconds
where present. Sequence breaks timestamp ties. Bootstrap prints are excluded.

- `asof` uses the most recent valid quote at or before the horizon. A book
  exactly at the target wins when observed. Otherwise a later timestamp
  releases the prior quote before applying the later event. A trade needs
  a book observation after its sequence, including its own native block close.
  The pre-trade midpoint alone cannot mature a trade. Quotes older than
  `--max-quote-age-ms` expire. The default is the tolerance, initially 500 ms.
- `next` uses the first book at or after the target within `--tolerance-ms`.
  A label becomes available only when that book arrives. Do not backdate it.
- `block` interprets horizons as counts of subsequent recorded native closes.
  A trade's own close is zero. Archives may omit empty heights. A block count
  does not imply a fixed time or an uninterrupted range of chain heights.
- `realized_ms` gives the median, P95 and P99 elapsed time from fill to quote.
  These are exact through 8,192 samples and use deterministic reservoir
  sampling thereafter. Negative mean delay means an earlier endpoint.
  Pending entries remain pending at tape end. Pending memory grows with rate
  and horizon.

### Toxicity and ranking

The maker bid sign is +1 and the maker ask sign is −1. Net markout in bp is
`sign * (endpoint - fill) * 10000 / fill - fee_bps`. Breakevens are neutral.
Negative fees model rebates. Side and combined means use fill USD weights.
The arithmetic mean and sign fractions weight each print equally.

The spread component uses the latest fresh, previously observed midpoint.
Movement uses the signed change from that reference to the endpoint.
A native reference is a previous block close proxy. No later close is used
to infer the midpoint immediately before an execution. On the paired sample,
`spread_capture_bps + price_movement_bps - maker_fee_bps = paired_net_bps`.
Negative movement means adverse selection even if spread capture offsets it.
A missing pre-trade quote leaves the decomposition unavailable and does not
remove an otherwise valid net markout.

Eligible markets rank from lowest to highest weighted net bp at each horizon.
Defaults are `--min-matured 500 --min-count-coverage 0.8 --min-notional-coverage 0.8`.
These are configurable screening choices, not calibrated significance tests.
Unranked rows keep their diagnostics. Coverage denominators include all
non-bootstrap prints, even late, untimed, expired, interrupted and pending
prints. Compare both USD and count coverage by maker side, size (below $1k,
$1k to below $10k, $10k and above) and trailing volatility. High volatility
means at least 5 bp root sum of squared consecutive mid returns ending in
the trailing second. Long quote gaps are excluded and missing regimes
are labeled unknown. Censoring may still be nonrandom.

`weighted_net_ci95_bps` is a deterministic percentile interval from a streaming
Poisson time-block bootstrap. All matured fills in a session and trade-time
bucket share a weight. The ratio of weighted net dollars to traded dollars
is recomputed per replicate. Defaults are `--block-ms 60000 --bootstrap-reps 400`.
Use blocks longer than the dependence horizon and check sensitivity. Fewer
than ten populated buckets or zero replicates yield null. The interval
conditions on observed fills and cannot correct missing outcomes.

### Execution assumptions

Select a book close on native tapes. Untimed and bootstrap decisions are
rejected. Quote age at decision must pass both receipt and selected clock
checks. The default decision is the last observation of the requested coin.
This is tape time, not a wall-clock freshness guarantee.

Equal base-quantity slices are scheduled from the decision at
`--interval-ms` spacing. Each arrives after `--latency-ms` (default zero).
The default `--execution-policy asof` walks the last visible book at arrival.
`next` waits for the first subsequent close, subject to tolerance and the
next slot boundary. Each slice reports timing in nanoseconds as strings,
quote age, realized latency and unfilled quantity. Missed slots are listed
separately. Gaps, invalid books and tape end stop execution. There is no
catch-up. The original arrival mid is the benchmark for all legs. Positive
cost is worse. Total bp equals signed slippage dollars plus fees charged on
executed notional, divided by filled size times benchmark mid, times 10,000.

Each simulation reports three scenarios. `--depletion` selects the headline.

- **Conservative** carries prior consumption forward by price on L2. Native
  multi-slice replay tracks known order IDs, size reductions, removals and
  replacements. Live queues use observed priority. Archive changes are
  replayed from the start in recorded order, which can be expensive. When
  initial checkpoint orders are unidentified their residual size is grouped
  ahead of known adds and inventory is labeled `mixed`. This cannot recover
  missing queue positions or priority insertions. Single sweeps use levels.
- **Replenishment** credits observed regrowth after shrinkage or disappearance
  within visible depth. Prices outside recorded depth are not presumed gone.
- **Optimistic** independently sweeps every snapshot and can consume the
  same displayed size repeatedly.

`filled_range` and `cost_range_bps` span the scenarios. Costs exclude zero-fill
scenarios and can refer to different filled sizes. These are sensitivity
ranges, not guaranteed bounds on real trading. No orders are sent. There is
no endogenous price response, passive fill model or exchange lot rounding.

### Event reports

`investigate` returns a sequence-ordered window bounded by session breaks.
Radius counts same-market events per side. Signed flow counts aggressor
buys positively. Archive change counts distinguish executions from removals
such as `remove_fill`. HTML is offline and refuses to overwrite an existing
path. Review trade identifiers before sharing. This report includes future
observations and is intended for retrospective analysis.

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
