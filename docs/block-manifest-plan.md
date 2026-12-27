# Block manifest: design draft

Status: draft for ROADMAP M42. The format is version 1 but not frozen. There is a prototype, [scripts/block_manifest.py](../scripts/block_manifest.py), and no `hyperghost` command yet.

Two people who replay the same node files with different readers can compare books only where they have a checkpoint, 10,000 blocks apart in the bundled fixtures. A block manifest is a small file with one line per block that says what a reader saw and which book it had. Comparing two of them names the first block where the readers differ, and whether they differ in coverage, in events or only in the book.

Scope: recorded `--batch-by-block` node files for one coin. Off by default. No live mode, no signing, no hosted service. Oxford data is out, because it has no block heights.

**A manifest is not anonymous.** The digest of a small block can be tested against guesses ([below](#it-is-not-anonymous)). Don't share one made from data you keep private. This project publishes digests only for its two bundled fixtures.

## The file

JSON Lines: a header, then exactly one line for every block from `from` to `to`, in order. Compact JSON (no spaces), keys in the order shown, `\n` line ends, ASCII. Two correct writers given the same inputs produce the same bytes, so `cmp` or `sha256sum` settles the equal case.

```json
{"format":"hyperghost block manifest","version":1,"coin":"TEST","from":101,"to":107,"streams":["diffs","fills","statuses"],"start":{"block":100,"orders":3,"levels":2,"digest":"f3b4f3a10ba927efd9c16200d9d5a0ea"},"seeded":[100,106],"checked":[]}
{"block":102,"time_ns":"1767225600200000000","diffs":{"events":1,"digest":"703e4df9cdcf380bbeed054cf6ad6bba"},"fills":{"events":2,"digest":"69527148bf5b67403774cfaef5bb1eb0"},"statuses":{"events":0},"book":{"orders":5,"levels":3,"digest":"b913e6169394ddbf19956f4811546b9b"}}
{"block":104,"time_ns":"1767225600400000000","diffs":null,"fills":{"events":0},"statuses":{"events":0},"book":null}
```

Header:

| Field | Meaning |
|---|---|
| `streams` | The streams given, in the order `diffs`, `fills`, `statuses`. Each has a field in every block line; a stream not given has none |
| `start` | The book before `from`, when there is a checkpoint at `from - 1`; otherwise `null` |
| `seeded` | Checkpoint heights the book was taken from |
| `checked` | Checkpoint heights where the rebuilt book equaled the checkpoint. A difference fails the run and no file is written |

A stream has one of three states in a block:

| Value | Meaning |
|---|---|
| `{"events":31,"digest":"…"}` | The file has a line for the block, with this many events of the coin |
| `{"events":0}` | Confirmed empty: the file has a line for the block and it holds no event of the coin |
| `null` | Missing: the file has no line for the block |

`time_ns` is the block time in nanoseconds since the Unix epoch, a string because it does not fit a JavaScript number. It is `null` if every stream misses the block. Streams that disagree on a block's time fail the run.

`book` is the book after the block, or `null` where it is unknown: before the first checkpoint, and from a block whose diffs are missing until the next checkpoint.

A block that is in a file twice, as after a node restart, counts once if both copies have the same `block_time` and `events`, the rule `hyperghost check` uses. Two different copies fail the run.

## The bytes that are hashed

A digest is the first 16 bytes of SHA-256, written as 32 lowercase hex digits. The input is plain ASCII text, so any language, or `printf` and `sha256sum`, can reproduce it.

**Events.** One header line, then one line per event of the coin, in the order the file lists them. Every line ends in `\n`. An empty block has no digest.

```text
hlbm1 <stream> <coin> <block>
```

| Stream | Line |
|---|---|
| `diffs` | `new <oid> <side> <px> <sz> <insertBefore or ->` |
| `diffs` | `update <oid> <side> <px> <origSz> <newSz>` |
| `diffs` | `remove <oid> <side> <px>` |
| `fills` | `fill <oid> <side> <px> <sz> <taker or maker> <tid>` (`taker` if `crossed`) |
| `statuses` | `status <oid> <side> <limitPx> <sz> <status> <tif or -> <reduce or ->` (`reduce` if `reduceOnly`) |

`side` is `B` or `A`. Prices and sizes are the node's decimal strings without leading or trailing zeros: `3675.0` is `3675`, `0.70` is `0.7`, `0.0` is `0`. No tick or size scale is needed.

**Book.** Each price level that holds an order is hashed on its own, orders in queue order, front first:

```text
hlbm1 level <coin> <side> <px>
<oid> <sz>
<oid> <sz>
```

The book's digest is the sum of its level digests, each read as a big-endian 128-bit number, modulo 2^128. An empty book is zero. An order cut to size zero counts until its `remove`. Untriggered stop and take-profit orders in a checkpoint are not on the book.

The sum is why every block can carry the whole book: a writer subtracts the old digest and adds the new one for the levels a block touched, instead of hashing 12,000 orders again. A reader that keeps no running sum can hash every level and gets the same number.

**What the digests leave out.** `user`, `hash`, `cloid`, `builder` and `local_time`, all other fields of fills and statuses (fees, positions, direction, TWAP id, priority fee), and hyperghost's own reading of an event (its class, trade or size cut). Leaving out `user` is deliberate: the bundled fixtures carry pseudonyms, so their manifests can match a recording of the same blocks made by anyone's node.

## Test vector

[tests/fixtures/block_manifest](../tests/fixtures/block_manifest/README.md) holds seven made-up blocks and the expected `manifest.jsonl`. They cover all three diff kinds, `insertBefore`, a trade, an empty block (103), missing diffs (104), an unknown book (104 and 105) and a new start from a checkpoint (106).

Diffs of block 102, a maker order cut from 3 to 2.25:

```sh
printf 'hlbm1 diffs TEST 102\nupdate 12 A 100 3 2.25\n' | sha256sum | cut -c1-32
# 703e4df9cdcf380bbeed054cf6ad6bba
```

Book after block 101, where order 13 was placed in front of order 11:

| Hashed text | Digest |
|---|---|
| `hlbm1 level TEST B 99.5\n10 2\n13 1\n11 1.5\n` | `1527d1c10d835b1f7b39738eb19faddc` |
| `hlbm1 level TEST A 100\n12 3\n` | `eb9643dddabc1c16c2d4addfb24a74d5` |
| `hlbm1 level TEST A 100.5\n14 4\n` | `3c1edf16712c1c37a7f41b624ae1abf9` |
| Sum modulo 2^128 | `3cdcf4b5596b936de6023cd0aecbceaa` |

The bundled fixtures, 10,000 blocks each, with both checkpoints given:

| Fixture | Streams | SHA-256 of the manifest (uncompressed) |
|---|---|---|
| SOL, 1260150001 to 1260160000 | diffs, fills | `9ff7fb56bb26e4b2ba597c5389a1ba37017cb489e081dea117db6ea61158623c` |
| xyz:GOLD, 1260580001 to 1260590000 | diffs, fills, statuses | `b2cdd9bb9bcf14fdc997adc04c8d5cb274ef2b40a8159f5e4f3b74ae123533c4` |

Two programs produce these files byte for byte: the Python prototype, which uses nothing from hyperghost, and `tests/block_manifest.rs`, which takes diffs and books from hyperghost's own reader. That is evidence that the text above is complete. It is weaker than a reader written by someone else from this page alone, since both were written together.

The files themselves (about 2 MB each, 0.5 MB gzipped) are not committed while the format can still change. To make one:

```sh
F=tests/fixtures/node
python3 scripts/block_manifest.py write --coin SOL \
  --diffs $F/sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz \
  --fills $F/sol_1260150001_1260160000_node_fills.jsonl.gz \
  --checkpoint 1260150000=$F/sol_1260150000_l4_checkpoint.json.gz \
  --checkpoint 1260160000=$F/sol_1260160000_l4_checkpoint.json.gz \
  --out sol.jsonl
```

## Comparing two files

```sh
python3 scripts/block_manifest.py compare a.jsonl b.jsonl
```

It walks the blocks both files cover and reports the first block that differs, with every part that differs there, cause before effect:

1. **Coverage:** a stream is missing in one file and present in the other.
2. **Time:** the block times differ.
3. **Events:** the counts differ, or the counts agree and the contents or order do not.
4. **Book:** the books differ. If the block's diffs agree, the two readers apply the same events differently.

It also gives the first block for each part, since a wrong queue can hide behind an earlier missing fill, and says so if the starting books already differ. The xyz:GOLD fixture against a reader that ignores `insertBefore`:

```text
xyz:GOLD, blocks 1260580001 to 1260590000 (10000 in both files)
first difference: block 1260580001
  book: 3670 orders on 2627 levels in A, 3670 on 2627 in B; sizes, prices or queue order differ
  same diffs, different book: the two readers apply this block differently
7639 blocks differ; first block for each part:
  book: 1260580001
```

It never reports a match without its extent: streams only one file has, blocks only one file covers, blocks missing in both, and blocks after which a book is unknown are each listed as not compared.

| Exit code | Meaning |
|---|---|
| 0 | Nothing that was compared differs |
| 1 | A difference |
| 2 | Not comparable: another coin or version, no block in common, or a file that is damaged or cut short |

Then `show <block>` with the inputs of `write` prints the exact text hashed for that block: its events and the levels it changed, or every level with `--whole-book`. Two readers `diff` that output to find the event or order. It is the data itself, so it stays private if the data is.

## What it can and can't prove

Equal manifests show that two readers took the same listed fields, in the same order, from the blocks compared, and held the same orders, sizes and queues after each block.

They do not show that:

- **the data is right.** Two readers of the same files share every fault in them. Only `checked` ties a book to the node's own state, and only at those blocks;
- **the recording is complete.** "Confirmed empty" means the file has a line with no event of the coin. A node that wrote an empty line in error, a file filtered by a faulty script, or a misspelled coin looks the same. The prototype warns if the coin never appears. Blocks lost after the end of every file are visible only with `--to`;
- **the fields left out agree**, or that both readers simulate the same fills;
- **anyone in particular made the file, or when.** Nothing is signed. The digests find accidents, not forgeries: a sum of 128-bit digests is not built to resist someone who constructs a collision.

A difference says where two readers part, not which one is right.

### It is not anonymous

Every digest is an unsalted hash of short text, so anyone can test a guess. Order ids, prices and sizes come from small sets, and the format is public.

Block 1260150003 of the SOL fixture has one diff. Someone who has the book before it can hash "remove" for each of the 11,915 resting orders and finds the canceled one in well under a second; a test does this. Single-diff blocks are 499 of the 10,000 SOL blocks and 1,309 of the xyz:GOLD ones. Larger blocks are harder to guess, not safe, and the difference between two consecutive book digests exposes the levels that changed.

A salt known to both sides would not help: whoever can compare can also guess. A secret key would stop outsiders but not the person you share the key with. So the rule is about data, not format: a manifest of private data is private.

## What changes from the roadmap entry

M42 asks for a digest of the levels each block changed, plus the whole book at the start and at each checkpoint. Here every line covers the whole book instead. With changed levels only, a reader that damages some other level goes unseen until that level is touched again or a checkpoint comes, so the first differing block could be named thousands of blocks late.

## Left to build

- `hyperghost manifest write`, `compare` and `show` in Rust, with the format unchanged, streaming instead of holding the files in memory. Behind the existing `tools` feature, which already has SHA-256. Nothing else in the replay path changes, so speed and output without it stay as they are.
- The prototype reads `compute-l4-snapshots` checkpoints and plain or `.gz` files only. The command should take what the other commands take: info-server snapshots, `.zst` and whole node directories.
- Publish the two fixture manifests when the format is frozen, ideally after someone else's reader has reproduced one from this page.
