import argparse
import json
import sqlite3
from contextlib import closing

from . import feed, store


def main():
    p = argparse.ArgumentParser(prog="hl-market")
    commands = p.add_subparsers(dest="command", required=True)
    from . import l4, observatory, replay, scanner, web

    scanner.register(commands)
    observatory.register(commands)
    l4.register(commands)
    web.register(commands)
    replay.register(commands)
    for name in ("record", "snapshot", "status", "export"):
        sub = commands.add_parser(name)
        sub.add_argument("db")
        if name == "record":
            group = sub.add_mutually_exclusive_group(required=True)
            group.add_argument("--coins")
            group.add_argument("--dex")
            group.add_argument("--all", action="store_true")
            sub.add_argument("--lite", action="store_true")
            sub.add_argument("--retention-days", type=int)
        elif name == "snapshot":
            sub.add_argument("--coins", required=True)
        elif name == "export":
            sub.add_argument("out")
    try:
        args = p.parse_args()
        if hasattr(args, "run"):
            return args.run(args)
        with closing(
            store.open_db(args.db, args.command in ("record", "snapshot"))
        ) as db:
            if (
                args.command in ("record", "snapshot")
                and db.execute("SELECT 1 FROM metadata WHERE key='source'").fetchone()
            ):
                raise ValueError("choose a separate tape for public data")
            if args.command == "record":
                feed.capture(
                    db,
                    feed.markets(args.coins, args.dex, args.all),
                    lite=args.lite,
                    retention=args.retention_days,
                )
            elif args.command == "snapshot":
                feed.snapshot(db, feed.markets(args.coins))
            elif args.command == "status":
                print(json.dumps(store.status(db), indent=2))
            else:
                print(store.export(db, args.out))
    except KeyboardInterrupt:
        return
    except (RuntimeError, ValueError, OSError, sqlite3.Error) as exc:
        p.error(str(exc))


if __name__ == "__main__":
    main()
