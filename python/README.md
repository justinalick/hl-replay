# hl-replay (Python)

Python bindings for [hl-replay](https://github.com/justinalick/hl-replay): replay the Oxford L4 Hyperliquid dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data doi:10.5281/zenodo.18184441, CC BY 4.0) into Polars DataFrames. Every load is reconciled first; data that fails the checks raises instead of returning frames.

```python
import hl_replay

r = hl_replay.OxfordReplay(
    "btc_20251201_00_book_diffs.jsonl.gz",
    "btc_20251201_00_order_statuses.bin.gz",
    "btc_20251201_00_trades.jsonl.gz",
    coin="BTC",
)
events = r.events()             # one row per book event: add, fill, resize, remove
top = r.top_of_book(depth=5)    # one row per block, top five levels after it
for chunk in r.blocks(depth=1, chunk_blocks=10_000):
    ...                          # stream long windows in chunks
```

Version 0.1.2 changed this API: `OxfordReplay` takes the trade file as a third input, and `blocks()` replaces `batches()`. The reasons are in the [changelog](https://github.com/justinalick/hl-replay/blob/main/CHANGELOG.md).

The simulator, the cancel-first study and the hftbacktest export are in the Rust crate. See the main README.
