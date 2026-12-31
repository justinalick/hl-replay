"""A read-only private recorder and local journal verifier."""

import argparse
import asyncio

from .feed import capture
from .gateway import Instrument
from .journal import Journal
from .ledger import Ledger
from .recovery import Recovery


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("command", choices=["verify", "record"])
    p.add_argument("path")
    p.add_argument("--account", required=True)
    p.add_argument("--market", required=True)
    p.add_argument("--network", choices=["testnet", "mainnet"], default="testnet")
    p.add_argument("--asset", type=int)
    p.add_argument("--decimals", type=int)
    p.add_argument("--revision", type=int)
    args = p.parse_args()
    from pathlib import Path

    if args.command == "verify" and not Path(args.path).is_file():
        p.error("missing journal")
    j = Journal(args.path, args.account, args.market)
    try:
        if args.command == "verify":
            with j.tx() as db:
                print("Verified journal events", j.verify(db)[0])
            return
        instrument = Instrument(args.market, args.asset, args.decimals, args.revision)
        b = Ledger(j)
        Recovery(b)

        def record(kind, event):
            # Raw recorder has no trusted opening history. Keep private
            # observations apart from a reconstructed OMS until reconciled.
            j.append(kind, event)

        asyncio.run(
            capture(args.account, instrument, record, j.stop, network=args.network)
        )
    finally:
        j.close()


if __name__ == "__main__":
    main()
