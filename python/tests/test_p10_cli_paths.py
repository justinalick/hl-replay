"""Console arguments decoded with surrogateescape must still give a CLI status."""

import os
import subprocess
import sys

import pytest

from hyperghost import cli, node_fixture_dir


@pytest.mark.skipif(os.name != "posix", reason="POSIX byte argv")
def test_bad_bytes_in_console_arguments():
    result = subprocess.run(
        [sys.executable, "-m", "hyperghost.cli", "check", b"bad-\xff"],
        env={**os.environ, "PYTHONUTF8": "1"},
        capture_output=True,
    )
    assert result.returncode == 2
    assert result.stdout == b""
    assert b"UTF-8" in result.stderr and b"Traceback" not in result.stderr


def test_byte_pathlike_in_process(capfd):
    class Fixture:
        def __fspath__(self):
            return os.fsencode(node_fixture_dir())

    assert cli.run(["check", Fixture(), "--json"]) == 0
    assert '"problems": 0' in capfd.readouterr().out


def test_nonargument_encoding_error(monkeypatch):
    def failed_output(args):
        raise UnicodeEncodeError("ascii", "é", 0, 1, "output")

    monkeypatch.setattr(cli, "_cli", failed_output)
    with pytest.raises(UnicodeEncodeError):
        cli.run(["check"])
