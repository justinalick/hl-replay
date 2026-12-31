"""Draw the module charts of docs/architecture.md from the code.

    python3 -I scripts/make_architecture.py          # rewrite the charts
    python3 -I scripts/make_architecture.py --check  # fail if the page is out of date
    python3 -I scripts/make_architecture.py --edges  # print every direct import

The Rust and Python charts are generated. The data-flow chart is drawn by hand:
this script only checks that every file it names exists and that every Rust
module and top-level Python project is named in it or listed below the
chart. Standard library only.

Rust: every `crate::`, `hyperghost::` and (in a file of the crate root)
`super::` path outside tests and comments counts as an import, whether in a
`use`, in the middle of an expression or in a serde attribute. Python: every
import statement; one inside a function or under `if TYPE_CHECKING` is drawn
dashed.
"""

import ast
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PAGE = ROOT / "docs/architecture.md"

# --- Rust -----------------------------------------------------------------

# Comments, strings and character literals, so that braces and paths inside
# them do not count. A lifetime ('a) is not a character literal.
_NOISE = re.compile(
    r'r(#+)".*?"\1|r"[^"]*"|"(?:\\.|[^"\\])*"'
    r"|'(?:\\[^']+|[^'\\])'|//[^\n]*|/\*.*?\*/",
    re.S,
)
# serde names a function in a string: `deserialize_with = "crate::a::b"`.
_SERDE = re.compile(r'(?<=with )= "((?:crate|super)(?:::\w+)+)"')
_TEST = re.compile(r"#\[cfg\((?:all\()?test\b[^\]]*\]")


def matching(text, start):
    """Index just past the brace that closes the one at `start`."""
    depth = 0
    for i in range(start, len(text)):
        depth += (text[i] == "{") - (text[i] == "}")
        if depth == 0:
            return i + 1
    raise SystemExit("unbalanced braces: the Rust reader needs a look")


def without_tests(text):
    """The source without comments, literals and `#[cfg(test)]` items, and the
    names of modules in other files that are declared for tests only."""
    text = _NOISE.sub(" ", _SERDE.sub(r"= \1", text))
    test_files = set()
    while m := _TEST.search(text):
        semi, brace = text.find(";", m.end()), text.find("{", m.end())
        if brace == -1 or -1 < semi < brace:
            end = semi + 1
            if name := re.search(r"\bmod\s+(\w+)\s*;", text[m.end() : end]):
                test_files.add(name[1])
        else:
            end = matching(text, brace)
        text = text[: m.start()] + text[end:]
    return text, test_files


def first_names(text, root):
    """First path segment after each `root::`, looking inside `root::{a, b::c}`."""
    for m in re.finditer(rf"\b(?:{root})::(\{{|\w+)", text):
        if m[1] != "{":
            yield m[1]
            continue
        start, depth, item = m.end() - 1, 0, ""
        for ch in text[start + 1 : matching(text, start) - 1] + ",":
            depth += (ch == "{") - (ch == "}")
            if ch == "," and depth == 0:
                if name := re.match(r"\s*(\w+)", item):
                    yield name[1]
                item = ""
            else:
                item += ch


def rust_edges():
    src = ROOT / "src"
    lib = without_tests((src / "lib.rs").read_text())[0]
    modules = set(re.findall(r"\bmod\s+(\w+)\s*;", lib))
    # `pub use book::{Book, ..}` in lib.rs: crate::Book means book.
    reexported = {}
    for mod, names in re.findall(r"\bpub use (\w+)::(\{[^}]*\}|\w+)\s*;", lib):
        reexported.update(dict.fromkeys(re.findall(r"\w+", names), mod))
    texts, test_only = {}, set()
    for path in sorted(src.rglob("*.rs")):
        texts[path], tests = without_tests(path.read_text())
        folder = path.parent if path.name == "mod.rs" else path.with_suffix("")
        test_only |= {folder / f"{t}.rs" for t in tests}
    edges = {m: set() for m in modules}
    for path, text in texts.items():
        parts = path.relative_to(src).with_suffix("").parts
        if parts[0] not in modules or path in test_only:
            continue
        at_root = len(parts) == 1 or (len(parts) == 2 and parts[1] == "mod")
        for name in first_names(text, "crate|hyperghost" + ("|super" if at_root else "")):
            to = reexported.get(name, name)
            if to not in modules:
                raise SystemExit(f"{path.relative_to(ROOT)}: crate::{name} is no known module")
            if to != parts[0]:
                edges[parts[0]].add(to)
    return edges


def reach(graph, start, without=None):
    seen, todo = set(), [n for n in graph[start] if n != without]
    while todo:
        n = todo.pop()
        if n not in seen:
            seen.add(n)
            todo += graph[n]
    return seen


def reduced(edges):
    """Join modules that import each other, then drop every arrow that a
    longer path already implies. Returns (groups, arrows)."""
    far = {m: reach(edges, m) for m in edges}
    group = {m: tuple(sorted({m} | {n for n in far[m] if m in far[n]})) for m in edges}
    graph = {g: set() for g in group.values()}
    for a, targets in edges.items():
        graph[group[a]] |= {group[b] for b in targets} - {group[a]}
    arrows = [(a, b) for a in sorted(graph) for b in sorted(graph[a]) if b not in reach(graph, a, b)]
    return sorted(graph), arrows


STYLE = [
    "  classDef plain fill:#e8eef7,stroke:#4a6fa5,color:#111",
    "  classDef ring fill:#fbdcd6,stroke:#c0432b,color:#111",
    "  classDef main fill:#fff4dc,stroke:#c08a1e,color:#111",
]


def rust_chart(edges):
    groups, arrows = reduced(edges)
    # "m_" keeps a module name from meeting a word that Mermaid reserves.
    ids = {g: "m_" + "_".join(g) for g in groups}
    out = ["flowchart TB"]
    out += [f'  {ids[g]}["{" + ".join(g)}"]' for g in groups]
    out += [f"  {ids[a]} --> {ids[b]}" for a, b in arrows]
    out += STYLE
    out += [f"  class {ids[g]} {'ring' if len(g) > 1 else 'plain'}" for g in groups]
    direct = sum(map(len, edges.values()))
    note = (
        f"{len(edges)} modules with {direct} direct imports between them, "
        f"drawn as {len(arrows)} arrows."
    )
    return note, out


# --- Python ---------------------------------------------------------------

NATIVE, PACKAGE = "_hyperghost", "hyperghost"


def python_edges():
    """{module: {imported module: True if some import runs when it loads}}"""
    folder = ROOT / "python/hyperghost"
    names = {p.stem for p in folder.glob("*.py")} - {"__init__"} | {NATIVE}
    edges = {n: {} for n in sorted(names | {PACKAGE}) if n != NATIVE}

    def read(path, owner, relative):
        def visit(node, eager):
            targets = []
            if isinstance(node, ast.Import):
                for a in node.names:
                    head, _, rest = a.name.partition(".")
                    if head == PACKAGE:
                        targets.append(rest.split(".")[0] or PACKAGE)
            elif isinstance(node, ast.ImportFrom):
                module = node.module or ""
                own = module == PACKAGE or module.startswith(PACKAGE + ".")
                if (node.level == 1 and relative) or (node.level == 0 and own):
                    inner = module if node.level else module[len(PACKAGE) + 1 :]
                    if inner:
                        targets.append(inner.split(".")[0])
                    else:  # from . import a, b: modules, or names of the package
                        targets += [a.name if a.name in names else PACKAGE for a in node.names]
            for t in targets:
                if t not in names | {PACKAGE}:
                    raise SystemExit(f"{path.relative_to(ROOT)}: no module {t}")
                if t != owner:
                    edges[owner][t] = edges[owner].get(t, False) or eager
            if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda)):
                eager = False
            for child in ast.iter_child_nodes(node):
                typing_only = (
                    isinstance(node, ast.If)
                    and "TYPE_CHECKING" in ast.dump(node.test)
                    and child in node.body
                )
                visit(child, eager and not typing_only)

        visit(ast.parse(path.read_text()), True)

    for path in sorted(folder.glob("*.py")):
        read(path, PACKAGE if path.stem == "__init__" else path.stem, True)
    for label, where in (("mcp/", "mcp/hyperghost_mcp"), ("terminal/", "terminal/hl_market")):
        edges[label] = {}
        for path in sorted((ROOT / where).glob("*.py")):
            read(path, label, False)
    return edges


def python_chart(edges):
    used = {t for targets in edges.values() for t in targets}
    alone = [n for n in edges if not edges[n] and n not in used]
    drawn = [n for n in edges if n not in alone]
    ids = {n: "p_" + re.sub(r"\W", "", n) for n in drawn}
    ids[PACKAGE], ids[NATIVE] = "package", "native"
    label = {
        PACKAGE: "<b>hyperghost</b><br/>python/hyperghost/__init__.py",
        NATIVE: "<b>_hyperghost</b><br/>compiled Rust, python/src/",
    }
    out = ["flowchart TB"]
    out += [f'  {ids[n]}["{label.get(n, n)}"]' for n in [*drawn, NATIVE]]
    out.append('  crate["<b>Rust crate</b><br/>src/"]')
    for a in drawn:
        for b, eager in sorted(edges[a].items()):
            out.append(f"  {ids[a]} {'-->' if eager else '-.->'} {ids[b]}")
    out.append("  native --> crate")
    out += STYLE
    out += [f"  class {ids[n]} plain" for n in drawn if n != PACKAGE]
    out += ["  class package main", "  class native,crate ring"]
    note = "Not drawn, because they import no other module of the package and none imports them: "
    note += ", ".join(f"`{n}`" for n in alone) + "." if alone else "none."
    return note, out


# --- The page -------------------------------------------------------------


def put(page, name, chart):
    note, lines = chart
    start, end = f"<!-- {name}: written by scripts/make_architecture.py -->", f"<!-- end {name} -->"
    if page.count(start) != 1 or page.count(end) != 1:
        raise SystemExit(f"{PAGE.name}: the markers of the {name} chart are missing")
    head, rest = page.split(start)
    body = "\n".join(["", "", note, "", "```mermaid", *lines, "```", "", ""])
    return head + start + body.rstrip("\n") + "\n\n" + end + rest.split(end)[1]


def check_flow(page, modules):
    """Problems in the hand-drawn section: files that are gone, modules it leaves out."""
    section = page.split("<!-- flow -->")[1].split("<!-- end flow -->")[0]
    bad = []
    named = set()
    for name in re.findall(r"[\w./-]+\.rs\b|[\w-]+(?:/[\w-]+)*/(?![\w>])", section):
        if not any((ROOT / base / name).exists() for base in ("src", "", "python")):
            bad.append(f"names {name}, which does not exist")
        named.add(name.removeprefix("src/"))
    # live/ is a project and live.rs a module, so compare names as written.
    projects = {p.parent.name + "/" for p in ROOT.glob("*/pyproject.toml")}
    placed = {n.removesuffix(".rs").strip("/") for n in named - projects}
    bad += [f"does not place the module {m}" for m in sorted(modules - placed)]
    bad += [f"does not place the project {p}" for p in sorted(projects - named)]
    return [f"the data-flow section {b}" for b in bad]


def main():
    args = sys.argv[1:]
    if args not in ([], ["--check"], ["--edges"]):
        raise SystemExit(__doc__)
    rust, python = rust_edges(), python_edges()
    if args == ["--edges"]:
        for a, b in sorted((a, b) for a in rust for b in rust[a]):
            print("rust", a, b)
        for a, targets in python.items():
            for b, eager in sorted(targets.items()):
                print("python", a, b, "" if eager else "(lazy)")
        return
    old = PAGE.read_text()
    new = put(put(old, "rust", rust_chart(rust)), "python", python_chart(python))
    problems = check_flow(new, set(rust))
    if args and new != old:
        problems.append("the module charts are out of date: run scripts/make_architecture.py")
    elif new != old:
        PAGE.write_text(new)
        print(f"wrote {PAGE.relative_to(ROOT)}")
    if problems:
        raise SystemExit("\n".join(f"{PAGE.name}: {p}" for p in problems))


main()
