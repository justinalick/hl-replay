from .. import read_replica
from ..policies import compare


def run(replay, *, replica, asset, priority_bps, **options):
    if not priority_bps:
        raise ValueError("supply priority_bps")
    return compare(
        replay, rates=read_replica(replica, asset), priority_bps=priority_bps, **options
    )


__all__ = ["run"]
