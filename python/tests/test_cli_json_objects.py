"""Validate the raw research CLI arguments before loading a recording."""

import json
import sys

import pytest

from hyperghost import __main__ as cli


@pytest.mark.parametrize("field", ["--source", "--options"])
@pytest.mark.parametrize(
    "bad",
    [
        "[]",
        "null",
        '{"kind":"archive","kind":"node"}',
        '{"bucket":{"fee":1,"fee":2}}',
        '{"fee":NaN}',
        '{"fee":1e999}',
    ],
)
def test_unambiguous_objects_only(monkeypatch, tmp_path, capsys, field, bad):
    path = tmp_path / "source.json"
    path.write_text(bad if field == "--source" else '{"kind":"node"}')
    options = bad if field == "--options" else "{}"
    monkeypatch.setattr(
        sys, "argv", ["hyperghost", "quality", "--source", str(path), "--options", options]
    )
    monkeypatch.setattr(cli, "NodeReplay", lambda **kw: pytest.fail("opened replay"))
    monkeypatch.setattr(cli.NodeReplay, "from_archive", None, raising=False)
    with pytest.raises(SystemExit) as e:
        cli.main()
    assert e.value.code == 2
    output = capsys.readouterr()
    assert not output.out and field in output.err.split("error:")[-1]


def test_objects_reach_the_command(monkeypatch, tmp_path, capsys):
    path = tmp_path / "source.json"
    path.write_text('{"kind":"node","coin":"SOL"}')
    monkeypatch.setattr(
        sys, "argv", ["hyperghost", "quality", "--source", str(path), "--options", '{"x":2.5}']
    )
    monkeypatch.setattr(cli, "NodeReplay", lambda **kw: kw)
    monkeypatch.setattr(cli.NodeReplay, "from_archive", None, raising=False)
    monkeypatch.setattr(cli, "quality", lambda r, x: {**r, "x": x})
    cli.main()
    assert json.loads(capsys.readouterr().out) == {"coin": "SOL", "x": 2.5}
