# Leaving it running: live mode as a service

`hl-replay live` and `hl-replay serve` are meant to be left running beside a node: they stop serving when a book is in doubt, get a new checkpoint, and start again without help. This page says what that promise is, what has been tested, and how to run it as a service with alerts.

## What is promised, and what has been shown

| Promise | How it is checked | Not shown |
|---|---|---|
| No wrong book is served without a warning. A book in doubt is withdrawn, and every message says how far it is from the last matched checkpoint | A fake node with its own order book, which shares no code with hl-replay, compares digests with a websocket client's book: 4,618 compared over 48.9 hours of chain time (2,200,521 blocks, 2026-12-25), 0 wrong. On mainnet for 24 hours: 140 of 140 checkpoints matched and 536 of 536 books compared were equal | Blocks after the last matched checkpoint are only checked by the book's own rules ([live.md](live.md#what-is-served)) |
| It recovers alone from a node restart, lost or repeated blocks, a line cut in half, a stalled stream, a dead info server, half a snapshot, and its own `kill -9` | The same run: 440 faults, 176 stops, each over within 1.0 seconds. On mainnet: 5 restarts of the node and 3 stops, over in 5, 5 and 6 seconds | A day on mainnet with no stop. The causes of the 3 are fixed, but only tested on made-up faults |
| Memory does not grow with time | The same run: 17 MB, the same in the middle and at the end. On mainnet with four markets, 237 MB flat for 4 hours in one run | That it stays flat for a day: in the 24-hour run it rose in steps from about 250 to 445 MB (peak 786 MB), half of it while catching up after an outage, and never fell back. The likely cause, a buffer that never shrank, is fixed since |
| One bad client can't hurt the others | Tests: a client that stops reading, one that never finishes its handshake, one that vanishes, one that subscribes too often | A public, hostile network. Keep it behind a proxy |
| You can tell from outside whether it works | `/healthz` and `/metrics`, tested with the alert rules below | |

**The one 24-hour run on a real mainnet node did not pass.** The test was: every checkpoint matches, any stop recovers by itself, memory stays flat, nobody touches it. Memory did not stay flat, and two bugs in hl-replay caused all three stops. Treat this as well tested, not proven. The long run with made-up data tests the logic, not the load of mainnet.

### The 24 hours on mainnet

2026-12-25 07:44 to 2026-12-26 07:45 UTC, BTC, ETH, SOL and xyz:GOLD, on a 16 vCPU server that also ran the node; 1,207,192 blocks and 100 million events. The code was main before the fixes named below.

| | |
|---|---|
| Checkpoints | 140 of 140 matched; 8 more requests failed because the node was down |
| Books compared with a fresh start, by an independent client | 536 of 536 equal |
| Missing blocks | 0. About 13,800 were written twice after node restarts, with the same content, and dropped |
| Stops | 3, over in 5, 5 and 6 seconds with nobody's help |
| `/healthz` unhealthy | about 88 minutes, 6% of the day: apart from the start, always because the newest block was over 2 minutes old |
| Restarts of hl-replay | 0 |
| Newest block's age | median 0.84 s; at worst 39 minutes, while the node was down |
| Written by the node to in the book | mean 357 ms. No percentiles: the watcher did not save them |

- **The node was the weak part.** It stalled at 00:00 and again from 03:56 to 05:01, and a watchdog restarted it five times. Why is not known. hl-replay keeps serving its last exact book meanwhile, so a client must look at the age ([below](#what-a-client-must-do)).
- **Two stops were a bug.** hl-replay took a liquidation handed to the backstop, and a netting between vaults, for trades with missing data. Fixed.
- **The third was a second bug.** It asked for checkpoints by the clock while the node caught up at many times the chain's speed, and reached its own limit of 30,000 blocks without one. Fixed.
- **Memory.** The events since the last checkpoint are kept to start over from: about 58 MB between two checkpoints at that day's pace, 200 MB at the 30,000-block limit. The buffer never shrank after the outage. It does now. That fits the size of the rise, but a slow leak is not ruled out.
- The two fixes for the stops have tests that reproduce them. None of the three has run on a real node yet.

Repeat the long run yourself (about 5 minutes for 27 hours of chain time):

```
cargo build --release --features server
python3 scripts/live_soak.py --blocks 1200000
```

## Run it under systemd

[`deploy/hl-replay-serve.service`](https://github.com/justinalick/hl-replay/blob/main/deploy/hl-replay-serve.service) is a unit to copy and edit. It passes `systemd-analyze verify`; it has not been run for days on a real node. What matters in it:

- **`Restart=always`, `StartLimitIntervalSec=0`.** There is nothing to shut down cleanly and no state to save, so any end is safe, `kill -9` included. A restart seeds from the newest checkpoint, or asks the info server for a new one if that is more than 10,000 blocks (about 13 minutes) old.
- **Exit codes.** 1 is a failure that a restart may cure, such as a node that has not written anything yet after a reboot. 2 is a command line that can't work, and the unit does not retry it.
- **The node's own user.** The node process writes the info-server snapshots into the checkpoint directory, and hl-replay deletes them there.
- **`MemoryMax=4G`.** One market needs little, but every client may lag by up to `--max-buffer-mb` before it is dropped, so the worst case is about `--max-clients` x `--max-buffer-mb` (32 x 64 MB = 2 GB in the unit; the defaults, 256 x 64 MB, allow 16 GB) on top of about 0.6 GB while a snapshot is read. Set all three together.

For `hl-replay live`, change the subcommand and drop `--listen`, `--max-clients` and `--max-buffer-mb`.

**Always give `--info-server`** (start the node with `--serve-info`). Without it a stop lasts until you put a checkpoint in the directory yourself, and a restart reads every block since the last one, serving old books while it catches up.

## Keep the disk from filling

hl-replay deletes the snapshots it asked for, also those a killed run left behind (once they are an hour old). It never touches the node's files, and those fill a 500 GB disk within days. Run this from the node user's crontab:

```
15 * * * * find ~/hl/data/node_*_by_block/hourly -type f ! -name '*.gz' -mmin +90 -exec gzip {} \;
45 * * * * find ~/hl/data/node_*_by_block/hourly -type f -mmin +1440 -delete
```

Only finished hours are compressed, and an hour may be compressed or deleted while hl-replay runs. Keep at least two hours. The node's other output (`replica_cmds`, `periodic_abci_states`) needs its own rule: see the [node README](https://github.com/hyperliquid-dex/node).

## Health and metrics

`--metrics 127.0.0.1:9184` answers two requests, from a thread of its own:

- **`/healthz`**: 200 when a book is served, the read loop ran in the last 30 seconds, and the newest block is no older than `--max-age` seconds (default 120). Otherwise 503, with the reason in the body. A node can run steadily 70 seconds behind the chain ([live.md](live.md#latency-and-cost)), so if yours does better, set a tighter `--max-age`.
- **`/metrics`**: Prometheus text. The help line of each metric says what it is.

| Metric | Why you want it |
|---|---|
| `hl_replay_serving`, `hl_replay_healthy` | Is there a book, and is it fresh |
| `hl_replay_head_block_time_seconds` | Age of the newest block: `time() -` this |
| `hl_replay_blocks_since_verified` | How far the book has run past its last checkpoint |
| `hl_replay_checkpoint_mismatches_total` | A served book was wrong. The one number that must stay 0 |
| `hl_replay_stops_total`, `hl_replay_stalls_total` | How often serving stopped, or a stream paused |
| `hl_replay_stream_missing_blocks_total{stream}` | Blocks the node never wrote |
| `hl_replay_write_to_book_seconds`, `hl_replay_apply_seconds` | Histograms of the reader's own delay and work |
| `hl_replay_clients`, `hl_replay_clients_dropped_total` | `serve` only: who is connected, who was too slow |
| `process_resident_memory_bytes` | Memory |

```yaml
# prometheus.yml
rule_files: [prometheus-alerts.yml]
scrape_configs:
  - job_name: hl-replay          # the alert rules use this name
    static_configs:
      - targets: ["127.0.0.1:9184"]
```

[`deploy/prometheus-alerts.yml`](https://github.com/justinalick/hl-replay/blob/main/deploy/prometheus-alerts.yml) has nine rules, with a `promtool` test beside it. Four of them page: it can't be scraped, no book for 2 minutes, the newest block over 2 minutes old, and a checkpoint mismatch. **On a mismatch, distrust every book since the last `book matches checkpoint` line in the log.** A checkpoint that itself is wrong looks the same, and hl-replay sides with the checkpoint.

The endpoint has no password. Keep it on localhost or a private network.

## Serve it beyond localhost

`serve` has no TLS and no password on purpose. Put a proxy in front: [`deploy/nginx.conf`](https://github.com/justinalick/hl-replay/blob/main/deploy/nginx.conf) adds both, plus a limit on connections per address. It was tested with nginx 1.24: a client without the password gets 401, and an idle connection stays open past nginx's 60-second timeout because the server pings every 15 seconds.

## What a client must do

1. **Drop the book on `error` starting with `STOPPED`**, and quote nothing from it until the next `Snapshot`. Replace the whole book with that snapshot.
2. **Watch the clock.** Subscribe to `status`: it arrives at least every 10 seconds with `serving`, `headAgeMs` and `sinceLastBlockMs`. Treat 30 seconds of silence as a dead connection. A book can be exact and old.
3. **Reconnect** when the socket closes, with a delay, and subscribe again. A restart of the server closes every connection.
4. **Read fast enough.** A client more than `--max-buffer-mb` behind is disconnected.
5. **Decide how much `blocksSinceVerified` you accept.** With a snapshot every 10 minutes it climbs to about 8,700 and falls back.

## Still can't do

- Show a clean day on a real node ([what happened](#the-24-hours-on-mainnet)).
- Serve through a stop: there is no book between a gap and the next checkpoint. Two nodes, each with its own hl-replay, are the way to cover it; nothing here switches between them.
- Tell a wrong checkpoint from a wrong book.
- Get past a finished compressed hour that is damaged: it exits 1 naming the file. Delete the file.
- Report metrics from Python's `Live`. Its `health()` and `stats()` have the same facts.
- Start alone on a new market list: a change of markets is a restart.
