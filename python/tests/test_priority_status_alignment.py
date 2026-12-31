import json

import hyperghost
import pytest


@pytest.mark.parametrize("tif, kind", [("Alo", "resting"), ("Ioc", "filled")])
@pytest.mark.parametrize("count", [1, 3])
def test_partial_batch_cannot_assign_a_status_to_the_wrong_asset(
    tmp_path, tif, kind, count
):
    orders = [
        dict(a=a, b=True, p="100", s="1", t={"limit": {"tif": tif}}) for a in (5, 0)
    ]
    action = dict(type="order", orders=orders, grouping={"p": 100})
    bundle = {"signed_actions": [{"action": action}]}
    statuses = [{kind: {"oid": i}} for i in range(1, count + 1)]
    result = {"res": {"response": {"data": {"statuses": statuses}}}}
    path = tmp_path / "batch"
    path.write_text(
        json.dumps(
            {
                "abci_block": {
                    "time": "2026-12-16T19:00:00",
                    "signed_action_bundles": [["h", bundle]],
                },
                "resps": {"Full": [["h", [result]]]},
            }
        )
    )
    with pytest.raises(RuntimeError, match="statuses"):
        hyperghost.read_replica(path, 5)
