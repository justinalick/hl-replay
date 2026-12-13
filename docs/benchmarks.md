# Benchmarks

Two inputs, both BTC from the Oxford dataset:

| Input | Book updates | Orders added | Most orders resting at once |
|---|---:|---:|---:|
| Fixture: three minutes, committed in `tests/fixtures/oxford/` | 173,367 | 85,093 | 2,670 |
| Hour: 2025-12-01 00:00 to 01:00 UTC, not committed (see [Reproduce](#reproduce)) | 5,008,093 | 2,452,229 | 8,157 |

Every bench reconciles its input first and refuses to time a replay that fails (ROADMAP.md rule 6).

These numbers come from a shared 4-vCPU cloud VM, so treat them as indicative. Two runs of the same bench on the hour differ by 10 to 20 percent in the percentiles. No dedicated hardware was available.

**Machine:** Intel Xeon @ 2.30 GHz (cloud VM, 4 vCPU), Linux, rustc 1.100.1, `--release` (bench profile).
**Date:** 2026-12-13.

## Per-update latency

`cargo bench --bench latency`: every `Book::apply` is timed on its own with `Instant`. The fixture is replayed 20 times (3.47 M samples) and the hour 3 times (15.0 M samples), after one untimed pass.

| Percentile | Fixture, ns per update | Hour, ns per update |
|---|---:|---:|
| p50 | 66 | 77 |
| p90 | 86 | 110 |
| p99 | 187 | 294 |
| p99.9 | 329 | 780 |
| max | 708,084 | 167,241 |

The timer pair costs 22 ns at p50 and is included in the table. A second run of the hour gave p50 84, p99 365 and p99.9 850. The max is one sample on a shared VM and moves from run to run.

Each pass replays the same events, so they come from memory the processor has already read. One cold pass over fresh data would be slower.

## Throughput by stage

`cargo bench --bench replay` (criterion, 30 samples, median shown):

| Stage | Fixture | Hour |
|---|---:|---:|
| Parse order statuses (54-byte records) | 1.82 ms, 96 M records/s | 0.20 s, 25 M records/s |
| Parse trades (JSON) | 1.43 ms, 2.3 M trades/s | 0.06 s, 1.7 M trades/s |
| Parse book diffs (JSON via serde) | 67.9 ms, 2.6 M diffs/s | 2.11 s, 2.4 M diffs/s |
| Join the three streams | 40.2 ms, 4.3 M events/s | 4.53 s, 1.1 M events/s |
| Reconcile (every check) | 105 ms, 1.7 M events/s | 6.78 s, 0.74 M events/s |
| Replay, block driver, seeded book (hot path) | 7.81 ms, 22.2 M updates/s | 279 ms, 17.9 M updates/s |

The latency bench's best pass runs the same replay at 26.0 M updates/s on the fixture and 17.4 M on the hour.

## From compressed files to a verified replay

The latency bench also times one run of everything that comes before the replay. These are single runs, not medians.

| Step | Fixture | Hour |
|---|---:|---:|
| Decompress the three files | 0.03 s | 0.80 s |
| Parse statuses, trades and diffs | 0.07 s | 2.10 s |
| Join | 0.06 s | 3.87 s |
| Reconcile | 0.08 s | 7.14 s |
| **Total** | **0.24 s** | **13.9 s** |
| Events per second, end to end | 0.73 M | 0.36 M |
| Peak resident memory | 71 MB | 1,965 MB |

Nothing streams. The three files are read whole and the statuses are indexed by order, so memory grows with the input. By extrapolation from the hour, a full day of BTC would need tens of GB. That is not measured.

## What changed since 0.1.1

0.1.1 published the fixture's numbers only. An independent audit measured the hour: the replay ran at 7.6 M updates/s there, against 20.9 M on the fixture (issue #11). Two causes, both fixed in 0.1.2:

- `seeded_book()` reserved room for every order the input adds: 2.46 million for the hour, where at most 8,157 rest at once. The order index outgrew the processor's cache. The book now gets room for the peak.
- A copy of a book kept none of the room its original had reserved, and the benches replay on a copy. The copy grew as it went: 11 allocations over the fixture.

Same machine, same bench, same day, with the book sized the old way and the new way:

| | Room for every order added (0.1.1) | Room for the peak (0.1.2) |
|---|---:|---:|
| Fixture, p50 / p99 ns per update | 73 / 258 | 66 / 187 |
| Fixture, best pass | 17.9 M updates/s | 26.0 M updates/s |
| Hour, p50 / p99 ns per update | 201 / 677 | 77 / 294 |
| Hour, best pass | 6.1 M updates/s | 17.4 M updates/s |

## Reading the numbers

- **Allocations:** the replay allocates nothing, on the fixture and on the hour (`tests/alloc.rs`, a counting allocator; it checks a copy of the seeded book as well as the seeded book).
- **Where the time goes:** on the hour the replay itself takes 0.28 s and the steps before it take 13.9 s, about 50 times longer. Reconciliation is the largest step, then the join. Both look up each event's order among the hour's 5.1 million status records. A compact binary replay format is backlog item B10.
- **Hour against fixture:** the replay is about 20 percent slower on the hour (17.9 against 22.2 M updates/s). The hour's book holds up to 8,157 orders on 3,966 price levels, the fixture's 2,670 on 1,121. That is the likely reason; it was not isolated.

## Reproduce

```sh
cargo bench --bench latency
cargo bench --bench replay

# The hour: about 90 MB on disk. The script streams the parts it needs from
# Zenodo. The benches need 2 GB of memory for an hour of BTC.
python3 scripts/extract_oxford_fixture.py --seconds 3590 --out data/oxford_h0
HL_REPLAY_DATA=data/oxford_h0 cargo bench --bench latency
HL_REPLAY_DATA=data/oxford_h0 cargo bench --bench replay
HL_REPLAY_DATA=data/oxford_h0 cargo test --release --test alloc
```

`--hour 1` extracts the next hour (3,915,424 updates). It reconciles, replays without allocating, and ran at 19.3 M updates/s with p50 74 ns and p99 246 ns.
