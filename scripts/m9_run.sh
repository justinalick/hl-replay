#!/usr/bin/env bash
# Run every coin-hour of the M9 sample (docs/m9-analysis-plan.md) from a
# mirror written by scripts/mirror_oxford.py, in parallel, at low priority.
#
#   scripts/m9_run.sh <mirror dir> <out dir> [jobs]
#
# For each hour: extract it (scripts/extract_oxford_fixture.py --mirror
# --fast), reconcile it, check the queue model and run the study
# (examples/study_sums), keep the sums and the extract's manifest (with the
# SHA-256 of each extract), and delete the extract. An hour that fails is
# listed in <out>/failed.txt with its error and never silently dropped; rerun
# the script to retry it. Hours already done are skipped, but only in a directory
# whose run_manifest.txt matches this code and mirror (scripts/run_manifest.sh).
set -euo pipefail
mirror=$(realpath "$1"); out=$(realpath -m "$2"); jobs=${3:-4}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out/manifests" "$out/logs" "$out/tmp"
cargo build --release --example study_sums --manifest-path "$repo/Cargo.toml" >/dev/null
bin="$repo/target/release/examples/study_sums"
. "$repo/scripts/run_manifest.sh"
claim_out_dir "$out" "$repo" "$bin" "$mirror" study_sums
days=$(python3 -c "import json;print(' '.join(json.load(open('$mirror/book_diffs.manifest.json'))['days']))")

one() {
  local coin=$1 day=$2 h=$3
  local hh; hh=$(printf %02d "$h")
  local name="${coin}_${day}_${hh}" lc; lc=$(echo "$coin" | tr A-Z a-z)
  [ -s "$out/$name.json" ] && return 0
  local tmp="$out/tmp/$name"
  rm -rf "$tmp"
  if python3 "$repo/scripts/extract_oxford_fixture.py" --fast --mirror "$mirror" --coin "$coin" \
        --date "$day" --hour "$h" --seconds 3590 --out "$tmp" > "$out/logs/$name.extract.log" 2>&1 \
     && "$bin" "$tmp/${lc}_${day}_${hh}_book_diffs.jsonl.gz" "$tmp/${lc}_${day}_${hh}_order_statuses.bin.gz" \
          "$tmp/${lc}_${day}_${hh}_trades.jsonl.gz" "$coin" "$name" > "$out/$name.json.part" 2> "$out/logs/$name.study.log"; then
    mv "$tmp/${lc}_${day}_${hh}_manifest.json" "$out/manifests/$name.json"
    mv "$out/$name.json.part" "$out/$name.json"
    echo "$(date -u +%H:%M:%S) done $name"
  else
    rm -f "$out/$name.json.part"
    echo "$name $(tail -n 1 "$out/logs/$name.study.log" "$out/logs/$name.extract.log" 2>/dev/null | tr '\n' ' ')" >> "$out/failed.txt"
    echo "$(date -u +%H:%M:%S) FAILED $name"
  fi
  rm -rf "$tmp"
}
export -f one
export mirror out repo bin
# BTC hours are the largest; start them first so the tail is short.
for coin in BTC ETH SOL; do for d in $days; do for h in $(seq 0 23); do echo "$coin $d $h"; done; done; done \
  | xargs -P "$jobs" -L 1 bash -c 'one "$@"' _
echo "finished: $(ls "$out"/*.json 2>/dev/null | wc -l) hours, $(wc -l < "$out/failed.txt" 2>/dev/null || echo 0) failed"
