# Benchmarks

Measured on the committed fixture (`tests/fixtures/oxford/`, 173,367 BTC book updates over three minutes). Both benches verify the replay passes reconciliation before timing anything (ROADMAP.md rule 6).

These numbers come from a shared 4-vCPU cloud VM, so treat them as indicative. The README table (M4) will be measured on dedicated hardware with the CPU model stated.

**Machine:** Intel Xeon @ 2.30 GHz (cloud VM, 4 vCPU), Linux, rustc 1.97.0, `--release` (bench profile).
**Date:** 2026-12-13.

## Per-update latency

`cargo bench --bench latency`: every `Book::apply` is timed on its own with `Instant`, over 20 passes (3.47 M samples).

| Percentile | ns per update |
|---|---|
| p50 | 73 |
| p90 | 116 |
| p99 | 274 |
| p99.9 | 406 |
| max | 58,597 |

The timer pair costs 22 ns at both p50 and p99 and is included in the table. The max is a single scheduler or page-fault outlier on a shared VM.

## Throughput

`cargo bench --bench replay` (criterion, 30 samples, median shown):

| Stage | Time per fixture | Throughput |
|---|---|---|
| Replay, batch driver, seeded book (hot path) | 8.44 ms | 20.6 M updates/s |
| Parse order statuses (54-byte records) | 1.51 ms | 116 M records/s |
| Parse book diffs (JSON via serde) | 63.0 ms | 2.75 M diffs/s |
| Join diffs to statuses | 42.0 ms | 4.1 M diffs/s |

## Reading the numbers

- **Allocations:** the hot path allocates nothing (`tests/alloc.rs` checks this with a counting allocator).
- **Bottleneck:** JSON parsing is 7.5 times slower than applying the updates, and the join is 5 times slower. End-to-end replay from raw Oxford files is bound by ingest, not by the book. A compact binary replay format is backlog item B10. A hand-rolled diff scanner is the cheaper fix if ingest speed starts to matter before v0.1.
