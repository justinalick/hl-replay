import pytest

from hg_live.journal import Journal


@pytest.mark.parametrize("bad", [0, -1])
def test_verify_includes_rows_before_first_valid_sequence(tmp_path, bad):
    j = Journal(tmp_path / "events", "0x" + "a" * 40, "SOL")
    try:
        j.append("first", {"n": 1})
        cursor = j.verify(j.db)
        j.append("second", {"n": 2})
        assert j.verify(j.db, *cursor) == j.verify(j.db)
        j.db.execute("INSERT INTO events VALUES(?, 'raw', '{}', 'damaged')", (bad,))
        with pytest.raises(ValueError, match="event chain"):
            j.verify(j.db)
    finally:
        j.close()
