# Keep only what you replay

A node writes every coin into one file per stream per hour, and the node's README warns that "the network will generate around 100 GB of logs per day, so it is recommended to archive or delete old files" ([hyperliquid-dex/node](https://github.com/hyperliquid-dex/node)). If you replay a few coins, `hyperghost extract` keeps those coins and the blocks you want, in a small archive that replays to exactly what the raw files replay to, and checks that before it tells you it is done. Then you can delete the raw files.

## Run it

```text
pip install hyperghost   # the wheel carries the command; or cargo install --locked hyperghost
hyperghost check ~/hl/data --checkpoints ~/l4_checkpoints           # first: which windows are clean
hyperghost extract ~/hl/data --checkpoints ~/l4_checkpoints \
    --market BTC --market ETH --from 1260150001 --to 1260190000 --out ~/archive/btc-eth-0412
```

From Python (`pip install hyperghost`), the same, returning the manifest:

```python
import hyperghost
m = hyperghost.extract("/path/to/hl/data", "/path/to/archive", ["BTC", "ETH"],
                      checkpoints="/path/to/l4_checkpoints", from_block=1260150001)
r = hyperghost.NodeReplay.from_archive("/path/to/archive", "BTC")   # verified on load, as always
for seg in hyperghost.NodeReplay.segments_from_archive("/path/to/archive", "ETH"):
    ...                                                             # one checkpoint interval at a time
```

On the SOL fixture that ships with the package (`FIX=$(python3 -c 'import hyperghost; print(hyperghost.node_fixture_dir())')`; `tests/fixtures/node` in a clone):

```text
$ hyperghost extract "$FIX" --market SOL --out sol
wrote sol: SOL from block 1260150001 to 1260160000 (10000 blocks, 1 checkpoint interval(s)) in 1.0 s
  diffs           264238 events read,     264238 kept,       39532502 bytes read,      2641517 bytes written
  fills             1862 events read,       1862 kept,        1861176 bytes read,       250354 bytes written
  verified SOL: 264238 events, book equal to 1 checkpoint(s); 11939 orders rest at 1260160000
```

## What it does

1. Finds the files the way `hyperghost check` does (symlinked files included): every `node_raw_book_diffs_by_block`, `node_fills_by_block` and `node_order_statuses_by_block` file under the directory (plain, `.gz` or `.zst`), in hour order, and every checkpoint whose name carries its height. `--diffs`, `--fills` and `--statuses` name files directly (a vendor's copies of node output, for instance); then every file in `--checkpoints` whose name carries a height of six or more digits is taken as a checkpoint.
2. Picks the range. A replay can only start from a book and is only verified where it reaches one, so the archive runs from right after the last checkpoint before `--from` to the last checkpoint at or before `--to`. Without `--to` it ends at the last checkpoint every stream reaches, and the manifest's `short` lists the checkpoints left out (`unreached`) and the last block of each stream that ended early (`ended`). It says so when this moves the range you asked for. Only files read cleanly to their end, holding no block after the first one missing, can end the archive early: a block missing with later blocks after it is a gap, and a damaged file anywhere, such as a cut-off `.gz` hour in the middle, a `.zst` frame that fails its checksum or a malformed line ending a `.gz` or `.zst` hour, stops the extract with an error, with or without `--to`. The warning goes to stderr, also with `--json`.
3. Scans all supplied stream files, including hours that start outside the requested range, since a later line can repeat an earlier block. This can increase read time for narrow ranges. It reads each stream once, through the same reader the loaders use (`check::WindowReader`): a block the node wrote twice after a restart is kept once if both copies match, and a missing block or two differing copies inside the range stop the extract with the block number. Nothing is skipped or merged in silence.
4. Keeps, in every block line, the events of your coins and nothing else. The line keeps its `local_time`, `block_time` and `block_number`, and each kept event keeps its bytes. Blocks with none of your events stay as empty lines, so the archive has no gaps and `check` reads it clean.
5. Cuts each checkpoint to your coins, and fails if a coin is missing from one.
6. Writes the manifest last, then replays every coin through every checkpoint interval and requires the book to equal each checkpoint exactly, queue order included (skip with `--no-verify`). The result goes into the manifest under `verified`.

Exit code: 0 written and verified, 1 written but a checkpoint did not match, 2 any other error (bad arguments, a gap, an output directory that is not empty).

Verifying needs each coin's `szDecimals`. BTC, ETH and SOL are built in; for others, pass `--market xyz:GOLD=4`, or `--market xyz:GOLD` with `--markets <dir>` holding the `meta.json` and `perpDexs.json` your node's info server returns (`scripts/fetch_markets.sh` saves them), as for every command. The older `--coins A,B`, `--sz-decimals A=N` and `--info <dir>` still work. The archive records them, so readers don't need them again.

`.parquet` checkpoints (Hydromancer's `l4_snapshots` layout) are read by the Python `extract`, which converts them first; the command line reads JSON checkpoints.

## The archive (format version 1)

```text
<archive>/
  hyperghost-archive.json                              manifest, written last
  checkpoints/<height>_l4_checkpoint.json.gz          your coins only, in the checkpoint's own format
  node_raw_book_diffs_by_block/<from>_<to>.jsonl.gz   one file per checkpoint interval
  node_fills_by_block/<from>_<to>.jsonl.gz
  node_order_statuses_by_block/<from>_<to>.jsonl.gz   when the input had statuses
```

Each data file holds blocks `from..=to`, where `from - 1` and `to` are checkpoints in `checkpoints/`, so loading a later part of an archive reads only the files it needs. Files are gzip with a fixed header: the same input gives the same bytes from one version of hyperghost. Installed builds after 0.14.0 compress with zlib-rs, so they write the same lines in other bytes than 0.14.0 did (3% larger on the SOL recording's diffs). Because the folder names are the node's, `hyperghost check <archive>` and the node loaders read an archive as they read a node's own output.

The manifest (`hyperghost-archive.json`) holds `format` (`"hyperghost-archive"`), `version` (1), the hyperghost version that wrote it, the coins and their `szDecimals`, the block range and the range asked for, every checkpoint (height, file, resting orders per coin, bytes), every interval's files (blocks, events, bytes), per-stream totals (events read and kept, bytes read uncompressed and written), the verification result, and, only when the data ended before the last checkpoint found and no `--to` was given, `short`. `Archive::open` (Rust) and `NodeReplay.from_archive` (Python) refuse a directory with no manifest (an extract that did not finish), another `format`, and any version but 1. A later version will say what changed here.

## Size and speed

Measured on the fixture above (12 minutes of SOL, one coin in the input, so this shows the compression and the cost of the round trip, not the filtering): 41.4 MB of uncompressed lines in, 2.9 MB of data files out; 1.0 s to write and 1.4 s with the verifying replay (release build, one cloud vCPU per stream). On 50,000 recorded mainnet blocks with diffs, fills and order statuses (7.35 GB of lines, three coins in the input), keeping SOL took 151 s to write and 167 s with the verifying replay, in 108 MiB of memory, and gave an 87 MB archive; details in [benchmarks.md](benchmarks.md#extract-m28). Order statuses are most of the input and set the time.

## Limits

- Files are gzip at the default level, about half the ratio of `zstd -19`. Kept whole, an archive is larger than zstd-compressed node files: the saving comes from dropping coins and blocks.
  zstd was measured as the alternative on the fixture's diffs (39.5 MB of lines; gzip 2.84 MB): level 9 gives 2.31 MB at a speed the parse can keep up with, level 19 gives 1.83 MB but runs at about 1.4 MB/s, too slow for a 6 GB statuses stream. A 19% gain did not justify a C library in the wheel and a format change, so the format stays gzip. To store an archive smaller, compress the whole directory (`tar -I 'zstd -19'`).
- `.parquet` checkpoints are read only from Python.
- Extract decodes every hour it is given to its end, whatever `--from` and `--to` say, because only a file's contents, not its first block, show that a restart did not rewrite a block of the window. Its time therefore grows with the retention it is pointed at: to cut a short window from a long retention, copy or link the hours you need (and one on each side) into their own directory first. Lines outside the window are read for their block number only, so the extra hours cost their decoding (about 4 s per hour of three-coin book diffs on one core), not a full parse.

- One archive holds the coins you name, all with the same block range. For one archive per coin, run it once per coin (each run reads the files again).
- Memory: one line per stream while extracting, one checkpoint file while it is cut, and one checkpoint interval of one coin's events while verifying.
- It does not convert `periodic_abci_states` into checkpoints: run `hl-node compute-l4-snapshots` first, as for any replay.
- Order statuses, when recorded, are cut by the `coin` of each status's order; statuses of other coins are dropped like other events.
