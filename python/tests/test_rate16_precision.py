from decimal import Decimal, Inexact, localcontext

import pytest

import hyperghost as hg


@pytest.mark.parametrize("precision", [3, 28])
def test_priority_units_do_not_depend_on_the_callers_context(precision):
    with localcontext() as ctx:
        ctx.prec = precision
        ctx.traps[Inexact] = True
        for text, units in (("1.2345", 12345), ("0.00015", 2), ("0.00025", 2),
                            ("1844674407370955.1615", 2**64 - 1)):
            assert hg._rate_units("bps", Decimal(text)) == units
        for text in ("NaN", "Infinity", "1844674407370955.1616", "-1"):
            with pytest.raises(ValueError, match="bps"):
                hg._rate_units("bps", Decimal(text))
        assert ctx.prec == precision
