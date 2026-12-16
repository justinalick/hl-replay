#!/usr/bin/env bash
# Reproduce the M9 cancel-first study (docs/cancel-first.md).
#
#   scripts/m9_reproduce.sh sums        <work dir>          # 0.4.0 sums, seconds
#   scripts/m9_reproduce.sh sums-0.3.0  <work dir>          # 0.3.0 sums, seconds
#   scripts/m9_reproduce.sh full        <work dir> [jobs]   # from Zenodo, hours
#
# "sums" unpacks study/m9/m9_sums_040.tar.gz (the corrected 0.4.0 run) and
# reruns the pooled analysis; "sums-0.3.0" does the same for the 0.3.0 run
# (study/m9/m9_sums.tar.gz), kept as the record of what 0.3.0 published.
# "full" mirrors the sample days from Zenodo (scripts/mirror_oxford.py, about
# 94 GB read, 30 GB kept), extracts, reconciles and studies every coin-hour
# (scripts/m9_run.sh), checks the SHA-256 of every extract against
# docs/m9-hours.tsv, and reruns the pooled analysis on the new sums.
# Each ends by comparing the result with docs/m9-results-0.4.0.json, or
# docs/m9-results.json for sums-0.3.0.
#
# Needs Python 3.9+ with numpy, curl and a Rust toolchain. Data: Albers,
# Cucuringu, Howison, Shestopaloff, doi:10.5281/zenodo.18184441, CC BY 4.0.
set -euo pipefail
mode=${1:?usage: m9_reproduce.sh sums|sums-0.3.0|full <work dir> [jobs]}
work=$(realpath -m "${2:?work dir}"); jobs=${3:-4}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$work"
case "$mode" in
  sums)
    tar -xzf "$repo/study/m9/m9_sums_040.tar.gz" -C "$work"
    sums="$work/m9_sums_040" ;;
  sums-0.3.0)
    tar -xzf "$repo/study/m9/m9_sums.tar.gz" -C "$work"
    sums="$work/m9_sums"; want="$repo/docs/m9-results.json" ;;
  full)
    python3 "$repo/scripts/mirror_oxford.py" --plan --out "$work/mirror"
    "$repo/scripts/m9_run.sh" "$work/mirror" "$work/m9_sums" "$jobs"
    sums="$work/m9_sums" ;;
  *) echo "unknown mode: $mode" >&2; exit 2 ;;
esac
python3 "$repo/scripts/m9_pooled.py" "$sums" --out "$work/m9-results.json" > "$work/m9-results.md"
python3 "$repo/scripts/m9_check.py" "$repo/docs/m9-hours.tsv" "$sums/manifests" \
  "${want:-$repo/docs/m9-results-0.4.0.json}" "$work/m9-results.json"
