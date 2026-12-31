import json
from types import SimpleNamespace

import pytest
from hyperghost.shadow import Journal, parity


class Reader:
    height = 1

    def head(self):
        return self.height, 1

    def health(self):
        return {"serving": True}

    def place(self, **kwargs):
        return 1

    def l2(self, coin, depth):
        return []

    def virtual_order(self, id, maker_start=0, taker_start=0):
        takers = [[2, 99, 1]] if self.height >= 2 else []
        makers = [[3, 2]] if self.height >= 3 else []
        return dict(state="resting", fills=makers[maker_start:],
                    taker_fills=takers[taker_start:])


class Replay:
    _coin = "SOL"
    _session = SimpleNamespace(
        _active_heights=lambda: [1, 2, 3],
        _first_book_mismatch=lambda rows: next((i for i, r in enumerate(rows) if r[2]), None),
    )

    def simulate(self, strategy, latency):
        rows = [dict(height=2, px=99, sz=1), dict(height=3, px=100, sz=2)]
        return SimpleNamespace(fills=SimpleNamespace(to_dicts=lambda: rows))


@pytest.mark.parametrize("delta", [False, True])
def test_fill_cursor_and_first_mismatch(tmp_path, delta):
    path = tmp_path / "probe"
    reader = Reader()
    with Journal(reader, path, coin="SOL", side="bid", px=100, sz=4,
                 tif="gtc", delta=delta) as journal:
        for reader.height in (2, 2, 3):
            journal.capture()
    assert parity(Replay(), path)["state"] == "books_and_fills_match"
    rows = [json.loads(line) for line in path.read_text().splitlines()]

    def check(items):
        path.write_text("".join(json.dumps(row) + "\n" for row in items))
        return parity(Replay(), path)

    if delta:
        assert rows[2]["outcome"]["taker_fills"] == []
        assert check(rows[:2] + rows[3:]) == {"state": "invalid", "row": 2}
        assert check(rows[:3] + [dict(rows[-1], offsets=[0, 0])])["state"] == "invalid"
    rows[-1]["outcome"]["fills"][0][1] = 1
    report = check(rows)
    assert report["state"] == "fill_divergence" and report["row"] == 3
    assert report["recorded"] == [[2, 99, 1], [3, 100, 1]]
    assert report["simulated"] == [[2, 99, 1], [3, 100, 2]]


@pytest.mark.parametrize("delta", [False, True])
@pytest.mark.parametrize("last", [1, 3])
def test_dropped_probe_precedes_pending_or_inactive_arrival(tmp_path, delta, last):
    path = tmp_path / "probe"
    reader = Reader()
    replay = Replay()
    replay._session = SimpleNamespace(
        _active_heights=lambda: [1, 3],
        _first_book_mismatch=Replay._session._first_book_mismatch,
    )
    with Journal(reader, path, coin="SOL", side="bid", px=100, sz=4,
                 delta=delta) as journal:
        reader.height = last
        reader.virtual_order = lambda *a, **kw: dict(
            state="dropped", fills=[], taker_fills=[], reason="reset"
        )
        journal.capture()
    result = parity(replay, path)
    assert result["state"] == "invalid"
    assert result["row"] == 1
