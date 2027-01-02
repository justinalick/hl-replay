"""Queue result provenance includes the requested trajectory limit."""

import asyncio

from mcp import Client

from hyperghost_mcp import server
from hyperghost_mcp.core import Store


def test_queue_horizon_wire(monkeypatch):
    monkeypatch.setattr(server, "store", Store())

    async def run():
        async with Client(server.mcp) as client:
            loaded = await client.call_tool("load_window", {"stem": "fixture"})
            args = dict(window=loaded.structured_content["window"], side="bid", size=0.001, after_block=100)
            results = []
            for kw in ({}, {"horizon_blocks": 500}, {"horizon_blocks": 1}):
                result = await client.call_tool("queue_position", args | kw)
                assert not result.is_error
                results.append(result.structured_content)
            default, long, short = results
            assert long["trajectory"] == default["trajectory"]
            assert short["trajectory"] == default["trajectory"][:1]
            assert default != long
            assert [r["inputs"]["horizon_blocks"] for r in results] == [50, 500, 1]

    asyncio.run(run())
