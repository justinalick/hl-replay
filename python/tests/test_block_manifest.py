"""The block manifest reference (scripts/block_manifest.py) against its test
vector, the bundled fixtures, the differences it exists to find, and
`hyperghost manifest`."""

import copy
import gzip
import hashlib
import importlib.util
import json
from pathlib import Path

import pytest
from hyperghost import cli

ROOT = Path(__file__).parents[2]
FIXTURES = ROOT / "tests" / "fixtures"
VECTOR = FIXTURES / "block_manifest"

spec = importlib.util.spec_from_file_location(
    "block_manifest", ROOT / "scripts" / "block_manifest.py"
)
bm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bm)

VECTOR_FILES = {s: str(VECTOR / f"{s}.jsonl") for s in bm.STREAMS}
VECTOR_CHECKPOINTS = {h: str(VECTOR / f"checkpoint_{h}.json") for h in (100, 106)}

# tests/block_manifest.rs builds the same bytes from hyperghost's own reader
# and book. Change both together.
SOL_SHA256 = "5abd023ebf78b0f1f55458dce950d535fe2467d4f785caa5d0f6d020cf6f8574"
GOLD_SHA256 = "db39d4e3f6d6139ce5711e72bd14f65980eb36a292d021fb84e4ed555f8f79bd"


def fixture(directory, name, first, last, streams):
    base = FIXTURES / directory
    kinds = {"diffs": "raw_book_diffs", "fills": "fills", "statuses": "order_statuses"}
    files = {
        s: str(base / f"{name}_{first}_{last}_node_{kinds[s]}.jsonl.gz")
        for s in streams
    }
    cks = {
        h: str(base / f"{name}_{h}_l4_checkpoint.json.gz") for h in (first - 1, last)
    }
    return files, cks


@pytest.fixture(scope="module")
def gold():
    files, cks = fixture(
        "node_hip3", "xyzGOLD", 1260580001, 1260590000, ("diffs", "fills", "statuses")
    )
    return files, cks, bm.build("xyz:GOLD", files, cks)


def edited(path, out, edit):
    """A copy of a stream file after `edit(list of parsed lines)`."""
    with bm.opened(path) as fh:
        lines = [json.loads(x) for x in fh]
    edit(lines)
    out.write_bytes(
        gzip.compress("".join(json.dumps(x) + "\n" for x in lines).encode(), 1)
    )
    return str(out)


def sha(built):
    return hashlib.sha256(bm.to_bytes(*built)).hexdigest()


def test_vector_file():
    built = bm.build("TEST", VECTOR_FILES, VECTOR_CHECKPOINTS)
    assert bm.to_bytes(*built) == (VECTOR / "manifest.jsonl").read_bytes()


def test_canonical_numbers():
    for text, want in {
        "3675.0": "3675",
        "0.70": "0.7",
        "0.0": "0",
        # Float noise in the node's own files, and a carry into a new digit.
        "1701208.8999999999": "1701208.9",
        "3.9999999999999996": "4",
        "999999999.99999999": "1000000000",
        "0.30000000000000004": "0.3",
        "123456789012345.5": "123456789012346",
    }.items():
        assert bm.dec(text) == want


def test_vector_by_hand():
    # The book after block 101, straight from the text in the design.
    def h(text):
        return int(hashlib.sha256(text).hexdigest()[:32], 16)

    total = (
        h(b"hlbm1 level TEST B 99.5\n10 2\n13 1\n11 1.5\n")
        + h(b"hlbm1 level TEST A 100\n12 3\n")
        + h(b"hlbm1 level TEST A 100.5\n14 4\n")
    ) % 2**128
    _, records = bm.build("TEST", VECTOR_FILES, VECTOR_CHECKPOINTS)
    assert records[0]["book"] == {"orders": 5, "levels": 3, "digest": f"{total:032x}"}


def test_sol_fixture():
    files, cks = fixture("node", "sol", 1260150001, 1260160000, ("diffs", "fills"))
    assert sha(bm.build("SOL", files, cks)) == SOL_SHA256


def test_gold_fixture_matches_itself(gold):
    _, _, built = gold
    assert sha(built) == GOLD_SHA256
    differs, text = bm.compare(built, built)
    assert not differs
    assert "the book after 10000 blocks" in text


def test_user_addresses_are_not_covered(tmp_path):
    def rename(lines):
        for x in lines:
            for e in x["events"]:
                e["user"] = "0x" + "9" * 40

    files = dict(VECTOR_FILES)
    files["diffs"] = edited(files["diffs"], tmp_path / "d.gz", rename)
    built = bm.build("TEST", files, VECTOR_CHECKPOINTS)
    assert bm.to_bytes(*built) == (VECTOR / "manifest.jsonl").read_bytes()


def test_dropped_block(gold, tmp_path):
    files, cks, whole = gold
    drop = 1260585000 - 1260580001
    cut = {
        **files,
        "diffs": edited(files["diffs"], tmp_path / "d.gz", lambda x: x.pop(drop)),
    }
    built = bm.build("xyz:GOLD", cut, cks)
    assert built[0]["seeded"] == [1260580000, 1260590000]
    differs, text = bm.compare(whole, built)
    assert differs
    assert "first difference: block 1260585000\n  diffs: missing in B" in text
    # The book is unknown from there to the next checkpoint, not wrong.
    assert "the book after 5000 blocks, unknown" in text
    assert "1 blocks differ" in text


def test_two_swapped_events(gold, tmp_path):
    files, cks, whole = gold
    at = []

    def swap(lines):
        for x in lines[5000:]:
            ev = x["events"]
            # Two orders added at different prices: the book ends the same.
            if (
                len(ev) >= 2
                and all(
                    isinstance(e["raw_book_diff"], dict) and "new" in e["raw_book_diff"]
                    for e in ev[:2]
                )
                and ev[0]["px"] != ev[1]["px"]
            ):
                ev[0], ev[1] = ev[1], ev[0]
                at.append(x["block_number"])
                return

    built = bm.build(
        "xyz:GOLD",
        {**files, "diffs": edited(files["diffs"], tmp_path / "d.gz", swap)},
        cks,
    )
    differs, text = bm.compare(whole, built)
    assert differs
    assert f"first difference: block {at[0]}\n  diffs: " in text
    assert "contents or order differ" in text
    assert "1 blocks differ" in text
    assert "  book: " not in text


def test_one_order_moved_in_its_queue(gold, monkeypatch):
    """A reader that ignores insertBefore once: same events, wrong queue."""
    files, cks, whole = gold
    real, state = bm.Book.apply, {}

    def faulty(self, line):
        parts = line.split()
        if parts[0] == "new" and parts[5] != "-" and "oid" not in state:
            state["oid"] = parts[1]
            line = " ".join([*parts[:5], "-"]) + "\n"
        real(self, line)

    monkeypatch.setattr(bm.Book, "apply", faulty)
    built = bm.build("xyz:GOLD", files, {1260580000: cks[1260580000]})
    assert state
    differs, text = bm.compare(whole, built)
    assert differs
    assert "sizes, prices or queue order differ" in text
    assert "same diffs, different book" in text
    # The block found is the block that holds that order's add.
    first = int(text.split("first difference: block ")[1].split("\n")[0])
    with bm.opened(files["diffs"]) as fh:
        added = [
            x["block_number"]
            for x in map(json.loads, fh)
            for e in x["events"]
            if str(e["oid"]) == state["oid"]
            and isinstance(e["raw_book_diff"], dict)
            and "new" in e["raw_book_diff"]
        ]
    assert [first] == added


def test_a_wrong_starting_book_is_named(gold):
    _, _, whole = gold
    other = copy.deepcopy(whole)
    other[0]["start"]["digest"] = "0" * 32
    differs, text = bm.compare(whole, other)
    assert differs
    assert "the starting books differ (after block 1260580000)" in text


def test_what_is_not_compared_is_said():
    a = bm.build("TEST", VECTOR_FILES, VECTOR_CHECKPOINTS)
    b = bm.build("TEST", {"diffs": VECTOR_FILES["diffs"]}, VECTOR_CHECKPOINTS, last=106)
    differs, text = bm.compare(a, b)
    assert not differs
    assert "not compared: fills, statuses (only in A)" in text
    assert "not compared: the rest of A, which covers 101 to 107" in text
    assert "not compared: diffs of 1 blocks, missing in both files" in text
    assert "not compared: the book after 2 blocks" in text


@pytest.mark.parametrize("cut", [slice(0, -1), slice(0, 3), slice(1, None)])
def test_a_damaged_manifest_is_refused(tmp_path, cut):
    lines = (VECTOR / "manifest.jsonl").read_text().splitlines(keepends=True)
    bad = tmp_path / "bad.jsonl"
    bad.write_text("".join(lines[cut]))
    assert bm.main(["compare", str(VECTOR / "manifest.jsonl"), str(bad)]) == 2


def test_a_conflicting_copy_is_refused_and_an_equal_one_is_not(tmp_path):
    def repeat(lines):
        lines.insert(1, {**lines[0], "local_time": "later"})

    def conflict(lines):
        lines.insert(1, {**lines[0], "events": []})

    same = {
        **VECTOR_FILES,
        "diffs": edited(VECTOR_FILES["diffs"], tmp_path / "s.gz", repeat),
    }
    built = bm.build("TEST", same, VECTOR_CHECKPOINTS)
    assert bm.to_bytes(*built) == (VECTOR / "manifest.jsonl").read_bytes()
    bad = {
        **VECTOR_FILES,
        "diffs": edited(VECTOR_FILES["diffs"], tmp_path / "c.gz", conflict),
    }
    with pytest.raises(bm.ManifestError, match="two different copies of block 101"):
        bm.build("TEST", bad, VECTOR_CHECKPOINTS)


def test_a_book_that_misses_its_checkpoint_writes_nothing(tmp_path):
    ck = json.loads((VECTOR / "checkpoint_106.json").read_text())
    ck[0][1][0].reverse()
    wrong = tmp_path / "ck.json"
    wrong.write_text(json.dumps(ck))
    diffs = edited(
        VECTOR_FILES["diffs"],
        tmp_path / "d.gz",
        lambda x: x.insert(
            3, {**x[2], "block_number": 104, "block_time": "2026-01-01T00:00:00.4"}
        ),
    )
    fine = bm.build("TEST", {"diffs": diffs}, VECTOR_CHECKPOINTS)
    assert fine[0]["checked"] == [106]
    with pytest.raises(
        bm.ManifestError, match="after block 106 differs from its checkpoint"
    ):
        bm.build("TEST", {"diffs": diffs}, {**VECTOR_CHECKPOINTS, 106: str(wrong)})


def test_a_small_block_can_be_guessed():
    """Why a manifest of private data must not be shared: with a book before
    the block, its one cancel is found by trying every resting order."""
    files, cks = fixture("node", "sol", 1260150001, 1260160000, ("diffs",))
    _, records = bm.build("SOL", files, cks, last=1260150003)
    target = records[2]["diffs"]
    assert target["events"] == 1
    book = bm.read_checkpoint(cks[1260150000], "SOL")
    data = bm.read_stream(files["diffs"], "diffs", "SOL")
    for b in (1260150001, 1260150002):
        for line in data[b][1]:
            book.apply(line)
    hits = [
        oid
        for oid, (sd, px) in book.where.items()
        if bm.digest(
            bm.events_bytes("diffs", "SOL", 1260150003, [f"remove {oid} {sd} {px}\n"])
        )
        == target["digest"]
    ]
    assert len(book.where) == 11915
    assert len(hits) == 1


def test_the_command_agrees_with_the_reference(gold, tmp_path, monkeypatch, capfd):
    """The same report, word for word, on every kind of difference."""
    files, cks, whole = gold
    v = bm.build("TEST", VECTOR_FILES, VECTOR_CHECKPOINTS)
    swapped = edited(
        VECTOR_FILES["diffs"],
        tmp_path / "swap.gz",
        lambda x: x[0]["events"].reverse(),
    )
    holed = edited(VECTOR_FILES["diffs"], tmp_path / "hole.gz", lambda x: x.pop(1))
    late = {106: VECTOR_CHECKPOINTS[106]}
    built = {
        "whole": v,
        "swapped": bm.build(
            "TEST", {**VECTOR_FILES, "diffs": swapped}, VECTOR_CHECKPOINTS
        ),
        "holed": bm.build("TEST", {**VECTOR_FILES, "diffs": holed}, VECTOR_CHECKPOINTS),
        "short": bm.build(
            "TEST", {"diffs": VECTOR_FILES["diffs"]}, VECTOR_CHECKPOINTS, last=106
        ),
        "fills": bm.build("TEST", {"fills": VECTOR_FILES["fills"]}, {}),
        "late": bm.build("TEST", VECTOR_FILES, late, first=101),
        "gold": whole,
    }
    wrong_start = copy.deepcopy(v)
    wrong_start[0]["start"]["digest"] = "0" * 32
    built["wrong start"] = wrong_start
    # A reader that never honors insertBefore.
    real = bm.Book.apply
    with monkeypatch.context() as m:
        m.setattr(
            bm.Book,
            "apply",
            lambda self, line: real(
                self,
                " ".join([*line.split()[:5], "-"]) + "\n"
                if line.startswith("new ")
                else line,
            ),
        )
        first = {1260580000: cks[1260580000]}
        built["faulty gold"] = bm.build("xyz:GOLD", files, first)
        built["faulty"] = bm.build("TEST", VECTOR_FILES, {100: VECTOR_CHECKPOINTS[100]})
    paths = {}
    for i, (name, b) in enumerate(built.items()):
        paths[name] = tmp_path / f"{i}.jsonl"
        paths[name].write_bytes(bm.to_bytes(*b))
    codes = set()
    pairs = [(a, b) for a in built for b in built if ("gold" in a) == ("gold" in b)]
    for a, b in pairs:
        want = bm.main(["compare", str(paths[a]), str(paths[b])])
        text = capfd.readouterr().out
        got = cli.run(["manifest", "compare", paths[a], paths[b]])
        assert (got, capfd.readouterr().out) == (want, text), (a, b)
        codes.add(want)
    assert codes == {0, 1}

    inputs = [f"--{s}={p}" for s, p in VECTOR_FILES.items()]
    inputs += [f"--checkpoint={h}={p}" for h, p in VECTOR_CHECKPOINTS.items()]
    split = [y for x in inputs for y in x.split("=", 1)]
    for block in range(101, 108):
        for more in ([], ["--whole-book"]):
            assert bm.main(["show", str(block), "--coin", "TEST", *split, *more]) == 0
            text = capfd.readouterr().out
            args = ["manifest", "show", str(block), "--market", "TEST=2", *split, *more]
            assert cli.run(args) == 0
            assert capfd.readouterr().out == text
