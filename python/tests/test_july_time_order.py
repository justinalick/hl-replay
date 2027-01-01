"""Check the timestamps inside a chunk as well as those at its endpoints."""

import pytest

from hyperghost import _july2026, data


def stamp(second):
    return f"2026-07-19T00:00:{second}"


def chunk(field, seconds):
    return b"".join(f'{{"{field}":"{stamp(t)}"}}\n'.encode() for t in seconds)


def cut(chunks):
    return b"".join(_july2026._until(chunks, data._time_ns(stamp("10")), data._time_ns(stamp("20")),
                                     data._time_ns, data.DatasetError, {}))


@pytest.mark.parametrize("field", ["time", "block_time"])
@pytest.mark.parametrize("middle", ["09", "20", "14"])
def test_out_of_order_line_in_an_otherwise_in_range_chunk(field, middle):
    with pytest.raises(data.DatasetError, match="back in time"):
        cut([chunk(field, ["10", "15", middle, "18"])])


@pytest.mark.parametrize("field", ["time", "block_time"])
def test_equal_times_and_half_open_cuts(field):
    chunks = [chunk(field, ["09", "10", "10.000"]), chunk(field, ["10", "12.10", "12.1", "19.999999999", "20"])]
    assert cut(chunks) == chunk(field, ["10", "10.000", "10", "12.10", "12.1", "19.999999999"])


def test_each_line_needs_a_timestamp():
    text = chunk("time", ["10"]) + b'{"coin":"BTC"}\n' + chunk("time", ["11"])
    with pytest.raises(data.DatasetError, match="without a block time"):
        cut([text])


@pytest.mark.parametrize("split", [1, 2, 3])
def test_reversal_immediately_after_cutoff_does_not_depend_on_chunking(split):
    rows = ["10", "20", "19"]
    chunks = [chunk("time", rows[:split])]
    if split < len(rows):
        chunks.append(chunk("time", rows[split:]))
    with pytest.raises(data.DatasetError, match="back in time"):
        cut(chunks)


def test_short_window_does_not_consume_the_rest_of_the_hour():
    def source():
        yield chunk("time", ["10", "20"])
        yield chunk("time", ["21"])
        pytest.fail("read beyond the cutoff check")

    assert cut(source()) == chunk("time", ["10"])
