import pytest

from hg_live.journal import Journal


def test_special_memory_filename_cannot_discard_committed_events(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    account = "0x" + "1" * 40
    with pytest.raises(ValueError, match="file"):
        Journal(":memory:", account, "SOL").close()
    assert not (tmp_path / ":memory:").exists()
    # A literal file whose basename happens to have this spelling works.
    path = tmp_path / ":memory:"
    j = Journal(path, account, "SOL")
    j.append("record", {})
    j.close()
    j = Journal(path, account, "SOL")
    try:
        assert j.verify(j.db)[0] == 1
    finally:
        j.close()
