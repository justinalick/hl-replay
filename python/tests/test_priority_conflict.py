import json

import hyperghost
import pytest


def line(second, rate, tif):
    order = dict(a=5, b=True, p="100", s="1", t={"limit": {"tif": tif}})
    action = dict(type="order", orders=[order], grouping={"p": rate})
    bundle = {"signed_actions": [{"action": action}]}
    status = {"resting" if tif == "Alo" else "filled": {"oid": 7}}
    result = {"res": {"response": {"data": {"statuses": [status]}}}}
    return (
        json.dumps(
            {
                "abci_block": {
                    "time": f"2026-12-16T19:00:0{second}",
                    "signed_action_bundles": [["h", bundle]],
                },
                "resps": {"Full": [["h", [result]]]},
            }
        )
        + "\n"
    )


@pytest.mark.parametrize(
    "first, later", [("Alo", "Alo"), ("Ioc", "Ioc"), ("Alo", "Ioc"), ("Ioc", "Alo")]
)
def test_later_order_cannot_reprice_an_earlier_oid(tmp_path, first, later):
    path = tmp_path / "conflict"
    path.write_text(line(1, 10, first) * 2)
    assert hyperghost.read_replica(path, 5).info()["blocks"] == 2
    path.write_text(line(1, 10, first) + line(2, 5000, later))
    with pytest.raises(RuntimeError, match="conflicting.*7"):
        hyperghost.read_replica(path, 5)
