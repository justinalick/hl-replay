"""A read-only private recorder and local journal verifier."""

import argparse
import asyncio

from .feed import capture
from .gateway import Instrument
from .journal import Journal, encode
from .ledger import Ledger
from .recovery import Recovery
from .status import reader, status


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("command", choices=["verify", "status", "record"])
    p.add_argument("path")
    p.add_argument("--account", required=True)
    p.add_argument("--market", required=True)
    p.add_argument("--network", choices=["testnet", "mainnet"], default="testnet")
    p.add_argument("--asset", type=int)
    p.add_argument("--decimals", type=int)
    p.add_argument("--revision", type=int)
    args = p.parse_args()
    if args.command in ("status", "verify"):
        with reader(args.path, args.account, args.market) as db:
            if args.command == "verify":
                print("Verified journal events", Journal.verify(db)[0])
            else:
                print(encode(status(db)))
        return
    j = Journal(args.path, args.account, args.market)
    try:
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
