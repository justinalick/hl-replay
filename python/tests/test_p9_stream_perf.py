"""Routing July book diffs to several markets must preserve bytes and block coverage."""

import io

import pytest

from hyperghost import _july2026, data


@pytest.mark.parametrize("width", [1, 2, 10])
@pytest.mark.parametrize("chunk", [1, 9, 32])
def test_interleaved_diffs(width, chunk):
    coins = _july2026.COINS
    outs = {coin: io.BytesIO() for coin in reversed(coins[:width])}
    expected = {coin: [] for coin in coins}
    lines = []
    for i, coin in enumerate(coins * 3):
        head = f'{{"block_number":{i // 3},"block_time":"2026-07-19T00:00:00","user":"0x0A",'.encode()
        rest = f'"oid":{i},"coin":"{coin}","side":"A","px":"1.00","raw_book_diff":"remove"}}\n'.encode()
        lines.append(head + rest)
        expected[coin].append(b"{" + rest)
    blocks = (b"".join(lines[i:i + chunk]) for i in range(0, len(lines), chunk))
    assert _july2026._diffs(blocks, outs, data.DatasetError) == (dict.fromkeys(outs, 3), 0, 9)
    for coin, out in outs.items():
        assert out.getvalue() == b"".join(expected[coin])
