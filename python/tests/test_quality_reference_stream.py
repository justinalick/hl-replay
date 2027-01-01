import polars as pl

from hyperghost.research import quality


class Tape:
    _coin = "X"

    def top_of_book(self):
        return pl.DataFrame({"ts_ns": [1, 4], "bid_px_0": [1, 1], "ask_px_0": [3, 3]})

    def cost(self, *args, **kwargs):
        return {"mid": "2"}


def test_reused_reference_buffer_keeps_each_clock_price_and_closure():
    def feed():
        row = {}
        for ts, px, closed in [(1, 1, False), (2, 2, True), (3, 4, False)]:
            row.update(ts_ns=ts, px=px, closed=closed)
            yield row
        row.clear()

    result = quality(Tape(), budget=1, samples=3, reference=feed())
    assert [(x["reference_state"], x["basis_bps"]) for x in result["observations"]] == [
        ("valid", 10000), ("closed", None), ("valid", -5000)
    ]
