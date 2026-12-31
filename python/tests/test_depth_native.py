"""Check both replay cursors against the original frame calculation."""

import pytest
from polars.testing import assert_frame_equal

import hyperghost as hg
from hyperghost import metrics


@pytest.mark.parametrize("market", ["SOL", "xyz:GOLD", "BTC"])
def test_native_depth_matches_book_rebuilt_from_rows(market, monkeypatch):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if market == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(market)))
    events, seed = metrics._frames(replay)
    monkeypatch.setattr(replay, "events", lambda: pytest.fail("exported the full event frame"))
    for n, k, step in [(10, 1, 1), (20, 5, 100)]:
        expected = metrics._survival(events, seed, n, k, step)
        result = metrics.depth_survival(replay, blocks=n, levels=k, every=step)
        assert_frame_equal(result, expected, check_exact=True)
    # Never emit a sample without a complete horizon.
    empty = metrics.depth_survival(replay, blocks=2**70)
    assert empty.is_empty() and empty.schema == expected.schema


def test_depth_custom_replay_uses_frame_contract():
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))

    class Wrapper:
        events = replay.events
        book_at = replay.book_at

    assert_frame_equal(metrics.depth_survival(Wrapper(), every=50),
                       metrics.depth_survival(replay, every=50), check_exact=True)
    for key in ("blocks", "levels", "every"):
        with pytest.raises(ValueError, match="at least 1"):
            metrics.depth_survival(replay, **{key: 0})


@pytest.mark.parametrize("native", [True, False])
def test_replaced_depth_does_not_survive_id_reuse(tmp_path, native):
    import json

    def write(name, rows):
        path = tmp_path / name
        path.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return path

    def block(i, events):
        return dict(block_number=i, block_time=f"2026-01-01T00:00:0{i}.0",
                    local_time="x", events=events)

    def diff(change):
        return dict(user="u", coin="X", side="B", oid=7, px="10", raw_book_diff=change)

    add = diff({"new": {"sz": "1"}})
    remove = diff("remove")
    diffs = [block(1, [add]), block(2, [remove]), block(3, [add]), block(4, [remove])]
    snapshots = [write(name, [[["X", [[], []]]]]) for name in ("start", "end")]
    replay = hg.NodeReplay(write("d", diffs), write("f", [block(i, []) for i in range(1, 5)]),
                           snapshots, "X", 2, heights=[0, 4])

    class Wrapper:
        events = replay.events
        book_at = replay.book_at

    result = metrics.depth_survival(replay if native else Wrapper(), blocks=2)
    assert result.select("side", "depth", "surviving").row(0) == ("bid", 1, 0)
