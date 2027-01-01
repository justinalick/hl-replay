"""The durable journal and the projection must consume the same evidence."""

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery


def test_nested_input_changes_during_write_cannot_change_projection(tmp_path):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    try:
        b = Ledger(j)
        event = dict(kind="ledger", tx="tx", delta=dict(type="deposit", usdc="1"))

        def mutate(sql):
            if "INSERT INTO events" in sql and "'evidence'" in sql:
                event["delta"]["usdc"] = "3"

        j.db.set_trace_callback(mutate)
        assert b.ingest(event)
        j.db.set_trace_callback(None)
        assert event["delta"]["usdc"] == "3"
        assert b.snapshot(j.db)["cash"] == 100_000_000
        Recovery(b)
    finally:
        j.close()
