"""Retain the exact maker execution from the change stored at its close."""

from decimal import Inexact, localcontext

import pytest

from hl_market import l4, store


class Frame:
    def __init__(self, row):
        self.row = row

    def iter_rows(self, named):
        yield self.row


class Replay:
    report = {}

    def event_chunks(self):
        yield Frame(dict(
            kind="fill", side="ask", oid=5, seq=42, height=7, ts_ns=1_000_000,
            px=100, size_before=12.34, size_after=0.01,
        ))

    def blocks(self, depth, chunk_blocks):
        yield Frame(dict(
            block=0, ts_ns=1_000_000, resting=2, n_lead=0, n_maker=1,
            n_cancel=0, n_taker=0, bid_px_0=99, ask_px_0=100,
            bid_sz_0=1, ask_sz_0=0.01,
        ))


@pytest.mark.parametrize("precision,trap", [(3, True), (3, False), (28, False)])
def test_stored_trade_matches_stored_maker_change(tmp_path, precision, trap):
    with l4.destination(tmp_path / "tape", "node") as db:
        with localcontext() as ctx:
            ctx.prec = precision
            ctx.traps[Inexact] = trap
            assert l4.archive(db, Replay(), "SOL", "node", 1) == 1
            assert ctx.prec == precision
        trade, close = store.read(db)
        change, = l4.unpack(db, close["seq"])
        assert (change["size_before"], change["size_after"]) == (12.34, 0.01)
        assert trade["data"]["sz"] == "12.33"
