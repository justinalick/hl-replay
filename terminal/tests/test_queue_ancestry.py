import json
import sqlite3
import zlib
from contextlib import closing

import pytest
from hl_market import l4


@pytest.mark.parametrize("fault", ["text_parent", "missing_level", "duplicate_key", "bad_shape"])
def test_incomplete_delta_never_returns_parent_or_duplicates_size(fault):
    with closing(sqlite3.connect(":memory:")) as db:
        db.execute("CREATE TABLE orders(seq INTEGER PRIMARY KEY, payload BLOB)")
        q = l4.Queues()
        order = dict(side="bid", px="99", oid="1", sz="1", ahead="0")
        first = q.pack("X", 1, [order])
        key = ["bid", "99"]
        patch = [1, [key], []]
        if fault == "text_parent":
            first = json.dumps([order])
            patch[2] = [[dict(order, sz="2")]]
        elif fault == "missing_level":
            patch[1] = [["bid", "98"]]
        elif fault == "duplicate_key":
            patch[1].append(key)
        else:
            patch[2] = [[]]
        db.execute("INSERT INTO orders VALUES(1,?)", (first,))
        db.execute("INSERT INTO orders VALUES(2,?)", (zlib.compress(json.dumps(patch).encode()),))
        assert l4.unpack(db, 1) == [order]
        with pytest.raises(ValueError, match="queue"):
            l4.unpack(db, 2)
