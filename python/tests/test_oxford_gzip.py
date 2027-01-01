import gzip

import pytest

from hyperghost import data


@pytest.mark.parametrize("split", [0, 1, 5])
def test_oxford_gzip_stream_reads_every_member(split):
    first = gzip.compress(b"first\n")
    second = gzip.compress(b"second\n")
    decoder = data._Gz()
    got = decoder.feed(first + second[:split]) + decoder.feed(second[split:])
    decoder.check_end("0.gz")
    assert got == gzip.decompress(first + second)


def test_complete_prefix_does_not_hide_a_partial_final_member():
    decoder = data._Gz()
    decoder.feed(gzip.compress(b"first\n") + gzip.compress(b"second\n")[:-1])
    with pytest.raises(data.FetchError, match="truncated"):
        decoder.check_end("0.gz")


@pytest.mark.parametrize("split", [0, 3])
def test_zero_padding_is_not_another_member(split):
    member = gzip.compress(b"first\n")
    stream = member + bytes(8) + member + bytes(8)
    cut = len(member) + split
    decoder = data._Gz()
    got = decoder.feed(stream[:cut]) + decoder.feed(stream[cut:])
    decoder.check_end("0.gz")
    assert got == gzip.decompress(stream) == b"first\n" * 2
