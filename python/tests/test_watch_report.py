import json
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "watch_report.py"


def metrics(t, matched):
    return dict(kind="metrics", t=t, health=200, values=dict(
        hyperghost_head_block_time_seconds=t - .25,
        hyperghost_serving=1, hyperghost_healthy=1,
        hyperghost_blocks_since_verified=5,
        hyperghost_checkpoint_mismatches_total=0,
        hyperghost_stops_total=0,
        hyperghost_checkpoints_matched_total=matched,
    ))


@pytest.fixture
def rows():
    return [metrics(100, 0), dict(kind="compare", t=110, equal=True, coin="SOL"),
            metrics(110, 1), metrics(120, 1)]


def run(tmp_path, rows, *extra):
    path = tmp_path / "watch.jsonl"
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))
    return subprocess.run([
        sys.executable, str(SCRIPT), str(path), "--coin", "SOL",
        "--max-age-ms", "250", "--max-unverified", "5", "--min-seconds", "20",
        "--max-gap-seconds", "10", "--max-compare-seconds", "10", *extra,
    ], capture_output=True, text=True)


def test_limits_inclusive(tmp_path, rows):
    result = run(tmp_path, rows)
    assert result.returncode == 0
    report = json.loads(result.stdout)
    assert report["passed"] and report["age_ms"] == dict(p50=250, p99=250, max=250)
    assert report["comparisons"]["SOL"] == dict(count=1, max_gap_seconds=10)


@pytest.mark.parametrize("key,value,reason", [
    ("head_block_time_seconds", 109, "stale"),
    ("head_block_time_seconds", 111, "future_head"),
    ("blocks_since_verified", 6, "too_far_from_checkpoint"),
    ("healthy", 0, "not_ready"),
    ("checkpoint_mismatches_total", 1, "mismatch_counter_nonzero"),
    ("stops_total", 1, "stop_counter_nonzero"),
    ("checkpoints_matched_total", 2, "counter_reset"),
    ("head_block_time_seconds", float("nan"), "missing_or_invalid_metrics"),
])
def test_bad_sample(tmp_path, rows, key, value, reason):
    rows[2]["values"]["hyperghost_" + key] = value
    result = run(tmp_path, rows)
    assert result.returncode == 1
    assert json.loads(result.stdout)["failures"][reason] == 1


def test_missing_coverage(tmp_path, rows):
    rows.pop(2)
    rows[1]["equal"] = False
    rows[-1]["values"] = {}
    result = run(tmp_path, rows, "--coin", "BTC")
    assert result.returncode == 1
    assert set(json.loads(result.stdout)["failures"]) == {
        "comparison_failed", "scrape_gap", "scrape_failed", "no_new_checkpoint",
        "comparison_gap_SOL", "comparison_gap_BTC",
    }


def test_gaps_at_edges(tmp_path, rows):
    rows[1]["t"] = 109
    assert json.loads(run(tmp_path, rows).stdout)["failures"] == {"comparison_gap_SOL": 1}


def test_invalid_input(tmp_path, rows):
    assert run(tmp_path, rows, "--max-age-ms", "nan").returncode == 2
    assert run(tmp_path, rows[::-1]).returncode == 2
    assert run(tmp_path, []).returncode == 2
