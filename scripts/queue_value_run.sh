#!/usr/bin/env bash
# Run the M14 queue-value twins over the M9 sample (docs/queue-value-plan.md)
# from the mirror written by scripts/mirror_oxford.py, in parallel, at low
# priority.
#
#   scripts/queue_value_run.sh <mirror dir> <out dir> [jobs]
#
# For each coin-hour of docs/m9-hours.tsv with status ok: extract it, check
# that the extract's SHA-256 values match the ones M9 recorded, reconcile it,
# check the queue model and write its twins (examples/queue_value_twins) as
# <out>/<COIN>_<YYYYMMDD>_<HH>.csv.gz, then delete the extract. An hour that
# fails is listed in <out>/failed.txt with its error, never dropped
# silently; rerun the script to retry it. Hours already done are skipped, but only in a directory
# whose run_manifest.txt matches this code and mirror (scripts/run_manifest.sh).
set -euo pipefail
mirror=$(realpath "$1"); out=$(realpath -m "$2"); jobs=${3:-4}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out/logs" "$out/tmp"
cargo build --release --example queue_value_twins --manifest-path "$repo/Cargo.toml" >/dev/null
bin="$repo/target/release/examples/queue_value_twins"
. "$repo/scripts/run_manifest.sh"
claim_out_dir "$out" "$repo" "$bin" "$mirror" queue_value_twins

one() {
  local coin=$1 day=$2 h=$3 sha_d=$4 sha_s=$5 sha_t=$6
  local hh; hh=$(printf %02d "$h")
  local name="${coin}_${day}_${hh}" lc; lc=$(echo "$coin" | tr A-Z a-z)
  [ -s "$out/$name.csv.gz" ] && return 0
  local tmp="$out/tmp/$name" p
  rm -rf "$tmp"
  p="$tmp/${lc}_${day}_${hh}"
  if python3 "$repo/scripts/extract_oxford_fixture.py" --fast --mirror "$mirror" --coin "$coin" \
        --date "$day" --hour "$h" --seconds 3590 --out "$tmp" > "$out/logs/$name.extract.log" 2>&1 \
     && echo "$sha_d  ${p}_book_diffs.jsonl.gz
$sha_s  ${p}_order_statuses.bin.gz
$sha_t  ${p}_trades.jsonl.gz" | sha256sum -c --quiet - > "$out/logs/$name.sha.log" 2>&1 \
     && "$bin" "${p}_book_diffs.jsonl.gz" "${p}_order_statuses.bin.gz" "${p}_trades.jsonl.gz" \
          "$coin" "$day" "$hh" "$out/$name.csv.gz.part" > "$out/logs/$name.log" 2>&1; then
    mv "$out/$name.csv.gz.part" "$out/$name.csv.gz"
    echo "$(date -u +%H:%M:%S) $(cat "$out/logs/$name.log")"
  else
    rm -f "$out/$name.csv.gz.part"
    echo "$name $(tail -q -n 1 "$out/logs/$name.log" "$out/logs/$name.sha.log" "$out/logs/$name.extract.log" 2>/dev/null | tr '\n' ' ')" >> "$out/failed.txt"
    echo "$(date -u +%H:%M:%S) FAILED $name"
  fi
  rm -rf "$tmp"
}
export -f one
export mirror out repo bin
# BTC hours are the largest; the TSV lists them first, so the tail is short.
awk -F'\t' 'NR > 1 && $4 == "ok" { print $1, $2, $3, $5, $6, $7 }' "$repo/docs/m9-hours.tsv" \
  | xargs -P "$jobs" -L 1 nice -n 19 bash -c 'one "$@"' _
echo "finished: $(ls "$out"/*.csv.gz 2>/dev/null | wc -l) hours, $(wc -l < "$out/failed.txt" 2>/dev/null || echo 0) failed"
