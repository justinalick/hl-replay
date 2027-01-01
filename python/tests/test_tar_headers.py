"""Only select a tar member by its complete, checksum-verified name."""

import pytest

from hyperghost import data
from test_data import tar_bytes


class Archive:
    def __init__(self, blob):
        self.blob = blob

    def read_range(self, url, first, last):
        assert last - first == 511
        return self.blob[first:last + 1]


def test_corrupted_hour_digit_cannot_relabel_another_hours_payload():
    archive = tar_bytes([("20251201/1.gz", b"first"), ("20251201/0.gz", b"second")])
    damaged = archive.replace(b"20251201/1.gz", b"20251201/0.gz", 1)
    with pytest.raises(ValueError, match="checksum"):
        data._find_tar_member(Archive(damaged), "trades", "20251201/0.gz")


def test_ustar_prefix_distinguishes_a_decoy_with_the_same_name_field():
    target = "20251201/0.gz"
    archive = tar_bytes([("d" * 99 + "/" + target, b"first"), (target, b"second")])
    assert archive.startswith(target.encode() + b"\0")
    offset, size = data._find_tar_member(Archive(archive), "trades", target)
    assert archive[offset:offset + size] == b"second"


def test_end_marker_terminates_the_header_walk():
    with pytest.raises(data.FetchError, match="not found"):
        data._find_tar_member(Archive(bytes(512)), "trades", "20251201/0.gz")
