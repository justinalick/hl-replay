"""Compare batch snapshot costs with individual walks on verified node data."""

import json
from decimal import Decimal

import hyperghost as h
import pytest


def _recording(tmp_path, *, price="11.25", remove=False, seed=100, delay=1):
    def order(oid, side, px):
        return dict(
            coin="SOL",
            oid=oid,
            side=side,
            limitPx=px,
            sz="1.0",
            tif="Alo",
            isTrigger=False,
        )

    bid, ask = order(1, "B", "10.0"), order(2, "A", "12.0")
    checkpoints = []
    final = [ask] if remove else [order(3, "A", price), ask]
    for height, asks in [(seed, [ask]), (seed + 4, final)]:
        path = tmp_path / f"{height:06}.json"
        path.write_text(json.dumps([["SOL", [[bid], asks]]]))
        checkpoints.append(path)

    # The two active heights can have the same timestamp. The final
    # checkpoint still covers quiet heights after the last event.
    added = dict(user="u", oid=3, coin="SOL", side="A", px=price)
    changes = {delay: [dict(added, raw_book_diff={"new": {"sz": "1.0"}})]}
    if remove:
        changes[2] = [dict(added, raw_book_diff="remove")]
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    for path, stream in [(diffs, changes), (fills, {})]:
        with path.open("w") as out:
            for offset in range(1, 5):
                row = dict(
                    local_time="x",
                    block_time=f"2026-12-16T00:00:00.{max(offset, 2):03}",
                    block_number=seed + offset,
                    events=stream.get(offset, []),
                )
                print(json.dumps(row), file=out)
    return h.NodeReplay(diffs, fills, checkpoints, "SOL", 2)


@pytest.fixture
def replay(tmp_path):
    return _recording(tmp_path)


@pytest.mark.parametrize(
    "side, options",
    [
        ("buy", dict(size=Decimal("1.20"), fee_bps=3)),
        ("buy", dict(quote_budget="13.25", limit="11.5")),
        ("sell", dict(size="0.37", limit_bps=700, fee_bps=-1)),
    ],
)
def test_series_matches_scalar_in_input_order(replay, side, options):
    blocks = [104, 100, 101, 104, 102]
    expected = []
    for height in blocks:
        row = replay.cost(side, block=height, **options)
        expected.append(
            dict(
                row,
                requested_block=height,
                seed_height=100,
                verified_to=104,
                event_age_blocks=None if height == 100 else height - 101,
                seeded=height == 100,
            )
        )
    result = replay.cost_series(side, blocks=blocks, **options)
    assert blocks == [104, 100, 101, 104, 102]
    assert result == expected
    # Duplicates must not share the mutable capacity curve or report object.
    result[0]["capacity_from_mid"][0]["size"] = "changed"
    result[0]["market"] = "changed"
    assert result[3] == expected[3]
    assert replay.cost_series(side, blocks=blocks, **options) == expected


def test_quiet_before_first_event_and_after_last_event(tmp_path):
    replay = _recording(tmp_path, delay=2)
    rows = replay.cost_series("buy", blocks=[100, 101, 102, 104], size="1.20")
    assert [r["block"] for r in rows] == [None, None, 102, 102]
    assert [r["seeded"] for r in rows] == [True, True, False, False]
    assert [r["event_age_blocks"] for r in rows] == [None, None, 0, 2]
    assert [r["quote"] for r in rows] == ["12", "12", "13.65", "13.65"]
    assert [r["remaining_size"] for r in rows] == ["0.2", "0.2", "0", "0"]


def test_heights_with_equal_timestamps_stay_distinct(tmp_path):
    replay = _recording(tmp_path, remove=True)
    after, before = replay.cost_series("buy", blocks=[102, 101], size=1)
    assert before["time_ns"] == after["time_ns"]
    assert (before["block"], before["quote"]) == (101, "11.25")
    assert (after["block"], after["quote"]) == (102, "12")


def test_invalid_height_rejects_entire_series(replay):
    for invalid in [99, 105, -1, 2**64, 101.0, "101", None]:
        with pytest.raises(ValueError):
            replay.cost_series("buy", blocks=[100, invalid, 104], size=1)
    assert replay.cost_series("buy", blocks=[], size=1) == []


def test_boolean_heights_rejected_even_when_zero_and_one_are_in_range(tmp_path):
    replay = _recording(tmp_path, seed=0)
    rows = replay.cost_series("buy", blocks=iter([0, 1]), size=1)
    assert [r["requested_block"] for r in rows] == [0, 1]
    for invalid in [True, False]:
        with pytest.raises(ValueError):
            replay.cost_series("buy", blocks=[invalid], size=1)


def test_invalid_request_rejects_entire_series(replay):
    for options in [{}, {"size": "0.001"}, {"size": 1, "quote_budget": 10}]:
        with pytest.raises(ValueError):
            replay.cost_series("buy", blocks=[100, 104], **options)


def test_crossed_sample_aborts_series_without_poisoning_replay(tmp_path):
    replay = _recording(tmp_path, price="9", remove=True)
    with pytest.raises(ValueError, match="crossed"):
        replay.cost_series("buy", blocks=[100, 101, 104], size=1)
    valid = replay.cost_series("buy", blocks=[100, 104], size=1)
    assert [row["quote"] for row in valid] == ["12", "12"]


def test_scalar_cost_before_seed_raises_like_the_series(replay):
    assert replay.cost("buy", block=100, size=1)["block"] is None  # the seed checkpoint itself
    with pytest.raises(ValueError, match="outside the verified range"):
        replay.cost("buy", block=99, size=1)


def test_public_sol_fixture_rejects_zero_height():
    replay = h.NodeReplay(**h.node_fixture_paths("SOL"))
    with pytest.raises(ValueError):
        replay.cost_series("buy", blocks=[0], size="0.01")


def test_empty_batch_validates_request_without_pricing_seed(replay):
    for side, options in [
        ("sideways", {"size": 1}),
        ("buy", {"size": "-1"}),
        ("buy", {"size": 1, "limit": "0"}),
        ("buy", {"size": 1, "limit_bps": 10001}),
    ]:
        with pytest.raises(ValueError):
            replay.cost_series(side, blocks=[], **options)
    assert replay.cost_series("buy", blocks=[], size=1, limit_bps=50) == []


def test_scalar_refuses_a_carry_and_warns_on_an_undated_seed(replay):
    with pytest.raises(ValueError, match="outside the verified range"):
        replay.cost("buy", block=105, size=1)
    with pytest.warns(UserWarning, match="seed"):
        assert replay.cost("buy", time_ns=1, size=1)["time_ns"] is None


def test_invalid_element_position(replay):
    with pytest.raises(ValueError, match=r"blocks\[2\]"):
        replay.cost_series("buy", blocks=[100, 101, True], size=1)
