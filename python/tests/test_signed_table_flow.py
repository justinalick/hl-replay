from decimal import localcontext

import polars as pl

from hyperghost.research import tables


class Tape:
    _coin = "X"

    def top_of_book(self):
        return pl.DataFrame({
            "block": range(4), "ts_ns": range(1, 5),
            "bid_px_0": [1] * 4, "ask_px_0": [2] * 4,
            "bid_sz_0": [1] * 4, "ask_sz_0": [1] * 4,
        })

    def book_at(self, *, time_ns):
        return pl.DataFrame({"oid": [1, 2], "sz": [0.3, 0.1]})

    def events(self):
        return pl.DataFrame({
            "ts_ns": [1, 1, 2, 2, 2, 3, 4, 4],
            "seq": range(8), "height": [1, 1, 2, 2, 2, 3, 4, 4],
            "oid": [1, 2, 1, 2, 2, 3, 3, 3],
            "side": ["ask", "bid", "ask", "bid", "bid", "ask", "ask", "ask"],
            "kind": ["fill", "remove", "remove", "add", "remove", "add", "fill", "remove"],
            "size_before": [0.3, None, None, None, None, None, 0.5, None],
            "size_after": [0.2, None, None, 0.2000000000000001, None, 0.5, 0., None],
            "remove_reason": [None, "fill", "fill", None, "fill", None, None, "fill"],
        })


def test_net_taker_size_preserves_zero_and_small_real_imbalances():
    with localcontext() as ctx:
        ctx.prec = 4
        features, _ = tables(Tape())
    # Initial orders offset. The reused bid then trades slightly more than
    # the remaining ask. A terminal remove after a full fill adds no volume.
    assert features["signed_taker_size"].to_list() == [0., -1e-16, 0., 0.5]
    assert features["signed_taker_size"].dtype == pl.Float64
