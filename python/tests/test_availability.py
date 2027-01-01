from decimal import Decimal

import pytest
from hyperghost import node_fixture_paths
from hyperghost.availability import node_activity, records, score, trace_ages


def test_sol_activity():
    files = node_fixture_paths()
    ages, tape = node_activity(records(files["diffs"]), records(files["fills"]), "SOL")
    for ms, blocks, trades, value in [
        (250, 4691, 571, "523699.53485"),
        (500, 1880, 279, "273711.46413"),
        (1000, 1036, 212, "218713.68169"),
        (2000, 139, 16, "4673.16826"),
    ]:
        r = score(1260150001, 1260160000, ms * 10**6, ages, tape)
        assert r["total"]["trades"] == 931
        assert r["total"]["notional"] == Decimal("969736.67623")
        late = r["unavailable"]
        assert (late["blocks"], late["trades"], late["notional"]) == (
            blocks,
            trades,
            Decimal(value),
        )


def test_missing_decision_and_overlapping_reasons():
    rows = [
        {
            "market": "SOL",
            "generation": 1,
            "reader": "rust",
            "height": h,
            "chain": 10,
            "decision": t,
            "accepted": True,
            "uncrossed": h == 1,
        }
        for h, t in [(1, 12), (3, 15)]
    ]
    ages, rejected = trace_ages(rows, "SOL", "rust")
    tape = {1: [], 2: [("a", 5, 3)] * 2, 3: []}
    desk = {1: [("x", 4, 1)], 2: [], 3: [("y", 4, 2)]}
    result = score(1, 3, 5, ages, tape, rejected=rejected, desk=desk)
    assert result["longest_unavailable"] == (2, 3)
    assert result["missing"]["notional_share"] == 1
    assert result["unavailable"]["blocks"] == 2
    assert result["unavailable"]["desk_notional_share"] == pytest.approx(2 / 3)
    assert result["stale"]["blocks"] == result["ineligible"]["blocks"] == 1
    assert result["total"]["trades"] == 1


def test_unknown_coverage_and_zero():
    for tape in ({1: []}, {1: [], 2: []}, {1: [("a", 1, 1)]}):
        result = score(1, 2, 5, {1: -1}, tape)
        assert result["total"]["notional_share"] is None
        assert result["total"]["unknown_blocks"] == 2 - len(tape)
    with pytest.raises(ValueError):
        score(1, 2, 5, {}, {1: [("a", 1, 1)], 2: [("a", 2, 1)]})


def test_node_ages_compare_nanoseconds_across_timestamp_spellings():
    second = "2026-12-16T19:16:30"
    diff = {
        "block_number": 1,
        "block_time": second + ".1",
        "local_time": second + ".12Z",
    }
    fill = dict(
        diff,
        block_time=second + ".100000000Z",
        local_time=second + ".120000001",
        events=[],
    )
    ages, _ = node_activity([diff], [fill], "SOL")
    assert ages == {1: 20_000_001}
    with pytest.raises(ValueError, match="mismatched"):
        node_activity([diff], [dict(fill, block_time=second + ".100000001")], "SOL")


@pytest.mark.parametrize(
    "stamp",
    [
        "1970-01-01T00:00:00.1234567890Z",
        "1970-01-01T00:00:00.123456789x",
        "1970-01-01T00:00:00+01:00",
        "1969-12-31T23:59:59.999999999",
        "2554-07-21T23:34:33.709551616",
    ],
)
def test_unrepresentable_node_time_cannot_be_truncated_or_shifted(stamp):
    row = {"block_number": 1, "block_time": stamp, "local_time": stamp, "events": []}
    with pytest.raises(ValueError):
        node_activity([row], [row], "SOL")


@pytest.mark.parametrize("stream", ["diffs", "fills", "both"])
def test_trace_matches_recorded_block_time_even_with_one_node_stream_missing(
    stream, tmp_path, monkeypatch, capsys
):
    import json
    import sys

    from hyperghost.availability import main

    node = {
        "block_number": 7,
        "block_time": "1970-01-01T00:00:01",
        "local_time": "1970-01-01T00:00:01.02",
        "events": [],
    }
    args = ["availability", "--first", "7", "--last", "7", "--ms", "1"]
    for name in ("diffs", "fills"):
        path = tmp_path / name
        path.write_text(json.dumps(node) if stream in (name, "both") else "")
        args.extend(["--" + name, str(path)])
    trace = tmp_path / "trace"
    args.extend(["--trace", str(trace), "--reader", "rust"])
    monkeypatch.setattr(sys, "argv", args)
    # The replay chain clock is synthetic. Only recorded_chain identifies the block.
    row = dict(
        market="SOL", generation=1, reader="rust", height=7,
        chain=100, decision=110, accepted=True, uncrossed=True,
        recorded_chain=1_000_000_000,
    )
    trace.write_text(json.dumps(row))
    main()
    assert json.loads(capsys.readouterr().out)["unavailable"]["blocks"] == 0
    row["recorded_chain"] += 1
    trace.write_text(json.dumps(row))
    with pytest.raises(ValueError, match="mismatched"):
        main()


def test_notional_and_shares_ignore_callers_decimal_precision():
    from decimal import localcontext

    tape = {1: [("a", "123.45", "2.5")], 2: [("b", "0.01", "0.5")]}
    with localcontext() as ctx:
        ctx.prec = 3
        report = score(1, 2, 5, {1: 5, 2: 0}, tape, desk=tape)
    for name in ("notional", "desk_notional"):
        assert report["total"][name] == Decimal("308.630")
        assert report["stale"][name] == Decimal("308.625")
        assert report["stale"][name + "_share"] == float(Decimal("308.625") / Decimal("308.630"))
