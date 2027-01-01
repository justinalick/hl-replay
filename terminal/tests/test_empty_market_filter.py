from contextlib import closing

import pytest
from hl_market import observatory, store


def test_explicit_empty_market_does_not_select_every_market(tmp_path):
    with closing(store.open_db(tmp_path / "db", True)) as db:
        store.append(db, [(coin, "gap", 1, None, {}) for coin in ["BTC", "ETH"]])
        assert store.read(db, coin="") == []
        with pytest.raises(ValueError, match="no matching"):
            next(observatory.monitor(db, "liquidity", coin=""))
        assert [r["coin"] for r in store.read(db)] == ["BTC", "ETH"]
        assert [r["coin"] for r in store.read(db, coin="ETH")] == ["ETH"]
