"""Check the Python docs as a stranger would see them (rules 16 and 18 of ROADMAP.md).

    python3 -I scripts/check_python_docs.py names
        Fails if a Python name used in docs/usage.md is missing from
        python/README.md, the page PyPI shows.

    python3 -I scripts/check_python_docs.py run PYTHON
        Runs, with interpreter PYTHON from a temporary directory outside the
        checkout, the Python blocks of README.md, docs/usage.md, docs/data.md,
        docs/limits.md and python/README.md, and each Python block of
        docs/execution-tools.md and docs/outside-prices.md on its own unless an HTML comment starting
        "<!-- not run:" precedes it. README.md's "Try it" block must print
        exactly the text block that follows it. PYTHON must have hyperghost
        installed from a wheel, not from this checkout.

Only blocks fenced as ```python run. An example that needs the network (a
download from Zenodo, say) is fenced as ```py instead: shown with the same
highlighting, never run here.
"""

from __future__ import annotations

import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FENCE = re.compile(r"^```(\w*)\n(.*?)^```", re.M | re.S)
# A block that cannot run on its own says why, just above its fence.
NOT_RUN = re.compile(r"<!-- not run: [^>]+-->\s*\Z")
# Pages whose Python blocks are independent examples, each run separately.
SEPARATE = ("docs/execution-tools.md", "docs/outside-prices.md")
# Names reached through the module, a replay, a simulation or a context.
NAME = re.compile(r"\b(?:hyperghost|r|sim|ctx)\.([A-Za-z_]\w*)")


def blocks(path: Path) -> list[tuple[str, str]]:
    return [(m.group(1), m.group(2)) for m in FENCE.finditer(path.read_text(encoding="utf-8"))]


def separate_blocks(path: Path) -> list[str]:
    text = path.read_text(encoding="utf-8")
    return [
        m.group(2)
        for m in FENCE.finditer(text)
        if m.group(1) == "python" and not NOT_RUN.search(text[: m.start()])
    ]


def names() -> int:
    used = set()
    for lang, code in blocks(ROOT / "docs/usage.md"):
        if lang == "python":
            used |= set(NAME.findall(code))
    pypi = (ROOT / "python/README.md").read_text(encoding="utf-8")
    missing = sorted(n for n in used if not re.search(rf"\b{re.escape(n)}\b", pypi))
    if missing:
        print("python/README.md lacks names used in docs/usage.md:", ", ".join(missing))
        return 1
    print(f"python/README.md shows all {len(used)} Python names used in docs/usage.md")
    return 0


def run_code(python: str, code: str, where: str) -> str:
    with tempfile.TemporaryDirectory() as tmp:
        script = Path(tmp) / "example.py"
        script.write_text(code, encoding="utf-8")
        p = subprocess.run([python, "-I", str(script)], cwd=tmp, capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit(f"{where} failed:\n{p.stderr}")
    return p.stdout


def run(python: str) -> int:
    probe = subprocess.run(
        [python, "-I", "-c", "import hyperghost; print(hyperghost.__file__)"],
        capture_output=True, text=True, cwd=tempfile.gettempdir(), check=True,
    ).stdout.strip()
    if Path(probe).resolve().is_relative_to(ROOT):
        raise SystemExit(f"hyperghost imports from the checkout ({probe}); install the wheel")

    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    if len(readme.split()) >= 800:
        raise SystemExit("Keep README.md below 800 words")
    m = re.search(r"^## Try it\n.*?^```python\n(.*?)^```\n\s*^```text\n(.*?)^```", readme, re.M | re.S)
    if not m:
        raise SystemExit("README.md: no python block followed by a text block under 'Try it'")
    got = run_code(python, m.group(1), "README.md 'Try it'")
    want = m.group(2)
    if [l.rstrip() for l in got.splitlines()] != [l.rstrip() for l in want.splitlines()]:
        print("README.md 'Try it' output changed.\n--- README\n" + want + "--- run\n" + got)
        return 1
    print("README.md 'Try it': output matches")

    for doc in ("docs/usage.md", "docs/data.md", "docs/limits.md", "python/README.md"):
        code = "\n".join(c for lang, c in blocks(ROOT / doc) if lang == "python")
        run_code(python, code, doc)
        print(f"{doc}: every Python block runs")
    for doc in SEPARATE:
        codes = separate_blocks(ROOT / doc)
        if not codes:
            raise SystemExit(f"{doc}: no runnable Python block")
        for i, code in enumerate(codes, 1):
            run_code(python, code, f"{doc} Python block {i}")
        print(f"{doc}: {len(codes)} Python blocks run")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["names"]:
        sys.exit(names())
    if len(sys.argv) == 3 and sys.argv[1] == "run":
        sys.exit(run(sys.argv[2]))
    sys.exit(__doc__)
