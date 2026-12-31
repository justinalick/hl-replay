"""The block manifest reference (scripts/block_manifest.py) against its test
vector, the bundled fixtures, the differences it exists to find, and
`hyperghost manifest`."""

import copy
import gzip
import hashlib
import importlib.util
import json
import os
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

# A line the node has not finished writing: no newline after it yet.
UNFINISHED = (
    b'{"block_time":"2026-01-01T00:00:00.8","block_number":108,'
    b'"events":[{"oid":16,"coin":"TE'
)


def vector_args(**other):
    """The vector's inputs on the command line, with `other` files for a stream."""
    files = {**{s: [p] for s, p in VECTOR_FILES.items()}, **other}
    args = ["--coin", "TEST"]
    for s in bm.STREAMS:
        for path in files[s]:
            args += [f"--{s}", str(path)]
    for h, path in VECTOR_CHECKPOINTS.items():
        args += ["--checkpoint", f"{h}={path}"]
    return args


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


def test_a_stream_in_several_files_is_read_whole(tmp_path):
    lines = (VECTOR / "diffs.jsonl").read_bytes().splitlines(keepends=True)
    parts = [tmp_path / "a.jsonl", tmp_path / "b.jsonl"]
    parts[0].write_bytes(b"".join(lines[:3]))
    parts[1].write_bytes(b"".join(lines[3:]))
    out = tmp_path / "m.jsonl"
    assert bm.main(["write", *vector_args(diffs=parts), "--out", str(out)]) == 0
    assert out.read_bytes() == (VECTOR / "manifest.jsonl").read_bytes()


def test_a_line_the_node_is_still_writing_is_skipped(tmp_path):
    growing = (VECTOR / "diffs.jsonl").read_bytes() + UNFINISHED

    def build(name, content):
        path = tmp_path / name
        path.write_bytes(content)
        files = {**VECTOR_FILES, "diffs": str(path)}
        return bm.build("TEST", files, VECTOR_CHECKPOINTS)

    built = build("d.jsonl", growing)
    assert bm.to_bytes(*built) == (VECTOR / "manifest.jsonl").read_bytes()
    # With its newline the line was written whole, and a compressed file is
    # not one the node is writing: there the same line is damage.
    for name, content in {
        "whole.jsonl": growing + b"\n",
        "d.jsonl.gz": gzip.compress(growing),
    }.items():
        with pytest.raises(bm.ManifestError, match="line 7: "):
            build(name, content)


def test_damaged_input_is_one_line_and_exit_2(tmp_path, capsys):
    good = VECTOR / "manifest.jsonl"
    flipped = bytearray(gzip.compress(good.read_bytes()))
    flipped[24] ^= 0xFF
    odd = (
        b'{"block_time":"2026-01-01T00:00:00.1","block_number":101,"events":'
        b'[{"oid":1,"coin":"TEST","side":"B","px":"1","raw_book_diff":{"new":"x"}}]}\n'
    )
    files = {
        "flipped.jsonl.gz": bytes(flipped),
        "no_start.jsonl": good.read_bytes().replace(b'"start":', b'"begin":', 1),
        "to.jsonl": good.read_bytes().replace(
            b'"to":107', b'"to":18446744073709551615', 1
        ),
        "cut.json": (VECTOR / "checkpoint_100.json").read_bytes()[:100],
        "odd.jsonl": odd,
    }
    for name, content in files.items():
        (tmp_path / name).write_bytes(content)
    at = {name: str(tmp_path / name) for name in files}
    write = ["write", "--coin", "TEST", "--out", str(tmp_path / "m.jsonl"), "--diffs"]
    for args in [
        ["compare", str(good), at["flipped.jsonl.gz"]],
        ["compare", str(good), at["no_start.jsonl"]],
        ["compare", str(good), at["to.jsonl"]],
        [*write, VECTOR_FILES["diffs"], "--checkpoint", f"100={at['cut.json']}"],
        [*write, at["odd.jsonl"]],
    ]:
        assert bm.main(args) == 2, args
        err = capsys.readouterr().err
        assert err.startswith("error: ") and err.count("\n") == 1, args
    assert not (tmp_path / "m.jsonl").exists()


def test_a_range_over_the_limit_is_refused(tmp_path, monkeypatch, capsys):
    assert bm.MAX_BLOCKS == 20_000_000
    # The same check with a small limit, so a miss cannot fill the memory.
    monkeypatch.setattr(bm, "MAX_BLOCKS", 50)
    out = tmp_path / "m.jsonl"
    assert bm.main(["write", *vector_args(), "--to", "150", "--out", str(out)]) == 0
    assert bm.main(["write", *vector_args(), "--to", "151", "--out", str(out)]) == 2
    assert "block 152 is over 50 blocks after the first, 101" in capsys.readouterr().err


def test_write_refuses_a_name_compare_could_not_read(tmp_path, capsys):
    for name in ("m.jsonl.GZ", "m.jsonl.zst", "m.jsonl.lz4"):
        out = tmp_path / name
        assert bm.main(["write", *vector_args(), "--out", str(out)]) == 2, name
        assert "name it .jsonl or .jsonl.gz" in capsys.readouterr().err
        assert not out.exists(), name


def test_show_prints_a_block_at_or_before_the_first_checkpoint(capsys):
    assert bm.main(["show", "100", *vector_args(), "--whole-book"]) == 0
    # The same text is in tests/manifest_cli.rs.
    assert capsys.readouterr().out == (
        "# diffs: missing\n# fills: missing\n# statuses: missing\n# book: every level\n"
        "hlbm1 level TEST B 99.5\n10 2\n11 1.5\nhlbm1 level TEST A 100\n12 3\n"
    )
    assert bm.main(["show", "99", *vector_args()]) == 0
    assert capsys.readouterr().out.endswith("# statuses: missing\n# book: unknown\n")


def test_book_rows_are_rounded_like_event_lines(tmp_path):
    # The same files and the same text are in tests/manifest_cli.rs.
    ck, diffs = tmp_path / "ck.json", tmp_path / "diffs.jsonl"
    ck.write_bytes(
        b'[["TEST",[[{"coin":"TEST","side":"B","limitPx":"99.5",'
        b'"sz":"12345678901.12345","oid":10,"isTrigger":false}],[]]]]'
    )
    diffs.write_bytes(
        b'{"block_time":"2026-01-01T00:00:00.1","block_number":101,'
        b'"events":[{"oid":11,"coin":"TEST","side":"A","px":"100.5",'
        b'"raw_book_diff":{"new":{"sz":"98765432109.54321"}}}]}\n'
    )
    assert bm.show(101, "TEST", {"diffs": str(diffs)}, {100: str(ck)}, True) == (
        "# diffs: 1 events\nhlbm1 diffs TEST 101\nnew 11 A 100.5 98765432109.5432 -\n"
        "# book: every level\nhlbm1 level TEST B 99.5\n10 12345678901.1235\n"
        "hlbm1 level TEST A 100.5\n11 98765432109.5432\n"
    )


def test_two_checkpoints_for_one_block_are_refused(tmp_path, capsys):
    again = ["--checkpoint", f"100={VECTOR_CHECKPOINTS[100]}"]
    out = tmp_path / "m.jsonl"
    assert bm.main(["write", *vector_args(), *again, "--out", str(out)]) == 2
    assert "two checkpoints for block 100" in capsys.readouterr().err
    assert not out.exists()


def test_a_temporary_file_that_is_not_ours_is_left_alone(tmp_path):
    out = tmp_path / "m.jsonl"
    theirs = tmp_path / f"m.jsonl.{os.getpid()}.tmp"
    theirs.write_bytes(b"theirs")
    with pytest.raises(FileExistsError):
        bm.write_file(str(out), b"ours")
    assert theirs.read_bytes() == b"theirs"
    assert not out.exists()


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


@pytest.mark.parametrize("reader", [bm.main, cli.run])
@pytest.mark.parametrize(
    "key, duplicate",
    [
        ('"coin":"TEST"', '"coin":"OTHER","coin":"TEST"'),
        ('"block":101', r'"bl\u006fck":104,"block":101'),
        ('"diffs":{', '"diffs":null,"diffs":{'),
        ('"events":2', '"events":0,"events":2'),
        ('"orders":5', '"orders":1,"orders":5'),
    ],
)
def test_duplicate_manifest_fields_are_refused(tmp_path, reader, key, duplicate):
    good = VECTOR / "manifest.jsonl"
    bad = tmp_path / "bad.jsonl"
    bad.write_text(good.read_text().replace(key, duplicate, 1))
    prefix = ["manifest"] if reader is cli.run else []
    assert reader([*prefix, "compare", str(good), str(bad)]) == 2
