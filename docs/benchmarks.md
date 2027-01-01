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

## Rechecked on 0.5.4 (2026-12-18)

The hour's numbers below were taken on the code of 2026-12-13 and 14. To check that later releases did not slow the replay, the hour was extracted again from Zenodo (the same 5,008,093 updates) and `HYPERGHOST_DATA=data/oxford_h0 cargo bench --bench latency` was run for 0.3.0 (tag v0.3.0) and 0.5.4 (8bbfec8), alternating, three runs each, on one shared 4-vCPU cloud VM (Intel Xeon @ 2.10 GHz), rustc 1.100.1:

| | 0.3.0 | 0.5.4 |
|---|---:|---:|
| p50, ns per update | 102 [101, 103] | 102 [102, 102] |
| p99 | 366 [350, 375] | 366 [361, 369] |
| Replay driver, best pass | 14.3 M updates/s [13.9, 14.3] | 14.2 M updates/s [13.8, 14.2] |

Median run, range in brackets. The two releases are the same speed. This VM was in a slow phase (timer pair 29 ns, not 22), which the note above says makes every figure about 30 percent worse; that matches the gap to the tables below (78 ns and 18.7 M updates/s). The tables below stay the reference figures, and these runs say they still describe the current code on that kind of machine.

## Node data (0.5.0)

`HYPERGHOST_NODE=1 cargo bench --bench latency`: the public node fixture (10,000 blocks of SOL, 264,238 updates, 6% of them priority adds with `insertBefore`), verified against its end checkpoint before timing. Five runs on 2026-12-17, same machine, rustc 1.100.1; median run, fastest and slowest in brackets. Three runs of the Oxford fixture in the same session for scale: the machine was in a slow phase (timer pair 29-38 ns instead of 22), so compare the two columns, not these with the tables above.

| | Node fixture (SOL) | Oxford fixture (BTC), same session |
|---|---:|---:|
| p50, ns per update | 116 [115, 131] | 89 [88, 111] |
| p99 | 338 [311, 398] | 244 [236, 307] |
| p99.9 | 639 [619, 814] | |
| Replay driver | 12.8 M updates/s | 18.3 M updates/s |
| Compressed files to verified events | 0.24 s | |
| Heap allocations in the replay | 0 (`tests/alloc.rs`) | 0 |

Node updates cost more than Oxford ones: a priority add walks to its anchor inside the level, and SOL's book on node data holds every resting order, including those Oxford never shows.

### Two recorded hours of node data

Our own node's recording of 2026-12-16, 19:00 to 21:00 UTC (blocks 1,260,135,890 to 1,260,238,002), filtered to BTC, ETH and SOL. The recording holds trader addresses, so it stays private and only the timings are published. Each run seeds from the checkpoint at 1,260,140,000 and must equal all 9 later checkpoints exactly before anything is timed (`HYPERGHOST_NODE_DIR=...`, see the bench's header). Three runs per coin, median run with the range in brackets, ns per update with the timer included.

**Machine:** shared 8-vCPU cloud VM (Broadwell class), one core pinned, `nice 19`, other workloads running on other cores; rustc 1.100.1; 2026-12-17. Indicative only.

| | BTC | ETH | SOL |
|---|---:|---:|---:|
| Book updates | 6,873,114 | 2,874,117 | 2,290,470 |
| p50 | 181 [180, 190] | 148 [146, 167] | 155 [155, 165] |
| p90 | 322 [318, 346] | 213 [206, 256] | 242 [239, 277] |
| p99 | 595 [590, 632] | 478 [463, 533] | 491 [482, 556] |
| p99.9 | 1,961 [1,956, 2,085] | 860 [800, 1,090] | 1,014 [1,007, 1,403] |
| Replay driver, M updates/s | 7.6 [7.6, 7.7] | 10.0 [8.8, 10.1] | 9.3 [9.1, 9.5] |
| Compressed files to verified events | 30 s [27, 30] | 28 s [25, 30] | 26 s [24, 27] |

Ingest takes about the same for every coin because it is mostly decompressing and parsing the three-coin hourly files. These latencies are higher than the fixture's above: a slower, shared machine, and a fuller book (BTC rests every order, priority adds walk to their anchor).

### Extract (M28)

`hyperghost extract` on the same recording, release build of 2f31dc6, same machine, rustc 1.100.1, 2026-12-17, one run each. The recording was cut to BTC, ETH and SOL when it was saved, so the input holds three coins, not the node's every coin: this measures the cost of reading, cutting and verifying, and the size of what is kept, not the saving on a full node's output. Input: 50,000 blocks (1,260,180,001 to 1,260,230,000, five checkpoint intervals) of diffs, fills and order statuses, 7,353,472,613 bytes of JSON lines (statuses 6,373,039,541, diffs 941,970,282, fills 38,462,790). On disk, the node's hourly files compress about 24 to 1 with zstd -19 (the 20:00 hour: 313,585,753 bytes for 7,454,079,210).

| Coins kept | Events kept (diffs, fills, statuses) | Archive | Write | Write and verify | Peak memory |
|---|---:|---:|---:|---:|---:|
| SOL | 1,187,766, 5,902, 1,531,096 | 87,255,798 B | 151 s | 167 s | 108 MiB |
| BTC, ETH, SOL (everything) | 6,393,818, 76,520, 13,156,983 | 661,311,771 B | 266 s | 401 s | 274 MiB |

Every coin matched all 5 checkpoints after writing. What this shows:

- Order statuses are 87% of the bytes and set the time: each stream is read on its own thread, so the run takes as long as the statuses, about 45 MB of JSON per second on one core.
- Kept as gzip, everything is about twice the size of the zstd -19 input: extract saves space by dropping coins and blocks, not by compressing better. SOL alone is 87 MB, about 3.5 times smaller than the three-coin zstd files for the same blocks and 84 times smaller than their uncompressed lines.
- Memory stays flat while writing (one line per stream); verifying holds one checkpoint interval of one coin.

## Simulated orders

Until 0.11.0 the cost of a simulation grew with the orders in it: every update was offered to every resting hypothetical order, and every order ever placed was visited at the end of every block. Resting orders are now looked up by price. Both versions ran on the public SOL node fixture (10,000 blocks, 264,238 updates) on the same shared 4-vCPU cloud VM, 2026-12-27, rustc 1.100.1, and gave identical fills, orders and anomalies.

| | Orders placed | Before, s | After, s | |
|---|---:|---:|---:|---:|
| Held-out fill test, every eligible order, two passes (`examples/holdout_node`, whole run) | 106,361 a pass | 29.3 to 36.3 | 2.6 to 3.6 | about 10x |
| Rust strategy, 1 level a side, requoted every block | about 2 a block | 0.48 | 0.06 to 0.10 | 5x to 9x |
| Rust strategy, 5 levels a side | about 10 a block | 2.6 | 0.09 to 0.15 | 18x to 29x |
| Rust strategy, 20 levels a side | about 40 a block | 21.8 | 0.30 to 0.33 | about 70x |
| Rust strategy, 5 levels a side, impact mode | about 10 a block | 3.0 | 0.12 to 0.13 | about 25x |
| Rust strategy, 1 level a side, requoted every 50 blocks | about 2 every 50 | 0.06 | 0.05 | about 1.1x |
| Python strategy, 1 level a side | about 2 a block | 0.67 to 0.68 | 0.12 to 0.15 | about 5x |
| Python strategy, 5 levels a side | about 10 a block | 3.3 to 4.0 | 0.43 to 0.49 | about 8x |
| Python `kit.JoinTouch` | few | 0.14 to 0.16 | 0.12 to 0.14 | about 1.1x |

The machine's speed moved by half or more between runs, so the ranges are what repeated runs gave: 3 before and 6 after for the held-out test, the best of 3 passes for each Rust strategy (3 such runs after, 1 before), the best of 2 for Python (2 runs each). The old cost grew with orders times blocks, so the gain depends on the length of the run and on how many orders it places. The replay itself, loading and verification are not faster. What is left in Python is mostly the call into the strategy.

On our own node's private recording (2026-12-16, two windows run before and after on one busy machine, one window at a time, one run each) the whole held-out run went from 8 min 14 s to 1 min 52 s on SOL (4.4x) and from 51 s to 7 s on xyz:GOLD (7x), with the same bytes out.

`cargo bench --bench replay -- runner_requoter` times such a strategy on the Oxford fixture. Sharing each traded lot between open orders, the default since 0.14.0, makes it about 8% slower (medians of three alternating runs: 14.5 ms against 13.5); a strategy with one order per side costs the same.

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

`cargo bench --bench replay` (criterion, 30 samples per stage, median shown), one run per input on 2026-12-14, on the machine described above, rustc 1.97.0:

| Stage | Fixture | Hour |
|---|---:|---:|
| Parse order statuses (54-byte records) | 1.40 ms, 125 M records/s | 0.21 s, 24 M records/s |
| Parse trades (JSON) | 1.34 ms, 2.4 M trades/s | 0.04 s, 2.4 M trades/s |
| Parse book diffs (JSON) | 22.1 ms, 7.9 M diffs/s | 0.76 s, 6.6 M diffs/s |
| Join the three streams | 7.34 ms, 23.6 M events/s | 1.02 s, 4.9 M events/s |
| Reconcile (every check) | 57.4 ms, 3.0 M events/s | 3.84 s, 1.3 M events/s |
| Replay, block driver, seeded book (hot path) | 6.73 ms, 25.8 M updates/s | 282 ms, 17.8 M updates/s |

The bench repeats each stage on data it has already read, so its join is faster than the one-off join in the next section, which also pays for fresh memory. The ingest rows changed on 2026-12-14; see [The ingest speedup](#the-ingest-speedup).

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

Each run of the latency bench also times, once, everything that comes before the replay. Every row is the median over the runs (5 on the fixture, 3 on the hour, on 2026-12-14, rustc 1.97.0), so the steps need not add up to the total.

This table is from 2026-12-14 and the bench was not rerun on the hour. Loading has since become about twice as fast, on this hour too: on 2026-12-28 an installed build loaded and reconciled it in 4.26 s where main took 8.26 s ([Loading an hour](#loading-an-hour-2026-12-28)). Those two figures were taken in one session and compare with each other, not with the total below, which is from another session and from the bench's build, whose gzip reader was already the faster one. The bench now loads the way the library does and prints reading and parsing as one step.

| Step | Fixture | Hour |
|---|---:|---:|
| Decompress the three files | 0.03 s | 0.82 s |
| Parse statuses, trades and diffs | 0.03 s | 1.01 s |
| Join | 0.02 s | 1.17 s |
| Reconcile | 0.06 s | 3.93 s |
| **Total** | **0.15 s** [0.13, 0.15] | **6.96 s** [6.69, 7.01] |
| Events per second, end to end | 1.2 M | 0.72 M |
| Peak resident memory | 65 MB | 1,830 MB |

Nothing streams. The three files are read whole and the statuses are indexed by order, so memory grows with the input. By extrapolation from the hour, a full day of BTC would need tens of GB. That is not measured.

## Loading an hour (2026-12-28)

Loading an hour of Oxford-layout files, from compressed files to verified events, takes about half the time it did, with the same events, trades, reconciliation report and final book, and the same peak memory. What changed:

- **The three files are read and parsed side by side** (`oxford::read_window`): order statuses and trades each on a thread of their own, and the text of the book diffs cut at line ends into up to four pieces, one thread each. Rows and error messages are those of the one-thread parsers.
- **Order ids are hashed so that neighbours share memory** (`oidmap`). In the July BTC hour below, 94% of the events name an order within 65,536 ids of the newest one seen, and half of the orders rest for under half a second, so most lookups now land in memory the processor already holds.
- **The check of the book's own bookkeeping reads less.** It reads the price levels a block changed after every block, and the whole book after the first block, every 64th and the last, where it read the whole book after every block. This is the one change that checks less than before; [DESIGN.md section 6](../DESIGN.md#6-reconciliation) says what it gives up. `HYPERGHOST_FULL_BOOK_CHECK=1` in the environment restores the old reading, and the table has a row for it.
- **Installed builds unpack gzip with zlib-rs.** The benches and tests did already, through a dev-dependency, while installed builds used flate2's default reader, and zlib-rs unpacks these files in 10 to 30% less time. So the decompress rows on this page were timed on a build that nobody installed. Now the two are one build.

**Data:** hour 2026-07-22 14:00 UTC of the [July 2026 dataset](data.md#an-hour-of-july-2026) for BTC, ETH and SOL, and in the last column this page's hour of 2025-12-01 (the same 5,008,093 updates, extracted again from Zenodo). **Machine:** shared 4-vCPU cloud VM (Intel Xeon @ 2.10 GHz), rustc 1.100.1. A small program called the two functions behind `OxfordReplay` and the command line (`source::OxfordFiles::load`, then `reconcile::replay_oxford`) and was built against each commit as an installed build is. Seven runs each, taken in turn, median with the fastest and the slowest in brackets. "Before" was built from main at 089301e; the code that loads an hour and its dependencies are the same in 498a481, main when this was written. The December column was timed in a later session, in which the machine was less steady: its slowest runs are far from its medians.

| | BTC | ETH | SOL | BTC, 2025-12-01 |
|---|---:|---:|---:|---:|
| Book updates | 3,061,122 | 2,516,034 | 1,049,251 | 5,008,093 |
| Blocks | 43,444 | 43,279 | 41,301 | 37,577 |
| Before | 4.68 s [4.50, 4.76] | 3.81 s [3.70, 4.00] | 1.51 s [1.48, 1.54] | 8.26 s [8.08, 12.07] |
| After | 2.35 s [2.25, 2.44] | 1.97 s [1.86, 2.15] | 0.82 s [0.81, 0.84] | 4.26 s [3.99, 4.99] |
| After, whole book read after every block | 3.48 s [3.35, 3.73] | 2.83 s [2.57, 3.00] | 1.20 s [1.18, 1.31] | 5.80 s [5.28, 7.77] |
| Whole-book reads, after | 680 | 678 | 647 | 589 |
| Peak resident memory, before and after | 653 MB | 551 MB | 238 MB | 1,105 MB |

**The outputs are the same.** On the four hours and on the fixture, every event, seed and trade, every count of the reconciliation report and the final book were hashed and compared with main's, with and without `HYPERGHOST_FULL_BOOK_CHECK`. `examples/inject_errors` prints the same bytes as on main under both settings: the same 43 of 8,675 injected errors get through, and none of the others is caught by the check that changed.

**One core.** Pinned to one core, where nothing can run side by side, the July BTC hour took 5.05 s [4.83, 6.71] before and 3.25 s [3.02, 3.99] after (seven runs each, taken in turn) and peaked at 653 MB and 655 MB. So a sweep that keeps every core busy still loads in about a third less time, from the other three changes.

**Memory.** Read side by side as first written, the July BTC hour peaked at 711 MB, 9% over main. Two changes brought it back to 653 MB in every run: each piece's list of diffs gets its room before it is filled, and the diffs are parsed once the statuses are, so that the statuses' packed bytes are gone by then.

### Where an hour's time goes

The July BTC hour above, by step. "Before" is one thread at a time, median of five runs; "after" is what `HYPERGHOST_DATA=... cargo bench --bench latency` prints, median of three runs. Both were taken in a later session than the table above, and the steps add up to 3% and 8% more than its totals.

| Step | Before | After |
|---|---:|---:|
| Unpack the three files | 0.74 s | |
| Parse statuses, trades and diffs | 0.69 s | |
| Read and parse, side by side | | 0.63 s |
| Join | 0.78 s | 0.64 s |
| Reconcile | 2.62 s | 1.26 s |

For scale, on the same hour and machine, through the Python package after the change: `OxfordReplay(...)` 2.5 s, one `simulate` of `kit.JoinTouch` 0.42 s, and `events()` about 2 s for its 3.1 million rows, which a later change brought to 0.3 s ([the events table](#the-events-table)). The replay itself takes 0.15 s (timed on main; this change leaves its code alone). Loading the public node recording (SOL, 10,000 blocks) takes 0.21 s.

**There is no tenfold gain left in loading** (ROADMAP M39). The three steps that remain are about the same size, and each is bound by memory: the hour's 1.5 million orders and 3 million statuses do not fit the processor's cache. Only work that is not done at all would go much further, which means a file of events that were verified once. In a trial, such a file of the BTC hour was read back in 0.24 s (143 MB uncompressed; gzipped it is 22 MB). That is backlog item B10 and is not built. The other place where a large factor was left was `events()`, and that one is built: the next section.

### The events table

`events()` took about as long as loading the hour. The extension filled twelve Python lists with one entry per value, 36 million entries for the 3.1 million rows of the July BTC hour, and Polars read them back into columns. The extension now hands over each column as one run of bytes. The table is the same, values and column types.

| | BTC | ETH | SOL | BTC, 2025-12-01 |
|---|---:|---:|---:|---:|
| Rows | 3,061,122 | 2,516,034 | 1,049,251 | 5,008,093 |
| Before | 2.26 s [1.93, 2.61] | 1.69 s [1.60, 2.16] | 0.65 s [0.64, 0.91] | 3.42 s [3.18, 3.86] |
| After | 0.30 s [0.29, 0.36] | 0.26 s [0.25, 0.30] | 0.14 s [0.13, 0.16] | 0.49 s [0.45, 0.52] |
| After, in a program that had imported NumPy | 0.24 s [0.20, 0.27] | 0.18 s [0.18, 0.20] | 0.09 s [0.09, 0.11] | 0.36 s [0.34, 0.44] |
| After, without NumPy | 0.72 s [0.59, 1.00] | 0.60 s [0.55, 0.64] | 0.25 s [0.23, 0.36] | 1.07 s [0.93, 1.18] |
| Memory added at the peak, before | 1,583 MB | 1,299 MB | 603 MB | 2,572 MB |
| Memory added at the peak, after | 484 MB | 399 MB | 170 MB | 733 MB |
| Memory added at the peak, after, without NumPy | 649 MB | 532 MB | 219 MB | 971 MB |

**How it was timed.** The hours and the machine of the table above, Python 3.13, Polars 2.2.0, NumPy 2.5.3. A run is a new process that loads the hour and calls `events()` once. Five runs per cell, the four rows of an hour taken in turn, median with the fastest and the slowest in brackets. A second call in the same process is faster (0.18 s for BTC), because it reuses memory the first one touched; a script that builds the table once does not see that. Memory is the most the process held during the call over what it held before it (`VmHWM` in `/proc/self/status`, reset before the call); the five runs agree to 2 MB. "Before" is main at c061eb7. On Polars 1.0.0, the oldest the package allows, the BTC hour took 2.46 s before and takes 0.27 s, or 0.70 s without NumPy.

**NumPy is optional**, and hyperghost does not depend on it. With NumPy a column's bytes become a Polars column without a visit to each value. Without it Polars reads them one Python number at a time, which is still about three times faster than the lists were. NumPy is used when the program has imported it, and hyperghost imports it for 500,000 rows or more, where the import (0.06 s on the BTC hour) is repaid; the "After" row includes that import. An install of NumPy that fails to import is passed over.

**In chunks.** `event_chunks()` gives the same rows in batches of 16,384. One pass over the July BTC hour, 187 batches, took 1.04 s [0.94, 1.11] and takes 0.38 s [0.34, 0.43], or 0.81 s [0.80, 0.87] without NumPy (five runs each, as above). A batch under 8,192 rows is built from lists as before, so smaller batches gain nothing: the bytes cost 0.5 to 0.9 ms a table before the first row, and overtake the lists between 4,000 and 8,000 rows without NumPy and between 1,000 and 4,000 with it, depending on the recording and the Polars version.

**Memory afterwards.** The finished table takes what it took, about 340 MB for the BTC hour. Two seconds after the call the process holds 388 MB over its level before the call, where it held 337 MB before the change (one run each). The other 50 MB are NumPy itself (12 MB) and freed memory that the C allocator keeps for reuse (`malloc_trim` hands back 35 MB).

**The tables are the same.** For the three bundled recordings and the four hours, `events()` and `event_chunks()` at two to four batch sizes were hashed, values and column types separately: 27 tables and sets of batches over 12.1 million rows, on Polars 2.2.0 and 1.0.0, with NumPy, without it, and with every table sent through the bytes however short. Every hash of values equals main's, and so does every column type of the seven whole tables. Of the 20 sets of batches, 12 have main's column types and 8 differ in one column, by a fault this change fixes: `insert_before` had no type in a batch where no order had paid to be placed ahead of another, which is every batch of the 2025 data and some batches of 100 rows of the node recordings. It is `Int64` in every batch now.

## The ingest speedup

Until 2026-12-14 an hour took 13.4 s from compressed files to verified events, and the replay 0.3 s of that. Three causes, all fixed:

- The join and reconciliation built eight hash maps over the hour's 5.1 million statuses (an order's first status, its entry, its first terminal one, and so on), with Rust's default SipHash. Each event then cost two to four lookups, most of them cache misses. Now one map holds every view of an order's statuses (`oxford::index`), each event costs one lookup, and the maps use FxHash, as the book always has. The join also gives each event its class while it dates it, instead of looking each order up again afterwards.
- Diff lines were parsed with serde's `untagged` enum, which buffers each `raw_book_diff` and fails one variant, building an error message, before it tries the next. Lines in the exact layout Oxford writes now go through a small reader; anything else still goes through serde. A test checks that the reader and serde agree on every fixture line and on lines built to fall back.
- The structure check after every block stays as it was. A version that proved the same thing without a lookup per order was slower on the hour, because it scanned the whole oid index at every block. (On 2026-12-28 the check changed: it now reads the levels a block touched, see [Loading an hour](#loading-an-hour-2026-12-28).)

The outputs did not change: the events, seeds, trades, reconciliation report and final book are bit-identical to before on the fixture and on the hour.

Old code (main at 9fe320c) and new, run back to back on the same machine on 2026-12-14. The latency bench is the median of 5 runs on the fixture and 3 on the hour, with [min, max]. Criterion is one run each.

| | Before | After |
|---|---:|---:|
| Fixture, compressed files to verified events | 0.25 s [0.23, 0.28] | 0.15 s [0.13, 0.15] |
| Hour, compressed files to verified events | 13.4 s [12.8, 14.0] | 6.96 s [6.69, 7.01] |
| Hour, parse book diffs (criterion) | 1.85 s | 0.76 s |
| Hour, join (criterion) | 3.95 s | 1.02 s |
| Hour, reconcile (criterion) | 6.03 s | 3.84 s |
| Hour, replay (criterion) | 284 ms | 282 ms |
| Hour, peak resident memory | 1,965 MB | 1,830 MB |

Of the 3.84 s that reconciliation still takes, about 1.3 s is the full structure check at each of the hour's 37,577 blocks and most of the rest is lookups among 2.6 million orders.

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
- **Where the time goes:** on the hour, as measured on 2026-12-14, the replay itself takes 0.28 s and the steps before it took about 7 s, 25 times longer. Reconciliation was the largest step: it looks up each event's order among the hour's 2.6 million orders, and it then checked the whole book after every block. Those steps have since halved ([Loading an hour](#loading-an-hour-2026-12-28)), and reconciliation is still the largest. A compact binary replay format is backlog item B10.
- **Hour against fixture:** the replay is about a quarter slower on the hour (18.7 against 25.3 M updates/s, best pass). The hour's book holds up to 8,157 orders on 3,966 price levels, the fixture's 2,670 on 1,121. That is the likely reason; it was not isolated.

## Reproduce

```sh
cargo bench --bench latency
cargo bench --bench replay

# The hour: about 90 MB on disk. The script streams the parts it needs from
# Zenodo. The benches need 2 GB of memory for an hour of BTC.
python3 scripts/extract_oxford_fixture.py --seconds 3590 --out data/oxford_h0
HYPERGHOST_DATA=data/oxford_h0 cargo bench --bench latency
HYPERGHOST_DATA=data/oxford_h0 cargo bench --bench replay
HYPERGHOST_DATA=data/oxford_h0 cargo test --release --test alloc

# An hour of July 2026 (needs the Python package): any of its ten coins.
python3 -c 'from hyperghost import data; data.fetch_july_2026("ETH", "2026-07-22T14:00Z", dest="july")'
HYPERGHOST_DATA=july/eth_20260722_14_3600s HYPERGHOST_COIN=ETH cargo bench --bench latency
# The same, with the whole book's structure read after every block.
HYPERGHOST_FULL_BOOK_CHECK=1 HYPERGHOST_DATA=july/eth_20260722_14_3600s HYPERGHOST_COIN=ETH cargo bench --bench latency

# The events table: the first call of a new process. Run it with NumPy
# installed and without.
python3 -c 'import time, hyperghost
from hyperghost import data
r = hyperghost.OxfordReplay(*data.fetch_july_2026("BTC", "2026-07-22T14:00Z", dest="july"), coin="BTC")
t = time.perf_counter(); table = r.events(); print(time.perf_counter() - t, table.shape)'
```

`--hour 1` extracts the next hour (3,915,424 updates). It reconciles, replays without allocating, and over five runs its median was 19.2 M updates/s with p50 76 ns and p99 266 ns.

## Memory across hours

`hyperghost.simulate_segments` runs one strategy across checkpoint intervals and keeps only one interval's events in memory. `scripts/bench_segments.py ARCHIVE` runs the same quoter (it joins the touch with one lot each side and re-quotes every 200 blocks, at latency 2) over a whole archive built with `scripts/build_dataset.py` twice, each run in its own process:

- **whole:** one `NodeReplay` over every interval, then `simulate`
- **segments:** `simulate_segments(data.node_segments(paths), ...)`

It reports each run's peak resident memory and time, and whether the two runs' fills are byte for byte the same (the SHA-256 of the fills as CSV). Every interval is verified against its checkpoint before it is simulated.

| Archive | Span | Blocks with events | Fills | Peak memory, whole | Peak memory, segments | Time, whole | Time, segments | Same fills |
|---|---|---:|---:|---:|---:|---:|---:|---|
| BTC 2026-12-16 | 1 h 46 min, 9 intervals | 77,647 | 821 | 785 MB | 288 MB | 109 s | 114 s | yes |
| ETH 2026-12-16 | 1 h 46 min, 9 intervals | 75,657 | 645 | 388 MB | 147 MB | 37 s | 35 s | yes |
| SOL 2026-12-16 | 1 h 46 min, 9 intervals | 72,906 | 464 | 336 MB | 145 MB | 24 s | 25 s | yes |
| xyz:GOLD 2026-12-17 | 1 h 11 min, 6 intervals | 26,306 | 123 | 87 MB | 85 MB | 2.3 s | 2.4 s | yes |

**Machine:** 8-vCPU cloud VM (DigitalOcean "Regular"), 16 GB, shared with other jobs. Measured on 2026-12-23 with hyperghost 0.8.0 plus the unreleased branch, Python 3.14.

What this shows:

- The segmented run's memory is set by its largest interval, not by the span.
- The whole run's memory grows with the span: BTC took 785 MB for under two hours.
- Splitting the run costs about 5% in time on BTC and nothing measurable on the others.

**Not yet measured: 24 continuous hours.** No 24-hour recording exists yet. At BTC's rate, a whole-file run over 24 hours would need about 10 GB, more than an 8 GB laptop has. The segmented run should stay near 300 MB, but that is an extrapolation until a 24-hour run is measured.

The fill counts in this table were rerun on 2026-12-25 with hyperghost 0.11.0, after the node reader's class fix of 2026-12-24 ([corrections](corrections.md)): all four are unchanged, and whole and segmented runs still give the same fills. Memory and time are from the earlier run and do not depend on the fix.

These archives are not distributed. To run it on your own data: build an archive with `scripts/build_dataset.py` from your node's files ([build and share an archive](build-an-archive.md)), then run `python3 scripts/bench_segments.py <archive dir>`.

## Compare two Python builds offline

Build both wheels with the same compiler and profile. In an environment with
their runtime dependencies installed, use separate empty target directories.

```sh
python -m pip install --no-deps --target base path/to/base.whl
python -m pip install --no-deps --target candidate path/to/candidate.whl
python scripts/bench_paired.py base candidate --pairs 5 --max-slowdown 0.15 > results.json
```

Each pair runs the SOL replay, queue observations, cohort survival and a
fractional-weight quote search in fresh processes. The script alternates
the order of the builds, limits Polars and Rayon to one thread each and
warms each operation once. It records wall and CPU times, then checks the
output digests across builds and repetitions. SOL depths are compared in
lots and cohort survival to twelve decimal places.

The script reports the median paired CPU ratio. With the options above it
exits unsuccessfully if any output differs or at least four of five pairs
for one workload exceed a 15% slowdown. Omit `--max-slowdown` to check
only the outputs. Repeat timing failures on an idle host. These fixtures
do not measure production feed throughput or tail latency.
