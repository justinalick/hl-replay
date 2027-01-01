# hyperghost-mcp

An [MCP](https://modelcontextprotocol.io) server over the [hyperghost](https://github.com/justinalick/hyperghost) Python bindings. It lets an agent load one coin's hour of the Oxford L4 Hyperliquid dataset, read the replayed book, and simulate one hypothetical order with exact queue position, per-block batch matching and latency in blocks.

## Tools

Loading changed files reconciles them again. A successful refresh replaces the previous replay for that stem and coin. Callers must use the new window ID. A failed refresh leaves the last verified window available under its original ID.

| Tool | What it does |
| --- | --- |
| `load_window` | Loads the three Oxford files for one coin and window and reconciles them. Refuses data that does not reconcile; no other tool runs on an unverified window. |
| `book` | The book after each block: time, event counts by in-block class, top levels. At most 200 blocks a call. |
| `simulate_order` | One order (`alo`, `gtc` or `ioc`) decided after a block, live `latency` blocks later: status, fills, size ahead at the first block close where it still rests, PnL with fees. |
| `queue_position` | A post-only order's size ahead and size left, block by block, until it fills. |

Every simulation result carries the model's limits, and the tool descriptions state them:

- Hyperliquid as of December 2025, Oxford data only; no priority fees; nobody reacts to the order.
- Resting orders the data never touches are invisible, so size ahead is a lower bound.
- Copies of hidden real orders got 61% [55, 67] of the real fill notional on Oxford data, so fills run low ([fidelity](../docs/fidelity.md)).
- A few in-block labels are wrong, and the simulation does not correct them ([sorted labels](../docs/sorted-labels.md)).

## Run

Needs Python 3.10+ and [uv](https://docs.astral.sh/uv/). `hyperghost` comes from PyPI as a wheel.

```
uvx --from "git+https://github.com/justinalick/hyperghost@main#subdirectory=mcp" hyperghost-mcp
```

Relative paths resolve against `HYPERGHOST_DATA`, or the working directory. In Claude Code, the plugin in [`plugin/`](../plugin) starts this server and adds two skills:

```
/plugin marketplace add justinalick/hyperghost
/plugin install hyperghost@hyperghost
```

Data: [`scripts/extract_oxford_fixture.py`](../scripts/extract_oxford_fixture.py) cuts an hour (`--seconds 3590`). The Oxford L4 dataset is by Albers, Cucuringu, Howison and Shestopaloff ([doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441)), under CC BY 4.0.

## Test

```
pip install ./python ./mcp pytest && pytest -q mcp/tests
```

The tests run on the fixture in `tests/fixtures/oxford/`, including one through an in-process MCP client.

License: MIT or Apache-2.0.
