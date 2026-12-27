"""M27: hyperghost.check gives the same report as `hyperghost check --json`."""

from pathlib import Path

import pytest

import hyperghost

NODE = Path(hyperghost.__file__).parent / "fixture" / "node"


def test_bundled_node_fixture_is_clean():
    r = hyperghost.check(NODE)
    assert r["problems"] == 0
    assert [s["stream"] for s in r["streams"]] == ["diffs", "fills"]
    (w,) = r["windows"]
    assert (w["from"], w["to"], w["checkpoint"]) == (1260150001, 1260160000, 1260150000)
    assert w["verify_at"] == [1260160000]
    assert w["from_time"] == "2026-12-16T19:16:30.966Z"


def test_gap_is_reported(tmp_path):
    d = tmp_path / "node_raw_book_diffs_by_block" / "hourly" / "20261216"
    d.mkdir(parents=True)
    line = '{{"local_time":"x","block_time":"2026-12-16T19:00:00.{:09d}","block_number":{},"events":[]}}'
    (d / "19").write_text("\n".join(line.format(b, b) for b in [1, 2, 3, 7, 8]) + "\n")
    r = hyperghost.check(tmp_path)
    (s,) = r["streams"]
    assert s["missing"] == [{"from": 4, "to": 6}]
    assert s["missing_blocks"] == 3
    assert r["windows"] == []
    assert r["problems"] > 0


def test_checkpoint_directory_kept_apart(tmp_path):
    data, cks = tmp_path / "data", tmp_path / "l4"
    data.mkdir()
    cks.mkdir()
    for f in NODE.iterdir():
        if "checkpoint" in f.name:
            (cks / f.name.split("_")[1]).write_bytes(f.read_bytes())
        elif f.name.endswith(".gz"):
            (data / f.name).write_bytes(f.read_bytes())
    assert hyperghost.check(data)["windows"] == []
    r = hyperghost.check(data, checkpoints=cks)
    assert r["problems"] == 0
    assert [w["verify_at"] for w in r["windows"]] == [[1260160000]]


def test_missing_path_raises():
    with pytest.raises(RuntimeError):
        hyperghost.check("/nonexistent/hyperghost")


def test_clocks_are_opt_in_and_preserve_coverage():
    original = hyperghost.check(NODE)
    assert "clocks" not in original
    report = hyperghost.check(NODE, clocks=True)
    clocks = report.pop("clocks")
    assert report == original
    assert [c["stream"] for c in clocks] == ["diffs", "fills"]
    for c in clocks:
        assert c["valid"] == 10_000
        assert c["comparisons"] == 9_999
        assert c["max_forward_ns"] == 180_990_059
        assert c["invalid"] == c["reversals"] == c["ties"] == 0
        assert c["first_invalid"] is None and c["first_reversal"] is None


def test_clock_reversal_and_bad_time_in_statuses(tmp_path):
    import json

    directory = tmp_path / "node_order_statuses_by_block" / "hourly" / "20251201"
    directory.mkdir(parents=True)
    times = ["1970-01-01T00:00:01", "1970-01-01T00:00:00", "broken"]
    (directory / "0").write_text("".join(
        json.dumps(dict(block_number=h, block_time=t, events=[])) + "\n"
        for h, t in enumerate(times, 10)
    ))
    audit, = hyperghost.check(tmp_path, clocks=True)["clocks"]
    assert audit["stream"] == "statuses"
    assert audit["comparisons"] == audit["invalid"] == audit["reversals"] == 1
    assert audit["first_reversal"]["line"] == 2
    assert audit["first_invalid"]["height"] == 12
