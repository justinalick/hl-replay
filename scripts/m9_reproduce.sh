#!/usr/bin/env bash
# Reproduce the M9 cancel-first study (docs/cancel-first.md).
#
#   scripts/m9_reproduce.sh sorted      <work dir>          # current sums, seconds
#   scripts/m9_reproduce.sh sums        <work dir>          # 0.4.0 sums, seconds
#   scripts/m9_reproduce.sh sums-0.3.0  <work dir>          # 0.3.0 sums, seconds
#   scripts/m9_reproduce.sh full        <work dir> [jobs]   # from Zenodo, hours
#
# "sorted" unpacks study/m9/m9_sums_sorted.tar.gz, the run with corrected
# in-block labels (docs/sorted-labels.md; scripts/sorted_labels_run.py writes
# those sums from the mirror), and the same for study/m16, and reruns the
# pooled analysis of both studies.
# "sums" unpacks study/m9/m9_sums_040.tar.gz (the corrected 0.4.0 run) and
# reruns the pooled analysis; "sums-0.3.0" does the same for the 0.3.0 run
# (study/m9/m9_sums.tar.gz), kept as the record of what 0.3.0 published.
# "full" mirrors the sample days from Zenodo (scripts/mirror_oxford.py, about
# 94 GB read, 30 GB kept), extracts, reconciles and studies every coin-hour
# (scripts/m9_run.sh), checks the SHA-256 of every extract against
# docs/m9-hours.tsv, and reruns the pooled analysis on the new sums.
# Each ends by comparing the result with docs/m9-results-0.4.0.json, or
# docs/m9-results-sorted.json for sorted and docs/m9-results.json for sums-0.3.0.
#
# Needs Python 3.9+ with numpy, curl and a Rust toolchain. Data: Albers,
# Cucuringu, Howison, Shestopaloff, doi:10.5281/zenodo.18184441, CC BY 4.0.
set -euo pipefail
mode=${1:?usage: m9_reproduce.sh sorted|sums|sums-0.3.0|full <work dir> [jobs]}
work=$(realpath -m "${2:?work dir}"); jobs=${3:-4}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$work"
case "$mode" in
  sorted)
    # Each hour's SHA-256 values were checked against docs/m9-hours.tsv
    # before its sums were written, so there are no manifests to compare.
    tar -xzf "$repo/study/m9/m9_sums_sorted.tar.gz" -C "$work"
    python3 "$repo/scripts/m9_pooled.py" "$work/m9_sums_sorted" --out "$work/m9-results.json" > "$work/m9-results.md"
    python3 "$repo/scripts/m9_check.py" --results "$repo/docs/m9-results-sorted.json" "$work/m9-results.json"
    tar -xzf "$repo/study/m16/m16_sums_sorted.tar.gz" -C "$work"
    python3 "$repo/scripts/priority_rules.py" "$work/m16_sums_sorted" --hours "$repo/docs/m9-hours.tsv" \
      --out "$work/priority-rules-results.json" > "$work/priority-rules-results.md"
    python3 "$repo/scripts/m9_check.py" --results "$repo/docs/priority-rules-results-sorted.json" "$work/priority-rules-results.json"
    exit ;;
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
