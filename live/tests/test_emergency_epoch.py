"""A cancel sweep belongs to the epoch that initiated it."""

from contextlib import closing
from types import SimpleNamespace

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery
from hg_live.runtime import emergency
from hg_live.strategy import Intent
from hg_live.throttle import Throttle
from hg_live.watchdog import Watchdog


@pytest.mark.parametrize("restart", [True, False])
def test_emergency_never_adopts_a_new_restart_epoch(tmp_path, restart):
    path = tmp_path / "j"
    with (
        closing(Journal(path, "0x" + "1" * 40, "SOL")) as j,
        closing(Journal(path, j.account, j.market)) as peer,
        closing(Throttle(tmp_path / "ip")) as throttle,
    ):
        book, second = Ledger(j), Ledger(peer)
        client = "0x" + "2" * 32
        with j.tx() as db:
            book.reserve(db, Intent(client, 1, 10000000, 500, "mm"))
        throttle.sync(j.account, 100, 0)

        class Watch(Watchdog):
            def tick(self, *args, **kwargs):
                clients = super().tick(*args, **kwargs)
                assert clients == (client,)
                if restart:
                    Recovery(second)
                return clients

        def rehearse(*args):
            raise TimeoutError("reached signer")

        signer = SimpleNamespace(j=j, generation=1, rehearse=rehearse)
        with pytest.raises(PermissionError if restart else TimeoutError):
            emergency(book, Watch(peer), signer, throttle, 100, 200)
        assert throttle.db.execute("SELECT used FROM quota").fetchone()[0] == int(not restart)
        assert book.snapshot(j.db)["working"] == [[client, None, 1, 10000000]]
        assert j.db.execute("SELECT epoch FROM control").fetchone()[0] == 1 + restart


def test_delayed_sweep_cannot_expire_a_new_owner(tmp_path):
    path = tmp_path / "j"
    with (
        closing(Journal(path, "0x" + "1" * 40, "SOL")) as j,
        closing(Journal(path, j.account, j.market)) as peer,
    ):
        book, second = Ledger(j), Ledger(peer)

        class Watch(Watchdog):
            def tick(self, *args, **kwargs):
                owner = Recovery(second)
                snap = dict(
                    second.snapshot(peer.db),
                    account=peer.account,
                    market=peer.market,
                    complete=True,
                    executions=execution_summary([]),
                    cut=1,
                )
                assert second.reconcile(1, 100, snap, snap)
                self.scheduled(1000, 7000, 0, True)
                owner.arm_shadow(110, 1000, 100, 500)
                return super().tick(*args, **kwargs)

        # The interrupted supervisor has an invalid clock. Only a current
        # watchdog may use its own sample to fence an active writer.
        with pytest.raises(PermissionError, match="supervisor lost authority"):
            emergency(book, Watch(peer), SimpleNamespace(j=j), None, 0, 1000)
        assert tuple(peer.db.execute(
            "SELECT epoch,stopped,verified_ns FROM control,totals"
        ).fetchone()) == (2, 0, 100)
        assert Watchdog(peer).tick(0, 1000) == ()
        assert peer.db.execute("SELECT stopped FROM control").fetchone()[0] == 1
