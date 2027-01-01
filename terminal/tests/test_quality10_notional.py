"""Each report operation shares its dollar value across groups."""

from decimal import Decimal

from hl_market.markouts import Print, Stats


def test_compute_notional_once_per_status_and_horizon():
    products = []

    class Price(Decimal):
        def __mul__(self, size):
            products.append(size)
            return super().__mul__(size)

    fill = Print(1, 1, "bid", Price("5.00"), Decimal("200"), None, "unknown_vol", 0)
    for _ in range(4):
        stats = Stats(0, 1000, 0)
        stats.record(fill, "total")
        stats.mature(fill, Decimal("5.01"), 100)
        row = stats.report()
        assert row["weighted_net_bps"] == 20
        group = row["coverage_by_group"]["1k_to_10k"]
        assert group["usd"] == group["matured_usd"] == 1000
    assert products == [Decimal(200)] * 8
