import asyncio

from mcp import Client

from hyperghost_mcp import server
from hyperghost_mcp.core import Store


def test_refuse_mistyped_and_unknown_wire_arguments(monkeypatch):
    monkeypatch.setattr(server, "store", Store())

    async def run():
        async with Client(server.mcp) as client:
            loaded = await client.call_tool("load_window", {"stem": "fixture"})
            name = loaded.structured_content["window"]
            order = dict(window=name, side="bid", size=0.001, after_block=100)
            for name, args in (
                ("simulate_order", order | {"size": True}),
                ("simulate_order", order | {"impact": "yes"}),
                ("simulate_order", order | {"maker_fees": 0.01}),
                ("queue_position", order | {"after_block": False}),
                ("book", {"window": order["window"], "depth": True}),
                ("load_window", {"stem": "fixture", "coins": "ETH"}),
            ):
                result = await client.call_tool(name, args)
                assert result.is_error, args
            ok = await client.call_tool("simulate_order", order | {"price": None, "maker_fee": -0.001, "impact": False})
            assert not ok.is_error
            assert ok.structured_content["pnl"]["fees"] < 0
            for tool in (await client.list_tools()).tools:
                assert tool.input_schema["additionalProperties"] is False

    asyncio.run(run())
