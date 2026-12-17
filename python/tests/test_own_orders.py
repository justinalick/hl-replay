"""M29: replay one trader's own orders from the pseudonymized node fixture.

"The user" is pseudonym 0x...0f (tests/fixtures/node/README.md); real fills
come from the fixture itself.
"""
import gzip
import json

import polars as pl
import pytest

import hl_replay

USER = "0x000000000000000000000000000000000000000f"


@pytest.fixture(scope="module")
def paths():
    return hl_replay.node_fixture_paths()


@pytest.fixture(scope="module")
def replay(paths):
    return hl_replay.NodeReplay(**paths)


def test_by_address(replay):
    r = replay.own_orders(users=[USER.upper().replace("0X", "0x")])
    assert (r.given, r.compared) == (704, 702)
    assert r.excluded == {"resting at start": 2}
    assert r.summary["k"].to_list() == [1, 2, 3, 4, 5, 6]
    assert r.best_k == 1
    k1 = r.summary.row(0, named=True)
    assert k1["false_fills"] == 0.0
    assert 0 < k1["twin_filled"] <= k1["real_filled"]
    assert r.orders.height == 702 * 6
    assert set(r.orders["k"].unique()) == {1, 2, 3, 4, 5, 6}
    assert (r.orders.filter(pl.col("k") == 1)["twin_live_block"]
            == r.orders.filter(pl.col("k") == 1)["add_block"]).all()


def test_by_export_matches_address(replay, paths):
    # A userFills-shaped export: the fixture's own fill records of the user.
    fills = []
    with gzip.open(paths["fills"], "rt") as f:
        for line in f:
            fills += [x for u, x in json.loads(line)["events"] if u == USER]
    assert fills
    by_export = replay.own_orders(orders=fills)
    by_user = replay.own_orders(users=[USER])
    traded = set(by_export.orders["oid"].unique())
    assert traded <= set(by_user.orders["oid"].unique())
    # Same orders give the same twins, whichever way they were picked.
    a = by_export.orders.filter(pl.col("k") == 1).sort("oid")
    b = by_user.orders.filter(pl.col("oid").is_in(list(traded)) & (pl.col("k") == 1)).sort("oid")
    assert a["twin_filled"].to_list() == b["twin_filled"].to_list()


def test_send_times_measure_lag(replay):
    base = replay.own_orders(users=[USER], max_k=1)
    blocks = replay.top_of_book()
    ts = blocks["ts_ns"].to_list()
    sent = {o: ts[b - 2] + 1 for o, b in zip(base.orders["oid"], base.orders["add_block"]) if b >= 2}
    r = replay.own_orders(users=[USER], sent=sent, max_k=3)
    assert r.send_times
    assert r.lag_blocks == {2: r.compared}
    assert 2 in r.tied_k
    assert sum(r.lag_heights.values()) == r.compared


def test_nothing_picked_raises(replay):
    with pytest.raises(ValueError):
        replay.own_orders(users=["0x" + "e" * 40])
