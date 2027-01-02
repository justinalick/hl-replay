"""Never combine a session's display state with a replacement database."""

from contextlib import closing

import pytest

from hl_market import replay, store, web


def record(path, px):
    with closing(store.open_db(path, True)) as db:
        store.append(db, [
            ("BTC", "book", i, i, dict(bids=[[px, 1]], asks=[[px + 1, 1]]))
            for i in (1, 2)
        ])


@pytest.mark.parametrize("viewer", [web.Tape, replay.Replay])
@pytest.mark.parametrize("route", ["/meta", "/data", "/orders", "/analysis"])
def test_tape_replacement(tmp_path, viewer, route):
    path, other = tmp_path / "original", tmp_path / "second"
    record(path, 10)
    tape = viewer(path)
    q = {"coin": ["BTC"], "seq": ["2"], "side": ["buy"], "quantity": ["1"]}
    before = tape.api("/data", q)
    record(other, 20)
    other.replace(path)
    assert before != viewer(path).api("/data", q)
    with pytest.raises(ValueError, match="tape changed"):
        tape.api(route, q)


@pytest.mark.parametrize("viewer", [web.Tape, replay.Replay])
def test_append_preserves_identity(tmp_path, viewer):
    path = tmp_path / "tape"
    record(path, 10)
    tape = viewer(path)
    with closing(store.open_db(path, True)) as db:
        store.append(db, [("BTC", "gap", 3, None, {})])
    rows = tape.api("/data", {"coin": ["BTC"]})["events"]
    assert len(rows) == (3 if viewer is web.Tape else 2)


def test_rejected_swap_cannot_poison_restored_view(tmp_path, monkeypatch):
    a, b, path = tmp_path / "a", tmp_path / "b", tmp_path / "current"
    record(a, 10)
    record(b, 20)
    try:
        path.symlink_to(a)
    except OSError as exc:
        pytest.skip(str(exc))
    tape = web.Tape(path)
    original = web.open_db

    def rotate(p):
        path.unlink()
        path.symlink_to(b)
        return original(p)

    with monkeypatch.context() as patch:
        patch.setattr(web, "open_db", rotate)
        with pytest.raises(ValueError, match="tape changed"):
            tape.data("BTC", 0)
    path.unlink()
    path.symlink_to(a)
    with pytest.raises(ValueError, match="tape changed"):
        tape.data("BTC", 0)
    assert web.Tape(path).data("BTC", 0)["events"]


def test_final_identity_check_still_owns_scanner(tmp_path, monkeypatch):
    from concurrent.futures import ThreadPoolExecutor

    path = tmp_path / "a"
    record(path, 10)
    tape = web.Tape(path)
    original = web.os.path.samestat
    probes = []

    def peer():
        if tape.lock.acquire(blocking=False):
            tape.lock.release()
            return True
        return False

    def verify(a, b):
        if a is tape.identity:
            probes.append(pool.submit(peer).result(timeout=5))
        return original(a, b)

    with ThreadPoolExecutor(max_workers=1) as pool:
        monkeypatch.setattr(web.os.path, "samestat", verify)
        tape.data("BTC", 0)
    assert probes and not probes[-1]


def test_unverifiable_final_read_retires_view(tmp_path, monkeypatch):
    path = tmp_path / "a"
    record(path, 10)
    tape = web.Tape(path)
    original = type(path).stat

    def unavailable(p, *args, **kwargs):
        if p == path and tape.cursor:
            raise PermissionError("recording unavailable")
        return original(p, *args, **kwargs)

    with monkeypatch.context() as patch:
        patch.setattr(type(path), "stat", unavailable)
        with pytest.raises(ValueError, match="tape changed"):
            tape.data("BTC", 0)
    with pytest.raises(ValueError, match="tape changed"):
        tape.data("BTC", 0)
