"""A negative weight consumes the opposite touch, including its capacity."""
from fractions import Fraction
from random import Random

from hyperghost.synthetic import Definition, Quote, replay


def test_signed_fractional_capacity_and_timestamped_rebalance():
    rng = Random(9173)
    quotes = [Quote(i, str(i % 7), 99 + i, 101 + i, rng.randrange(100), rng.randrange(100))
              for i in range(14)]
    legs = tuple((str(i), Fraction((-1)**i * (i + 1), i + 2)) for i in range(7))
    rows = [*quotes[:7], Definition(6, 6, legs), *quotes[7:], Definition(13, 15, (("1", -2),))]
    snapshots = list(replay(rows, max_age_ns=6))
    for basket in snapshots[:-1]:
        books = {q.market: q for q in quotes if q.received <= basket.ts_ns}
        for side in ("bid", "ask"):
            price = 0
            capacities = []
            for market, w in legs:
                book = books[market]
                use_ask = (w > 0) == (side == "ask")
                price += w * (book.ask if use_ask else book.bid)
                capacities.append((book.ask_size if use_ask else book.bid_size) // abs(w))
            assert getattr(basket, side) == price
            assert getattr(basket, side + "_capacity") == min(capacities)
    assert snapshots[-1].missing == ("1",)
