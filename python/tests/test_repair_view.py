from contextlib import ExitStack, closing

import pytest

from hyperghost.repair import Derived, RepairLog


@pytest.mark.parametrize("writer", ["same", "peer", "wal"])
def test_open_view_respects_committed_fences_and_replacements(tmp_path, writer):
    path = tmp_path / "reports"
    with ExitStack() as stack:
        log = stack.enter_context(closing(RepairLog(path)))
        if writer == "wal":
            log.db.execute("PRAGMA journal_mode=WAL")
        other = log
        if writer != "same":
            other = stack.enter_context(closing(RepairLog(path)))
            other.db.execute("PRAGMA busy_timeout=100")
        for h in (3, 1, 2):
            log.append("g", Derived("report", str(h), h, h, -1))

        rows = log.view("g")
        assert next(rows)[0].key == "1"
        assert other.invalidate("g", 1, 2, 3, 3) == 2
        assert next(rows) == (Derived("report", "2", 2, 2, -1), True, True, None)

        assert other.replay(
            "g",
            3,
            lambda h: h,
            [(2, 20), (3, 30)],
            lambda state, h, payload: payload,
            lambda state, *_: state,
        ) == 2
        other.append("g", Derived("report", "4", 4, 4, 40))
        assert list(rows) == [(Derived("report", "3", 3, 3, -1), True, False, 30)]
        assert [value for *_, value in log.view("g")] == [-1, 20, 30, 40]


def test_view_keeps_tied_horizons_in_kind_and_key_order():
    with closing(RepairLog(":memory:")) as log:
        for kind, key in [("report", "b"), ("report", "a"), ("feature", "a")]:
            log.append("g", Derived(kind, key, 0, 0, key))
        rows = log.view("g")
        assert next(rows)[0].kind == "feature"
        log.append("g", Derived("report", "aa", 0, 0, "late"))
        assert [value for *_, value in rows] == ["a", "b"]
