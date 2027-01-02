"""hyperghost.data, offline: synthetic Zenodo archives on a local server.

The archives are rebuilt from the bundled Oxford fixture, with the fields
the fetcher must remove put back (book diff `user`, trade addresses and
hashes), other coins and rejected statuses mixed in, and a decoy member
ahead of each wanted one. A two-minute fetch from them must reconcile in
OxfordReplay and, when the repository's extractor is present, give the
same bytes as `scripts/extract_oxford_fixture.py --mirror`.
"""

import functools
import gzip
import os
import hashlib
import io
import json
import lzma
import shutil
import struct
import subprocess
import sys
import tarfile
import threading
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

import hyperghost
from hyperghost import data

ROOT = Path(__file__).resolve().parents[2]
EXTRACTOR = ROOT / "scripts" / "extract_oxford_fixture.py"
RECORD = struct.Struct("<QIBBBIIQIiBBBBBBBII")
DATE, HOUR = "20251201", 0
START = "2025-12-01T00:00Z"


def gz(b):
    return gzip.compress(b, mtime=0)


def tar_bytes(members):
    bio = io.BytesIO()
    with tarfile.open(fileobj=bio, mode="w", format=tarfile.USTAR_FORMAT) as t:
        for name, payload in members:
            info = tarfile.TarInfo(name)
            info.size = len(payload)
            t.addfile(info, io.BytesIO(payload))
    return bio.getvalue()


@functools.lru_cache(maxsize=None)
def source_members():
    """The hour's three source members, as Zenodo would hold them."""
    diffs_p, stat_p, trades_p = hyperghost.fixture_paths()
    statuses = gzip.decompress(Path(stat_p).read_bytes())
    recs = [statuses[i:i + RECORD.size] for i in range(0, len(statuses), RECORD.size)]
    out = []
    for i, raw in enumerate(recs):
        out.append(raw)
        if i % 50 == 0:  # a rejection the fetcher must drop
            f = list(RECORD.unpack(raw))
            f[3] = 3
            out.append(RECORD.pack(*f))
    stat_member = b"".join(out)

    lines = []
    for i, line in enumerate(gzip.decompress(Path(diffs_p).read_bytes()).splitlines()):
        user = b'{"user":"0x%040x",' % (i % 997)
        full = user + line[1:]
        lines.append(full)
        if i % 7 == 0:  # another coin, interleaved
            lines.append(full.replace(b'"coin":"BTC"', b'"coin":"ETH"'))
    diff_member = b"\n".join(lines) + b"\n"

    tlines = []
    for line in gzip.decompress(Path(trades_p).read_bytes()).splitlines():
        r = json.loads(line)
        side_info = [{"user": "0x" + "ab" * 20, "start_pos": "1.5", "oid": s["oid"],
                      "twap_id": s["twap_id"], "cloid": None} for s in r["side_info"]]
        full = {"coin": "BTC", "side": r["side"], "time": r["time"], "px": r["px"], "sz": r["sz"],
                "hash": "0x" + "00" * 32, "trade_dir_override": "Na", "side_info": side_info}
        tlines.append(json.dumps(full, separators=(",", ":")).encode())
        tlines.append(json.dumps(dict(full, coin="ETH"), separators=(",", ":")).encode())
    trade_member = b"\n".join(tlines) + b"\n"
    return gz(stat_member), gz(diff_member), gz(trade_member)


def write_archives(root, stat_gz, diff_gz, trade_gz):
    decoy = gz(b"x" * 1000)
    files = {
        "btc_orders_202512.tar.xz": lzma.compress(tar_bytes([
            (f"{DATE}/btc_22.data.gz", decoy), (f"{DATE}/btc_00.data.gz", stat_gz)])),
        "book_diffs_202512.tar": tar_bytes([(f"{DATE}/ex22.gz", decoy), (f"{DATE}/ex0.gz", diff_gz)]),
        "trades_2025_12.tar": tar_bytes([(f"{DATE}/22.gz", decoy), (f"{DATE}/0.gz", trade_gz)]),
    }
    for name, b in files.items():
        p = root / "files" / name / "content"
        p.parent.mkdir(parents=True)
        p.write_bytes(b)


@pytest.fixture(scope="module")
def archives(tmp_path_factory):
    root = tmp_path_factory.mktemp("zenodo")
    stat_gz, diff_gz, trade_gz = source_members()
    write_archives(root, stat_gz, diff_gz, trade_gz)
    mirror = root / "mirror"
    for sub, b in ((f"orders/{DATE}/btc_00.data.gz", stat_gz), (f"book_diffs/{DATE}/ex0.gz", diff_gz),
                   (f"trades/{DATE}/0.gz", trade_gz)):
        (mirror / sub).parent.mkdir(parents=True, exist_ok=True)
        (mirror / sub).write_bytes(b)
    return root


class Server:
    """A Range-capable static server with switchable faults."""

    def __init__(self, root):
        self.root = root
        self.requests = []
        self.mode = "ok"
        outer = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                outer.requests.append((self.path, self.headers.get("Range")))
                path = self.path
                if path.startswith("/real/"):
                    path = path[len("/real"):]
                elif outer.mode == "redirect":
                    # The address comes from the files served, not from the request.
                    served = ("/" + f.relative_to(outer.root).as_posix() for f in outer.root.rglob("*"))
                    target = next(("/real" + u for u in served if u == path), None)
                    if target is None:
                        self.send_error(404)
                        return
                    self.send_response(302)
                    self.send_header("Location", target)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                p = outer.root / path.lstrip("/")
                if not p.is_file():
                    self.send_error(404)
                    return
                body = p.read_bytes()
                rng = self.headers.get("Range")
                if rng and outer.mode != "ignore_range":
                    a, b = (int(x) for x in rng.split("=")[1].split("-"))
                    b = min(b, len(body) - 1)
                    part = body[a:b + 1]
                    self.send_response(206)
                    cr = {"cr_start": (a + 1, b, len(body)), "cr_end": (a, b - 1, len(body)),
                          "cr_total": (a, b, b)}.get(outer.mode, (a, b, len(body)))
                    self.send_header("Content-Range", "bytes %d-%d/%d" % cr)
                else:
                    part = body
                    self.send_response(200)
                self.send_header("Content-Length", str(len(part)))
                self.end_headers()
                cut = len(part) > 512 and (outer.mode == "truncate" or outer.mode == "truncate_range" and rng)
                self.wfile.write(part[:len(part) // 2] if cut else part)
                if cut:
                    self.close_connection = True

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}/files/"

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


@pytest.fixture
def server(archives):
    s = Server(archives)
    yield s
    s.close()


def sha(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


def test_fetch_reconciles_and_writes_manifest(server, tmp_path):
    dest = tmp_path / "out"
    paths = data.fetch_oxford("btc", START, minutes=2, dest=dest, base_url=server.base)
    final = dest / "btc_20251201_00_120s"
    assert [p.name for p in dest.iterdir()] == [final.name]
    assert len(paths) == 3 and all(Path(p).parent == final for p in paths)
    assert sorted(p.name for p in final.iterdir()) == sorted(
        f"btc_20251201_00_{s}" for s in ("book_diffs.jsonl.gz", "order_statuses.bin.gz",
                                         "trades.jsonl.gz", "manifest.json"))
    m = json.loads((final / "btc_20251201_00_manifest.json").read_text())
    assert m["schema"] == 1
    assert m["source"]["doi"] == data.OXFORD_DOI and m["source"]["license"] == "CC-BY-4.0"
    assert "Albers" in m["source"]["attribution"] and m["transformations"]
    assert m["window_seconds"] == 120 and m["coin"] == "BTC"
    for key, p in zip(("book_diffs", "order_statuses", "trades"), paths):
        assert m[key]["sha256"] == sha(p)
        assert m[key]["source_url"].startswith(server.base)

    # No trader field survives, no other coin, no rejected status.
    diffs = gzip.decompress(Path(paths[0]).read_bytes()).splitlines()
    assert diffs and not any(b'"user"' in d or b'"ETH"' in d for d in diffs)
    trades = gzip.decompress(Path(paths[2]).read_bytes()).splitlines()
    assert trades and all(set(json.loads(t)) == {"coin", "side", "time", "px", "sz", "side_info"} for t in trades)
    st = gzip.decompress(Path(paths[1]).read_bytes())
    assert len(st) % RECORD.size == 0
    assert all(st[i + 13] not in (0, 3, 6, 8, 15, 17) for i in range(0, len(st), RECORD.size))
    # Every kept record is the fixture's, byte for byte, in order.
    fixture = gzip.decompress(Path(hyperghost.fixture_paths()[1]).read_bytes())
    assert fixture.startswith(st)

    r = hyperghost.OxfordReplay(*paths, coin="BTC")
    assert r.report["events"] > 0


@pytest.mark.skipif(not EXTRACTOR.is_file(), reason="needs the repository's scripts/")
def test_same_bytes_as_extractor(server, archives, tmp_path):
    paths = data.fetch_oxford("BTC", datetime(2025, 12, 1, tzinfo=timezone.utc), minutes=2,
                              dest=tmp_path / "a", base_url=server.base)
    out = tmp_path / "b"
    if shutil.disk_usage(tmp_path).free < 2 * 1024**3:
        pytest.skip("the extractor refuses to run with less than 2 GB free")
    p = subprocess.run([sys.executable, "-I", str(EXTRACTOR), "--coin", "BTC", "--date", DATE, "--hour", "0",
                        "--seconds", "120", "--out", str(out), "--mirror", str(archives / "mirror")],
                       capture_output=True, text=True)
    assert p.returncode == 0, p.stderr
    for p in paths:
        assert sha(p) == sha(out / Path(p).name), Path(p).name
    ours = json.loads((Path(paths[0]).parent / "btc_20251201_00_manifest.json").read_text())
    theirs = json.loads((out / "btc_20251201_00_manifest.json").read_text())
    for key in ("status_ts_first_ns", "status_ts_cutoff_ns", "max_open_oid_in_window"):
        assert ours[key] == theirs[key]
    for key in ("records", "by_kind", "stopped_at", "oids_touched_before_new", "non_monotone_new_oids"):
        assert ours["book_diffs"][key] == theirs["book_diffs"][key]
    assert ours["trades"]["records_with_twap_id"] == theirs["trades"]["records_with_twap_id"]


@pytest.mark.parametrize("coin,start,minutes,match", [
    ("DOGE", START, 10, "no Oxford data for coin"),
    ("BTC", "2025-11-30T23:00Z", 10, "outside the data"),
    ("BTC", "2026-01-01T00:00Z", 10, "needs your own node"),
    ("SOL", datetime(2026, 6, 1, 12, tzinfo=timezone.utc), 10, "priority-fee cutover"),
    ("BTC", "2025-12-01T00:30Z", 10, "start of a UTC hour"),
    ("BTC", START, 0, "minutes"),
    ("BTC", START, 61, "minutes"),
    ("BTC", "not a time", 10, "ISO 8601"),
    ("ETH", "2025-12-18T16:00Z", 10, "known-bad Oxford hour .crossed_book"),
    ("SOL", "2025-12-09T12:00:00+00:00", 1, "known-bad Oxford hour .statuses_out_of_order"),
])
def test_refused_before_any_request(server, tmp_path, coin, start, minutes, match):
    with pytest.raises(ValueError, match=match) as e:
        data.fetch_oxford(coin, start, minutes=minutes, dest=tmp_path / "out", base_url=server.base)
    if match in ("no Oxford data for coin", "outside the data", "needs your own node", "priority-fee cutover"):
        assert "2025-12-01T00:00Z to 2025-12-31T23:00Z" in str(e.value)  # names what is available
    assert server.requests == []
    assert not (tmp_path / "out").exists()


def test_start_forms():
    # Naive is UTC; an aware time in another zone is converted.
    assert data._validate("eth", datetime(2025, 12, 9, 14), 10)[1] == datetime(2025, 12, 9, 14, tzinfo=timezone.utc)
    tokyo = timezone(timedelta(hours=9))
    assert data._validate("ETH", datetime(2025, 12, 9, 23, tzinfo=tokyo), 60)[1:] == (
        datetime(2025, 12, 9, 14, tzinfo=timezone.utc), 3590)
    assert data._validate("SOL", "2025-12-31T23:00:00+00:00", 5)[1].day == 31


def test_server_ignoring_range_fails_cleanly(server, tmp_path):
    server.mode = "ignore_range"
    dest = tmp_path / "out"
    with pytest.raises(data.FetchError, match="Range"):
        data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    assert list(dest.iterdir()) == []


@pytest.mark.parametrize("mode", ["truncate", "truncate_range"])
def test_truncated_body_fails_cleanly(server, tmp_path, mode):
    server.mode = mode  # the stream, or only the range reads, cut halfway
    dest = tmp_path / "out"
    with pytest.raises(data.FetchError, match="body ended|broke"):
        data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    assert list(dest.iterdir()) == []


@pytest.mark.parametrize("mode", ["cr_start", "cr_end", "cr_total"])
def test_mismatched_content_range_fails_cleanly(server, tmp_path, mode):
    # 206, but Content-Range names another start, another length, or a
    # total that cannot hold the requested range.
    server.mode = mode
    dest = tmp_path / "out"
    with pytest.raises(data.FetchError, match="Content-Range"):
        data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    assert list(dest.iterdir()) == []


def test_truncated_member_in_archive_fails_cleanly(archives, tmp_path):
    # The server is honest but the archive's member is cut short.
    root = tmp_path / "bad"
    for name in ("btc_orders_202512.tar.xz", "trades_2025_12.tar"):
        p = root / "files" / name / "content"
        p.parent.mkdir(parents=True)
        p.write_bytes((archives / "files" / name / "content").read_bytes())
    _, diff_gz, _ = source_members()
    p = root / "files" / "book_diffs_202512.tar" / "content"
    p.parent.mkdir(parents=True)
    p.write_bytes(tar_bytes([(f"{DATE}/ex0.gz", diff_gz[:len(diff_gz) // 50])]))
    s = Server(root)
    try:
        dest = tmp_path / "out"
        with pytest.raises(data.FetchError, match="truncated|ended|missing"):
            data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=s.base)
        assert list(dest.iterdir()) == []
    finally:
        s.close()


def test_coverage_is_json_and_names_the_limits():
    cov = data.coverage()
    json.dumps(cov)
    ox = next(c for c in cov if c["source"] == "oxford")
    assert ox["coins"] == ["BTC", "ETH", "SOL"]
    assert (ox["start"], ox["end"]) == ("2025-12-01T00:00:00Z", "2025-12-31T23:59:59Z")
    assert ox["license"] == "CC-BY-4.0" and ox["doi"] == "10.5281/zenodo.18184441"
    assert {c["paths"] for c in cov if c["source"] == "bundled"} >= {
        "hyperghost.fixture_paths()", "hyperghost.node_fixture_paths()"}
    node = next(c for c in cov if c["source"] == "your node")
    assert any("2026" in n for n in node["notes"])


def test_bad_hours_in_coverage_match_m9_table():
    ox = data.coverage()[0]
    listed = {(b["date"], b["hour"]): b["reason"] for b in ox["known_bad_hours"]}
    assert listed == data.KNOWN_BAD_HOURS and len(listed) == 13
    tsv = ROOT / "docs" / "m9-hours.tsv"
    if tsv.is_file():
        rows = [l.split("\t") for l in tsv.read_text().splitlines()[1:]]
        bad = {(r[1], int(r[2])): r[3].split(":", 1)[1] for r in rows if r[3].startswith("excluded:")}
        assert bad == data.KNOWN_BAD_HOURS
    assert all(c["schema"] == 1 for c in data.coverage())


def tree(d):
    return {str(p.relative_to(d)): sha(p) for p in sorted(d.rglob("*")) if p.is_file()}


def test_failed_publish_keeps_previous_set(server, tmp_path, monkeypatch):
    dest = tmp_path / "out"
    data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    before = tree(dest)

    def boom(*a, **k):
        raise OSError("disk went away")

    monkeypatch.setattr(os, "rename", boom)
    with pytest.raises(data.FetchError, match="disk went away"):
        data.fetch_oxford("BTC", START, minutes=1, dest=dest, base_url=server.base)
    monkeypatch.undo()
    assert tree(dest) == before  # same files, same bytes, no stray temporaries


def test_same_window_is_reused_without_requests(server, tmp_path):
    dest = tmp_path / "out"
    first = data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    n = len(server.requests)
    assert data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base) == first
    assert len(server.requests) == n
    # A tampered set is refused, not silently returned or overwritten.
    Path(first[2]).write_bytes(b"x")
    with pytest.raises(data.FetchError, match="SHA-256"):
        data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    assert len(server.requests) == n


def test_concurrent_publish_of_same_window(server, tmp_path, monkeypatch):
    # Another fetch publishes the same window while this one runs: this one
    # loses the rename, keeps the winner's set and leaves no temporaries.
    other = tmp_path / "other"
    won = Path(data.fetch_oxford("BTC", START, minutes=2, dest=other, base_url=server.base)[0]).parent
    dest = tmp_path / "out"
    real = os.rename

    def race(src, dst):
        shutil.copytree(won, dst)
        return real(src, dst)

    monkeypatch.setattr(os, "rename", race)
    paths = data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    monkeypatch.undo()
    assert [p.name for p in dest.iterdir()] == [won.name]
    assert tree(dest / won.name) == tree(won) and all(Path(p).is_file() for p in paths)


def test_max_bytes_aborts_cleanly(server, tmp_path):
    dest = tmp_path / "out"
    with pytest.raises(data.FetchError, match="max_bytes"):
        data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base, max_bytes=100_000)
    assert list(dest.iterdir()) == []
    with pytest.raises(ValueError, match="max_bytes"):
        data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base, max_bytes=0)


def test_malformed_input_is_a_fetch_error(tmp_path):
    stat_gz, diff_gz, trade_gz = source_members()
    body = gzip.decompress(diff_gz)
    i = body.index(b'"raw_book_diff":"remove"')
    bad = body[:i] + b'"raw_book_diff":{}' + body[i + len(b'"raw_book_diff":"remove"'):]
    root = tmp_path / "zenodo"
    write_archives(root, stat_gz, gz(bad), trade_gz)
    s = Server(root)
    try:
        dest = tmp_path / "out"
        with pytest.raises(data.FetchError, match="StopIteration"):
            data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=s.base)
        assert list(dest.iterdir()) == []
    finally:
        s.close()


def test_works_without_lzma_until_fetch(server, tmp_path):
    have = tmp_path / "have"
    first = data.fetch_oxford("BTC", START, minutes=2, dest=have, base_url=server.base)
    n = len(server.requests)
    code = (
        "import sys\n"
        "sys.modules['_lzma'] = None\n"
        "import hyperghost.data as d\n"
        "assert d.coverage()[0]['coins'] == ['BTC', 'ETH', 'SOL']\n"
        "assert 'lzma' not in sys.modules or sys.modules['lzma'] is None\n"
        "try:\n"
        "    d.fetch_oxford('BTC', '2025-12-01T00:00Z', minutes=1, dest=sys.argv[1])\n"
        "except d.FetchError as e:\n"
        "    assert 'lzma' in str(e), e\n"
        "    print('refused')\n"
        "print(list(d.fetch_oxford('BTC', '2025-12-01T00:00Z', minutes=2, dest=sys.argv[2],\n"
        "                          base_url=sys.argv[3])))\n"
        "assert 'lzma' not in sys.modules or sys.modules['lzma'] is None\n"
    )
    dest = tmp_path / "out"
    p = subprocess.run([sys.executable, "-I", "-c", code, str(dest), str(have), server.base],
                       capture_output=True, text=True)
    assert p.returncode == 0, p.stderr
    out = p.stdout.strip().splitlines()
    assert out[0] == "refused" and not dest.exists()
    assert out[1] == repr(list(first))  # the set on disk is reused without lzma
    assert len(server.requests) == n


def test_reuse_requires_the_same_request(server, tmp_path):
    dest = tmp_path / "out"
    paths = data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    man = Path(paths[0]).parent / "btc_20251201_00_manifest.json"
    good = man.read_text()
    n = len(server.requests)
    before = tree(dest)
    # Another source: the same window from another base_url is not reused.
    with pytest.raises(data.FetchError, match="base_url"):
        data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base + "mirror/")
    for edit, why in [({"schema": 999}, "schema"), ({"schema": True}, "schema"), ({"schema": 1.0}, "schema"),
                      ({"written_by": "someone"}, "written by"),
                      ({"window_seconds": 60}, "another window"), ({"coin": "ETH"}, "another window"),
                      ({"hour": 1}, "another window")]:
        man.write_text(json.dumps(dict(json.loads(good), **edit)))
        with pytest.raises(data.FetchError, match=why):
            data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    man.write_text("{not json")
    with pytest.raises(data.FetchError, match="cannot be read"):
        data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
    # A set fetched by 0.12.0 or earlier, under the project's old name.
    man.write_text(good.replace("hyperghost.data", "hl_replay.data"))
    assert "hl_replay.data" in man.read_text()
    assert data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base) == paths
    man.write_text(good)
    assert tree(dest) == before and len(server.requests) == n  # nothing fetched, nothing overwritten


@pytest.mark.skipif(os.name == "nt", reason="Windows has no Unix permission bits or umask")
def test_published_modes_follow_umask(server, tmp_path):
    old = os.umask(0o027)
    try:
        dest = tmp_path / "out"
        paths = data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=server.base)
        ref = tmp_path / "ref"
        os.mkdir(ref)
        with open(ref / "f", "w"):
            pass
    finally:
        os.umask(old)
    final = Path(paths[0]).parent
    assert final.stat().st_mode & 0o777 == ref.stat().st_mode & 0o777 == 0o750
    assert os.umask(old) == old  # the fetch read the umask without changing it
    for f in final.iterdir():
        assert f.stat().st_mode & 0o777 == (ref / "f").stat().st_mode & 0o777 == 0o640, f.name


@pytest.mark.skipif(os.name == "nt", reason="Windows has no Unix permission bits or umask")
@pytest.mark.parametrize("mask", [0o022, 0o027, 0o077])
def test_umask_probe_without_proc(tmp_path, monkeypatch, mask):
    def no_proc(*a, **k):
        raise FileNotFoundError

    monkeypatch.setattr(data, "open", no_proc, raising=False)  # as on macOS
    old = os.umask(mask)
    try:
        assert data._current_umask(tmp_path) == mask
    finally:
        os.umask(old)
    assert not list(tmp_path.iterdir())  # the probe is gone


def test_redirect_keeps_range(server, tmp_path):
    server.mode = "redirect"
    paths = data.fetch_oxford("BTC", START, minutes=2, dest=tmp_path / "out", base_url=server.base)
    assert all(Path(p).is_file() for p in paths)
    redirected = [(p, r) for p, r in server.requests if p.startswith("/real/")]
    assert any(r for p, r in redirected if p.endswith(".tar/content"))
    assert all(r for p, r in redirected if p.endswith(".tar/content"))  # every tar read stayed ranged


def test_quiet_tail_is_refused(tmp_path):
    # A `new` diff with no status in the window, about a third of the way in,
    # ends the diffs long before the 120 s cutoff: the inherited rule takes
    # that as data missing and refuses the window (fails safe).
    stat_gz, diff_gz, trade_gz = source_members()
    lines = gzip.decompress(diff_gz).split(b"\n")
    stray = b'{"user":"0x01","oid":1,"coin":"BTC","side":"A","px":"90326.0","raw_book_diff":{"new":{"sz":"1.0"}}}'
    lines.insert(len(lines) // 3, stray)
    root = tmp_path / "zenodo"
    write_archives(root, stat_gz, gz(b"\n".join(lines)), trade_gz)
    s = Server(root)
    try:
        dest = tmp_path / "out"
        with pytest.raises(data.FetchError, match="before the cutoff.*data missing"):
            data.fetch_oxford("BTC", START, minutes=2, dest=dest, base_url=s.base)
        assert list(dest.iterdir()) == []
    finally:
        s.close()


def test_status_xz_input_can_pause_without_ending_the_member(tmp_path):
    from types import SimpleNamespace

    def row(ts):
        fields = list(RECORD.unpack(bytes(RECORD.size)))
        fields[0], fields[3], fields[7] = ts, 1, 7
        return RECORD.pack(*fields)

    raw = row(1)
    archive = lzma.compress(tar_bytes([("s", gz(raw + row(1_000_000_001)))]))

    class Stream(io.BytesIO):
        def read(self):
            return super().read(1)

    def extract(payload, path):
        http = SimpleNamespace(open=lambda _: Stream(payload))
        return data._stream_statuses(http, "fixture", "s", 1, path, 1)

    path = tmp_path / "status.gz"
    assert extract(archive, path)["records"] == 1
    assert gzip.decompress(path.read_bytes()) == raw
    with pytest.raises(data.FetchError, match="truncated"):
        extract(archive[:len(archive) // 2], tmp_path / "short.gz")
