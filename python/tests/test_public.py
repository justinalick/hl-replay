import json
import os
from pathlib import Path

import hyperghost as h
import pytest
from hyperghost.policies import compare
from hyperghost.research import _cohort, explain_order, quality, survival, tables
from hyperghost.selection import _score, audit
from hyperghost.shadow import Journal, parity


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def test_selection_sign_and_censoring():
    for first, expected in [(1, 2), (0, -6)]:
        trace = {
            "divisor": 100,
            "marks": [[0, 20000], [1000000, 20004], [2000000, 19988]],
            "orders": [
                {
                    "oid": i,
                    "sign": 1,
                    "actual": 1,
                    "predicted": int(i == first),
                    "excluded": None,
                }
                for i in (0, 1)
            ],
            "actual": [[1, 0, 10000, 1, 1], [0, 1000000, 10000, 1, 2]],
            "predicted": [[first, (1 - first) * 1000000, 10000, 1, 1]],
        }
        row = _score(trace, 1, "fifo", "after", "predicted", 0)
        assert row["actual"]["gross_bps"] == pytest.approx(-2)
        assert row["captured"]["gross_bps"] == pytest.approx(expected)
        assert row["missed"]["lots"] == 1
        assert (
            _score(trace, 3, "fifo", "after", "predicted", 0)["actual"]["gross_bps"]
            is None
        )


def test_holdout(btc):
    row = audit(btc, count=500, horizons=[1000])["horizons_ms"]["1000"]
    assert row["actual"]["lots"] == row["captured"]["lots"] + row["missed"]["lots"] > 0
    assert (
        row["predicted"]["lots"] == row["sim_matched"]["lots"] + row["excess"]["lots"]
    )


def test_cohort():
    events = [
        {"oid": 1, "kind": "fill", "ts_ns": 1, "size_after": 30, "remove_reason": None},
        {
            "oid": 2,
            "kind": "remove",
            "ts_ns": 2,
            "size_after": None,
            "remove_reason": "cancel",
        },
        {"oid": 3, "kind": "add", "ts_ns": 3, "size_after": 70, "remove_reason": None},
    ]
    row = _cohort({1: 50, 2: 50}, events, 0, 4)
    assert row["departed"] == {"fill": 20, "cancel": 50}
    assert (
        row["survival"] == 0.3
        and row["new_depth"] == 70
        and row["recovery_ns"]["90"] == 3
    )


def test_research(btc, tmp_path):
    f, l = tables(btc, output=tmp_path / "study")
    assert (
        len(f) == len(l)
        and "future_mid" not in f.columns
        and l["future_mid"][-1] is None
    )
    t = f["ts_ns"][30]
    assert survival(btc, time_ns=t, side="buy", limit=90300)["initial"] > 0
    assert survival(btc, time_ns=f["ts_ns"][-1], side="sell", limit=90000)["censored"]
    assert explain_order(btc, 253900105335)["filled"] == pytest.approx(1.3856)
    assert not explain_order(btc, 0)["matched"]
    obs = quality(
        btc, budget=50000, reference=[{"ts_ns": t, "closed": True}], samples=2
    )["observations"]
    assert [x["reference_state"] for x in obs] == ["absent", "closed"]
    assert all(x["basis_bps"] is None for x in obs)


def test_policy(btc):
    rows = compare(btc, side="buy", size=0.002, limit=90500, start=30, deadline=60)[
        "rows"
    ]
    assert rows[0]["filled"] == 0.002 and rows[3]["filled"] == 0
    assert rows[3]["shortfall"] == pytest.approx(0.029)
    assert all(x["residual"] >= 0 and (x["vwap"] or 0) <= 90500 for x in rows)


def test_priority():
    args = h.node_fixture_paths("xyz:GOLD")
    rate = h.read_replica(next(Path(args["diffs"]).parent.glob("*replica*")), 110003)
    r = h.NodeReplay(**args)
    rows = compare(
        r,
        side="buy",
        size=0.02,
        limit=6000,
        start=20,
        deadline=60,
        rates=rate,
        priority_bps=[1],
    )["rows"]
    assert rows[-1]["placement"] > 0 and rows[3]["placement"] == 0
    # Paying changed no fill here, so the fee buys nothing: break-even is 0.
    assert rows[-1]["filled"] == rows[3]["filled"]
    assert rows[-1]["conditional_break_even_bps"] == 0


def test_matching_independent():
    path = Path(__file__).resolve().parents[2] / "src/public_data/matching-v1.json"
    cases = json.loads(path.read_text())["cases"]

    def check(v):
        crosses = v["px"] >= 101
        alo = v["tif"] == "Alo"
        status = (
            "Rejected"
            if crosses and alo
            else "Expired"
            if v["tif"] == "Ioc"
            else "Resting"
        )
        rate = v["rate"] if alo and not crosses else 0
        ahead = (
            None
            if status != "Resting"
            else 0
            if crosses or (rate and v["age_ns"] < 400000000)
            else 5
        )
        assert (v["status"], v["filled"], v["ahead"], v["fee"]) == (
            status,
            int(crosses and not alo),
            ahead,
            200 * rate,
        )

    for case in cases:
        check(case)
    with pytest.raises(AssertionError):
        check(dict(cases[0], ahead=0))


@pytest.mark.parametrize("market", ["SOL", "xyz:GOLD"])
def test_journal(tmp_path, market):
    r = h.NodeReplay(**h.node_fixture_paths(market))
    heights = r.events()["height"].unique().sort().to_list()
    first = next(x for x, y in zip(heights, heights[1:]) if y > x + 1)  # noqa: RUF007 - Python 3.9

    class Reader:
        height = first

        def head(self):
            return self.height, 1

        def health(self):
            return {"serving": True}

        def l2(self, coin, depth):
            return r.l2_at(depth, block=self.height).rows()

        def place(self, **kw):
            return 0

        def virtual_order(self, id):
            return {"state": "pending", "fills": [], "taker_fills": []}

    path = tmp_path / "private.jsonl"
    reader = Reader()
    with Journal(reader, path, coin=market, side="bid", px=10, sz=1) as j:
        reader.height += 1
        j.capture()
    if os.name == "posix":  # Windows has no POSIX permission bits
        assert path.stat().st_mode & 0o777 == 0o600
    report = parity(r, path)
    assert (
        report["state"] == "inactive_arrival"
        and report["active_arrival"] > report["chain_arrival"]
    )
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    rows[1]["valid"] = False
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))
    assert parity(r, path) == {"state": "invalid", "row": 1}


def test_book_review(btc):
    t = btc.top_of_book()["ts_ns"][30] // 1000000
    fill = {
        "coin": "BTC",
        "time": t,
        "side": "B",
        "px": "90250",
        "sz": "0.1",
        "fee": "0",
        "feeToken": "USDC",
        "tid": 1,
        "oid": 2,
    }
    report = h.review([fill], replay=btc)
    m = report["groups"][0]["marks"][0]
    assert m["pre_mid"] and m["future_mid"] and m["markout_bps"] is not None
    assert (
        h.review([dict(fill, time=0)], replay=btc)["groups"][0]["marks"][0]["pre_mid"]
        is None
    )


def test_paired_and_strata(btc):
    from hyperghost.policies import paired

    study = paired(btc, [(30, 60), (31, 61)], side="buy", size=0.002, limit=90500)
    assert all(x["p95_bps"] >= x["median_bps"] for x in study["summary"])
    result = audit(btc, count=500, horizons=[1000], breakdown_ms=1000)
    assert sum(x["sampled"] for x in result["strata"].values()) == 500
    assert (
        sum(x["score"]["actual"]["lots"] for x in result["strata"].values())
        == result["horizons_ms"]["1000"]["actual"]["lots"]
    )


def test_shadow_one_pass_preserves_duplicates_silent_heights_and_first_error(
    tmp_path, monkeypatch
):
    r = h.NodeReplay(**h.node_fixture_paths("SOL"))
    heights = r.events()["height"].unique().sort().to_list()
    assert r._session._active_heights() == heights
    start = next(x for x, y in zip(heights, heights[1:]) if y == x + 1)  # noqa: RUF007
    quiet = next(x + 1 for x, y in zip(heights, heights[1:]) if x > start and y > x + 1)  # noqa: RUF007
    path = tmp_path / "observations.jsonl"
    intent = dict(coin="SOL", side="bid", px=10, sz=1, latency=1, tif="alo")

    def row(block, depth):
        return dict(
            schema=1,
            valid=True,
            head=[block, 0],
            depth=depth,
            intent=intent,
            book=r.l2_at(depth=depth, block=block).rows(),
            outcome=dict(state="resting", fills=[], taker_fills=[]),
        )

    rows = [row(start, 1), row(start, 3), row(quiet, 2), row(heights[-1], 5)]

    def check(items):
        path.write_text("".join(json.dumps(item) + "\n" for item in items))
        return parity(r, path)

    def no_prefix_rebuild(*args, **kwargs):
        raise AssertionError("materialized the event frame or rebuilt a prefix")

    monkeypatch.setattr(type(r), "events", no_prefix_rebuild)
    monkeypatch.setattr(type(r), "l2_at", no_prefix_rebuild)
    assert check(rows)["state"] == "books_and_fills_match"
    assert check(rows[:2])["state"] == "pending"
    assert check(rows + [rows[0]]) == {"state": "invalid", "row": 4}
    assert (
        check([dict(rows[0], head=[start - 100, 0])])["state"]
        == "outside_active_window"
    )
    bad = dict(rows[1], book=[])
    assert check([rows[0], bad, {}]) == {
        "state": "book_divergence",
        "row": 1,
        "height": start,
    }
    changed = dict(rows[-1], outcome=dict(rows[-1]["outcome"], fills=[[quiet, 1]]))
    result = check(rows[:-1] + [changed])
    assert (result["state"], result["row"]) == ("fill_divergence", 3)
