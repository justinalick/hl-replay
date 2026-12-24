# The hl-replay open node dataset (2026)

**Status: built and verified, not yet published.** The first publication needs the maintainer's decision on the questions under [Before publication](#before-publication). Until then `hl_replay.data.fetch_node` has no default address, and says so.

Who it is for: a researcher with Python and a laptop and no node, who wants to replay current (2026) Hyperliquid books, order by order, and get a result someone else can reproduce. What they have today: December 2025 from the Oxford dataset (before priority fees) and two 12-minute fixtures. What it does not do: it is not a live feed, it covers a few markets on a few days, and it does not name traders.

## Try it

```python
from hl_replay import data
import hl_replay

paths = data.fetch_node("BTC", "2026-12-16", dest="hl-data")       # one archive, checked by SHA-256
r = hl_replay.NodeReplay(**paths)                                    # every checkpoint matched on load
part = data.fetch_node("SOL", "2026-12-16", dest="hl-data", blocks=(1260150001, 1260160000))  # 12 minutes only
```

`blocks=` fetches only the 10,000-block intervals (about 12 minutes each) that cover the blocks you name, plus the checkpoints at their ends. `base_url=` reads a mirror: an `https://` URL or a local directory. The mirror holds one directory per archive, named as in the table below (`sol-2026-12-16`; `xyz:GOLD` becomes `xyzgold-2026-12-17`), each with its `manifest.json`. A second fetch keeps files whose SHA-256 already matches, so an interrupted download resumes.

## What is in it

| Archive | Market | Day (UTC) | Blocks | Intervals | Streams | Pseudonyms | Size |
|---|---|---|---|---|---|---|---|
| `btc-2026-12-16` | BTC | 2026-12-16, 19:05 to 20:51 | 1260140001 to 1260230000 | 9 | diffs, fills, statuses | 8,198 | 293 MB |
| `eth-2026-12-16` | ETH | same | same | 9 | diffs, fills, statuses | 2,487 | 111 MB |
| `sol-2026-12-16` | SOL | same | same | 9 | diffs, fills, statuses | 1,543 | 73 MB |
| `xyzgold-2026-12-17` | xyz:GOLD (HIP-3) | 2026-12-17, 03:31 to 04:42 | 1260570001 to 1260630000 | 6 | diffs, fills, statuses | 213 | 9 MB |

Replayed before publication with hl-replay 0.7.0, every checkpoint matched and no block went unchecked: BTC 9 of 9 checkpoints, 6,873,114 events, 56,265 fills; ETH 9 of 9, 2,874,117 events, 13,742 fills; SOL 9 of 9, 2,290,470 events, 6,555 fills; xyz:GOLD 6 of 6, 173,341 events, 615 fills (the `verified` entry of each manifest). A few counts in `report` can be above zero in a good replay. `removes_unexplained` counts removes that no status explained; they are taken as cancels, and SOL has 2. `adds_tif_guessed` counts adds whose time in force no status gave; they are taken as post-only, which never invents a fill, and SOL has 2. The replay fails only if a book differs from a checkpoint, or the fills do not explain the trades.

Each archive is one directory: per interval, one gzip file each of book diffs, fills and order statuses, in the node's own line format (`{"local_time", "block_time", "block_number", "events"}`), and one L4 checkpoint per 10,000 blocks. `manifest.json` lists every file with its block range, event count, size and SHA-256, the fields removed, and the result of replaying the archive with hl-replay before it was published (every checkpoint matched, no block unchecked).

The archives are rebuilt from the private recording by `scripts/build_dataset.py` ([how to build one from your own node's files](build-an-archive.md)). The script is deterministic: the same recording gives the same bytes.

## Datasheet

Following Gebru et al., "Datasheets for Datasets" (Communications of the ACM 64(12), 2021).

**Motivation.** No public L4 data for Hyperliquid covers 2026, the priority-fee rules that started on 2026-04-13, or any HIP-3 market. Without it, execution research on current rules needs a node of your own ([data.md](data.md#what-exists)). This dataset lets anyone replay a few current hours without one.

**Composition.** Every book event (order added, resized, removed), every fill and every order status that the node wrote for the listed markets and blocks, and the full book (every resting order) every 10,000 blocks. Nothing is sampled: within its blocks an archive is complete, and hl-replay checks that by replaying it to each checkpoint. Each record is one event of one pseudonymous account.

**Collection.** A Hyperliquid non-validator node run by the maintainers in AWS Tokyo, started with `--write-raw-book-diffs --write-fills --write-order-statuses --batch-by-block`, and L4 checkpoints from its `compute-l4-snapshots`. The node writes what the chain decided; local_time is the node's clock when it wrote the line.

**Preprocessing.** Only the listed market's events are kept. Every Ethereum address becomes a pseudonym `0x000...N`, numbered by first appearance, with a new numbering for every archive, so a pseudonym does not link one account across markets or days. Removed everywhere: `hash` (transaction hash), `cloid` (client order id) and `builder`. Removed from fills: `startPosition`, `closedPnl`, `dir` and `builderFee`, because a position history identifies its owner. The script refuses to write an archive in which any address that is not a pseudonym, or any 64-hex string, is left.

**Uses.** Replaying books, queue position and fills of hypothetical orders; microstructure statistics. Not suited to: anything about who trades (the data is pseudonymized for that reason), long horizons (a few hours), or markets and days not listed.

**Distribution.** Proposed license: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), the license of the Oxford dataset, pending the checks below. Cite it as in [CITATION.cff](../CITATION.cff), with the archive names.

**Maintenance.** Archives are never changed once published: a fix is a new archive with a new name. Removal requests: open an issue, or write to the maintainer listed on the repository.

## Privacy

**Pseudonymized is not anonymized.** Hyperliquid is a public chain. Its public API and explorers show every trade with both addresses, its time, price and size, and each fill here keeps time, price, size, side and the order and trade ids. Anyone who matches one fill of a pseudonym to a public trade learns the address behind it, and with it everything that pseudonym did in the archive. The pseudonyms only stop casual linking. They do not stop linking across archives either: once a pseudonym in each archive is matched to the same public address, the two are linked.

Rules for every archive:

- No market the maintainer trades is ever included. `build_dataset.py` refuses any market on a private exclusion list, read from `HL_DATASET_EXCLUDE` and kept out of git, and will not run without it. Names match ignoring case, and a name without a dex prefix matches that market in every dex.
- No order of the maintainer's own addresses is ever included, in any market. `build_dataset.py` also reads a private address list, `HL_DATASET_EXCLUDE_ADDRESSES` (kept out of git; required, an empty string if there are none), and any event of one of those addresses fails the build.
- No raw recording is published or committed: only archives built by the script, after its leak scan.
- No wallet-level labels are added, here or in hl-replay's metrics.

## Before publication

The maintainer decides, before the first archive is published:

1. **Hyperliquid's terms.** Whether they allow redistributing data a node records. The node software is Apache-2.0; we found nothing on its data, and the terms pages could not be read by our tools (December 2026). If the terms forbid it, the dataset is not published.
2. **Markets.** That no listed market is one the maintainer trades.
3. **License and host.** CC BY 4.0 on Zenodo (a DOI, versioned, free up to 50 GB a record) is proposed. Publishing needs the maintainer's account.
