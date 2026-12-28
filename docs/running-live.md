# Leaving it running: live mode as a service

`hyperghost live` and `hyperghost serve` are meant to be left running beside a node: they stop serving when a book is in doubt, get a new checkpoint, and start again without help. This page says what that promise is, what has been tested, and how to run it as a service with alerts.

## What is promised, and what has been shown

| Promise | How it is checked | Not shown |
|---|---|---|
| No wrong book is served without a warning. A book in doubt is withdrawn, and every message says how far it is from the last matched checkpoint | A fake node with its own order book, which shares no code with hyperghost, compares digests with a websocket client's book: 4,618 compared over 48.9 hours of chain time (2,200,521 blocks, 2026-12-25), 0 wrong. On mainnet, two runs of 24 hours: 284 of 284 checkpoints matched and 1,088 of 1,088 books compared were equal | Blocks after the last matched checkpoint are only checked by the book's own rules ([live.md](live.md#what-is-served)) |
| It recovers alone from a node restart, lost or repeated blocks, a line cut in half, a stalled stream, a dead info server, half a snapshot, and its own `kill -9` | The same run: 440 faults, 176 stops, each over within 1.0 seconds. On mainnet: 5 restarts of the node and 3 stops on the first day, over in 5, 5 and 6 seconds; none on the second | The causes of the 3 stops are fixed, but only tested on made-up faults |
| Memory does not grow with time | A simulated day with a book of mainnet's size: lowest memory after a checkpoint 52 MB in the first hours and 56 MB in the last ([memory](#memory)) | That it stays flat for a day on mainnet. It rose in both 24-hour runs, before the fix |
| One bad client can't hurt the others | Tests: a client that stops reading, one that never finishes its handshake, one that vanishes, one that subscribes too often, and, since 0.12.0, one that never stops sending | A public, hostile network. Keep it behind a proxy |
| You can tell from outside whether it works | `/healthz` and `/metrics`, tested with the alert rules below | |

**Two 24-hour runs on a real mainnet node, neither a clean pass.** The test was: every checkpoint matches, any stop recovers by itself, memory stays flat, nobody touches it. Every checkpoint and every compared book matched in both. The first had three stops, all bugs in hyperghost. The second had none, but memory rose all day. The cause is found and fixed ([memory](#memory)), and the fix has not run for a day on a real node. Treat this as well tested, not proven.

### The two days on mainnet

BTC, ETH, SOL and xyz:GOLD, on a 16 vCPU server that also ran the node.

| | 2026-12-25 07:44 to 12-26 07:45 UTC | 2026-12-26 09:24 to 12-27 09:25 UTC |
|---|---|---|
| Blocks, events | 1,207,192 and 100 million | 1,201,611 and 60 million |
| Checkpoints | 140 of 140 matched; 8 more requests failed because the node was down | 144 of 144 matched |
| Books compared with a fresh start, by an independent client | 536 of 536 equal | 552 of 552 equal |
| Missing blocks | 0. About 13,800 were written twice after node restarts, with the same content, and dropped | 0, and none twice |
| Stops | 3, over in 5, 5 and 6 seconds with nobody's help | 0 |
| `/healthz` unhealthy | about 88 minutes, 6% of the day | about 11 minutes |
| Restarts of hyperghost, of the node | 0 and 5 | 0 and 0 |
| Newest block's age | median 0.84 s; at worst 39 minutes, while the node was down | median 0.84 s, p99 75 s, at worst 4.6 minutes |
| Written by the node to in the book | mean 357 ms | median about 0.4 s, p99 about 2.3 s (from the histogram) |
| Resident memory | 250 to 445 MB, peak 786 MB | 188 MB after an hour, 276 MB at the end, which was the peak |

- **The node was the weak part both days.** On the first it stalled at 00:00 and from 03:56 to 05:01, and a watchdog restarted it five times; its log was not kept, so why is not known. On the second it lost its peers twice, for 2.5 to 4.5 minutes, and found new ones alone. Both times it had just begun to write its own state to disk (2.2 GB every 10,000 blocks). A slow disk is a guess, not a finding.
- **A node can be steadily late.** For the first half hour of the second day, and for 13 minutes after an outage, the node ran about 74 seconds behind the chain. hyperghost keeps serving its last exact book meanwhile, so a client must look at the age ([below](#what-a-client-must-do)).
- **The three stops were two bugs, fixed before the second day.** hyperghost took a liquidation handed to the backstop, and a netting between vaults, for trades with missing data. And it asked for checkpoints by the clock while the node caught up at many times the chain's speed, and reached its own limit of 30,000 blocks without one. Both have tests that reproduce them. The second day had neither event as far as its log shows, so the fixes are tested on made-up data only.

### Memory

**The growth was mostly the allocator, not lost data.** At each checkpoint hyperghost frees the events since the last one, tens of MB. The first time glibc's `malloc` frees such a buffer it moves later ones onto its own heap, and there small live blocks keep the freed space from going back to the system. Three things fix it: the systemd unit sets `MALLOC_MMAP_THRESHOLD_=131072`, which switches that behaviour off; the per-block timing samples stop at 100,000 instead of a million; and the event buffer shrinks sooner. **If you don't use the unit, set the variable yourself** (Linux with glibc).

`scripts/live_memory.py` reproduces it without a node: a book of 100,000 orders, busy and quiet spells, and a checkpoint every 8,300 blocks. Same data, one simulated day (144 checkpoints, 1.2 million blocks, 59 million events):

| Resident memory after a checkpoint | First sixth of the day | Last sixth |
|---|---|---|
| Before: median, lowest | 106 MB, 70 MB | 169 MB, 137 MB |
| With the code changes, no variable | 114 MB, 79 MB | 141 MB, 124 MB |
| With both | 68 MB, 52 MB | 74 MB, 56 MB |

With both, the difference between resident memory and what hyperghost itself has reserved did not grow over the day. `hyperghost_memory_bytes` reports the reserved part by what it holds, so you can watch for growth outside it.

Memory still follows the market: an event takes 80 bytes until the next checkpoint, and the busiest spell of that day took 246 MB.

On two hours recorded from a mainnet node (BTC, ETH and SOL, 90,000 blocks), fed much faster than a node writes, the old build ended at 410 MB and the new one with the variable at 283 MB. Every checkpoint matched in both.

**A backlog leaves some memory behind.** Lines wait in memory, up to 64 MB a stream, when hyperghost falls behind, and glibc keeps part of that space afterwards. In that fast feed its heap grew to 138 MB in four checkpoints and then stopped. Fed no faster than hyperghost could follow, it stayed at 11 to 12 MB. So expect a step after a long outage of the node, not a slope.

Not shown: that this was all of the growth on the two real days. Their logs don't split memory by part; `hyperghost_memory_bytes` is new.

**Statuses of orders that never rested were kept.** Found in an audit on 2026-12-28 and fixed. When the node writes order statuses, hyperghost keeps what they say of an order (its time in force, its cancel reason, that it is reduce-only) until the order's `remove`. An order that never reaches the book gets none: an IOC or market order, a trigger order, a rejected reduce-only order. Each stayed for the life of the process, 57 bytes for a reduce-only IOC order, and `hyperghost_memory_bytes` did not count it. The simulated day above feeds no statuses, so it could not show this; the 12 minutes of the xyz:GOLD fixture leave 26 such orders behind. They are now forgotten at the end of their block, and `hyperghost_memory_bytes{part="order_statuses"}` counts what is kept for the orders in the books. How much of the growth on the two real days this was is not known.

Repeat both yourself: the last two rows of the table above (`live_memory.py`, a day in minutes on the large book), and the long run with its faults (`live_soak.py`, about 5 minutes for 27 hours of chain time on a small book, so its memory says nothing about the table). The table's resident figures were read 2.4% low: the script took the kernel's kB, which are 1,024 bytes, for 1,000. The script is fixed; the table is as measured.

```
cargo build --release --features server
python3 scripts/live_memory.py --checkpoints 144
python3 scripts/live_soak.py --blocks 1200000
```

## Run it under systemd

[`deploy/hyperghost-serve.service`](https://github.com/justinalick/hyperghost/blob/main/deploy/hyperghost-serve.service) is a unit to copy and edit. It passes `systemd-analyze verify`; it ran for two separate days on a real node, before the memory setting was added. What matters in it:

- **`Restart=always`, `StartLimitIntervalSec=0`.** There is nothing to shut down cleanly and no state to save, so any end is safe, `kill -9` included. A restart seeds from the newest checkpoint, or asks the info server for a new one if that is more than 10,000 blocks (about 13 minutes) old.
- **Exit codes.** 1 is a failure that a restart may cure, such as a node that has not written anything yet after a reboot. 2 is a command line that can't work, and the unit does not retry it.
- **The node's own user.** The node process writes the info-server snapshots into the checkpoint directory, and hyperghost deletes them there.
- **`MemoryMax=4G`.** One market needs little, but every client may lag by up to `--max-buffer-mb` before it is dropped, so the worst case is about `--max-clients` x `--max-buffer-mb` (32 x 64 MB = 2 GB in the unit; the defaults, 256 x 64 MB, allow 16 GB) on top of about 0.6 GB while a snapshot is read. Set all three together.

For `hyperghost live`, change the subcommand and drop `--listen`, `--max-clients` and `--max-buffer-mb`.

**Always give `--info-server`** (start the node with `--serve-info`). Without it a stop lasts until you put a checkpoint in the directory yourself, and a restart reads every block since the last one, serving old books while it catches up.

## Keep the disk from filling

hyperghost deletes the snapshots it asked for, also those a killed run left behind (once they are an hour old). It never touches the node's files, and those fill a 500 GB disk within days. Run this from the node user's crontab:

```
15 * * * * find ~/hl/data/node_*_by_block/hourly -type f ! -name '*.gz' -mmin +90 -exec gzip {} \;
45 * * * * find ~/hl/data/node_*_by_block/hourly -type f -mmin +1440 -delete
```

Only finished hours are compressed, and an hour may be compressed or deleted while hyperghost runs. Keep at least two hours. The node's other output (`replica_cmds`, `periodic_abci_states`) needs its own rule: see the [node README](https://github.com/hyperliquid-dex/node).

## Health and metrics

`--metrics 127.0.0.1:9184` answers two requests, from a thread of its own:

- **`/healthz`**: 200 when a book is served, the read loop ran in the last 30 seconds, and the newest block is no older than `--max-age` seconds (default 120). Otherwise 503, with the reason in the body. A node can run steadily 70 seconds behind the chain ([live.md](live.md#latency-and-cost)), so if yours does better, set a tighter `--max-age`.
  With `--demo` it stays 503: the recorded blocks are old.
- **`/metrics`**: Prometheus text. The help line of each metric says what it is.

| Metric | Why you want it |
|---|---|
| `hyperghost_serving`, `hyperghost_healthy` | Is there a book, and is it fresh |
| `hyperghost_head_block_time_seconds` | Age of the newest block: `time() -` this |
| `hyperghost_blocks_since_verified` | How far the book has run past its last checkpoint |
| `hyperghost_checkpoint_mismatches_total` | A served book was wrong. The one number that must stay 0 |
| `hyperghost_stops_total`, `hyperghost_stalls_total` | How often serving stopped, or a stream paused |
| `hyperghost_stream_missing_blocks_total{stream}` | Blocks the node never wrote |
| `hyperghost_write_to_book_seconds`, `hyperghost_apply_seconds` | Histograms of the reader's own delay and work |
| `hyperghost_clients`, `hyperghost_clients_dropped_total` | `serve` only: who is connected, who was too slow |
| `process_resident_memory_bytes`, `hyperghost_memory_bytes{part}` | Memory, and what hyperghost's own share of it holds |

```yaml
# prometheus.yml
rule_files: [prometheus-alerts.yml]
scrape_configs:
  - job_name: hyperghost          # the alert rules use this name
    static_configs:
      - targets: ["127.0.0.1:9184"]
```

[`deploy/prometheus-alerts.yml`](https://github.com/justinalick/hyperghost/blob/main/deploy/prometheus-alerts.yml) has nine rules, with a `promtool` test beside it. Four of them page: it can't be scraped, no book for 2 minutes, the newest block over 2 minutes old, and a checkpoint mismatch. **On a mismatch, distrust every book since the last `book matches checkpoint` line in the log.** A checkpoint that itself is wrong looks the same, and hyperghost sides with the checkpoint.

The endpoint has no password. Keep it on localhost or a private network.

## Serve it beyond localhost

`serve` has no TLS and no password on purpose. Put a proxy in front: [`deploy/nginx.conf`](https://github.com/justinalick/hyperghost/blob/main/deploy/nginx.conf) adds both, plus a limit on connections per address. It was tested with nginx 1.24: a client without the password gets 401, and an idle connection stays open past nginx's 60-second timeout because the server pings every 15 seconds.

## What a client must do

1. **Drop the book on `error` starting with `STOPPED`**, and quote nothing from it until the next `Snapshot`. Replace the whole book with that snapshot.
2. **Watch the clock.** Subscribe to `status`: it arrives at least every 10 seconds with `serving`, `headAgeMs` and `sinceLastBlockMs`. Treat 30 seconds of silence as a dead connection. A book can be exact and old.
3. **Reconnect** when the socket closes, with a delay, and subscribe again. A restart of the server closes every connection.
4. **Read fast enough.** A client more than `--max-buffer-mb` behind is disconnected.
5. **Decide how much `blocksSinceVerified` you accept.** With a snapshot every 10 minutes it climbs to about 8,700 and falls back.

## Still can't do

- Show a day on a real node with flat memory ([what happened](#the-two-days-on-mainnet)).
- Serve through a stop: there is no book between a gap and the next checkpoint. Two nodes, each with its own hyperghost, are the way to cover it; nothing here switches between them.
- Tell a wrong checkpoint from a wrong book.
- Get past a finished compressed hour that is damaged: it exits 1 naming the file. Delete the file.
- Report metrics from Python's `Live`. Its `health()` and `stats()` have the same facts.
- Start alone on a new market list: a change of markets is a restart.

## Audit a recorded run

From a checkout, start with a fresh log and a newly started server, and wait
until `/healthz` answers 200: a sample taken while it still loads its first
checkpoint fails the run. The counters include the server's entire lifetime.
Use the same markets on both commands. Choose the limits before collecting data.

```sh
python3 scripts/live_watch.py --coin SOL --coin BTC --seconds 86500 --out watch.jsonl
python3 scripts/watch_report.py watch.jsonl --coin SOL --coin BTC \
  --min-seconds 86400 --max-age-ms 120000 --max-unverified 12000 \
  --max-gap-seconds 20 --max-compare-seconds 720
```

The age limit here is the one `/healthz` uses by default. Both days above
would fail it: the book was 4.6 and 39 minutes old at worst. A limit near the
median age (0.84 s) fails almost any day, since one late sample is enough.
A node writes its own checkpoint every 10,000 blocks and it is matched some
blocks later, so `--max-unverified` must be above 10,000 unless
`--info-server` asks for snapshots more often.

The report measures from the first metrics sample to the last. It includes
nearest-rank median, p99 and worst head age, the longest scrape gap, and the
longest gap between successful comparisons per market including both ends.
A comparison checks two clients of the same server. A new matched node
checkpoint is also required. A nonzero stop or mismatch counter, failed
scrape, unhealthy response, missed comparison, disconnect recorded as
`reconnect`, or even one sample beyond a limit fails the run. Counts for
cumulative counters are **samples affected**, not distinct incidents.
Exit 0 means the sampled checks passed, 1 means a failed report, 2 means
bad input or insufficient rows.

Head age uses the watcher's wall clock when it logs the sample minus the
cached head's block timestamp. Synchronize the hosts. HTTP delay and metric
caching contribute to age. Ten-second samples can miss brief outages. This
cannot certify per-block delivery, detect every restart, measure memory
growth or decide whether to quote.

## Collect host evidence for an unattended day

**Tested on made-up logs and a short demo only.** No mainnet day has been
collected with it, and none is planned.

Start from a newly started, synchronized service. Use the production
allocator setting above. Record the server build and node revision in
your run notes. On Linux, run the collector as the node's user with
permission to read both processes' /proc entries. Choose the device
that carries the node writes and a checkpoint directory whose files
remain visible between samples. Do not use a directory full of unrelated
writes. The collector starts its own watcher. It never restarts a service.

Save the following as `plan.json` before starting. Set limits appropriate
to the intended use. The example age limit is the default of `/healthz`: one
sample past it fails the day. A node writes its own checkpoint every 10,000
blocks, about 12 minutes, and it is matched some blocks later, so the
checkpoint limits must leave room for that. The byte counts correspond to the published
service unit. The collector checks the two client settings against the
server command line.

```json
{
  "coins": ["SOL", "xyz:GOLD"],
  "max_age_ms": 120000,
  "max_unverified": 12000,
  "max_gap_seconds": 20,
  "max_compare_seconds": 720,
  "max_checkpoint_seconds": 900,
  "memory_limit": 4294967296,
  "max_growth": 33554432,
  "clients": 32,
  "buffer_bytes": 67108864
}
```

```sh
python3 scripts/service_evidence.py collect run-01 plan.json \
  --node "$NODE_PID" --server "$SERVER_PID" --device "$DEVICE" \
  --checkpoints "$CHECKPOINT_DIR"
python3 scripts/service_evidence.py report run-01
```

A fresh directory contains the plan and five-second host samples in
`host.jsonl` beside `watch.jsonl`. The watcher runs for 24 hours plus
one minute to cover sampling at both ends. Preserve both files together.
The report fails without explicit confirmation. Only after verifying
mainnet provenance, the post-fix build, allocator and absence of manual
recovery, run the report again with `--attest-mainnet-unattended`.
That assertion is supplied by the operator. The logs alone cannot prove it.

The report requires at least 24 hours of overlapping observations and
applies the [watch checks](#audit-a-recorded-run). Process changes, gaps,
zero observed peers, missing checkpoint writes, failed checkpoints and
counter resets fail the report. It compares the median post-checkpoint
RSS floor in the first and final sixths. Each floor is the lowest sample
within 30 seconds of observing a new match. Its row includes book
capacity, total reserved bytes, read-ahead backlog and RSS minus reserved
bytes. The budget conservatively adds all configured client buffers to
the higher of sampled RSS and process lifetime high-water RSS, even if
some buffers were already resident. A restart invalidates the run.

Peer counts cover established node TCP connections on ports 4001/4002.
Disk latency is the change in cumulative read and write milliseconds
divided by completed operations on the selected device. Checkpoint writes
are file modification times and sizes, without contents. Sampling misses
short-lived files. Neither measure establishes why a node stalled.
A successful report still needs review of the raw evidence.

The synthetic fault and large-book checks can be repeated without a node:

```sh
cargo build --release --locked --features server
MALLOC_MMAP_THRESHOLD_=131072 python3 scripts/live_soak.py --blocks 1200000 --json soak.json
python3 scripts/live_memory.py --checkpoints 12 --env MALLOC_MMAP_THRESHOLD_=131072 --json memory.json
```

### Synthetic retest on 2026-12-28

A pinned Linux release binary with the server feature and the allocator
setting above processed 1,200,521 blocks in 323 seconds, or 26.7 hours
of synthetic chain time. Across 240 injected faults it stopped 96 times,
with a median outage of 0.19 seconds and a maximum of 0.98 seconds.
All 2,520 compared books and 137 matched checkpoints agreed. RSS peaked
at 15 MB in both the middle and final thirds of this small-book run.

The separate 100,000-order test processed 3.7 million events over 12
checkpoint intervals with zero stops. Peak sampled RSS was 102 MB.
Median post-checkpoint readings by sixth were 48, 56, 66, 75, 101 and
69 MB. That short series does not establish flat memory on mainnet.
Both tests used the same binary across restarts (SHA-256
`81c175d6c8599bd2670b34c5ed31f57e45aa69e3c400f7dfb03950949b4619f0`).
The 24-hour mainnet requirement remains open.
