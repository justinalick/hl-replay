# HFT roadmap for verified market data and execution research

**Proposed sequence, December 2026.** The first deployment target is a
read-only shadow process that tells a trader which decisions had a usable
book and whether replay reproduces them. Keep signing, order routing,
position limits and cancellation authority in the trading system. An expired
data feed does nothing to an order already resting at the venue.

This track complements the [release plan](../ROADMAP.md). It can use longer
public backtests and third-party fill comparisons as they arrive. Neither
substitutes for observing delivery on a running node. M35 remains open.
A further mainnet soak requires a separate operator decision.

## What determines the order of work

| Observation | Consequence for a trader |
|---|---|
| [BTC replay](benchmarks.md) took 78 ns per update at the median on the reference VM. On a separate [mainnet run](running-live.md), head age was 840 ms at the median and 75 s at p99. | These measure different work on different inputs. Measure how old the information was **at decision time** before optimizing the matching loop. |
| All 284 checkpoints matched across two days. Neither day passed the service test. The second went from 188 to 276 MB RSS after warm-up. | Track correctness, availability, latency and memory separately. A green checkpoint cannot establish freshness. |
| [Service health](../src/monitor.rs) defaults to 120 s maximum age. [Server status](../src/server.rs) has a 10 s periodic interval. An L4 subscription can be quiet. | A connected socket can deliver an unusable book. A missing quote change alone cannot diagnose a stalled chain. |
| [Live placement](live.md) counts chain blocks. Offline placement counts blocks touching the instrument. Only 44.2% touch xyz:GOLD in the fixture. | Three replay blocks span about 6.8 chain blocks on average there. Scaling every delay by that average would erase bursts and misplace individual orders. |

## P0 · Make bad decisions observable and prevent stale reuse

### 1. Capture the entire delay distribution

Extend [serve_latency](../examples/serve_latency.rs) with a reader-side trace.
Key records by source generation, market, block and local delivery sequence.
Record chain stamp, node write, reader receipt, completed apply, client decode
and decision. Use monotonic time for local intervals and synchronized UTC
with a recorded uncertainty for host boundaries. Count clock reversals.
Keep timestamps for empty blocks. Record the last height known to the
strategy, even if the reader has already advanced.

- [ ] Reconcile the SOL and GOLD fixtures first. Replay at recorded pace and
  inject catch-up bursts, delayed fills, file rotation and a slow subscriber.
  Compare native Rust, Python and loopback WebSocket on the same host.
- [ ] Publish p50/p99/p99.9, maximum, sample counts, missing pairs, longest
  blackout, high-water backlog and time to drain. Mark a tail estimate
  provisional when fewer than 100 samples fall in that tail. Measure from
  scheduled writes so a stall cannot remove itself from the sample.
- [ ] Set each strategy's age and silence limits before testing. Derive them
  from held-out [break-even curves](backtest.md) and observed receipt times.
  Report the fraction of opportunities rejected and the results on the
  remaining population. Keep rejected observations in the denominator.

### 2. Enforce a decision deadline independently of service health

Use one reader per stream. Invalidate on a stop, reset, sequence error,
unacceptable verification distance, future timestamp or expired deadline.
Rebuild state after reseeding. For WebSocket add an opt-in end-of-block
marker after all subscribed updates, with generation and sequence. A jump
between two market changes alone is legal. Independently expire the last
decision when the reader thread stops running.

- [ ] Inject silent disconnect, repeated height, delayed snapshot, clock
  step, old-generation packet and a quiet market. Require zero eligible
  decisions on invalid frames and zero unexplained gaps in the capture.
- [ ] Test the handoff to an external risk supervisor with a fake sink.
  Record each inhibit, acknowledgment and recovery. Never infer that
  outstanding orders were canceled from feed state.

### 3. Close the unattended-service evidence gap

Start from the [two mainnet runs](running-live.md) and repeat the synthetic
fault suite with the production allocator settings. Save peer counts, disk
latency, checkpoint writes, counter resets and per-process memory alongside
watcher logs. Disk contention during node snapshots remains a hypothesis.

- [ ] Compare post-checkpoint RSS floors against reserved memory, book size
  and backlog. Declare a memory budget and allowed growth before the run.
  Include restart peaks and client buffers in the service limit.
- [ ] Before claiming production readiness, require at least 24 uninterrupted
  hours on mainnet after the fix, every checkpoint matched, independent
  client comparisons for each market, no manual recovery, and memory and
  freshness within the declared budgets. Report missing samples as gaps.
  A second client checks delivery consistency. It shares the server's book.

## P1 · Match live decisions to replay and isolate slow consumers

### 4. Replay the decision the strategy actually saw

Extend [shadow parity](../python/hyperghost/shadow.py) beyond one probe.
Record input height, receive time, intent, cancellation, acknowledgment,
partial fills and terminal state. Persist the latency unit and exact arrival
height. Use [both measured clocks](order-latency.md). Preserve the current
offline default for reproducibility. Represent inactive arrivals explicitly
until an all-block mode can process them.

- [ ] On SOL and GOLD, compare live and replay at the same arrival height,
  including empty blocks, same-block cancels, priority inserts, multiple
  orders sharing a level and resets. Report unmatched and censored rows.
  Pin the first different event with a [manifest](manifest.md).
- [ ] Split fill quantity, queue ahead, markout and cancel-race errors by
  activity and feed age. Evaluate on held-out days with [measured delay
  draws](random-delays.md). Separate synthetic probes from real execution
  logs. Keep private logs local and keep simulator limits visible.

### 5. Pay only for requested data

[Python poll_block](../python/src/live.rs) builds L2, each selected level's
individual L4 orders and execution dictionaries for every market.
[The server](server.md) polls and serves clients on one thread. Measure both
costs before changing the transport.

- [ ] Prototype opt-in L2-only and executions-only projections. Compare
  depths 1, 5 and 20, sparse and crowded levels and 1/8/32 clients. Require
  exact equality of requested fields, original execution order and unchanged
  defaults. Publish allocations, CPU and tail delay with error bars.
- [ ] If fan-out dominates, isolate it with bounded per-consumer queues.
  Force overflow and require explicit gap plus resnapshot for lossless
  consumers. Coalescing is acceptable only for an explicitly latest-state
  display. Reject complexity without a repeatable improvement on the trace.

## P2 · Redundancy and release evidence

### 6. Switch sources without splicing books

Run two independent readers. Compare common-height digests and record
fault domains. Fence the old source, withdraw its state and start a new
generation from a verified snapshot. Hold on disagreement. Two sources
cannot vote away a conflicting checkpoint.

- [ ] Exercise source lag, one-sided restart, simultaneous stall, divergent
  queue order and delayed packets from the prior source. Require no mixed
  generations or duplicate executions. Publish time unavailable and time
  to first eligible decision. Re-run P0 with failover enabled.

### 7. Make the evidence easy to try

Keep the GitHub entry point short. Start with the browser replay and a
wheel-only example. Link from there to the strategy and operator guides.
For each release publish a small report with commit, hardware, input
digest, clock source, limits, pass/fail counts and known blind spots.

- [ ] Smoke-test the deployed viewer's clip and controls, the printed SOL
  result in a clean environment and a fixture-only age failure. Have a new
  user reproduce each path without a node, keys or private files.
- [ ] Label historical measurements by version. Publish failed runs next
  to successful ones. Withhold live performance claims when evidence only
  covers replay.
