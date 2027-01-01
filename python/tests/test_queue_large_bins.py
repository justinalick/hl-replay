from hyperghost import metrics


def test_more_bins_than_orders_cannot_wrap_the_queue_ranks():
    # A request for more groups than observations can only separate
    # distinct values. A repeated zero must stay together.
    ahead = [3.0, 0.0, 1.0, 0.0, 2.0]
    filled = [False, True, False, False, True]
    ordinary = metrics._queue_bins(ahead, filled, len(ahead))
    assert ordinary.select("bin", "orders", "filled").rows() == [
        (0, 2, 1), (1, 1, 0), (2, 1, 1), (3, 1, 0)
    ]
    for bins in (2**62, 10**50):
        assert metrics._queue_bins(ahead, filled, bins).equals(ordinary)
