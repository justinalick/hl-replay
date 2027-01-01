"""MCP server over the hyperghost Python bindings.

Run with ``hyperghost-mcp`` (stdio). Paths are read on the machine the server
runs on; relative paths resolve against ``HYPERGHOST_DATA`` or the working
directory.
"""

from __future__ import annotations

from typing import Annotated, Any, Literal

from jsonschema import Draft202012Validator
from mcp.server.mcpserver import MCPServer
from mcp.server.mcpserver.exceptions import ToolError
from mcp.types import ToolAnnotations
from pydantic import Field

from . import __version__
from .core import CAVEATS, MAX_BOOK_ROWS, MAX_DEPTH, MAX_HORIZON, Refused, Store

INSTRUCTIONS = f"""\
hyperghost replays one coin's Hyperliquid order-by-order (L4) book from the Oxford L4 dataset \
(BTC, ETH, SOL, December 2025) and simulates hypothetical orders against it with exact queue position, \
per-block batch matching (cancels and post-only orders before takers) and latency in blocks.

Start with load_window. It reconciles the three files and refuses data that does not reconcile; \
no other tool works on a window that was not verified. Then read the book with book, and test one order \
with simulate_order or queue_position.

Known limits, to state whenever you report a result:
- {CAVEATS[0]}
- {CAVEATS[1]}
- {CAVEATS[2]}
- {CAVEATS[3]}
- {CAVEATS[4]}
Report simulated fills as what this model gives, not as what would have happened."""


class _Server(MCPServer):
    """Enforce the advertised JSON types before the SDK coerces arguments."""

    async def list_tools(self):
        tools = await super().list_tools()
        for tool in tools:
            tool.input_schema = {**tool.input_schema, "additionalProperties": False}
        return tools

    async def call_tool(self, name: str, arguments: dict[str, Any], context=None):
        for tool in await self.list_tools():
            if tool.name == name:
                error = next(Draft202012Validator(tool.input_schema).iter_errors(arguments), None)
                if error is not None:
                    field = ".".join(map(str, error.path)) or "arguments"
                    raise ToolError(f"Invalid {field} for {name}: {error.message}")
                break
        return await super().call_tool(name, arguments, context)


mcp = _Server(
    name="hyperghost",
    version=__version__,
    instructions=INSTRUCTIONS,
    website_url="https://github.com/justinalick/hyperghost",
)
store = Store()
READ_ONLY = ToolAnnotations(readOnlyHint=True, idempotentHint=True, openWorldHint=False)


def _call(fn: Any, *args: Any, **kw: Any) -> dict[str, Any]:
    try:
        return fn(*args, **kw)
    except Refused as e:
        raise ToolError(str(e)) from None


Window = Annotated[str, Field(description="Window id returned by load_window.")]
Side = Annotated[Literal["bid", "ask"], Field(description="'bid' buys, 'ask' sells.")]
Size = Annotated[float, Field(gt=0, description="Size in coins, on the coin's size grid (BTC 0.00001).")]
Price = Annotated[
    float | None,
    Field(description="Limit price on the coin's tick. Omit to join the best level on the order's own side."),
]
Tif = Annotated[
    Literal["alo", "gtc", "ioc"],
    Field(
        description="'alo' is post-only (sorted before takers in a block), 'gtc' rests, 'ioc' takes and never rests."
    ),
]
AfterBlock = Annotated[
    int,
    Field(
        ge=0,
        description="The order is decided on the book after this block (as `book` shows it) and goes live `latency` blocks later.",
    ),
]
Latency = Annotated[int, Field(ge=1, description="Blocks from decision to live. 1 is the fastest possible.")]


@mcp.tool(annotations=READ_ONLY)
def load_window(
    stem: Annotated[
        str,
        Field(
            description="Path prefix of the three Oxford files, e.g. data/oxford_h0/btc_20251201_00 for "
            "btc_20251201_00_book_diffs.jsonl.gz, _order_statuses.bin.gz and _trades.jsonl.gz. "
            "Any one of the three full paths also works. 'fixture' loads the three-minute BTC sample "
            "(2025-12-01 00:00 UTC) bundled with hyperghost."
        ),
    ],
    coin: Annotated[str | None, Field(description="BTC, ETH or SOL. Default: the stem's first word.")] = None,
) -> dict[str, Any]:
    """Load one coin's Oxford L4 window and reconcile it, or refuse.

    Checks book invariants at every block, every event against its order
    status, and every fill against its trade. If any check fails the window
    is refused and nothing from it is served. A BTC hour needs about 2 GB of
    memory and a few seconds; loading the same stem again is free.
    """
    return _call(store.load, stem, coin)


@mcp.tool(annotations=READ_ONLY)
def book(
    window: Window,
    start_block: Annotated[int, Field(ge=0, description="First block to show.")] = 0,
    n_blocks: Annotated[
        int, Field(ge=1, le=MAX_BOOK_ROWS, description=f"Blocks to show, at most {MAX_BOOK_ROWS}.")
    ] = 20,
    depth: Annotated[int, Field(ge=1, le=MAX_DEPTH, description="Price levels per side.")] = 1,
) -> dict[str, Any]:
    """Replay the verified window and show the book after each block.

    One row per block that touches the coin: time, event counts by in-block
    class (lead, maker, cancel, taker), resting orders, and [price, size]
    levels best first. Use it to pick a block and price for simulate_order.
    """
    return _call(store.book, window, start_block, n_blocks, depth)


@mcp.tool(annotations=READ_ONLY)
def simulate_order(
    window: Window,
    side: Side,
    size: Size,
    after_block: AfterBlock,
    price: Price = None,
    tif: Tif = "alo",
    latency: Latency = 1,
    cancel_after_blocks: Annotated[
        int | None, Field(ge=1, description="Cancel this many blocks after the decision if still open. Default: never.")
    ] = None,
    cancel_timing: Annotated[
        Literal["before_takers", "after_takers"],
        Field(description="'before_takers' is Hyperliquid's rule; 'after_takers' is the counterfactual."),
    ] = "before_takers",
    maker_fee: Annotated[
        float, Field(description="Fraction of notional; 0.00015 is 1.5 bp, negative is a rebate.")
    ] = 0.0,
    taker_fee: Annotated[float, Field(description="Fraction of notional.")] = 0.0,
    impact: Annotated[
        bool, Field(description="If true, the order takes size from the historical book (first order only).")
    ] = False,
) -> dict[str, Any]:
    """Simulate one hypothetical order against the verified replay.

    Returns its status, fills (block, price, size, maker or taker), size
    ahead at the first block close where it still rests, PnL marked to the final mid, and
    the model's caveats. Orders Hyperliquid rejects (5 significant figures,
    decimals, $10 minimum) come back with status 'rejected'.

    Limits: the queue ahead is a lower bound because untouched resting
    orders are invisible; copies of hidden real orders got 61% of the real
    fill notional (docs/fidelity.md), so fills run low; a few in-block
    labels are wrong and not corrected here (docs/sorted-labels.md). Say so
    when reporting.
    """
    return _call(
        store.simulate_order,
        window,
        side=side,
        size=size,
        price=price,
        tif=tif,
        after_block=after_block,
        latency=latency,
        cancel_after_blocks=cancel_after_blocks,
        cancel_timing=cancel_timing,
        maker_fee=maker_fee,
        taker_fee=taker_fee,
        impact=impact,
    )


@mcp.tool(annotations=READ_ONLY)
def queue_position(
    window: Window,
    side: Side,
    size: Size,
    after_block: AfterBlock,
    price: Price = None,
    latency: Latency = 1,
    horizon_blocks: Annotated[
        int, Field(ge=1, le=MAX_HORIZON, description=f"Blocks of the trajectory to return, at most {MAX_HORIZON}.")
    ] = 50,
) -> dict[str, Any]:
    """Follow a hypothetical post-only order's place in the queue, block by block.

    One row per block it rests: size ahead at its price and its own size
    left, until it fills or the window ends. The size ahead is a lower bound:
    resting orders the data never touches are invisible. Treat the
    trajectory as the model's, not as ground truth (docs/fidelity.md).
    """
    return _call(
        store.queue_position,
        window,
        horizon_blocks=horizon_blocks,
        side=side,
        size=size,
        price=price,
        tif="alo",
        after_block=after_block,
        latency=latency,
    )


def main() -> None:
    mcp.run("stdio")


if __name__ == "__main__":
    main()
