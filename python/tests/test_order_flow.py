from hyperghost.order_flow import Flow, from_replay
import hyperghost as hg


def test_rank_move_size_and_missing_side():
    f = Flow(2)
    assert f.update(1, [(10, 3), (9, 1)], [(12, 1), (13, 2)])["microprice"] == 11.5
    r = f.update(
        1000000001, [(10, 5), (9, 1)], [(13, 4), (14, 1)], adds=(1, 2), cancels=(5, 2)
    )
    assert (
        r["ofi"] == (3, 2)
        and r["cancel_pressure"] == -3
        and r["replenishment_per_s"] == 3
    )
    assert f.update(1000000002, [], [])["microprice"] is None


def test_stream_real_blocks():
    r = hg.OxfordReplay(*hg.fixture_paths())
    s = from_replay(r, 2)
    assert next(s)["ofi"] == (None, None)
    assert len(next(s)["ofi"]) == 2
