# Benchmarks

Two inputs, both BTC from the Oxford dataset:

| Input | Book updates | Orders added | Most orders resting at once |
|---|---:|---:|---:|
| Fixture: three minutes, committed in `tests/fixtures/oxford/` | 173,367 | 85,093 | 2,670 |
| Hour: 2025-12-01 00:00 to 01:00 UTC, not committed (see [Reproduce](#reproduce)) | 5,008,093 | 2,452,229 | 8,157 |

Every bench reconciles its input first and refuses to time a replay that fails (ROADMAP.md rule 6).

These numbers come from a shared 4-vCPU cloud VM, so treat them as indicative. The machine slows down for minutes at a time: in a slow run the timer pair itself costs 29 ns where it usually costs 22, and every figure is about 30 percent worse. So the latency bench was run 9 times on the fixture and 7 times on the hour, and the tables show the median run with the fastest and the slowest in brackets. No dedicated hardware was available.

**Machine:** Intel Xeon @ 2.30 GHz (cloud VM, 4 vCPU), Linux, rustc 1.100.1, `--release` (bench profile).
**Date:** 2026-12-13.

## Per-update latency

`cargo bench --bench latency`: every `Book::apply` is timed on its own with `Instant`. One run replays the fixture 20 times (3.47 M samples) or the hour 3 times (15.0 M samples), after one untimed pass.

| Percentile | Fixture, ns per update | Hour, ns per update |
|---|---:|---:|
| p50 | 66 [65, 87] | 78 [75, 95] |
| p90 | 87 [82, 117] | 120 [105, 149] |
| p99 | 187 [172, 260] | 327 [276, 363] |
| p99.9 | 325 [264, 427] | 827 [770, 866] |

The timer pair costs 22 ns at p50 and is included in the table. The slowest single update of a run took between 0.04 and 1.3 ms on the fixture and between 0.3 and 2.9 ms on the hour. That is one sample in millions on a shared VM, and it moves by a factor of ten from run to run.

Each pass replays the same events, so they come from memory the processor has already read. One cold pass over fresh data would be slower.

## Throughput by stage

`cargo bench --bench replay` (criterion, 30 samples per stage, median shown):

| Stage | Fixture | Hour |
|---|---:|---:|
| Parse order statuses (54-byte records) | 1.58 ms, 111 M records/s | 0.20 s, 25 M records/s |
| Parse trades (JSON) | 1.58 ms, 2.1 M trades/s | 0.07 s, 1.4 M trades/s |
| Parse book diffs (JSON via serde) | 73.6 ms, 2.4 M diffs/s | 2.27 s, 2.2 M diffs/s |
| Join the three streams | 49.6 ms, 3.5 M events/s | 4.82 s, 1.0 M events/s |
| Reconcile (every check) | 103 ms, 1.7 M events/s | 7.44 s, 0.67 M events/s |
| Replay, block driver, seeded book (hot path) | 8.48 ms, 20.4 M updates/s | 321 ms, 15.6 M updates/s |

The fixture column is the median of three runs of the bench. They differ by as much as the machine does: the replay stage took 6.96, 8.48 and 9.03 ms. The hour column is one run, which takes 12 minutes.

### Under the strategy runner (M12)

`cargo bench --bench replay -- "replay_apply|runner"`, fixture only, median of three runs taken back to back on 2026-12-14 on a shared 4-vCPU cloud VM (Intel Xeon @ 2.10 GHz, not the machine of the tables above), rustc 1.97.0. The three stages ran in the same session, so compare them with each other, not with the tables above.

| Stage | Median [three runs] | Updates/s |
|---|---:|---:|
| Replay, block driver (as above) | 8.74 ms [7.77, 9.07] | 19.8 M |
| Strategy runner, strategy that never acts | 8.94 ms [8.81, 9.51] | 19.4 M |
| Strategy runner, quoting both sides at the touch every 50 blocks | 9.93 ms [9.38, 10.03] | 17.5 M |

The runner with a strategy that never acts is within the machine's noise of the bare replay, and it allocates nothing (`tests/alloc.rs`). The hour column was not rerun.

The latency bench times the same replay as whole passes and keeps the best pass of each run. The median over its runs is 25.3 M updates/s on the fixture [16.0, 26.8] and 18.7 M on the hour [13.0, 19.1].

## From compressed files to a verified replay

Each run of the latency bench also times, once, everything that comes before the replay. Every row is the median over the runs (9 on the fixture, 7 on the hour), so the steps need not add up to the total.

| Step | Fixture | Hour |
|---|---:|---:|
| Decompress the three files | 0.03 s | 0.81 s |
| Parse statuses, trades and diffs | 0.07 s | 2.16 s |
| Join | 0.06 s | 4.10 s |
| Reconcile | 0.09 s | 6.26 s |
| **Total** | **0.26 s** [0.22, 0.42] | **13.2 s** [12.5, 16.2] |
| Events per second, end to end | 0.67 M | 0.38 M |
| Peak resident memory | 71 MB | 1,965 MB |

Nothing streams. The three files are read whole and the statuses are indexed by order, so memory grows with the input. By extrapolation from the hour, a full day of BTC would need tens of GB. That is not measured.

## What changed since 0.1.1

0.1.1 published the fixture's numbers only. An audit measured the hour: the replay ran at 7.6 M updates/s there, against 20.9 M on the fixture (issue #11). Two causes, both fixed in 0.1.2:

- `seeded_book()` reserved room for every order the input adds: 2.46 million for the hour, where at most 8,157 rest at once. The order index outgrew the processor's cache. The book now gets room for the peak.
- A copy of a book kept none of the room its original had reserved, and the benches replay on a copy. The copy grew as it went: 11 allocations over the fixture.

Same machine and same bench, with the book sized the old way and the new way. These are single runs taken back to back, earlier on the day of the tables above, so the right-hand column is one run where those tables show a median:

| | Room for every order added (0.1.1) | Room for the peak (0.1.2) |
|---|---:|---:|
| Fixture, p50 / p99 ns per update | 73 / 258 | 66 / 187 |
| Fixture, best pass | 17.9 M updates/s | 26.0 M updates/s |
| Hour, p50 / p99 ns per update | 201 / 677 | 77 / 294 |
| Hour, best pass | 6.1 M updates/s | 17.4 M updates/s |

## Reading the numbers

- **Allocations:** the replay allocates nothing, on the fixture and on the hour (`tests/alloc.rs`, a counting allocator; it checks a copy of the seeded book as well as the seeded book).
- **Where the time goes:** on the hour the replay itself takes 0.27 s and the steps before it take 13.2 s, about 50 times longer. Reconciliation is the largest step, then the join. Both look up each event's order among the hour's 5.1 million status records. A compact binary replay format is backlog item B10.
- **Hour against fixture:** the replay is about a quarter slower on the hour (18.7 against 25.3 M updates/s, best pass). The hour's book holds up to 8,157 orders on 3,966 price levels, the fixture's 2,670 on 1,121. That is the likely reason; it was not isolated.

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

`--hour 1` extracts the next hour (3,915,424 updates). It reconciles, replays without allocating, and over five runs its median was 19.2 M updates/s with p50 76 ns and p99 266 ns.
