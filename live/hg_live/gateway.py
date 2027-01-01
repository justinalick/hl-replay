"""Construct canonical exchange actions. There is deliberately no POST client."""

from dataclasses import dataclass

from .strategy import integer


def decimal(n, places):
    q, r = divmod(n, 10**places)
    return str(q) if not r else f"{q}.{r:0{places}d}".rstrip("0")


@dataclass(frozen=True)
class Instrument:
    symbol: str
    asset: int
    sz_decimals: int
    revision: int

    def __post_init__(self):
        if (
            not self.symbol
            or integer(self.sz_decimals) > 6
            or integer(self.asset) > 2**32 - 1
        ):
            raise ValueError("perp definition")
        integer(self.revision, 1)

    def _order_price(self, intent):
        if intent.kind != "order" or abs(intent.lots) * intent.price < 10_000_000:
            raise ValueError("minimum perp notional")
        p = decimal(intent.price, 6 - self.sz_decimals)
        if "." in p and len(p.replace(".", "").lstrip("0")) > 5:
            raise ValueError("price precision")
        return p

    def validate_decision(self, actions):
        """Replay gets nonempty, unique-client tuples from strategy.decide."""
        if all(a.kind == "cancel" for a in actions):
            return
        for action in actions:
            self._order_price(action)

    def order(self, intent):
        p = self._order_price(intent)
        return dict(
            a=self.asset,
            b=intent.lots > 0,
            p=p,
            s=decimal(abs(intent.lots), self.sz_decimals),
            r=False,
            t={"limit": {"tif": "Alo"}},
            c=intent.client,
        )

    def batch(self, actions, *, replace_oids=None):
        actions = tuple(actions)
        if not actions or len({a.client for a in actions}) != len(actions):
            raise ValueError("empty or duplicate batch")
        if all(a.kind == "cancel" for a in actions) and replace_oids is None:
            return dict(
                type="cancelByCloid",
                cancels=[dict(asset=self.asset, cloid=a.client) for a in actions],
                f=True,
            )
        orders = [self.order(a) for a in actions]
        if replace_oids is None:
            return dict(type="order", orders=orders, grouping="na")
        if len(set(replace_oids)) != len(orders) or len(replace_oids) != len(orders):
            raise ValueError("modify identity")
        return dict(
            type="batchModify",
            modifies=[
                dict(oid=integer(oid, 1), order=o)
                for oid, o in zip(replace_oids, orders)
            ],
        )

    def cancel(self, oids):
        if not oids or len(set(oids)) != len(oids):
            raise ValueError("cancel identity")
        return dict(
            type="cancel",
            cancels=[dict(a=self.asset, o=integer(i, 1)) for i in oids],
            f=True,
        )


def outcomes(reply, n):
    """Missing or malformed evidence never implies rejection or a fill."""
    integer(n, 1)
    try:
        if reply["status"] != "ok":
            raise ValueError
        rows = reply["response"]["data"]["statuses"]
        if not isinstance(rows, list) or len(rows) != n:
            raise ValueError
        result = []
        seen = set()
        for row in rows:
            if row == "success":
                result.append(("ack", None))
            elif isinstance(row, dict) and len(row) == 1:
                kind, data = next(iter(row.items()))
                if kind == "error" and type(data) is str and data:
                    result.append(("error", data))
                elif kind in ("resting", "filled"):
                    oid = integer(data["oid"], 1)
                    if oid in seen:
                        raise ValueError
                    seen.add(oid)
                    result.append((kind, oid))
                else:
                    raise ValueError
            else:
                raise ValueError
        return tuple(result)
    except (KeyError, TypeError, ValueError):
        return (("unknown", None),) * n


def submit(*args, **kwargs):
    raise PermissionError("exchange writes disabled in this build")
