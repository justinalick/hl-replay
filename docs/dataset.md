# Build and share an archive of your own node data

**hl-replay does not distribute a 2026 dataset, and none is planned.** The package ships two 12-minute test fixtures and nothing else from 2026. Current-rules data comes from your own node: [Record a short node window](record-a-node-window.md) is the recipe. This page is for the step after that: turning a recording into a small archive that someone else can fetch and replay, and what you are responsible for when you do.

Two tools, two purposes:

| You want | Use | Addresses |
|---|---|---|
| A small copy for yourself | [`hl-replay extract`](extract.md) | Kept as recorded. Private |
| An archive to hand to someone else | `scripts/build_dataset.py` (below), read with `hl_replay.data.fetch_node` | Replaced by pseudonyms, identifying fields removed |

Read [Privacy](#privacy) before you share anything. Pseudonyms are reversible, and whether Hyperliquid's terms let you redistribute what your node recorded is your question to answer: this project found nothing either way on the node's data and could not read the terms pages with its tools (December 2026).

## Build

`scripts/build_dataset.py` is in the repository, not in the wheel. It needs the `zstd` command and never reads the network. It reads a directory of zstd-compressed hourly files and L4 checkpoints, named like this:

```text
rec/diffs_20261216_19.jsonl.zst      # ~/hl/data/node_raw_book_diffs_by_block/hourly/20261216/19
rec/fills_20261216_19.jsonl.zst      # ~/hl/data/node_fills_by_block/hourly/20261216/19
rec/statuses_20261216_19.jsonl.zst   # ~/hl/data/node_order_statuses_by_block/hourly/20261216/19
rec/l4_abci_1260150000.json.zst      # compute-l4-snapshots output for that height
rec/l4_abci_1260160000.json.zst
```

So, from a node's data directory (`zstd -q FILE -o OUT` for each file), then:

```text
export HL_DATASET_EXCLUDE='MARKETS,YOU,TRADE'          # never published; names match ignoring case
export HL_DATASET_EXCLUDE_ADDRESSES='0x...,0x...'      # your own addresses; '' if you have none
python3 scripts/build_dataset.py rec/ out/ --market SOL --from 1260150000 --to 1260160000 --day 2026-12-16
# out/sol-2026-12-16: 4 files, 402 pseudonyms, verified
```

`--from` and `--to` are checkpoint heights (multiples of 10,000) and the recording must hold every block between them: a gap stops the build. Both lists are required, so that forgetting them is an error and not a leak. The script writes one directory per market, `out/<market>-<day>/` (`xyz:GOLD` becomes `xyzgold-...`): per 10,000-block interval one gzip file per stream, one L4 checkpoint per boundary, and `manifest.json` with every file's block range, event count, size and SHA-256. Before it finishes it replays the archive with hl-replay (every checkpoint must match) and scans the output for any address or 64-hex string left; either failing fails the build. It is deterministic: the same input gives the same bytes.

Checked for this page by building an archive from the bundled SOL fixture and fetching it back (the output line above is from that run). CI tests the script's exclusion lists, not a full build.

## Share and fetch

Put the output directory on any static `https://` host, or hand over the directory. The reader passes its address:

```python
from hl_replay import data
import hl_replay

paths = data.fetch_node("SOL", "2026-12-16", dest="hl-data", base_url="https://example.org/hl/")  # or a local directory
r = hl_replay.NodeReplay(**paths)                 # every checkpoint matched on load
part = data.fetch_node("SOL", "2026-12-16", dest="hl-data", base_url="https://example.org/hl/",
                       blocks=(1260150001, 1260160000))   # only the intervals covering these blocks
```

`fetch_node` has **no default address**: without `base_url=` it stops and says so. Every file is checked against the size and SHA-256 in the manifest; a second fetch keeps files that already match, so an interrupted download resumes. Plain `http://` is refused except for localhost. The manifest is not signed: an archive is as trustworthy as the host you fetched it from, and the replay's checkpoint check proves the files are consistent with each other, not that they are what the chain did.

For many hours, `hl_replay.data.node_segments(paths)` and `NodeReplay.segments_from_archive` replay one interval at a time ([usage.md](usage.md#many-hours-with-the-memory-of-one)).

## What the script changes

Only the listed market's events are kept. Every Ethereum address becomes a pseudonym `0x000...N`, numbered by first appearance, with a new numbering for every archive. Removed everywhere: `hash` (transaction hash), `cloid` (client order id) and `builder`. Removed from fills: `startPosition`, `closedPnl`, `dir` and `builderFee`, because a position history identifies its owner. Everything else is the node's own line format (`{"local_time", "block_time", "block_number", "events"}`); nothing is sampled, and within its blocks an archive is complete.

A few counts in a good replay's `report` can be above zero: `removes_unexplained` (removes no status explained, taken as cancels) and `adds_tif_guessed` (adds whose time in force no status gave, taken as post-only, which never invents a fill). The replay fails only if a book differs from a checkpoint, or the fills do not explain the trades.

## Privacy

**Pseudonymized is not anonymized.** Hyperliquid is a public chain. Its public API and explorers show every trade with both addresses, its time, price and size, and each fill in an archive keeps time, price, size, side and the order and trade ids. Anyone who matches one fill of a pseudonym to a public trade learns the address behind it, and with it everything that pseudonym did in the archive. The pseudonyms only stop casual linking. They do not stop linking across archives either: once a pseudonym in each archive is matched to the same public address, the two are linked.

So, for anything you share:

- **Leave out every market you trade.** Your own flow is the easiest to recognize. `build_dataset.py` refuses any market on `HL_DATASET_EXCLUDE` (kept out of git) and will not run without the list. A name without a dex prefix matches that market in every dex.
- **Leave out your own addresses, in every market.** Any event of an address on `HL_DATASET_EXCLUDE_ADDRESSES` fails the build.
- **Never share the raw recording,** an `extract` archive, or an info-server snapshot made with `includeUsers`: they carry real addresses.
- Add no wallet-level labels. hl-replay's metrics add none.
- Say what it is: the market, the blocks, the hl-replay version that verified it (the manifest's `verified` entry), and that it is pseudonymized, not anonymous.

The two fixtures bundled with hl-replay are pseudonymized as well, and the same caveat applies to them.
