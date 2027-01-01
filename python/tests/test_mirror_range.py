"""Drive curl's stdout pipe with a local process instead of a server."""

import importlib.util
import subprocess
import sys
from pathlib import Path

import pytest


@pytest.fixture
def mirror(monkeypatch):
    path = Path(__file__).resolve().parents[2] / "scripts" / "mirror_oxford.py"
    spec = importlib.util.spec_from_file_location("mirror_oxford", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    popen = subprocess.Popen
    responses = []

    def curl(args, **kwargs):
        assert args[0] == "curl"
        assert args[args.index("-r") + 1] == "2-5"
        headers, body, code = responses.pop(0)
        if "--include" in args:
            body = headers + body
        return popen([sys.executable, "-c", f"import sys; sys.stdout.buffer.write({body!r}); sys.exit({code})"],
                     **kwargs)

    monkeypatch.setattr(module.subprocess, "Popen", curl)
    monkeypatch.setattr(module.time, "sleep", lambda delay: None)
    return module, responses


VALID = b"HTTP/2 206\r\ncontent-range: bytes 2-5/8\r\n\r\n"


@pytest.mark.parametrize("header", [
    b"HTTP/2 200\r\n\r\n",
    b"HTTP/2 206\r\n\r\n",
    VALID.replace(b"2-5", b"0-3"),
    VALID.replace(b"2-5/8", b"2-5/5"),
    VALID[:-2] + b"Content-Range: bytes 1-4/8\r\n\r\n",
])
def test_same_length_wrong_range(mirror, header):
    script, responses = mirror
    responses.append((header, b"oops", 0))
    with pytest.raises(SystemExit, match="range 2-5 failed"):
        script.get_range("orders", 2, 5, tries=1)


@pytest.mark.parametrize("bad", [(b"abc", 0), (b"extra", 0), (b"oops", 18)])
def test_retry_after_failed_transfer(mirror, bad):
    script, responses = mirror
    redirect = b"HTTP/1.1 302 Found\r\nLocation: /archive\r\n\r\n"
    responses.extend([(VALID, *bad), (redirect + VALID, b"ok\x00\n", 0)])
    assert script.get_range("orders", 2, 5, tries=2) == b"ok\x00\n"
