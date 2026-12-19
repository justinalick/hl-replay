"""Local-only entry points. All monetary arithmetic lives in Rust."""

from __future__ import annotations

import json


from . import _hl_replay as native


def request(
    side, *, size=None, quote_budget=None, limit=None, limit_bps=None, fee_bps=0
):
    amounts = {"size": size, "quote_budget": quote_budget, "limit": limit}
    return json.dumps(
        dict(
            side=side,
            limit_bps=limit_bps,
            fee_bps=fee_bps,
            **{k: str(x) for k, x in amounts.items() if x is not None},
        ),
        allow_nan=False,
    )


def cost(side: str, *, book=None, demo=False, **kwargs) -> dict:
    """Walk a depth dict with decimal strings, or explicitly select the synthetic demo."""
    if (book is None) != bool(demo):
        raise ValueError("give a book or demo=True")
    data = None if demo else json.dumps(book, allow_nan=False)
    return json.loads(native.cost_json(data, request(side, **kwargs)))
