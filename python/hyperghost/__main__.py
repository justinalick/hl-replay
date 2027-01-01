"""Local Python research CLI. Use hyperghost for standalone Rust reports."""

import argparse
import json
import math
from pathlib import Path

from . import NodeReplay, OxfordReplay, fixture_paths, node_fixture_paths, read_replica
from .execution import review
from .policies import compare, paired
from .research import explain_order, quality, survival, tables
from .selection import audit, score_hour
from .shadow import parity


def _object(text, flag):
    def fields(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f"{flag} contains a duplicate key {key!r}")
            result[key] = value
        return result

    def finite(token):
        value = float(token)
        if not math.isfinite(value):
            raise ValueError(f"{flag} contains a non-finite number")
        return value

    obj = json.loads(
        text, object_pairs_hook=fields, parse_constant=finite, parse_float=finite
    )
    if not isinstance(obj, dict):
        raise ValueError(f"{flag} must be a JSON object")
    return obj


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "command",
        choices=[
            "audit",
            "review",
            "score-hour",
            "survival",
            "explain-order",
            "tables",
            "quality",
            "compare",
            "paired",
            "priority",
            "parity",
        ],
    )
    src = p.add_mutually_exclusive_group(required=True)
    src.add_argument("--fixture", choices=["BTC", "SOL", "xyz:GOLD"])
    src.add_argument(
        "--source",
        type=Path,
        help="JSON with node or oxford constructor keyword arguments",
    )
    src.add_argument("--extracts", type=Path, help="Oxford directory for score-hour")
    p.add_argument(
        "--options", default="{}", help="JSON object of Python keyword arguments"
    )
    args = p.parse_args()
    try:
        kw = _object(args.options, "--options")
        if args.command == "score-hour":
            if not args.extracts:
                p.error("use --extracts and a label option")
            out = score_hour(args.extracts, **kw)
        else:
            if args.source:
                config = _object(args.source.read_text(encoding="utf-8"), "--source")
                kind = config.pop("kind")
                replay = {
                    "node": NodeReplay,
                    "oxford": OxfordReplay,
                    "archive": NodeReplay.from_archive,
                }[kind](**config)
            elif args.fixture:
                replay = (
                    OxfordReplay(*fixture_paths())
                    if args.fixture == "BTC"
                    else NodeReplay(**node_fixture_paths(args.fixture))
                )
            else:
                p.error("choose --source or --fixture")
            if args.command == "review":
                out = review(replay=replay, **kw)
            elif args.command == "tables":
                if not kw.get("output"):
                    p.error("supply an output directory")
                f, l = tables(replay, **kw)
                out = {
                    "features": len(f),
                    "labels": len(l),
                    "marked": l["future_mid"].count(),
                }
            else:
                if args.command == "priority":
                    if not kw.get("priority_bps"):
                        p.error("supply priority_bps")
                    kw["rates"] = read_replica(kw.pop("replica"), kw.pop("asset"))
                out = {
                    "compare": compare,
                    "paired": paired,
                    "priority": compare,
                    "quality": quality,
                    "audit": audit,
                    "survival": survival,
                    "explain-order": explain_order,
                    "parity": parity,
                }[args.command](replay, **kw)
        print(json.dumps(out, allow_nan=False))
        if out.get("reproduces") is False or (
            args.command == "parity" and out["state"] != "books_and_fills_match"
        ):
            raise SystemExit(1)
    except (ValueError, KeyError, TypeError, OSError, RuntimeError) as e:
        p.error(str(e))


if __name__ == "__main__":
    main()
