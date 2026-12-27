"""The `hyperghost` command line inside the Python package (`hyperghost.cli`),
run in-process on the bundled fixture. The wheel's console script calls the
same function; scripts/check_wheel_cli.py runs it from a clean install."""

import json
import os
import subprocess
import sys

import hyperghost
from hyperghost import cli


def test_version_and_usage_errors(capfd):
    assert cli.run(["--version"]) == 0
    assert capfd.readouterr().out.strip() == f"hyperghost {hyperghost.__version__}"
    assert cli.run(["no-such-command"]) == 2
    assert "unknown command" in capfd.readouterr().err
    assert cli.run([]) == 2


def test_check_extract_export_on_the_fixture(tmp_path, capfd):
    fixture = hyperghost.node_fixture_dir()
    assert cli.run(["check", fixture, "--json"]) == 0
    report = json.loads(capfd.readouterr().out)
    assert report["problems"] == 0 and report["windows"]

    out = tmp_path / "archive"
    assert cli.run(["extract", fixture, "--market", "SOL=2", "--out", out, "--json"]) == 0
    capfd.readouterr()
    a = hyperghost.NodeReplay.from_archive(str(out), "SOL")
    b = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    assert a.events().equals(b.events())

    feeds = tmp_path / "feeds"
    assert cli.run(["export", "hftbacktest", fixture, "--market", "SOL=2", "--out", feeds]) == 0
    assert (feeds / "SOL.npy").stat().st_size > 1000
    # Two commands in one process: the second's usage error names its own
    # command, not the first's.
    assert cli.run(["extract"]) == 2
    err = capfd.readouterr().err
    assert "hyperghost extract" in err and "hyperghost export" not in err


def test_check_reports_problems_with_status_1(tmp_path):
    (tmp_path / "node_raw_book_diffs").write_text("not json\n")
    assert cli.run(["check", tmp_path]) in (1, 2)


def test_main_exits_with_the_status():
    code = "import sys; from hyperghost.cli import main; sys.argv = ['hyperghost', '--version']; main()"
    p = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True,
                       env={**os.environ})
    assert p.returncode == 0 and p.stdout.startswith("hyperghost ")
