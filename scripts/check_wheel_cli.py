"""Run the wheel's `hyperghost` command as a stranger would (ROADMAP, public
good, feature 1): from a clean environment with no Rust and no checkout,
on the data the wheel bundles.

    python -I scripts/check_wheel_cli.py <python of the clean environment>

Runs `--version`, `check`, `extract`, `export hftbacktest` and `fill-test` on the
bundled SOL node fixture, checks their exit status and output, and replays
the extracted archive. Exits nonzero with the failing command on error.
Works on Linux, macOS and Windows.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path


def fail(msg: str) -> None:
    print(f"FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def main() -> None:
    if len(sys.argv) != 2:
        fail("usage: check_wheel_cli.py <python>")
    python = Path(sys.argv[1])
    scripts = python.parent
    exe = scripts / ("hyperghost.exe" if os.name == "nt" else "hyperghost")
    if not exe.exists():
        fail(f"{exe} not installed by the wheel")
    # Run from an empty directory, so nothing from a checkout is in reach.
    work = Path(tempfile.mkdtemp(prefix="hyperghost-wheel-cli-"))
    env = {k: v for k, v in os.environ.items() if k not in ("PYTHONPATH", "PYTHONHOME")}

    def run(*args: str, expect: int = 0) -> str:
        p = subprocess.run([str(exe), *args], cwd=work, env=env, capture_output=True, text=True)
        print(f"$ hyperghost {' '.join(args)}  -> {p.returncode}")
        if p.returncode != expect:
            fail(f"hyperghost {' '.join(args)} exited {p.returncode}, expected {expect}\n"
                 f"stdout:\n{p.stdout[-2000:]}\nstderr:\n{p.stderr[-2000:]}")
        return p.stdout

    def py(code: str) -> str:
        p = subprocess.run([str(python), "-I", "-c", code], cwd=work, env=env,
                           capture_output=True, text=True)
        if p.returncode != 0:
            fail(f"python -c failed:\n{code}\n{p.stderr[-2000:]}")
        return p.stdout.strip()

    version = py("import hyperghost; print(hyperghost.__version__)")
    out = run("--version")
    if out.strip() != f"hyperghost {version}":
        fail(f"--version printed {out.strip()!r}, the package is {version}")

    fixture = py("import hyperghost; print(hyperghost.node_fixture_dir())")

    report = json.loads(run("check", fixture, "--json"))
    if report.get("problems") != 0 or not report.get("windows"):
        fail(f"check found problems or no window: {json.dumps(report)[:500]}")

    archive = work / "archive"
    manifest = json.loads(run("extract", fixture, "--market", "SOL=2", "--out", str(archive), "--json"))
    if not (archive / "hyperghost-archive.json").exists():
        fail(f"extract wrote no manifest: {json.dumps(manifest)[:500]}")
    # The archive replays, verified, to the same events as the bundled files.
    same = py(
        "import hyperghost\n"
        f"a = hyperghost.NodeReplay.from_archive({str(archive)!r}, 'SOL')\n"
        "b = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())\n"
        "print(len(a.events()) > 0 and a.events().equals(b.events()))"
    )
    if same != "True":
        fail("the extracted archive does not replay like the bundled fixture")

    feeds = work / "feeds"
    run("export", "hftbacktest", fixture, "--market", "SOL=2", "--out", str(feeds), "--json")
    npy = feeds / "SOL.npy"
    if not npy.exists() or npy.stat().st_size < 1000:
        fail(f"export wrote no feed: {sorted(p.name for p in feeds.iterdir()) if feeds.exists() else []}")

    test = work / "fill-test"
    run("fill-test", "make", fixture, "SOL", "2", str(test))
    (work / "fills.jsonl").write_text(run("fill-test", "run", str(test)), encoding="utf-8")
    score = json.loads(run("fill-test", "score", str(test), str(work / "fills.jsonl")))
    if not 0 < score["filled"]["found"] <= score["filled"]["orders"]:
        fail(f"fill-test scored nothing: {score}")

    run("check", str(work / "no-such-dir"), expect=2)
    run("no-such-command", expect=2)
    print("ok: the wheel's hyperghost command ran check, extract, export and fill-test")


if __name__ == "__main__":
    main()
