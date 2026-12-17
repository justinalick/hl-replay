#!/usr/bin/env bash
# Run the fidelity sample (docs/fidelity-plan.md, section 2) from a mirror
# written by scripts/mirror_oxford.py, in parallel, at low priority.
#
#   scripts/fidelity_run.sh <mirror dir> <out dir> [jobs]
#
# For each of the 120 coin-hours: extract it (scripts/extract_oxford_fixture.py
# --mirror --fast), run examples/holdout_sums on it (which reconciles it
# first), keep its output gzipped and the extract's manifest (with the SHA-256
# of each extract, checked later against docs/m9-hours.tsv), and delete the
# extract. An hour that fails is listed in <out>/failed.txt with its error and
# never silently dropped; rerun the script to retry it. Hours already done are
# skipped, but only in a directory whose run_manifest.txt matches this code
# and mirror (scripts/run_manifest.sh).
set -euo pipefail
mirror=$(realpath "$1"); out=$(realpath -m "$2"); jobs=${3:-4}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out/manifests" "$out/logs" "$out/tmp"
# HLR_FIDELITY_EXAMPLE=holdout_visibility runs the exploratory follow-up
# (docs/fidelity.md) on the same orders instead.
ex=${HLR_FIDELITY_EXAMPLE:-holdout_sums}
cargo build --release --example "$ex" --manifest-path "$repo/Cargo.toml" >/dev/null
bin="$repo/target/release/examples/$ex"
. "$repo/scripts/run_manifest.sh"
claim_out_dir "$out" "$repo" "$bin" "$mirror" "$ex"

# The sample, as fixed in docs/fidelity-plan.md section 2.
hours=(
  "20251202 6 12 19 23" "20251209 2 6 7 9" "20251211 5 10 15 19" "20251212 3 9 11 19"
  "20251214 2 6 10 20" "20251218 3 5 6 10" "20251221 1 3 9 21" "20251226 3 5 6 9"
  "20251230 2 4 12 16" "20251231 3 6 11 19"
)

one() {
  set -o pipefail
  local coin=$1 day=$2 h=$3
  local hh; hh=$(printf %02d "$h")
  local name="${coin}_${day}_${hh}" lc; lc=$(echo "$coin" | tr A-Z a-z)
  [ -s "$out/$name.json.gz" ] && return 0
  local tmp="$out/tmp/$name"
  rm -rf "$tmp"
  if python3 "$repo/scripts/extract_oxford_fixture.py" --fast --mirror "$mirror" --coin "$coin" \
        --date "$day" --hour "$h" --seconds 3590 --out "$tmp" > "$out/logs/$name.extract.log" 2>&1 \
     && "$bin" "$tmp/${lc}_${day}_${hh}_book_diffs.jsonl.gz" "$tmp/${lc}_${day}_${hh}_order_statuses.bin.gz" \
          "$tmp/${lc}_${day}_${hh}_trades.jsonl.gz" "$coin" "$name" 20000 2> "$out/logs/$name.log" \
          | gzip -n -9 > "$out/$name.json.gz.part" \
     && gzip -t "$out/$name.json.gz.part" \
     && [ "$(zcat "$out/$name.json.gz.part" | head -c 1)" = "{" ]; then
    mv "$tmp/${lc}_${day}_${hh}_manifest.json" "$out/manifests/$name.json"
    mv "$out/$name.json.gz.part" "$out/$name.json.gz"
    echo "$(date -u +%H:%M:%S) done $name"
  else
    rm -f "$out/$name.json.gz.part"
    echo "$name $(tail -n 1 "$out/logs/$name.log" "$out/logs/$name.extract.log" 2>/dev/null | tr '\n' ' ')" >> "$out/failed.txt"
    echo "$(date -u +%H:%M:%S) FAILED $name"
  fi
  rm -rf "$tmp"
}
export -f one
export mirror out repo bin
for coin in BTC ETH SOL; do
  for line in "${hours[@]}"; do
    set -- $line; day=$1; shift
    for h in "$@"; do echo "$coin $day $h"; done
  done
done | xargs -P "$jobs" -L 1 bash -c 'one "$@"' _
echo "finished: $(ls "$out"/*.json.gz 2>/dev/null | wc -l) hours, $(wc -l < "$out/failed.txt" 2>/dev/null || echo 0) failed"
