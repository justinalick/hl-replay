"""The fee test's intervals: which five minutes are one cluster (docs/fidelity-paid.md)."""
import gzip
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import fidelity_paid as paid

KEYS = ["bucket", "group", "fate", "ahead_usd", "rate"]
SUMS = [
    "orders", "traded", "twin_traded", "real", "twin", "exact", "over", "false_fills", "false_usd",
    "both_filled", "same_first_block", "placed", "place_same", "place_ahead", "place_behind",
    "ahead_real", "ahead_twin", "zero", "zero_placed", "zero_ahead_twin", "zero_ahead_real",
    "top", "top_over", "top_false_fills", "first", "first_over", "first_false_fills", "first_false_usd",
]
# 2026-12-16 19:00 UTC, the hour of the published test, as a five-minute number.
CLOCK = 1_797_447_600 // 300


def write_output(directory, label, coin, cells, basis=paid.UTC_BUCKETS, **more):
    """What examples/holdout_paid prints for one window. `cells` are
    (bucket, group, real USD, twin USD), each of them ten orders that all traded."""
    rows = []
    for bucket, group, real, twin in cells:
        c = dict.fromkeys(SUMS, 0.0)
        c.update(orders=10, traded=10, twin_traded=10, real=real, twin=twin, exact=twin, zero=twin / 2,
                 top=real, placed=10, place_same=10, ahead_real=1.0, ahead_twin=1.0, zero_placed=10,
                 zero_ahead_real=1.0, zero_ahead_twin=2.0, both_filled=10, same_first_block=10)
        rows.append([bucket, group, "filled", "0", "<=0.001bp"] + [c[k] for k in SUMS])
    d = {
        "label": label, "coin": coin, "window_ns": [0, 1], "events": 1, "excluded_crossed": 0,
        "post_only_orders_read": 1, "single_modifies_unread": 0, "first_in_block": False,
        "placements": dict(paid=10, jumped=10, jumped_exact=10, exact=10, exact_uncut=10, too_far_ahead=0,
                           too_far_back=0, stopped_by_age=0, unpaid_jumped=0),
        "coverage": {"all_usd": 1.0, "groups": {"held_out_jumped": {"usd": 1.0, "traded_orders": 10}}},
        "cell_columns": KEYS + SUMS, "cells": rows, **more,
    }
    if basis:
        d["bucket_basis"] = basis
    (directory / (label + ".json")).write_text(json.dumps(d))


def read_sums(path):
    with gzip.open(path, "rt") as f:
        return json.load(f)


def one_evening(directory, basis=paid.UTC_BUCKETS, at=CLOCK):
    """Three five-minute stretches. The second holds the end of BTC's first
    part, the start of its second, and ETH: one stretch of time in three
    windows. (twin, real) per stretch: (2, 10), (95, 140), (55, 60)."""
    directory.mkdir()
    write_output(directory, "BTC_a", "BTC", [(at, "jumped", 10, 2), (at + 1, "jumped", 20, 10)], basis)
    write_output(directory, "BTC_b", "BTC", [(at + 1, "jumped", 30, 15), (at + 2, "jumped", 60, 55)], basis)
    write_output(directory, "ETH_a", "ETH", [(at + 1, "jumped", 90, 70)], basis)
    return directory


def test_five_minutes_that_two_parts_and_two_coins_share_are_drawn_once(tmp_path, capsys):
    paid.sums(str(one_evening(tmp_path / "out")), str(tmp_path / "sums.json.gz"))
    s = read_sums(tmp_path / "sums.json.gz")
    assert s["bucket_basis"] == paid.UTC_BUCKETS
    cells = s["buckets"]
    assert len({(c["label"], c["bucket"]) for c in cells}) == 5 and len({c["bucket"] for c in cells}) == 3
    # Drawn as the three stretches of time they are, all three draws are the
    # first stretch once in 27, more often than 2.5%, so the low end is that
    # stretch's own 20% and the high end the last one's. Drawn per window
    # there are five clusters, and both ends move inward.
    assert paid.clock_boot(cells, "twin", "real") == [pytest.approx(2 / 10), pytest.approx(55 / 60)]
    lo, hi = paid.boot(cells, "twin", "real")
    assert lo > 0.3 and hi < 0.9
    assert paid.draw_for(s) is paid.clock_boot

    capsys.readouterr()
    paid.report(str(tmp_path / "sums.json.gz"), str(tmp_path / "results.json"))
    text = capsys.readouterr().out
    assert "five-minute UTC clock buckets of add time, shared by all coins and parts" in text
    assert "| **All held-out orders** | 50 | 50 | 210 | 72.4% [20.0, 91.7] |" in text
    result = json.loads((tmp_path / "results.json").read_text())
    assert result["bucket_basis"] == paid.UTC_BUCKETS
    assert result["groups"]["all"]["recall_ci"] == [pytest.approx(2 / 10), pytest.approx(55 / 60)]


def test_outputs_without_a_marker_keep_the_first_published_method(tmp_path, capsys):
    # The outputs of the first run say nothing about their buckets. They
    # were counted from each window's first event: bucket 1 of BTC's second
    # part is not bucket 1 of its first.
    paid.sums(str(one_evening(tmp_path / "out", basis=None, at=0)), str(tmp_path / "sums.json.gz"))
    s = read_sums(tmp_path / "sums.json.gz")
    assert s["bucket_basis"] == paid.RELATIVE_BUCKETS
    assert paid.draw_for(s) is paid.boot
    capsys.readouterr()
    paid.report(str(tmp_path / "sums.json.gz"))
    text = capsys.readouterr().out
    assert "start at each window's first event" in text and "too narrow" in text
    lo, hi = paid.boot(s["buckets"], "twin", "real")
    assert f"| **All held-out orders** | 50 | 50 | 210 | 72.4% [{100 * lo:.1f}, {100 * hi:.1f}] |" in text
    # The first published sums have no marker either.
    del s["bucket_basis"]
    assert paid.draw_for(s) is paid.boot
    with pytest.raises(ValueError, match="unknown bucket basis"):
        paid.draw_for({**s, "bucket_basis": "utc"})


def test_outputs_that_count_buckets_differently_are_not_added_up(tmp_path):
    out = one_evening(tmp_path / "out")
    write_output(out, "SOL_a", "SOL", [(1, "jumped", 10, 5)], paid.RELATIVE_BUCKETS)
    with pytest.raises(SystemExit) as e:
        paid.sums(str(out), str(tmp_path / "sums.json.gz"))
    said = str(e.value)
    assert "must all count their buckets the same way" in said
    assert "window_relative_5min_v1: SOL_a.json" in said and "utc_epoch_5min_v1: BTC_a.json, BTC_b.json, ETH_a.json" in said
    assert not (tmp_path / "sums.json.gz").exists()
