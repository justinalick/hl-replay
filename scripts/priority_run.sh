#!/usr/bin/env bash
# Run the M16 priority-rule sums over the M9 sample (docs/priority-rules-plan.md)
# from the mirror written by scripts/mirror_oxford.py, in parallel, at low
# priority.
#
#   scripts/priority_run.sh <mirror dir> <out dir> [jobs]
#
# For each coin-hour of docs/m9-hours.tsv with status ok: extract it, check
# that the extract's SHA-256 values match the ones M9 recorded, reconcile it,
# check the queue model and write its sums (examples/priority_sums) as
# <out>/<COIN>_<YYYYMMDD>_<HH>.json, then delete the extract. An hour that
# fails is listed in <out>/failed.txt with its error, never dropped
# silently; rerun the script to retry it. Hours already done are skipped, but only in a directory
# whose run_manifest.txt matches this code and mirror (scripts/run_manifest.sh).
set -euo pipefail
mirror=$(realpath "$1"); out=$(realpath -m "$2"); jobs=${3:-4}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out/logs" "$out/tmp"
cargo build --release --example priority_sums --manifest-path "$repo/Cargo.toml" >/dev/null
bin="$repo/target/release/examples/priority_sums"
. "$repo/scripts/run_manifest.sh"
claim_out_dir "$out" "$repo" "$bin" "$mirror" priority_sums

one() {
  local coin=$1 day=$2 h=$3 sha_d=$4 sha_s=$5 sha_t=$6
  local hh; hh=$(printf %02d "$h")
  local name="${coin}_${day}_${hh}" lc; lc=$(echo "$coin" | tr A-Z a-z)
  [ -s "$out/$name.json" ] && return 0
  local tmp="$out/tmp/$name" p
  rm -rf "$tmp"
  p="$tmp/${lc}_${day}_${hh}"
  if python3 "$repo/scripts/extract_oxford_fixture.py" --fast --mirror "$mirror" --coin "$coin" \
        --date "$day" --hour "$h" --seconds 3590 --out "$tmp" > "$out/logs/$name.extract.log" 2>&1 \
     && echo "$sha_d  ${p}_book_diffs.jsonl.gz
$sha_s  ${p}_order_statuses.bin.gz
$sha_t  ${p}_trades.jsonl.gz" | sha256sum -c --quiet - > "$out/logs/$name.sha.log" 2>&1 \
     && "$bin" "${p}_book_diffs.jsonl.gz" "${p}_order_statuses.bin.gz" "${p}_trades.jsonl.gz" \
          "$coin" "$name" > "$out/$name.json.part" 2> "$out/logs/$name.log"; then
    mv "$out/$name.json.part" "$out/$name.json"
    echo "$(date -u +%H:%M:%S) done $name"
  else
    rm -f "$out/$name.json.part"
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
echo "finished: $(ls "$out"/*.json 2>/dev/null | wc -l) hours, $(wc -l < "$out/failed.txt" 2>/dev/null || echo 0) failed"
