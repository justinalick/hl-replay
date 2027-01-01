"""A restart can repeat earlier blocks inside a single decompressed chunk."""

import io

import pytest

from hyperghost import _july2026, data


def line(block, coin="BTC"):
    return (f'{{"block_number":{block},"block_time":"2026-07-27T15:00:{block:02d}","user":"0x00",'
            f'"oid":1,"coin":"{coin}","side":"A","px":"1","raw_book_diff":"remove"}}\n').encode()


@pytest.mark.parametrize("split", [False, True])
def test_block_numbers_cannot_go_back_even_for_another_coin(split):
    # The endpoints of the whole chunk are in order, hiding the restart.
    a, b = line(10) + line(11), line(10, "ETH") + line(12)
    chunks = [a, b] if split else [a + b]
    with pytest.raises(data.DatasetError, match="11 to 10"):
        _july2026._diffs(chunks, {"BTC": io.BytesIO()}, data.DatasetError)


def test_a_block_can_span_chunks_and_coins():
    chunks = [line(10) + line(11), line(11, "ETH") + line(11) + line(12)]
    got = _july2026._diffs(chunks, {"BTC": io.BytesIO()}, data.DatasetError)
    assert got == ({"BTC": 4}, 10, 12)
