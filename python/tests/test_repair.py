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


def test_second_bad_range_is_fenced_while_the_first_is_pending():
    log = RepairLog(":memory:")
    log.append("g", Derived("label", "long", 5, 12, -1))
    log.append("g", Derived("feature", "late", 8, 9, -1))
    assert log.invalidate("g", 1, 5, 5, 6) == 1
    assert log.invalidate("g", 7, 8, 8, 10) == 2
    assert all(pending and value is None for _, _, pending, value in log.view("g"))
    seeds = []

    def seed(checkpoint):
        seeds.append(checkpoint)
        return {}

    fixed = log.replay(
        "g",
        10,
        seed,
        ((h, h) for h in range(2, 13)),
        lambda state, h, x: {**state, h: x},
        lambda s, k, n, a, b: sum(s[i] for i in range(a, b + 1)),
    )
    assert fixed == 2 and seeds == [1]
    assert [value for *_, value in log.view("g")] == [17, sum(range(5, 13))]
    assert log.replay("g", 6, seed, (), None, None) == 0
    with pytest.raises(ValueError, match="newer"):
        log.invalidate("g", 1, 2, 3, 4)
    log.close()


def test_repair_requires_whole_block_heights():
    log = RepairLog(":memory:")
    with pytest.raises(ValueError):
        log.append("g", Derived("feature", "bad", 2, 2.5, -1))
    with pytest.raises(ValueError):
        log.invalidate("g", 1.5, 2, 2, 3)
    assert log.db.execute("SELECT count(*) FROM incidents").fetchone() == (0,)
    log.close()


def test_replay_never_closes_an_incident_with_an_unreachable_row(tmp_path):
    path = tmp_path / "report"
    log = RepairLog(path)
    log.append("g", Derived("feature", "a", 2, 2, -1))
    log.append("g", Derived("feature", "b", 2, 3, -1))
    # Older logs allowed a fractional end height in SQLite's INTEGER column.
    with log.db:
        log.db.execute("UPDATE derived SET last=2.5 WHERE name='a'")
    assert log.invalidate("g", 1, 2, 2, 4) == 2

    def rebuild():
        return log.replay(
            "g",
            4,
            lambda h: h,
            ((h, h) for h in range(2, 5)),
            lambda state, h, x: x,
            lambda state, *_: state,
        )

    with pytest.raises(ValueError, match="height"):
        rebuild()
    log.close()
    log = RepairLog(path)
    assert all(pending for _, _, pending, _ in log.view("g"))
    with log.db:
        log.db.execute("UPDATE derived SET last=2 WHERE name='a'")
    assert rebuild() == 2
    assert [value for *_, value in log.view("g")] == [2, 3]
    log.close()
