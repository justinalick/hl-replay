"""A failed export must release its WAL snapshot even while the error is held."""

from contextlib import closing

import polars as pl
import pytest
from hl_market import store


def test_export_failure_releases_wal_snapshot(tmp_path, monkeypatch):
    tape = tmp_path / "tape"
    out = tmp_path / "out"
    with (
        closing(store.open_db(tape, True)) as writer,
        closing(store.open_db(tape)) as reader,
    ):
        writer.execute("PRAGMA busy_timeout=0")
        store.append(writer, [("BTC", "gap", i, None, {}) for i in range(10001)])

        def fail(*args, **kwargs):
            raise OSError("write failed")

        with monkeypatch.context() as m:
            m.setattr(pl.DataFrame, "write_parquet", fail)
            with pytest.raises(OSError, match="write failed") as error:
                store.export(reader, out)
        store.append(writer, [("BTC", "gap", 10001, None, {})])
        assert error.value.__traceback__ is not None
        assert writer.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()[0] == 0
        assert store.export(reader, out) == 10002
