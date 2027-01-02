"""Snapshot order identifiers keep one dtype throughout a verified replay."""

import polars as pl
import pytest

from test_chunk_widths import recording


@pytest.mark.parametrize("first", [2**63 - 1, 2**64 - 1])
def test_snapshot_ids_match_event_width_even_when_empty(tmp_path, first):
    times = [f"2026-01-01T00:00:0{i}.0" for i in range(4)]
    tape = recording(tmp_path, first, times, jump=True)
    frames = [tape.book_at(block=i) for i in range(5)]
    assert pl.concat(frames)["oid"].to_list() == [first, 2, first, 2]
    assert all(frame["oid"].dtype == tape.events()["oid"].dtype for frame in frames)
    assert next(tape.event_chunks(1))["oid"].dtype == frames[0]["oid"].dtype
