"""Backlog B8: order latency in blocks from an order log and node files.

No real order log is public: "the user" is pseudonym 0x...0f of the node
fixture and the send times are made from the fixture's own clocks.
"""
import gzip
import json
from datetime import datetime, timezone

import polars as pl
import pytest

import hyperghost

USER = "0x000000000000000000000000000000000000000f"


def _ns(s: str) -> int:
    whole, _, frac = s.partition(".")
    t = datetime.strptime(whole, "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)
    return int(t.timestamp()) * 10**9 + int((frac + "0" * 9)[:9])


@pytest.fixture(scope="module")
def paths():
    return hyperghost.node_fixture_paths()


@pytest.fixture(scope="module")
def log(paths):
    """Each order sent 1 ms after the node wrote the block 5 before its own."""
    written, rows = [], []
    with gzip.open(paths["diffs"], "rt") as f:
        for i, line in enumerate(f):
            block = json.loads(line)
            written.append(_ns(block["local_time"]))
            for e in block["events"]:
                d = e["raw_book_diff"]
                if e["user"] == USER and isinstance(d, dict) and "new" in d and i >= 5:
                    rows.append({"oid": e["oid"], "sent_ns": written[i - 5] + 1_000_000})
    return rows


def test_lag_is_the_lag_built_in(paths, log):
    r = hyperghost.order_latency(paths["diffs"], "SOL", log)
    assert r["basis"] == "node_write"
    assert r["place"]["measured"] == len(log) == 701
    assert r["place"]["chain_blocks"] == {5: 701}
    assert sum(r["place"]["replay_blocks"].values()) == 701
    assert max(r["place"]["replay_blocks"]) <= 5
    assert r["sim_latency"]["p50"] == 4 and r["sim_latency"]["p90"] == 5
    # By block time the same orders read far shorter: the trap.
    assert r["block_time_basis"][0] < r["sim_latency"]["p50"]
    assert "orders" not in r and "0x" not in json.dumps(r)


def test_inputs_and_options(paths, log, tmp_path):
    base = hyperghost.order_latency(paths["diffs"], "SOL", log)
    frame = hyperghost.order_latency([paths["diffs"]], "SOL", pl.DataFrame(log))
    assert frame["place"] == base["place"]
    csv = tmp_path / "sent.csv"
    csv.write_text("oid,sent_ns\n" + "".join(f"{r['oid']},{r['sent_ns']}\n" for r in log))
    assert hyperghost.order_latency(paths["diffs"], "SOL", csv)["place"] == base["place"]
    # A strategy that reads each line 100 ms after the node wrote it had
    # seen fewer blocks, so its orders took more blocks to land.
    slow = hyperghost.order_latency(paths["diffs"], "SOL", log, feed_delay_ms=100)
    assert slow["place"]["mean_replay_blocks"] > base["place"]["mean_replay_blocks"] + 0.5
    shift = next(s for s in base["sensitivity"] if s["shift_ms"] == 100)
    assert shift["mean"] == pytest.approx(slow["place"]["mean_replay_blocks"])
    rows = hyperghost.order_latency(paths["diffs"], "SOL", log, per_order=True)["orders"]
    assert len(rows) == 701 and all(o["chain_blocks"] == 5 for o in rows)
    with pytest.raises(ValueError, match="basis"):
        hyperghost.order_latency(paths["diffs"], "SOL", log, basis="wall")
    with pytest.raises(ValueError, match="sent_ns"):
        hyperghost.order_latency(paths["diffs"], "SOL", [{"oid": 1}])
