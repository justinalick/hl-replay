from contextlib import closing

import pytest
from hl_market import execution, investigation, store


@pytest.mark.parametrize("seq", [True, 1.5, 2**70, -(2**70)])
@pytest.mark.parametrize("mode", ["investigate", "execute"])
def test_selection_cannot_round_or_alias_an_event(tmp_path, seq, mode):
    with closing(store.open_db(tmp_path / "db", True)) as db:
        store.append(db, [("X", "book", 0, 0, dict(bids=[[99, 1]], asks=[[101, 1]]))])

        def select(at):
            if mode == "investigate":
                return investigation.investigate(db, at, 1, 5, "public", "recv")
            return execution.execute(db, "X", "recv", 1, "buy", 1, at_seq=at)

        with pytest.raises(ValueError):
            select(seq)
        assert select(1)["coin"] == "X"
