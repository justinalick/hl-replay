"""The dataset builder's private exclusion lists (scripts/build_dataset.py)."""

import importlib.util
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "build_dataset.py"
if not SCRIPT.exists():  # an installed wheel tested outside the checkout
    pytest.skip("needs the repository checkout", allow_module_level=True)
_spec = importlib.util.spec_from_file_location("build_dataset", SCRIPT)
bd = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(bd)

A = "0x" + "ab" * 20


@pytest.mark.parametrize("coin,listed", [
    ("dex:TOKEN", True),   # bare name matches the market in every dex
    ("TOKEN", True),
    ("abc:GOLD", True),    # case ignored
    ("xyz:GOLD", False),   # a dex-prefixed entry matches only that dex
    ("BTC", False),
])
def test_market_list_ignores_case_and_dex(coin, listed):
    assert bd.market_excluded(coin, {"token", "abc:gold"}) is listed


def test_address_list_is_required_and_checked(monkeypatch):
    monkeypatch.delenv(bd.EXCLUDE_ADDR_ENV, raising=False)
    with pytest.raises(SystemExit, match=bd.EXCLUDE_ADDR_ENV):
        bd.excluded_addresses()
    monkeypatch.setenv(bd.EXCLUDE_ADDR_ENV, "not-an-address")
    with pytest.raises(SystemExit, match="not 0x addresses"):
        bd.excluded_addresses()
    monkeypatch.setenv(bd.EXCLUDE_ADDR_ENV, f" {A.upper().replace('0X', '0x')} ,")
    assert bd.excluded_addresses() == {A}
    monkeypatch.setenv(bd.EXCLUDE_ADDR_ENV, "")
    assert bd.excluded_addresses() == set()


def test_a_listed_address_fails_the_build_in_any_case():
    ps = bd.Pseudonyms(frozenset({A}))
    assert ps("0x" + "11" * 20) == "0x%040x" % 1
    with pytest.raises(SystemExit, match="never published"):
        ps("0x" + "AB" * 20)
    with pytest.raises(SystemExit, match="never published"):
        bd.scrub({"user": "0x" + "aB" * 20}, ps)
