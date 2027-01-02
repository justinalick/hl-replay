"""The ``hyperghost`` command line, from the wheel: no Rust needed.

``pip install hyperghost`` installs a ``hyperghost`` command that runs the
same code as ``cargo install hyperghost --features tools``: ``check``,
``extract``, ``export hftbacktest``, ``own-orders``, ``live``,
``priority-fees`` and the execution tools. ``serve`` needs the cargo build
with ``--features server``. Run ``hyperghost --help`` for every command.

From Python, ``main(["check", path])`` returns the exit status instead of
exiting.
"""

from __future__ import annotations

import os
import signal
import sys
from collections.abc import Sequence

from ._hyperghost import _cli

__all__ = ["main", "run"]


def run(args: Sequence[str]) -> int:
    """Run the command line on ``args`` (no program name); return its exit
    status: 0 on success, 1 when ``check`` found problems, 2 on a usage, I/O
    or verification error. Output goes straight to this process's stdout
    and stderr, not through ``sys.stdout``."""
    args = [os.fsdecode(a) for a in args]
    sys.stdout.flush()
    sys.stderr.flush()
    try:
        for arg in args:
            arg.encode("utf-8")
    except UnicodeEncodeError:
        # POSIX argv can contain undecodable bytes, which the native
        # command's UTF-8 strings cannot represent.
        print("error: command arguments must be valid UTF-8", file=sys.stderr)
        return 2
    return _cli(args)


def main(argv: Sequence[str] | None = None) -> int:
    """Entry point of the ``hyperghost`` console script. With no ``argv``,
    reads ``sys.argv[1:]`` and exits with the command's status."""
    if argv is not None:
        return run(argv)
    # Behave like the native binary: Ctrl-C stops it (Python's handler would
    # wait for the Rust code to return, which `live` never does), and a
    # closed pipe (`| head`) ends it quietly.
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    if hasattr(signal, "SIGPIPE"):
        signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    sys.exit(run(sys.argv[1:]))


if __name__ == "__main__":  # python -m hyperghost.cli, where the hyperghost script is not on PATH
    main()
