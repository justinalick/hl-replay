"""Independent status members and early cuts of a July status stream."""

import io

import pytest

from hyperghost import _july2026, data


def record(ts):
    return ts.to_bytes(8, "little") + bytes(62)


@pytest.mark.parametrize("split", [1, 2, 3])
def test_immediate_status_reversal_after_cutoff(split):
    records = [record(n) for n in (10, 20, 19)]
    chunks = [b"".join(records[:split]), b"".join(records[split:])]
    with pytest.raises(data.DatasetError, match="back in time"):
        _july2026._statuses(chunks, 10, 20, io.BytesIO(), data.DatasetError)


def test_only_one_record_of_lookahead():
    def chunks():
        yield record(10) + record(20)
        yield record(20)[:19]
        yield record(20)[19:]
        pytest.fail("read past confirmation")

    out = io.BytesIO()
    result = _july2026._statuses(chunks(), 10, 20, out, data.DatasetError)
    assert result["records"] == 1
    assert out.getvalue() == record(10)[:54]
