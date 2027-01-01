import pytest

from hg_live.journal import Journal


@pytest.mark.parametrize("kind", [1, True, 1.25])
def test_event_kind_cannot_change_type_after_commit(tmp_path, kind):
    j = Journal(tmp_path / "events", "0x" + "a" * 40, "SOL")
    try:
        j.append("1", {"payload": "first"})
        with pytest.raises(ValueError, match="kind"):
            j.append(kind, {"payload": "bad"})
        assert j.append("next", {}) == 2
        assert j.verify(j.db)[0] == 2
    finally:
        j.close()
