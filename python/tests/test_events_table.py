"""A long events table is built from raw column bytes and must be the table
the lists gave: same values, same column types, whichever route builds it."""

import importlib.util
import math
import os
import struct
import subprocess
import sys
from itertools import islice

import polars as pl
import pytest

import hyperghost

# The types `event_chunks` asks for, so that an all-empty chunk keeps them.
CHUNK_TYPES = {
    "height": pl.UInt64, "size_before": pl.Float64, "size_after": pl.Float64,
    "remove_reason": pl.String, "insert_before": pl.Int64,
}
# So every chunk has these columns, whatever rows it holds.
CHUNK_SCHEMA = {
    "ts_ns": pl.Int64, "height": pl.UInt64, "seq": pl.Int64, "oid": pl.Int64,
    "side": pl.String, "px": pl.Float64, "kind": pl.String,
    "size_before": pl.Float64, "size_after": pl.Float64,
    "remove_reason": pl.String, "class": pl.String, "insert_before": pl.Int64,
}
NAMES = [
    "ts_ns", "height", "seq", "oid", "side", "px", "kind", "size_before",
    "size_after", "remove_reason", "class", "insert_before",
]


@pytest.fixture(scope="module")
def replays():
    return {
        "oxford": hyperghost.OxfordReplay(*hyperghost.fixture_paths(), coin="BTC"),
        "node": hyperghost.NodeReplay(**hyperghost.node_fixture_paths()),
        "hip3": hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD")),
    }


@pytest.fixture(params=["plain", "numpy"])
def route(request, monkeypatch):
    """Send every table through the bytes, however short it is, and unpack
    them the plain way or with NumPy."""
    np = None if request.param == "plain" else pytest.importorskip("numpy")
    monkeypatch.setattr(hyperghost, "_numpy", lambda rows: np)
    monkeypatch.setattr(hyperghost, "_RAW_ROWS", 0)
    return request.param


class Whole:
    """What `event_chunks` needs of a replay: its session."""

    def __init__(self, session):
        self._session = session


def from_lists(session, offset=0, limit=None, types=None):
    """The table as it was built before: one Python object per value."""
    return pl.DataFrame(session.events(offset, limit), schema_overrides=types or {})


def same(new, old):
    assert new.schema == old.schema
    assert new.equals(old)


@pytest.mark.parametrize("name", ["oxford", "node", "hip3"])
def test_the_whole_table_is_the_one_the_lists_give(replays, name, route):
    replay = replays[name]
    table = replay.events()
    assert table.columns == NAMES
    assert table.height == replay.report["events"]
    same(table, from_lists(replay._session))


def test_a_column_without_values_has_no_type(replays, route):
    # The Oxford recording has no block height and no order that paid for
    # its place.
    types = replays["oxford"].events().schema
    assert types["height"] == types["insert_before"] == pl.Null
    types = replays["node"].events().schema
    assert types["height"] == types["insert_before"] == pl.Int64
    assert [types[c] for c in ("ts_ns", "seq", "oid")] == [pl.Int64] * 3
    assert [types[c] for c in ("px", "size_before", "size_after")] == [pl.Float64] * 3
    assert [types[c] for c in ("side", "kind", "remove_reason", "class")] == [pl.String] * 4


@pytest.mark.parametrize("name", ["oxford", "node", "hip3"])
@pytest.mark.parametrize("size", [16384, 1000, 7, 1])
def test_chunks_are_the_ones_the_lists_give(replays, name, size, route):
    session = replays[name]._session
    chunks = list(islice(replays[name].event_chunks(size), 150))
    assert chunks
    offset = 0
    for chunk in chunks:
        same(chunk, from_lists(session, offset, size, CHUNK_TYPES))
        offset += chunk.height
    assert all(c.height == size for c in chunks[:-1])


@pytest.mark.parametrize("name", ["oxford", "node", "hip3"])
@pytest.mark.parametrize("size", [16384, 100])
def test_every_chunk_has_the_same_column_types(replays, name, size):
    # `insert_before` took its type from the rows a chunk happened to hold:
    # whole numbers in a chunk with an order that paid to be placed ahead of
    # another, and no type in a chunk without one. That was 474 of the SOL
    # recording's 2,643 chunks of 100 rows, and every chunk of the Oxford
    # recording, whose data has no such order.
    chunks = 0
    for chunk in replays[name].event_chunks(size):
        assert dict(chunk.schema) == CHUNK_SCHEMA
        chunks += 1
    assert chunks == -(-replays[name].report["events"] // size)


@pytest.mark.parametrize("name", ["oxford", "node", "hip3"])
def test_small_slices_with_and_without_types(replays, name, route):
    # A few rows from many places: slices where a column has no value at
    # all, with the type the caller asks for and without one.
    session = replays[name]._session
    rows = replays[name].report["events"]
    for offset in [*range(25), *range(rows // 2, rows // 2 + 25), rows - 2, rows - 1]:
        for limit in (1, 2, 3, 5):
            for types in (None, CHUNK_TYPES):
                same(
                    hyperghost._events_table(session, offset, limit, types),
                    from_lists(session, offset, limit, types),
                )


@pytest.mark.parametrize("name", ["oxford", "node"])
def test_no_rows(replays, name, route):
    session = replays[name]._session
    rows = replays[name].report["events"]
    for empty, offset, limit in (
        (session, rows, None), (session, rows + 5, 3), (session, 0, 0),
        (session.without_events(), 0, None),
    ):
        table = hyperghost._events_table(empty, offset, limit)
        assert table.shape == (0, 12)
        assert set(table.schema.values()) == {pl.Null}
        same(table, from_lists(empty, offset, limit))
        typed = hyperghost._events_table(empty, offset, limit, CHUNK_TYPES)
        same(typed, from_lists(empty, offset, limit, CHUNK_TYPES))
        assert typed.schema["height"] == pl.UInt64
    assert next(replays[name].event_chunks(5)).height == 5
    assert list(type(replays[name]).event_chunks(Whole(session.without_events()), 5)) == []


class Spy:
    """A session that notes which of its two tables was asked for."""

    def __init__(self, session):
        self.session, self.asked = session, []

    def report(self):
        return self.session.report()

    def events_raw(self, *args):
        self.asked.append("bytes")
        return self.session.events_raw(*args)

    def events(self, *args):
        self.asked.append("lists")
        return self.session.events(*args)


@pytest.mark.parametrize("name", ["oxford", "node", "hip3"])
def test_a_short_table_comes_from_the_lists_and_a_long_one_from_bytes(replays, name):
    session = replays[name]._session
    edge = hyperghost._RAW_ROWS
    assert 1000 < edge < 16384 < replays[name].report["events"]
    for rows, asked in ((1, ["bytes", "lists"]), (edge - 1, ["bytes", "lists"]), (edge, ["bytes"])):
        spy = Spy(session)
        same(hyperghost._events_table(spy, 5, rows), from_lists(session, 5, rows))
        assert spy.asked == asked
    spy = Spy(session)
    same(next(type(replays[name]).event_chunks(Whole(spy))), from_lists(session, 0, 16384, CHUNK_TYPES))
    assert spy.asked == ["bytes"]


def test_a_table_the_bytes_cannot_carry_comes_from_the_lists(replays):
    # The extension answers None for a value past a signed 64-bit number
    # (its unit tests show when). The wrapper must then ask for the lists,
    # with the same slice and the same types.
    class Session:
        asked = []

        def events_raw(self, offset, limit, min_rows):
            self.asked.append(("bytes", offset, limit))
            return None

        def events(self, offset, limit):
            self.asked.append(("lists", offset, limit))
            return replays["node"]._session.events(offset, limit)

    session = Session()
    table = hyperghost._events_table(session, 3, 9000, CHUNK_TYPES)
    assert session.asked == [("bytes", 3, 9000), ("lists", 3, 9000)]
    same(table, from_lists(replays["node"]._session, 3, 9000, CHUNK_TYPES))
    assert table.schema["height"] == pl.UInt64


class Raw:
    """A session whose long table is the one it was made with."""

    def __init__(self, table):
        self.table = table

    def events_raw(self, offset, limit, min_rows):
        return self.table


def test_what_each_kind_of_bytes_reads_as(route):
    # Values no recording holds: 0 where -1 stands for no value, the largest
    # number, a NaN in a column that has no word for "no value", an infinite
    # size, and "no value" in every row of a column of words.
    nan, inf = float("nan"), float("inf")
    columns = [
        ("int", "int", (), struct.pack("=3q", 0, -1, 2**63 - 1)),
        ("int_or_none", "int_or_none", (), struct.pack("=3q", 0, -1, 2**63 - 1)),
        ("float", "float", (), struct.pack("=3d", -0.5, nan, inf)),
        ("float_or_none", "float_or_none", (), struct.pack("=3d", -0.5, nan, inf)),
        ("words", "code", ("bid", "ask"), bytes([1, 2, 0])),
        ("no_bytes", "int_or_none", (), None),
        ("no_word", "code", ("bid", "ask"), bytes([2, 2, 2])),
        ("no_number", "float_or_none", (), struct.pack("=3d", nan, nan, nan)),
    ]
    table = hyperghost._events_table(Raw((3, columns)))
    assert table.columns == [name for name, *_ in columns]
    assert table.schema["int"] == table.schema["int_or_none"] == pl.Int64
    assert table["int"].to_list() == [0, -1, 2**63 - 1]
    assert table["int_or_none"].to_list() == [0, None, 2**63 - 1]
    assert table.schema["float"] == table.schema["float_or_none"] == pl.Float64
    kept = table["float"].to_list()
    assert kept[0] == -0.5 and math.isnan(kept[1]) and kept[2] == inf
    assert table["float_or_none"].to_list() == [-0.5, None, inf]
    assert table.schema["words"] == pl.String
    assert table["words"].to_list() == ["ask", None, "bid"]
    for name in ("no_bytes", "no_word", "no_number"):
        assert table.schema[name] == pl.Null
        assert table[name].to_list() == [None, None, None]
    # The same columns with the types a caller names.
    types = {"int": pl.UInt64, "int_or_none": pl.UInt64, "no_bytes": pl.UInt64,
             "no_word": pl.String, "no_number": pl.Float64}
    typed = hyperghost._events_table(Raw((3, [c for c in columns if c[0] != "int"])), 0, None, types)
    assert typed.schema["int_or_none"] == pl.UInt64
    assert typed["int_or_none"].to_list() == [0, None, 2**63 - 1]
    for name in ("no_bytes", "no_word", "no_number"):
        assert typed.schema[name] == types[name]
        assert typed[name].to_list() == [None, None, None]


class NoNumpy:
    """An import system in which NumPy is not installed; counts the tries."""

    def __init__(self):
        self.tries = 0

    def find_spec(self, name, path=None, target=None):
        if name == "numpy":
            self.tries += 1
            raise ImportError("no NumPy here")
        return None


def test_numpy_is_used_when_loaded_and_imported_only_for_long_tables(monkeypatch):
    loaded = object()
    monkeypatch.setitem(sys.modules, "numpy", loaded)
    assert hyperghost._numpy(0) is loaded
    # Not loaded: a short table goes the plain way and looks for nothing.
    finder = NoNumpy()
    monkeypatch.setattr(sys, "meta_path", [finder, *sys.meta_path])
    monkeypatch.delitem(sys.modules, "numpy")
    monkeypatch.setattr(hyperghost, "_numpy_failed", False)
    assert hyperghost._numpy(hyperghost._NUMPY_ROWS - 1) is None
    assert finder.tries == 0
    # A long table looks for NumPy, and an import that fails is not tried
    # again for every table.
    assert hyperghost._numpy(hyperghost._NUMPY_ROWS) is None
    assert hyperghost._numpy(hyperghost._NUMPY_ROWS) is None
    assert finder.tries == 1


def run(code, first_on_path=None):
    """Run ``code`` in a new interpreter, where nothing has imported NumPy."""
    env = dict(os.environ)
    if first_on_path is not None:
        rest = [env["PYTHONPATH"]] if env.get("PYTHONPATH") else []
        env["PYTHONPATH"] = os.pathsep.join([str(first_on_path), *rest])
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env)
    assert out.returncode == 0, out.stderr
    return out.stdout.split()


# 173,367 rows: long enough for the bytes, too short to import NumPy for.
TABLE = (
    "import sys, polars, hyperghost\n"
    "replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())\n"
    "{before}\n"
    "table = replay.events()\n"
    "lists = polars.DataFrame(replay._session.events())\n"
    "print(table.schema == lists.schema and table.equals(lists), 'numpy' in sys.modules)\n"
)


def test_a_table_of_the_fixture_s_length_does_not_import_numpy():
    assert hyperghost._RAW_ROWS < 173_367 < hyperghost._NUMPY_ROWS
    assert run(TABLE.format(before="assert 'numpy' not in sys.modules")) == ["True", "False"]


def test_a_long_table_imports_numpy_when_it_is_installed():
    installed = importlib.util.find_spec("numpy") is not None
    out = run(TABLE.format(before="hyperghost._NUMPY_ROWS = 1000"))
    assert out == ["True", str(installed)]


def test_a_numpy_that_fails_to_import_is_done_without(tmp_path):
    (tmp_path / "numpy").mkdir()
    (tmp_path / "numpy" / "__init__.py").write_text("raise RuntimeError('a broken install')\n")
    out = run(TABLE.format(before="hyperghost._NUMPY_ROWS = 1000"), first_on_path=tmp_path)
    assert out == ["True", "False"]


CHUNKS = (
    "import sys, hyperghost\n"
    "replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())\n"
    "{before}\n"
    "rows = sum(chunk.height for chunk in replay.event_chunks({size}))\n"
    "print(rows == replay.report['events'], 'numpy' in sys.modules)\n"
)


def test_the_chunks_of_a_long_recording_import_numpy_together():
    # No chunk of 16,384 rows is long enough to import NumPy for; the
    # recording, with its 173,367 rows, is.
    installed = importlib.util.find_spec("numpy") is not None
    long = "hyperghost._NUMPY_ROWS = 100_000"
    assert run(CHUNKS.format(before=long, size=16384)) == ["True", str(installed)]
    # Chunks built from lists have no use for it,
    assert run(CHUNKS.format(before=long, size=hyperghost._RAW_ROWS - 1)) == ["True", "False"]
    # and the fixture's 173,367 rows are too few.
    assert run(CHUNKS.format(before="pass", size=16384)) == ["True", "False"]
