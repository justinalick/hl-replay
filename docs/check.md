# Check your node's data before you replay it

`hyperghost check` reads the files your node wrote and tells you which block ranges are safe to replay. Run it before every replay: a node's writers lose and repeat data without logging an error.

- A by-block writer stalled for 70.6 s and "permanently dropp[ed] 985 blocks, no error logged" ([node #154](https://github.com/hyperliquid-dex/node/issues/154)).
- Crash loops leave scattered gaps in fills, order statuses and book diffs ([node #160](https://github.com/hyperliquid-dex/node/issues/160)).
- After a low-memory restart the node reloads its last saved state and writes the blocks after it again, in the same hourly file: block 885820213 was followed by 885820001 ([node #136](https://github.com/hyperliquid-dex/node/issues/136)).

## Install and run

```text
pip install hyperghost            # the `hyperghost` command comes with the wheel
hyperghost check ~/hl/data        # or any directory, or one file
hyperghost check ~/hl/data --json # the same report for scripts
hyperghost check ~/hl/data --checkpoints ~/l4_checkpoints  # checkpoints kept apart, named by height
```

From Python (`pip install hyperghost`), the same report as a dict:

```python
import hyperghost
r = hyperghost.check("/path/to/hl/data", checkpoints="/path/to/l4_checkpoints")
r["problems"], r["windows"]
```

It reads every file whose path names a by-block stream (`node_raw_book_diffs_by_block`, `node_fills_by_block`, `node_order_statuses_by_block`; plain, `.gz` or `.zst`), in hour order, and every checkpoint whose file name carries its height: `compute-l4-snapshots` output named like `sol_1260150000_l4_checkpoint.json`, an `l4_snapshots` `.parquet` table, or the node's own `periodic_abci_states/{date}/{height}.rmp` (listed as `abci_state`; turn it into an L4 book with `hl-node compute-l4-snapshots` before replaying). The node must run with `--batch-by-block`: other layouts have no block number per line and are reported as malformed. A `.zst` file is read frame after frame to its end, as `zstd -d` reads it (several frames, as `pzstd` or `cat a.zst b.zst` write, and skippable frames), and each frame's content checksum is compared; a checksum that does not match, a cut-off frame or bytes after the last frame make the file unreadable. A frame written with `zstd --no-check` has no checksum and is read unchecked. It needs one pass over the files and keeps about 8 bytes per block in memory, plus a few MB per stream for comparing repeated blocks. The checkpoint that ends a window is then loaded whole to count its orders (hundreds of MB for one with every mainnet coin), and freed.

## Check block times before measuring latency

A clean coverage report can still contain a backwards timestamp. To inspect
the clocks in the same pass, run the following command or pass
`clocks=True` to `hyperghost.check`. Rust callers can use `check_with_clocks`.

```sh
hyperghost check ~/hl/data --clocks --json
```

The extra `clocks` array has one entry per stream. Each parseable header
contributes either a `valid` timestamp (including epoch zero) or an `invalid`
one. `above_i64` counts valid times beyond signed 64-bit nanoseconds.
Validity follows the node parser. For example, `1970-01-01T00:00:00.0Z`
is valid and `1970-01-01T00:00:00Z` lacks the fraction required before a
trailing Z. Malformed headers are handled by the standard file report.

The scan follows file and line order, including repeated spans across overlapping directory layouts. Only
consecutive valid times on heights that rise by one enter `comparisons`,
including across file boundaries. A jump, rewind or repeat increments
`height_breaks` and starts a new sequence. A bad time, malformed line,
truncated tail or read error also breaks the sequence. Blank lines are ignored.

Check `comparisons` before interpreting `ties` or `reversals`. The largest
forward and backward steps are unsigned magnitudes in nanoseconds, zero
when absent. `first_invalid` and `first_reversal` locate the first examples
by file, physical line and height. A tie can represent distinct blocks.
These observations neither establish an outage nor compare clocks across
streams. Coverage, window labels, problem counts and exit codes are unchanged.

For example, a Python workflow can require adjacent samples and reject
invalid times or reversals explicitly. This also rejects an empty report.

```python
report = hyperghost.check("/path/to/hl/data", clocks=True)
if report["problems"] or not report["clocks"] or any(
    c["invalid"] or c["reversals"] or not c["comparisons"] for c in report["clocks"]
):
    raise ValueError("Review coverage and clocks before measuring latency")
```

## What it reports

On the SOL fixture (`tests/fixtures/node` in a clone; with only `pip install hyperghost`, run `hyperghost check "$FIX"` with `FIX=$(python3 -c 'import hyperghost; print(hyperghost.node_fixture_dir())')`, which prints the same with that path):

```text
$ hyperghost check tests/fixtures/node
hyperghost check tests/fixtures/node

diffs (1 file(s), blocks 1260150001..=1260160000, 10000 present)
  sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz   10000 lines  1260150001..1260160000  ok

fills (1 file(s), blocks 1260150001..=1260160000, 10000 present)
  sol_1260150001_1260160000_node_fills.jsonl.gz   10000 lines  1260150001..1260160000  ok

checkpoints:
    1260150000  l4         sol_1260150000_l4_checkpoint.json.gz
    1260160000  l4         sol_1260160000_l4_checkpoint.json.gz

usable (in every stream, no conflict):
  blocks 1260150001..=1260160000 (10000 blocks)

replayable windows:
  blocks 1260150001..=1260160000 (10000 blocks, 2026-12-16T19:16:30.966Z to 2026-12-16T19:28:19.423Z) from checkpoint 1260150000, verify at 1260160000; 11939 orders rest at 1260160000
note: no order status files: windows use diffs and fills only (times in force are guessed)

clean
```

Per stream and per file (one hour, in the node's layout): the first and last block and their times, blocks skipped inside the file, rewinds and repeated lines, malformed lines, and a cut-off last line. Per stream: every missing range, every rewind (file, line, the block before and after), and every conflicting block. Across streams: ranges that one stream has and another lacks, within the span all of them cover (streams that start or stop at slightly different blocks are not flagged). Lists stop at 50 entries; the counts beside them are complete.

A **replayable window** is a block range that every stream has in full (diffs and fills, and order statuses if you recorded any), with no conflicting copy and no file with a bad line, that starts right after one checkpoint and ends at a later one. A checkpoint at height H is the book after block H, so its window starts at H + 1; the window ends at the last checkpoint in the usable range, because a replay is only verified up to a checkpoint it reaches. Every checkpoint after the first, up to the end, is listed under "verify at": pass them to the replay and it checks the book against each, queue order included. The count at the end of the line is the orders resting in the checkpoint that ends the window, over every coin in it (`closing` in `--json`). If several L4 files are at that height (one per coin, say), only the first by path is counted, and a note names the others. `check` reads that file only to count: it does not compare the book with it. The report also lists the **usable** ranges (every stream, no conflict) before they are cut to checkpoints, and counts usable blocks outside every window; to use them, make a checkpoint at a block inside them with `hl-node compute-l4-snapshots`.

The exit code is 0 when clean, 1 when there is any problem (a gap, a conflict, a malformed line, an unreadable file, a mismatch between streams, a missing stream, or no window), and 2 when the path can't be read or the command is wrong. Rewinds whose copies all match and cut-off last lines are notes, not problems.

## The rule for repeated blocks

A block that appears twice, after a rewind or otherwise, is compared copy against copy: its `block_time` and its `events`, byte for byte. `local_time`, when the node wrote the line, is left out because a rewritten copy has a new one.

- **All copies equal:** the block is usable. The first copy is the one replayed.
- **Two copies differ:** the block is a conflict. No window contains it and the replay refuses it. Copies are never merged.
- **A repeat of a block more than 200,000 blocks back** can't be compared (the check keeps recent copies only) and counts as a conflict. A restart rewinds about 10,000 blocks, to the node's last saved state.

Copies are compared by a 64-bit hash of `block_time` and `events` (FxHash, not a cryptographic hash), not byte by byte: two different copies could in principle hash alike and pass as equal, which is negligible for data that is not built to collide.

A malformed last line of a plain (uncompressed) file with no newline after it is treated as cut off mid-write, which is normal for the hour the node is still writing, and skipped. Any other malformed line makes every block of its file unusable, because which block it held is unknown: a line with its newline was written whole, and a `.gz` or `.zst` hour is finished before it is compressed, so a bad last line there is damage, not a write in progress.

## Replaying a window

Directory discovery walks the data tree to detect loose stream copies. Start at the node data root to include linked stream, hourly and day directories. Starting at a stream or its `hourly` directory also follows linked days. A broken link at one of those directory positions fails discovery. A dangling hour file appears as unreadable. Unrelated directory links are skipped. Keep metadata filenames free of stream markers such as `node_fills`. Even inside an hourly directory, a nonnumeric file with a stream marker in its name is treated as a possible loose copy. Unreadable subdirectories can prevent discovery. Directory replay (`NodeDir`, `NodeReplay.from_node_dir`, the commands given a data directory) reads the hours whose first blocks fall in the window, plus one hour on each side, and scans those to their end for conflicting copies of window blocks: a restart that rewrites a window block within the next hour is caught, one two or more hours later is not. To check every hour, list the files explicitly (`NodeFiles`, `NodeReplay(...)`) or run `hyperghost check`. Lines outside the window are read for their block number only (from the node's fixed line prefix; any other layout is parsed in full), so a malformed interior line outside the window no longer fails a narrow replay; `check` still validates every line. The hours are read at the same time, one thread each, so a narrow replay costs about the time of its largest file. Reading several checkpoint intervals separately repeats the scan of the shared hours. For repeated studies, [extract a verified archive](extract.md) first. If both hourly layouts for one stream contain files (for example, `node_fills_by_block/hourly` and `node_fills/hourly`), directory replay rejects the ambiguity. The same applies to loose stream files beside hourly data. The checker inspects the combined files, while directory replay requires a single layout. Supply the complete ordered file list explicitly when combining layouts.

When a file has a malformed interior line or a read error, the check excludes the entire span between its lowest and highest observed block. The reported first and last blocks still describe file order and can differ from those bounds after a rewind. The `usable` ranges show coverage in the decoded data. The checker withholds all replayable windows if any stream has a read error or a malformed interior line, even if the damaged file has no readable heights.

Raw `NodeReader` requires consecutive diff blocks and one fills line for each selected block. It rejects repeats of those blocks even after the requested end, and a repeated or rewound selected block in the order statuses, even an identical copy. For files with rewinds or gaps outside your window, use `check::WindowReader`. It emits blocks `from..=to` once each, in order, and checks all supplied files for conflicting copies before returning the final block, so it also decodes every file to its end and a damaged `.zst` frame after the window still fails the read. Lines outside `from..=to`, except each file's last line, are read for their block number and content hash only, without parsing their events. A missing block or a cut in the middle of a file raises an error. When the files end cleanly before `to` and hold no later block, `WindowReader::ran_out` gives the first block they lack; `extract` without `--to` and a load with no end use that, never the error's kind, to stop at the last checkpoint every stream reaches. A block missing with a later one in the files is a gap and an error, wherever the window ends. A load that stops early this way still checks every stream up to the last checkpoint found (`WindowReader::scan_to`): a conflicting copy or a gap after the new end fails it, as it would have failed the full window.

Python `NodeReplay` uses `WindowReader` when you pass `to_block`. Without it the raw reader rules apply.

```rust
use hyperghost::check::WindowReader;
use hyperghost::node::NodeReader;
use hyperghost::Scale;

let (from, to) = (1_260_150_001, 1_260_160_000); // a window `check` listed
let hours = |s: &str| [format!("{s}/hourly/20261216/19"), format!("{s}/hourly/20261216/20")];
let data = NodeReader::new("SOL", Scale::perp(2))
    .blocks(Some(from), Some(to))
    .read(
        WindowReader::new(hours("node_raw_book_diffs_by_block"), from, to).into_buf_read(),
        WindowReader::new(hours("node_fills_by_block"), from, to).into_buf_read(),
    )?;
```

The tests in `tests/check_fixture.rs` do this on copies of the fixture with a 985-block stall, a 213-block rewind and a conflicting copy; the rewound window replays to the closing checkpoint exactly.

## Limits

- Checkpoint heights are read from file names, not from the files. A checkpoint whose name has no height is listed with a note and can't start a window.
- A window is a statement about the files, not about the book. Whether the book rebuilds exactly is known only from the replay, which checks every checkpoint in the window.
- The streaming (non-by-block) outputs and `.lz4` files are not read.
