# Usage

Moved from the README in 0.4.0.

Rust, placing a simulated post-only bid at the touch on the committed fixture (the crate doctest in `src/lib.rs`):

```rust
use std::num::NonZeroU64;
use std::path::Path;

use hl_replay::oxford::{self, diff::parse_diffs};
use hl_replay::reconcile::verified_replay;
use hl_replay::replay::ReplayConfig;
use hl_replay::sim::{SimConfig, Simulator, Tif};
use hl_replay::{Scale, Side, Sz};

let dir = Path::new("tests/fixtures/oxford");
let scale = Scale::for_coin("BTC").unwrap();
let statuses = oxford::parse_statuses(&oxford::read_gz(&dir.join("btc_20251201_00_order_statuses.bin.gz"))?)?;
let diffs = parse_diffs(&oxford::read_gz(&dir.join("btc_20251201_00_book_diffs.jsonl.gz"))?, "BTC", scale)?;
let trades = oxford::parse_trades(&oxford::read_gz(&dir.join("btc_20251201_00_trades.jsonl.gz"))?, "BTC", scale)?;
let joined = oxford::join(&diffs, &statuses, &trades, scale);
let window = verified_replay(&joined, &statuses, scale, ReplayConfig::default())?; // fails on any inconsistency

let cfg = SimConfig { latency: NonZeroU64::new(2).unwrap(), ..SimConfig::default() };
let mut sim = Simulator::verified(window, cfg).with_order_rules(scale); // reject what Hyperliquid rejects
let bid = sim.book().best_bid().unwrap();
let id = sim.submit(Side::Bid, bid, Sz(100), Tif::Alo); // 0.001 BTC, live two blocks later
while let Some(block) = sim.step() {
    block?;
    if sim.order(id).filled.0 > 0 {
        break;
    }
}
println!("{:?}, queue: {:?}", sim.order(id), sim.queue_position(id));
```

`Simulator::verified` takes only a window that `verified_replay` reconciled. `Simulator::unverified` skips the check on purpose (hand-built events in tests); `Simulator::new` is its deprecated name.

Python (`pip install hl-replay`, or `pip install ./python` from a clone). The package ships the three-minute BTC fixture; `hl_replay.fixture_paths()` returns its three paths:

```python
import hl_replay

r = hl_replay.OxfordReplay(*hl_replay.fixture_paths(), coin="BTC")
                               # the bundled 3 min of BTC; raises if files do not reconcile
# your own Oxford hour: hl_replay.OxfordReplay(diffs_path, statuses_path, trades_path, coin="ETH")
events = r.events()            # Polars: one row per book event
top = r.top_of_book(depth=5)   # Polars: one row per block, top five levels
```

A strategy in Python: rest a bid of 0.001 BTC at the touch and move it to every new best bid (a modify goes to the back of the queue).

```python
class Chase(hl_replay.Strategy):
    def __init__(self):
        self.id = None

    def on_block(self, ctx):              # after every block
        if self.id not in ctx.open:       # never placed, filled or rejected
            self.id = ctx.submit("bid", ctx.best_bid, 0.001, "alo")
        elif self.id in ctx.resting and ctx.resting[self.id][1] != ctx.best_bid:
            self.id = ctx.modify(self.id, ctx.best_bid, 0.001)

sim = r.simulate(Chase(), latency=2, maker_fee=0.00015, taker_fee=0.00045)
print(sim.fills, sim.orders)   # Polars frames
print(sim.pnl["gross"], sim.pnl["net"])
```

Export to [hftbacktest](https://github.com/nkaz001/hftbacktest)'s L3 feed format:

```text
cargo run --release --example export_hftbacktest -- \
    tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
    tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz \
    tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz BTC btc_l3.npy
```

Reproduce the study's pooled numbers from the committed per-hour sums in seconds with `scripts/m9_reproduce.sh sums /tmp/m9`, or from Zenodo in hours with `scripts/m9_reproduce.sh full <dir>`. Both check every number against `docs/m9-results-0.4.0.json` (`sums-0.3.0` reproduces the 0.3.0 numbers against `docs/m9-results.json`) and every extract against the SHA-256 in `docs/m9-hours.tsv`. Run the study on one hour:

```text
python3 -I scripts/extract_oxford_fixture.py --seconds 3590 --out data/oxford_h0
cargo run --release --example cancel_first -- \
    data/oxford_h0/btc_20251201_00_book_diffs.jsonl.gz \
    data/oxford_h0/btc_20251201_00_order_statuses.bin.gz \
    data/oxford_h0/btc_20251201_00_trades.jsonl.gz BTC
```

## From an agent (MCP)

`mcp/` is an MCP server over the Python bindings: load a verified window, read the book, simulate one order, follow its queue position. It refuses windows that do not reconcile, and every result carries the model's limits. In Claude Code:

```text
/plugin marketplace add justinalick/hl-replay
/plugin install hl-replay@hl-replay
```

Details: [mcp/README.md](../mcp/README.md).
