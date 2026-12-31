"""No real-time waits, node or external account required."""

import os
from pathlib import Path

import pytest


@pytest.fixture
def service(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts"))
    import service_evidence
    return service_evidence


@pytest.fixture
def logs(service):
    plan = dict(max_age_ms=500, max_unverified=9000, max_gap_seconds=60,
                max_compare_seconds=720, max_checkpoint_seconds=720,
                coins=["SOL"], memory_limit=5000, max_growth=100, clients=2, buffer_bytes=500)
    host = [dict(kind="plan", limits=plan, t=99, mono=99)]
    watch = []
    for i in range(1441):
        t = 100 + i * 60
        process = dict(pid=10, start=1, peak=2000, rss=1700)
        host.append(dict(t=t, mono=t, kind="sample", server=process, node=dict(process, pid=11),
                         watcher=dict(process, pid=12), disk=dict(ops=i, ms=i), peers=4,
                         checkpoint_writes=[[t, 20]] if i % 10 == 0 else []))
        v = dict(hyperghost_serving=1, hyperghost_healthy=1,
                 hyperghost_head_block_time_seconds=t-.25,
                 hyperghost_stops_total=0, hyperghost_blocks_since_verified=100,
                 hyperghost_bad_checkpoints_total=0, hyperghost_checkpoint_mismatches_total=0,
                 hyperghost_checkpoints_matched_total=i//10, hyperghost_blocks_total=i*10,
                 process_resident_memory_bytes=1700)
        for part in ("books", "books_at_checkpoint", "copy_hashes", "timings",
                     "events_since_checkpoint", "lines"):
            v[f'hyperghost_memory_bytes{{part="{part}"}}'] = 100
        v['hyperghost_read_ahead_bytes{stream="fills"}'] = 20
        watch.append(dict(kind="metrics", t=t, health=200, values=v))
        if i % 10 == 0:
            watch.append(dict(t=t, kind="compare", coin="SOL", equal=True))
    host.append(dict(kind="end", t=t+1, mono=t+1, status=0))
    return host, watch


def test_synthetic_day(service, logs):
    report = service.evaluate(*logs, True)
    assert report["passed"] and len(report["floors"]) == 144
    assert report["projected_bytes"] == 3000
    assert report["growth"]["rss"] == 0
    assert report["floors"][0]["residual"] == 1100
    assert not service.evaluate(*logs, False)["passed"]


@pytest.mark.parametrize("field,value,reason", [
    ("hyperghost_blocks_total", 0, "counter_reset"),
    ("hyperghost_bad_checkpoints_total", 1, "bad_checkpoint"),
    ("hyperghost_checkpoints_matched_total", 20, "unobserved_checkpoint"),
    ("process_resident_memory_bytes", 4001, "memory_limit"),
    ("hyperghost_head_block_time_seconds", 0, "stale"),
])
def test_service_failures(service, logs, field, value, reason):
    host, watch = logs
    [r for r in watch if r["kind"] == "metrics"][100]["values"][field] = value
    assert reason in service.evaluate(host, watch, True)["failures"]


def test_a_failed_scrape_is_not_a_counter_reset(service, logs):
    host, watch = logs
    rows = [r for r in watch if r["kind"] == "metrics"]
    rows[100].update(values={}, metrics_error="metrics request failed (0)")
    report = service.evaluate(host, watch, True)
    assert {"scrape_failed", "missing_telemetry"} <= set(report["failures"])
    assert "counter_reset" not in report["failures"] and report["counter_resets"] == []
    # A restart that the failed scrape hid still shows at the next sample.
    rows[101]["values"]["hyperghost_blocks_total"] = 0
    report = service.evaluate(host, watch, True)
    assert [r["counter"] for r in report["counter_resets"]] == ["hyperghost_blocks_total"]


def test_missing_peer_and_restart(service, logs):
    host, watch = logs
    host[10]["server"] = dict(host[10]["server"], start=3)
    host[20]["peers"] = 0
    del host[30]
    errors = service.evaluate(host, watch, True)["failures"]
    assert {"server_restart", "host_gap_or_clock_step", "no_peers"} <= set(errors)


def test_optional_memory_series_cannot_mask_missing_base_gauge(service, logs):
    host, watch = logs
    for row in watch:
        if row["kind"] == "metrics":
            values = row["values"]
            values['hyperghost_memory_bytes{part="order_statuses"}'] = 21
    assert service.evaluate(host, watch, True)["passed"]
    del watch[0]["values"]['hyperghost_memory_bytes{part="books_at_checkpoint"}']
    assert "missing_telemetry" in service.evaluate(host, watch, True)["failures"]


def test_growth_and_incomplete_coverage(service, logs):
    host, watch = logs
    for row in watch[-350:]:
        if row["kind"] == "metrics":
            row["values"]["process_resident_memory_bytes"] += 200
    host[0]["limits"]["coins"].append("xyz:GOLD")
    errors = service.evaluate(host, watch, True)["failures"]
    assert {"rss_growth", "comparison_gap_xyz:GOLD"} <= set(errors)


def test_truncated_or_short(service, logs):
    host, watch = logs
    with pytest.raises(ValueError):
        service.evaluate(host[:-1], watch, True)
    assert "too_short" in service.evaluate(host, watch[:-10], True)["failures"]


def test_snapshots_and_disk(service, logs):
    host, watch = logs
    for r in host[1:-1]:
        r["checkpoint_writes"] = []
    host[50]["disk"]["ops"] = 0
    errors = service.evaluate(host, watch, True)["failures"]
    assert {"checkpoint_writes_unobserved", "disk_counter_reset"} <= set(errors)


def test_plan_validation(service, logs):
    plan = logs[0][0]["limits"]
    for update in (dict(clients=20), dict(max_growth=True), dict(max_gap_seconds=120)):
        with pytest.raises(ValueError):
            service.validate(dict(plan, **update))


@pytest.mark.skipif(not Path("/proc/self/status").exists(), reason="Linux")
def test_process_fields(service):
    info = service.process(os.getpid())
    assert info["peak"] >= info["rss"] > 0
    assert info["start"] > 0


def test_only_published_checkpoint_candidates_count_as_writes(service, logs, tmp_path, monkeypatch):
    import json
    from types import SimpleNamespace
    from unittest.mock import MagicMock

    plan = logs[0][0]["limits"]
    args = SimpleNamespace(directory=tmp_path / "run", checkpoints=tmp_path / "ck",
                           node=10, server=11, port=8000, metrics_port=9184, device="disk")
    args.checkpoints.mkdir()
    monkeypatch.setattr(service, "client_limits", lambda pid: (2, 500))
    monkeypatch.setattr(service, "process", lambda pid: {})
    monkeypatch.setattr(service, "peers", lambda pid: 1)
    monkeypatch.setattr(service, "disk", lambda device: {"ops": 1, "ms": 1})
    child = MagicMock(pid=12, returncode=0)
    child.__enter__.return_value = child
    child.poll.side_effect = [None, None, None, None, None, 0, 0]
    monkeypatch.setattr(service.subprocess, "Popen", lambda cmd: child)
    pending = args.checkpoints / "123456.l4_snapshot.json.tmp"

    def between_samples(_):
        if pending.exists():
            pending.rename(args.checkpoints / "123456.l4_snapshot.json")
        else:
            for name in (pending.name, "watch.log", "replica_cmds_123456", "123457.json"):
                (args.checkpoints / name).write_bytes(b"" if name == "123457.json" else b"[1]")

    monkeypatch.setattr(service.time, "sleep", between_samples)
    service.capture(args, plan)
    rows = [json.loads(line) for line in (args.directory / "host.jsonl").read_text().splitlines()]
    assert [len(r["checkpoint_writes"]) for r in rows if r["kind"] == "sample"] == [0, 0, 1]
