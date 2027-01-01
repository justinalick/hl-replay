"""Repeated sweeps can share the work, never the returned dictionaries."""
from hyperghost import Delays


def test_describe_reuses_log_digest_without_sharing_output(monkeypatch):
    d = Delays([(10, "cancel", 1), (20, "cancel", 3)], alo=2, taker=2)
    control = Delays.from_dict(d.to_dict()).describe()
    first = d.describe()
    assert first == control
    first["cancel"].clear()
    first["alo"]["constant"] = 99
    first["sha256"] = "changed"
    monkeypatch.setattr(d, "to_dict", lambda: 1 / 0)
    assert d.describe() == control
