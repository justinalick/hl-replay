"""The fee test's intervals: which five minutes are one cluster (docs/fidelity-paid.md)."""
import gzip
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import fidelity_paid as paid
from test_fidelity_node_days import assert_same_figures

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


# The published test: BTC, ETH and SOL, 2026-12-16 (docs/fidelity-paid.md).
PUBLISHED = ROOT / "study/fidelity-paid"
DOCS = ROOT / "docs"
COUNTS = ("orders", "traded", "twin_traded", "false_fills", "both_filled", "same_first_block", "placed",
          "place_same", "place_ahead", "place_behind", "zero_placed", "top_false_fills", "first_false_fills")


def same_orders(new, old):
    """The two sums hold the same orders: every count equal, every USD
    column equal up to the cents its rows were rounded to."""
    assert new["bucket_basis"] == paid.UTC_BUCKETS and "bucket_basis" not in old
    totals = [{}, {}]
    for s, t in zip((new, old), totals):
        for r in s["buckets"]:
            row = t.setdefault((r["label"], r["group"]), {})
            for k, v in r.items():
                if k not in ("coin", "label", "group", "bucket"):
                    row[k] = row.get(k, 0.0) + v
    assert totals[0].keys() == totals[1].keys()
    for key, row in totals[1].items():
        for k, v in row.items():
            assert totals[0][key][k] == (v if k in COUNTS else pytest.approx(v, abs=0.5)), (key, k)
    # The tables by fate, queue ahead and rate never had buckets.
    for t, rows in old["tables"].items():
        got = {(r["group"], r[t]): r for r in new["tables"][t]}
        assert got.keys() == {(r["group"], r[t]) for r in rows}, t
        for r in rows:
            for k, v in r.items():
                if k not in ("group", t):
                    assert got[r["group"], r[t]][k] == (v if k in COUNTS else pytest.approx(v, abs=0.5)), (t, r[t], k)
    # Every row lies in five minutes of the clock that its window covers.
    spans = {w["label"]: [t // 300_000_000_000 for t in w["window_ns"]] for w in new["windows"]}
    assert all(spans[r["label"]][0] <= r["bucket"] <= spans[r["label"]][1] for r in new["buckets"])
    # What a window says of itself has no buckets in it: the blocks read, the
    # placements, the share of all maker fills. The first run did not write
    # which pass it was.
    assert len(new["windows"]) == len(old["windows"]) == 6
    for mine, theirs in zip(new["windows"], old["windows"]):
        assert {k: v for k, v in mine.items() if k in theirs} == theirs
        assert mine.keys() - theirs.keys() <= {"first_in_block"}


def test_the_utc_sums_hold_the_same_orders_as_the_first_published_sums():
    # The six windows were run again on 2026-12-28 to count their buckets on
    # the clock. Nothing else may differ from the run that was published.
    same_orders(read_sums(PUBLISHED / "paid_sums_utc.json.gz"), read_sums(PUBLISHED / "paid_sums.json.gz"))
    same_orders(read_sums(PUBLISHED / "bracket_sums_utc.json.gz"), read_sums(PUBLISHED / "bracket_sums.json.gz"))
    with pytest.raises(AssertionError):  # one order more is seen
        s = read_sums(PUBLISHED / "paid_sums_utc.json.gz")
        s["buckets"][0]["orders"] += 1
        same_orders(s, read_sums(PUBLISHED / "paid_sums.json.gz"))


def test_the_published_report_reproduces(tmp_path, capsys):
    target = tmp_path / "results.json"
    paid.report(str(PUBLISHED / "paid_sums_utc.json.gz"), str(target))
    text = capsys.readouterr().out
    assert text.strip() == (DOCS / "fidelity-paid-results.md").read_text(encoding="utf-8").strip()
    assert ("| Paid and went ahead (`insertBefore`) | 780,042 | 15,464 | 93,396,115 | 68.2% [64.2, 71.5] | "
            "70.2% [66.5, 73.4] | 97.0% [96.1, 97.8] |") in text
    assert "| **All held-out orders** | 5,323,418 | 47,893 | 370,840,248 | 64.0% [57.6, 70.0] |" in text
    published = json.loads((DOCS / "fidelity-paid-results.json").read_text(encoding="utf-8"))
    assert_same_figures(json.loads(target.read_text()), published)


def test_the_page_gives_the_intervals_of_the_report():
    page = (DOCS / "fidelity-paid.md").read_text(encoding="utf-8")
    fills = page[page.index("## Fills"):page.index("## What it does to the earlier number")]
    groups = json.loads((DOCS / "fidelity-paid-results.json").read_text(encoding="utf-8"))["groups"]
    with_ci = lambda r, k: f"{100 * r[k]:.1f}% [{100 * r[k + '_ci'][0]:.1f}, {100 * r[k + '_ci'][1]:.1f}]"  # noqa: E731
    for name, g in (("**Paid and went ahead**", "jumped"), ("Paid, nobody to go ahead of", "paid_back"),
                    ("Post-only, paid nothing", "unpaid"), ("GTC that came to rest", "gtc"), ("**All**", "all")):
        row = next(line for line in fills.splitlines() if line.startswith(f"| {name} |"))
        cells = [c.strip().replace("*", "") for c in row.split("|")]
        assert cells[4] == with_ci(groups[g], "recall"), g
        assert cells[5] == f"{100 * groups[g]['exact']:.1f}%", g
        if g != "gtc":
            assert cells[6] == with_ci(groups[g], "of_exact"), g
    assert f"recovers **{with_ci(groups['jumped'], 'recall')}** of the real fill notional" in page


def perps(name, *groups):
    return [c for c in read_sums(PUBLISHED / name)["buckets"]
            if paid.is_perp(c["coin"]) and (not groups or c["group"] in groups)]


def in_points(interval):
    return [round(100 * x, 1) for x in interval]


def test_where_the_buckets_start_moves_the_interval_and_how_they_are_drawn_hardly_does():
    # docs/corrections.md, for all held-out orders: the first published
    # interval, then the same way of drawing on UTC buckets, then each five
    # minutes drawn once with every coin and part in it.
    old, new = perps("paid_sums.json.gz"), perps("paid_sums_utc.json.gz")
    assert in_points(paid.boot(old, "twin", "real")) == [59.5, 67.8]
    assert in_points(paid.boot(new, "twin", "real")) == [57.4, 69.6]
    assert in_points(paid.clock_boot(new, "twin", "real")) == [57.6, 70.0]
    # The busiest five minutes, 20:40 to 20:45 UTC, lie between two of the
    # worst. Counted from the second part's first block (20:03:25) they were
    # cut at 20:43:25.
    by = {}
    for c in new:
        real, twin = by.get(c["bucket"], (0.0, 0.0))
        by[c["bucket"]] = (real + c["real"], twin + c["twin"])
    busiest = max(by, key=lambda b: by[b][0])
    assert busiest == (CLOCK * 300 + 100 * 60) // 300
    assert round(100 * by[busiest][0] / sum(real for real, _ in by.values()), 1) == 13.4
    assert [round(100 * by[b][1] / by[b][0], 1) for b in (busiest - 1, busiest, busiest + 1)] == [50.2, 83.0, 43.5]
    cut = {}
    for c in old:
        if c["label"].endswith("_b"):
            real, twin = cut.get(c["bucket"], (0.0, 0.0))
            cut[c["bucket"]] = (real + c["real"], twin + c["twin"])
    assert [round(100 * cut[b][1] / cut[b][0], 1) for b in (6, 7, 8)] == [54.8, 72.6, 75.3]
    # Those five minutes hold 19.3% of the fills of orders that paid nothing
    # and 6.1% of those that paid to go ahead, so the page's first row moves
    # no further than another set of 2,000 draws moves it.
    for group, share in (("unpaid", 19.3), ("jumped", 6.1)):
        cells = perps("paid_sums_utc.json.gz", group)
        there = sum(c["real"] for c in cells if c["bucket"] == busiest)
        assert round(100 * there / sum(c["real"] for c in cells), 1) == share
    ahead = perps("paid_sums_utc.json.gz", "jumped")
    assert in_points(paid.boot(perps("paid_sums.json.gz", "jumped"), "twin", "real")) == [64.7, 71.2]
    lows, highs = zip(*(paid.clock_boot(ahead, "twin", "real", seed=seed) for seed in range(1, 21)))
    assert (round(100 * lows[0], 1), round(100 * highs[0], 1)) == (64.2, 71.5)  # the published draws
    assert (round(100 * min(lows), 1), round(100 * max(lows), 1)) == (64.2, 64.8)
    assert (round(100 * min(highs), 1), round(100 * max(highs), 1)) == (71.1, 71.6)


def test_the_first_published_intervals_are_kept_under_their_own_name(capsys):
    # Published until 2026-12-28 (docs/corrections.md).
    paid.report(str(PUBLISHED / "paid_sums.json.gz"))
    text = capsys.readouterr().out
    assert "start at each window's first event" in text and "too narrow" in text
    assert ("| Paid and went ahead (`insertBefore`) | 780,042 | 15,464 | 93,396,115 | 68.2% [64.7, 71.2] | "
            "70.2% [66.8, 73.1] | 97.0% [96.2, 97.8] |") in text
    assert "| **All held-out orders** | 5,323,418 | 47,893 | 370,840,248 | 64.0% [59.5, 67.8] |" in text
    paid.bracket(str(PUBLISHED / "bracket_sums.json.gz"), str(PUBLISHED / "paid_sums.json.gz"))
    text = capsys.readouterr().out
    assert ("| Paid and went ahead (`insertBefore`) | 780,042 | 93,396,115 | 68.1% [64.6, 71.1] | "
            "70.2% [66.8, 73.1] | 71.7% [68.3, 74.7] | 3.7% [2.9, 4.5] |") in text


def test_the_bracket_table_of_the_node_page_is_the_scripts(capsys):
    # The default pass of the first-in-block run must be the fee test's own
    # run, or `bracket` stops: against today's sums and against the first.
    for published in ("paid_sums_utc.json.gz", "paid_sums.json.gz"):
        paid.bracket(str(PUBLISHED / "bracket_sums_utc.json.gz"), str(PUBLISHED / published))
        text = capsys.readouterr().out
    page = (DOCS / "fidelity-node.md").read_text(encoding="utf-8")
    section = page[page.index("### The bracket with real fee rates"):page.index("## By order size")]
    on_page = {"All but those that went ahead (the orders of fidelity-node.md)":
               "The orders of the table above (all but the first row)"}
    rows = [[c.strip() for c in line.split("|")[1:-1]] for line in text.splitlines()[2:]]
    assert len(rows) == 9
    for name, orders, real, last, exact, first, gain, beyond, _ in rows:
        row = next(line for line in section.splitlines() if line.startswith(f"| {on_page.get(name, name)} |"))
        cells = [c.strip() for c in row.split("|")[1:-1]]
        assert cells[1] == orders and cells[2] == f"{float(real.replace(',', '')) / 1e6:.1f} M", name
        if name == "GTC that came to rest":  # nothing to place: one figure, given once
            assert last == exact == first and gain == "0.0% [0.0, 0.0]"
            assert cells[3:7] == [last, last.split(" [")[0], last.split(" [")[0], "0.0"], name
        else:
            assert cells[3:7] == [last, exact, first, gain.replace("% [", " [")], name
        assert cells[7] == beyond, name
    # The row for the node test's orders: at the exact place a twin stands
    # where the order stood whatever it pays, so that column is the node
    # test's own figure (docs/fidelity-node-results.md). The intervals agree
    # to the digit the pages show and no further: the two files are
    # different sums of the same orders.
    node = json.loads((DOCS / "fidelity-node-results.json").read_text(encoding="utf-8"))["pooled"]["perps"]
    low, high = node["exact_ci"]
    assert rows[5][4] == f"{100 * node['exact']:.1f}% [{100 * low:.1f}, {100 * high:.1f}]" == "63.7% [55.8, 71.2]"
    assert int(rows[5][1].replace(",", "")) == node["orders"]
    # And its default column is the page's row on the earlier number.
    fee_page = (DOCS / "fidelity-paid.md").read_text(encoding="utf-8")
    assert f"| This run, each twin pays its own order's rate | {rows[5][3]} |" in fee_page
