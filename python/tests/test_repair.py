import pytest
from hyperghost.repair import Derived, RepairLog


def test_corruption_and_replay_after_failure(tmp_path):
    path = tmp_path / "report"
    log = RepairLog(path)
    for kind, end in zip(
        ("feature", "decision", "label", "report"), (104, 105, 110, 115)
    ):
        log.append("g", Derived(kind, kind, 102, end, -1))
    log.append("g", Derived("decision", "later", 111, 112, 223))
    log.append("other", Derived("feature", "feature", 102, 104, 309))
    log.execution("fill", {"size": 3})
    assert log.invalidate("g", 100, 104, 104, 110) == 4

    def rebuild(last):
        return log.replay(
            "g",
            110,
            lambda h: {},
            ((i, i) for i in range(101, last + 1)),
            lambda state, h, x: {**state, h: x},
            lambda s, k, n, a, b: sum(s[i] for i in range(a, b + 1)),
        )

    with pytest.raises(ValueError, match="115"):
        rebuild(114)
    log.close()
    log = RepairLog(path)
    assert sum(p for _, _, p, _ in log.view("g")) == 4
    assert rebuild(115) == 4
    assert log.invalidate("g", 100, 104, 104, 110) == 0
    assert rebuild(115) == 0
    for row, bad, pending, value in log.view("g"):
        assert not pending and bad == (row.value == -1)
        assert value == sum(range(row.first, row.last + 1))
    assert not next(log.view("other"))[1]
    assert log.db.execute("SELECT count(*) FROM executions").fetchone() == (1,)
    log.close()


def test_cannot_publish_late_rows_against_bad_generation():
    log = RepairLog(":memory:")
    log.invalidate("g", 1, 2, 3, 4)
    with pytest.raises(ValueError):
        log.append("g", Derived("label", "late", 3, 10, 7))
    log.execution("x", 1)
    with pytest.raises(ValueError):
        log.execution("x", 2)
    log.close()
