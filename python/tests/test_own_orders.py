"""M29: replay one trader's own orders from the pseudonymized node fixture.

"The user" is pseudonym 0x...0f (tests/fixtures/node/README.md); real fills
come from the fixture itself.
"""
import gzip
import json
from pathlib import Path
from datetime import datetime, timezone

import polars as pl
import pytest

import hyperghost

USER = "0x000000000000000000000000000000000000000f"


@pytest.fixture(scope="module")
def paths():
    return hyperghost.node_fixture_paths()


@pytest.fixture(scope="module")
def replay(paths):
    return hyperghost.NodeReplay(**paths)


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


def _ns(s: str) -> int:
    whole, _, frac = s.partition(".")
    t = datetime.strptime(whole, "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)
    return int(t.timestamp()) * 10**9 + int((frac + "0" * 9)[:9])


def _sent_5_blocks_back(paths) -> dict[int, int]:
    """Each order sent 1 ms after the node wrote the block 5 before its own."""
    written, sent = [], {}
    with gzip.open(paths["diffs"], "rt") as f:
        for i, line in enumerate(f):
            block = json.loads(line)
            written.append(_ns(block["local_time"]))
            for e in block["events"]:
                d = e["raw_book_diff"]
                if e["user"] == USER and isinstance(d, dict) and "new" in d and i >= 40:
                    sent[e["oid"]] = written[i - 5] + 1_000_000
    return sent


def test_csv_send_times_preserve_bom_first_row_and_use_named_cancels(tmp_path):
    path = tmp_path / "sent.csv"
    path.write_text("5,100\n6,200,300\n", encoding="utf-8-sig")
    assert sorted(hyperghost._sent_rows(path)) == [(5, 100, None), (6, 200, 300)]
    path.write_text("# strategy\nsent_ns,oid,ack_ns,cancel_sent_ns\n100,5,120,250\n200,6,220,\n")
    assert sorted(hyperghost._sent_rows(path)) == [(5, 100, 250), (6, 200, None)]
    path.write_text("oid,sent_ns,ack_ns\n5,100,120\n")
    assert hyperghost._sent_rows(path) == [(5, 100, None)]
    path.write_text("oid,sent_ns,SENT_NS\n5,100,200\n")
    with pytest.raises(ValueError):
        hyperghost._sent_rows(path)


def test_send_times_measure_lag(replay, paths):
    """The lag is counted from the last chain block the node had written
    when the order was sent (until 0.11.0: the last block stamped by then
    among the coin's blocks, which read short)."""
    sent = _sent_5_blocks_back(paths)
    r = replay.own_orders(users=[USER], sent=sent, max_k=3)
    assert r.send_times
    assert r.lag_basis == "node write time" and r.warnings == []
    assert r.lag_heights == {5: r.compared}
    assert set(r.lag_blocks) <= {1, 2, 3, 4, 5} and sum(r.lag_blocks.values()) == r.compared
    assert (r.sent_rows, r.sent_unmatched) == (len(sent), 0)
    # Every twin lands k replay blocks after the block seen at the send.
    o = r.orders
    assert (o["twin_live_block"] + o["lag_blocks"] == o["add_block"] + o["k"]).all()
    # Orders left out of the log are set apart under their own reason.
    assert r.excluded.get("no send time in your log", 0) >= 1
    assert "send time does not fit" not in r.excluded


def test_send_log_rows_without_an_order_and_duplicates(replay, paths):
    sent = _sent_5_blocks_back(paths)
    rejected = {2**63 + i: next(iter(sent.values())) for i in range(4)}
    r = replay.own_orders(users=[USER], sent={**sent, **rejected}, max_k=1)
    assert r.sent_unmatched == 4 and r.sent_rows == len(sent) + 4
    frame = pl.DataFrame({"oid": [7, 7], "sent_ns": [1, 2]}, schema={"oid": pl.UInt64, "sent_ns": pl.UInt64})
    with pytest.raises(ValueError, match="given twice"):
        replay.own_orders(users=[USER], sent=frame)


def test_nothing_picked_raises(replay):
    with pytest.raises(ValueError):
        replay.own_orders(users=["0x" + "e" * 40])


def test_a_running_nodes_cut_off_last_line(paths, tmp_path):
    """Plain hour files whose last line is cut off mid-write: the replay
    loads them, and so do own_orders with send times and order_latency
    (0.11.0 audit: both raised "EOF while parsing a string")."""
    cut = '{"local_time":"2026-12-16T19:28:19.5","block_num'
    for name, key in (("node_raw_book_diffs_by_block", "diffs"), ("node_fills_by_block", "fills")):
        hour = tmp_path / name / "hourly" / "20261216"
        hour.mkdir(parents=True)
        with gzip.open(paths[key], "rt") as f:
            (hour / "19").write_text(f.read() + cut)
    ckpts = str(Path(paths["diffs"]).parent)
    r = hyperghost.NodeReplay.from_node_dir(tmp_path, ckpts, "SOL", 2)
    sent = _sent_5_blocks_back(paths)
    own = r.own_orders(users=[USER], sent=sent, max_k=1)
    assert own.lag_basis == "node write time" and own.lag_heights == {5: own.compared}
    diffs = tmp_path / "node_raw_book_diffs_by_block" / "hourly" / "20261216" / "19"
    log = [{"oid": o, "sent_ns": t} for o, t in sent.items()]
    lat = hyperghost.order_latency(diffs, "SOL", log)
    assert lat["chain_blocks"] == 10_000 and lat["place"]["chain_blocks"] == {5: len(log)}
    # The same text with a newline after it is a complete, bad line.
    diffs.write_text(diffs.read_text() + "\n")
    with pytest.raises(Exception, match="diffs line 10001"):
        hyperghost.order_latency(diffs, "SOL", log)
