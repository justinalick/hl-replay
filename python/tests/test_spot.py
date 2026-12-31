import json
import pytest
from hyperghost.spot import SpotReplay, CashAccount
from hyperghost.portfolio import Portfolio


def test_spot_precision_and_cash_reservations(tmp_path):
    def write(name, rows):
        path = tmp_path / name
        path.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return path

    def order(i):
        return dict(
            coin="@1",
            side="A",
            limitPx="0.0001234",
            sz="100000",
            oid=i,
            timestamp=1,
            isTrigger=False,
            tif="Alo",
        )

    def block(i, data):
        return dict(
            local_time="x",
            block_time=f"2026-12-16T00:00:0{i}.5",
            block_number=i,
            events=data,
        )

    diffs = write(
        "d",
        [
            block(
                i,
                [
                    dict(
                        user="u",
                        oid=i,
                        coin="@1",
                        side="A",
                        px="0.0001234",
                        raw_book_diff={"new": {"sz": "100000"}},
                    )
                ],
            )
            for i in [1, 2]
        ],
    )
    fills = write("f", [block(i, []) for i in [1, 2]])
    ck = [
        write("a", [[["@1", [[], []]]]]),
        write("b", [[["@1", [[], [order(1), order(2)]]]]]),
    ]
    spot = SpotReplay(diffs, fills, ck, coin="@1", sz_decimals=1, heights=[0, 2])
    account = CashAccount("@1", 0, 1234000000)
    p = Portfolio([spot], hooks=[account])
    assert p.step() and p.decimals("@1") == (7, 1)
    p.submit("@1", "bid", 1234, 1000000, "ioc")
    with pytest.raises(ValueError, match="balance"):
        p.submit("@1", "bid", 1234, 1000000)
    p.step()
    assert (account.base, account.quote) == (1000000, 0)

    class Idle:
        def on_start(self, ctx):
            pass

        def on_block(self, ctx):
            pass

    assumptions = spot.simulate(Idle()).assumptions
    assert assumptions["source"] == "spot"
    v = assumptions["verification"]
    assert v["kind"] == "node_checkpoints"
    assert (v["seed_height"], v["verified_to"]) == (0, 2)
    assert v["checkpoints_compared"] == 1 and not v["order_statuses"]
