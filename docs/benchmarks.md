# Benchmarks

Measured on the committed fixture (`tests/fixtures/oxford/`, 173,367 BTC book updates over three minutes). Both benches verify the replay passes reconciliation before timing anything (ROADMAP.md rule 6).

These numbers come from a shared 4-vCPU cloud VM, so treat them as indicative. The README uses these numbers; no dedicated hardware was available, so they carry the same caveat.

**Machine:** Intel Xeon @ 2.30 GHz (cloud VM, 4 vCPU), Linux, rustc 1.100.1, `--release` (bench profile).
**Date:** 2026-12-13.

## Per-update latency

`cargo bench --bench latency`: every `Book::apply` is timed on its own with `Instant`, over 20 passes (3.47 M samples).

| Percentile | ns per update |
|---|---|
| p50 | 73 |
| p90 | 135 |
| p99 | 286 |
| p99.9 | 437 |
| max | 583,953 |

The timer pair costs 22 ns at p50 and 28 ns at p99 and is included in the table. The max is a single scheduler or page-fault outlier on a shared VM.

## Throughput

`cargo bench --bench replay` (criterion, 30 samples, median shown):

| Stage | Time per fixture | Throughput |
|---|---|---|
| Replay, batch driver, seeded book (hot path) | 9.05 ms | 19.2 M updates/s |
| Parse order statuses (54-byte records) | 1.41 ms | 124 M records/s |
| Parse book diffs (JSON via serde) | 60.9 ms | 2.85 M diffs/s |
| Join diffs to statuses (with the trade/resize pass, M3) | 54.1 ms | 3.2 M diffs/s |

The latency bench's best pass of 20 runs the same replay at 20.6 M updates/s. Re-measured after M3 (observer hooks, `Resize` events); the per-update latency is unchanged from M2.

## Reading the numbers

- **Allocations:** the hot path allocates nothing (`tests/alloc.rs` checks this with a counting allocator).
- **Bottleneck:** JSON parsing is 6.7 times slower than applying the updates, and the join is 6 times slower. End-to-end replay from raw Oxford files is bound by ingest, not by the book. A compact binary replay format is backlog item B10. A hand-rolled diff scanner is the cheaper fix if ingest speed starts to matter before v0.1.
