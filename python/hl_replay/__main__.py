"""Run installed replay reports against one recorded window."""

import argparse
import json
from importlib import import_module
from pathlib import Path
from pkgutil import iter_modules

from . import NodeReplay, OxfordReplay, fixture_paths, node_fixture_paths, reports


def main():
    commands = {
        m.name.replace("_", "-"): m.name
        for m in iter_modules(reports.__path__)
        if not m.name.startswith("_")
    }
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=sorted(commands))
    src = parser.add_mutually_exclusive_group(required=True)
    src.add_argument("--fixture", choices=["BTC", "SOL", "xyz:GOLD"])
    src.add_argument(
        "--source",
        type=Path,
        help="JSON with kind node, archive or oxford and constructor arguments",
    )
    parser.add_argument(
        "--options", default="{}", help="JSON object of report keyword arguments"
    )
    args = parser.parse_args()
    try:
        options = json.loads(args.options)
        if args.source:
            config = json.loads(args.source.read_text(encoding="utf-8"))
            kind = config.pop("kind")
            replay = {
                "node": NodeReplay,
                "oxford": OxfordReplay,
                "archive": NodeReplay.from_archive,
            }[kind](**config)
        elif args.fixture == "BTC":
            replay = OxfordReplay(*fixture_paths())
        else:
            replay = NodeReplay(**node_fixture_paths(args.fixture))
        module = import_module(
            f".reports.{commands[args.command]}", package=__package__
        )
        result = module.run(replay, **options)
        print(json.dumps(result, allow_nan=False))
        if getattr(module, "failed", lambda _: False)(result):
            raise SystemExit(1)
    except (OSError, ValueError, KeyError, RuntimeError, TypeError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
