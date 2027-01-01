from datetime import datetime, timezone
from fractions import Fraction

import pytest
from hyperghost.basis import Book

now = datetime(2026, 3, 9, tzinfo=timezone.utc)  # noqa: UP017
book = Book(((100, 1),), ((101, 1),), now, 1, "USD", (), per_contract=1)


@pytest.mark.parametrize("contracts", [-1, True, Fraction(1, 2)])
def test_proceeds_reject_invalid_contract_counts(contracts):
    with pytest.raises(ValueError, match="contracts"):
        book.proceeds(True, contracts, 1)


def test_proceeds_keep_zero_and_depth_boundaries():
    assert book.proceeds(True, 0, 1) == (0, 0)
    assert book.proceeds(True, 1, 1) == (-102, 1)
    assert book.proceeds(False, 1, 1) == (99, 1)
    with pytest.raises(ValueError, match="insufficient displayed depth"):
        book.proceeds(False, 2, 1)
