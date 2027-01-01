from datetime import datetime, timezone
from decimal import Decimal
from fractions import Fraction

import pytest
from hyperghost.basis import Book

now = datetime(2026, 3, 9, tzinfo=timezone.utc)  # noqa: UP017
book = Book(((100, 1),), ((101, 1),), now, 1, "EUR", (), per_contract="0.15")


@pytest.mark.parametrize("fx", [Decimal("1.05"), 1.05, "1.05", Fraction(21, 20)])
def test_proceeds_convert_gross_and_fees_exactly(fx):
    assert book.proceeds(True, 1, fx) == (Fraction("-106.2075"), Fraction("0.1575"))
    assert book.proceeds(False, 1, fx) == (Fraction("104.8425"), Fraction("0.1575"))


@pytest.mark.parametrize("fx", [0, -1])
def test_nonpositive_fx_cannot_erase_or_reverse_proceeds(fx):
    with pytest.raises(ValueError):
        book.proceeds(True, 1, fx)
