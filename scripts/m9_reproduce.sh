#!/usr/bin/env bash
# Reproduce the M9 cancel-first study (docs/cancel-first.md).
#
#   scripts/m9_reproduce.sh sums  <work dir>   # from the committed sums, seconds
#   scripts/m9_reproduce.sh full  <work dir> [jobs]   # from Zenodo, hours
#
# "sums" unpacks study/m9/m9_sums.tar.gz and reruns the pooled analysis.
# "full" mirrors the sample days from Zenodo (scripts/mirror_oxford.py, about
# 94 GB read, 30 GB kept), extracts, reconciles and studies every coin-hour
# (scripts/m9_run.sh), checks the SHA-256 of every extract against
# docs/m9-hours.tsv, and reruns the pooled analysis on the new sums.
# Both end by comparing the result with docs/m9-results.json.
#
# Needs Python 3.9+ with numpy, curl and a Rust toolchain. Data: Albers,
# Cucuringu, Howison, Shestopaloff, doi:10.5281/zenodo.18184441, CC BY 4.0.
set -euo pipefail
mode=${1:?usage: m9_reproduce.sh sums|full <work dir> [jobs]}
work=$(realpath -m "${2:?work dir}"); jobs=${3:-4}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$work"
case "$mode" in
  sums)
    tar -xzf "$repo/study/m9/m9_sums.tar.gz" -C "$work"
    sums="$work/m9_sums" ;;
  full)
    python3 "$repo/scripts/mirror_oxford.py" --plan --out "$work/mirror"
    "$repo/scripts/m9_run.sh" "$work/mirror" "$work/m9_sums" "$jobs"
    sums="$work/m9_sums" ;;
  *) echo "unknown mode: $mode" >&2; exit 2 ;;
esac
python3 "$repo/scripts/m9_pooled.py" "$sums" --out "$work/m9-results.json" > "$work/m9-results.md"
python3 "$repo/scripts/m9_check.py" "$repo/docs/m9-hours.tsv" "$sums/manifests" \
  "$repo/docs/m9-results.json" "$work/m9-results.json"
