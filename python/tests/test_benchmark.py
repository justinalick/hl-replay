import csv
import io

from hl_replay.benchmark import benchmark


def test_pack(tmp_path):
    hours = list(csv.DictReader(io.StringIO(benchmark())))
    files = list(csv.DictReader(io.StringIO(benchmark("inputs"))))
    assert len(hours) == 120 and len(files) == 360
    name = files[0]["extract"]
    (tmp_path / name).write_bytes(b"corrupt")
    inventory = benchmark("verify", directory=tmp_path)
    assert inventory["mismatches"] == [name] and len(inventory["missing"]) == 359
