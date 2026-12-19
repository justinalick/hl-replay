import json
from pathlib import Path

import pytest


def test_matching_independent():
    path = Path(__file__).resolve().parents[2] / "src/public_data/matching-v1.json"
    cases = json.loads(path.read_text())["cases"]

    def check(v):
        crosses = v["px"] >= 101
        alo = v["tif"] == "Alo"
        status = (
            "Rejected"
            if crosses and alo
            else "Expired"
            if v["tif"] == "Ioc"
            else "Resting"
        )
        rate = v["rate"] if alo and not crosses else 0
        ahead = (
            None
            if status != "Resting"
            else 0
            if crosses or (rate and v["age_ns"] < 400000000)
            else 5
        )
        assert (v["status"], v["filled"], v["ahead"], v["fee"]) == (
            status,
            int(crosses and not alo),
            ahead,
            200 * rate,
        )

    for case in cases:
        check(case)
    with pytest.raises(AssertionError):
        check(dict(cases[0], ahead=0))
