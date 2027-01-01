import polars as pl

from hyperghost import _log_csv


def test_reused_log_mapping_matches_materialized_records():
    def rows():
        row = {}
        for oid in (1, 2, 3):
            row.update(oid=oid, sent_ns=2**60 + oid, tif="Alo", unused=oid)
            yield row

    saved = [dict(r) for r in rows()]
    expected = _log_csv(saved)
    assert _log_csv(rows()) == expected
    assert _log_csv(pl.DataFrame(saved)) == expected
