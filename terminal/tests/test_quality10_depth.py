"""A shared endpoint should only need one price map per side."""

from hl_market.quality import Market


def test_same_endpoint_for_multiple_samples():
    market = Market("liquidity", (10, 20, 30), 500, 0, 200, mark_policy="next")
    for seq in range(40):
        market.step(dict(seq=seq, kind="book", recv=0,
                         data=dict(bids=[[99, 2]], asks=[[101, 4]])), "recv")
    scans = []

    class Levels(list):
        def __iter__(self):
            scans.append(1)
            return super().__iter__()

    book = {"bids": Levels([[99, 1]]), "asks": Levels([[101, 3]])}
    market.quote = (50_000_000, 100, book, 40)
    market.release(50_000_000, True)
    for row in market.results():
        assert row["matured"] == 40
        assert row["bids_overlap"] == 0.5
        assert row["asks_overlap"] == 0.75
    assert len(scans) == 2
