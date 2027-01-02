"""Bad records for one market must not blacklist a healthy sibling."""

import pytest
from test_july_missing_coin import START, server  # noqa: F401

import hyperghost
from hyperghost import _july2026, data


@pytest.mark.parametrize("kind,reason", [("trade", "one side"), ("diff", "layout"), ("gap", "no blocks")])
def test_only_chain_failures_propagate_to_other_markets(server, tmp_path, monkeypatch, kind, reason):  # noqa: F811
    original = _july2026._Xz.__iter__

    def edited(member):
        raw = b"".join(original(member))
        if member.name.endswith("/0.jsonl.xz") and kind == "trade":
            raw = b'{"time":"2026-07-19T00:00:00","coin":"ETH","side_info":[{}],"tid":12}\n'
        if member.name.endswith("/ex0.jsonl.xz"):
            if kind == "diff":
                bad = raw.splitlines(keepends=True)[0].replace(b"BTC", b"ETH").replace(b"0x01", b"invalid")
                raw = bad + raw
            if kind == "gap":
                raw = raw.replace(b'"block_number":2', b'"block_number":200')
        yield raw

    monkeypatch.setattr(_july2026._Xz, "__iter__", edited)
    with pytest.raises(data.DatasetError, match=reason):
        data.fetch_july_2026("ETH", START, dest=tmp_path / "eth", base_url=server.base)
    dest = tmp_path / "batch"

    def fetch():
        return data.fetch_july_2026_hours(["ETH", "BTC"], START, 1, dest=dest, base_url=server.base)

    before = len(server.requests)
    got = fetch()
    assert [r["coin"] for r in got["left_out"]] == (["BTC", "ETH"] if kind == "gap" else ["ETH"])
    assert all(reason in r["reason"] for r in got["left_out"])
    if kind != "gap":
        [hour] = _july2026.local_hours("BTC", START, 1, dest)
        assert hyperghost.OxfordReplay(*hour["paths"], coin="BTC").report["events"] == 2
    assert fetch() == {**got, "fetched": 0}
    assert len(server.requests) == before + 4
