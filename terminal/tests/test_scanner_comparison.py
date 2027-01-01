"""Only round scanner values when building public responses."""

import json

from hl_market.scanner import Scanner


def test_threshold_and_metric_compare_in_decimal():
    s = Scanner([{"name": "large", "all": [["trade_usd", ">=", 0.1]]}])
    def trade(t, size):
        return s.step(dict(kind="trade", coin="X", recv=t, seq=t,
                           data=dict(side="B", px="1", sz=size)))

    assert trade(1, "0.0999999999999999999") == []
    alert, = trade(2, "0.1")
    assert json.loads(json.dumps(alert))["values"]["trade_usd"] == 0.1
