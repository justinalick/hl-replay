import polars as pl
import pytest

from hyperghost import _log_csv, _sent_rows


@pytest.mark.parametrize("col", ["oid", "sent_ns", "ack_ns", "cancel_sent_ns", "cancel_ack_ns"])
@pytest.mark.parametrize("bad", [True, 3.5])
def test_discrete_order_fields_are_never_truncated(col, bad):
    row = {"oid": 2, "sent_ns": 3, col: bad}
    with pytest.raises(ValueError, match=col):
        _log_csv([row])
    if col in ("oid", "sent_ns", "cancel_sent_ns"):
        with pytest.raises(ValueError, match=col):
            _sent_rows(pl.DataFrame([row]))
        with pytest.raises(ValueError, match=col):
            _sent_rows({row["oid"]: (row["sent_ns"], row.get("cancel_sent_ns"))})


def test_whole_values_and_integer_text_keep_full_width():
    n = 2**63 + 1
    assert _sent_rows({str(n): [42.0, str(n)]}) == [(n, 42, n)]
    assert _log_csv([dict(oid=str(n), sent_ns=42.0)]).splitlines()[1] == f"{n},42,,,,"


def test_numpy_booleans_cannot_alias_real_orders():
    np = pytest.importorskip("numpy")
    with pytest.raises(ValueError, match="oid"):
        _log_csv([dict(oid=np.bool_(True), sent_ns=3)])
    with pytest.raises(ValueError, match="sent_ns"):
        _sent_rows({1: np.bool_(False)})
    assert _sent_rows({np.uint64(2**63 + 1): np.int64(3)}) == [(2**63 + 1, 3, None)]
