"""hl_replay.data.fetch_node against a local mirror built from the bundled
SOL fixture: served over HTTP and read as a directory. No network."""

import functools
import hashlib
import json
import shutil
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

import hl_replay
from hl_replay import data

DAY = "2026-12-16"


def sha(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


@pytest.fixture(scope="module")
def mirror(tmp_path_factory):
    """A one-interval archive in the layout scripts/build_dataset.py writes."""
    root = tmp_path_factory.mktemp("mirror")
    d = root / f"sol-{DAY}"
    d.mkdir()
    fx = hl_replay.node_fixture_paths()
    files = []
    for stream in ("diffs", "fills"):
        p = Path(fx[stream])
        shutil.copy(p, d / p.name)
        files.append({"stream": stream, "path": p.name, "from": 1260150001, "to": 1260160000,
                      "bytes": p.stat().st_size, "sha256": sha(p)})
    for h, c in zip((1260150000, 1260160000), fx["checkpoints"]):
        p = Path(c)
        shutil.copy(p, d / p.name)
        files.append({"stream": "checkpoint", "path": p.name, "height": h,
                      "bytes": p.stat().st_size, "sha256": sha(p)})
    m = {"format": "hl-replay-dataset", "version": 1, "market": "SOL", "day": DAY,
         "from_block": 1260150001, "to_block": 1260160000, "sz_decimals": 2, "files": files}
    (d / "manifest.json").write_text(json.dumps(m))
    return root


@pytest.fixture(scope="module")
def http(mirror):
    handler = functools.partial(SimpleHTTPRequestHandler, directory=str(mirror))
    handler.log_message = lambda *a: None
    httpd = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    t = threading.Thread(target=httpd.serve_forever, daemon=True)
    t.start()
    yield f"http://127.0.0.1:{httpd.server_address[1]}"
    httpd.shutdown()


def fixture_replay():
    return hl_replay.NodeReplay(**hl_replay.node_fixture_paths())


@pytest.mark.parametrize("kind", ["http", "dir"])
def test_fetch_replays_like_the_fixture(kind, http, mirror, tmp_path):
    base = http if kind == "http" else mirror
    paths = data.fetch_node("SOL", DAY, tmp_path, base_url=base)
    assert paths["coin"] == "SOL" and paths["sz_decimals"] == 2 and paths["statuses"] is None
    r = hl_replay.NodeReplay(**paths)
    want = fixture_replay().report
    assert r.report == want
    assert r.report["checkpoints_checked"] == 1
    assert (tmp_path / f"sol-{DAY}" / "manifest.json").exists()
    assert not list((tmp_path / f"sol-{DAY}").glob(".*.part"))


def test_a_second_fetch_keeps_good_files(http, tmp_path):
    p1 = data.fetch_node("SOL", DAY, tmp_path, base_url=http)
    before = {f: Path(f).stat().st_mtime_ns for f in p1["diffs"] + p1["checkpoints"]}
    p2 = data.fetch_node("SOL", DAY, tmp_path, base_url=http)
    assert p1 == p2
    assert before == {f: Path(f).stat().st_mtime_ns for f in p2["diffs"] + p2["checkpoints"]}


def test_a_damaged_mirror_is_refused(mirror, tmp_path):
    bad = tmp_path / "bad"
    shutil.copytree(mirror, bad)
    m = json.loads((bad / f"sol-{DAY}" / "manifest.json").read_text())
    victim = bad / f"sol-{DAY}" / m["files"][0]["path"]
    b = bytearray(victim.read_bytes())
    b[100] ^= 1
    victim.write_bytes(bytes(b))
    with pytest.raises(data.FetchError, match="damaged or changed"):
        data.fetch_node("SOL", DAY, tmp_path / "out", base_url=bad)
    assert not (tmp_path / "out" / f"sol-{DAY}" / victim.name).exists()
    assert not list((tmp_path / "out" / f"sol-{DAY}").glob(".*"))


@pytest.mark.parametrize("path", ["../../evil", "C:evil", "C:\\evil", "/evil", ".evil", "", 7])
def test_unsafe_paths_in_a_manifest_are_refused(mirror, tmp_path, path):
    bad = tmp_path / "bad"
    shutil.copytree(mirror, bad)
    mp = bad / f"sol-{DAY}" / "manifest.json"
    m = json.loads(mp.read_text())
    m["files"][0]["path"] = path
    mp.write_text(json.dumps(m))
    with pytest.raises(data.FetchError, match="unsafe path"):
        data.fetch_node("SOL", DAY, tmp_path / "out", base_url=bad)
    assert not (tmp_path / "evil").exists()


def test_a_plain_http_mirror_is_refused_off_this_machine(tmp_path):
    with pytest.raises(data.FetchError, match="https://"):
        data.fetch_node("SOL", DAY, tmp_path, base_url="http://mirror.example/hl")


def test_coverage_promises_no_dataset():
    cov = data.coverage()
    text = json.dumps(cov).lower()
    for promise in ("not yet published", "until it is published", "open 2026 dataset", "zenodo.org/records/0"):
        assert promise not in text
    mirror_entry = next(c for c in cov if c["source"] == "node archive mirror")
    assert mirror_entry["start"] is None and mirror_entry["end"] is None
    assert any("distributes no node data" in n for n in mirror_entry["notes"])
    assert not [c for c in cov if c["source"] == "hl-replay node dataset"]
    assert data.NODE_DATASET_URL is None and data.NODE_ARCHIVES == ()
    assert mirror_entry["coins"] == []


def test_errors_say_what_to_do(mirror, tmp_path):
    with pytest.raises(data.FetchError, match="no default address.*distributes no node data.*base_url"):
        data.fetch_node("SOL", DAY, tmp_path)
    with pytest.raises(data.FetchError, match="no archive btc-2026-12-16"):
        data.fetch_node("BTC", DAY, tmp_path, base_url=mirror)
    with pytest.raises(ValueError, match="YYYY-MM-DD"):
        data.fetch_node("SOL", "16/12/2026", tmp_path, base_url=mirror)
    with pytest.raises(ValueError, match="outside the archive"):
        data.fetch_node("SOL", DAY, tmp_path, base_url=mirror, blocks=(1, 2))


def test_blocks_selects_the_covering_intervals(mirror, tmp_path):
    p = data.fetch_node("SOL", DAY, tmp_path, base_url=mirror, blocks=(1260155000, 1260155001))
    assert len(p["diffs"]) == 1 and len(p["checkpoints"]) == 2
