#!/usr/bin/env bash
# Seed bugs into the simulator and check that the executable spec catches
# each one (ROADMAP.md M13).
#
#   scripts/spec_mutants.sh
#
# Each patch in tests/spec/mutants/ breaks one rule of DESIGN.md section 7
# in src/sim.rs. For each, the script applies it, runs tests/spec.rs, and
# reverts it. A mutant the spec does not catch, or a patch that no longer
# applies, fails the script. src/sim.rs must have no local changes.
# A mutant that does not compile also fails it: it proves nothing.
set -euo pipefail
cd "$(dirname "$0")/.."

# Proptest saves each failing case next to the test; a mutant's failures
# must not land there.
keep=(src/sim.rs tests/spec.proptest-regressions)
if ! git diff --quiet -- "${keep[@]}"; then
    echo "src/sim.rs or the proptest regressions have local changes; commit or stash them first" >&2
    exit 2
fi
trap 'git checkout -- "${keep[@]}"' EXIT

failed=0
for patch in tests/spec/mutants/*.patch; do
    name=$(basename "$patch" .patch)
    if ! git apply "$patch"; then
        echo "FAIL $name: patch does not apply"
        failed=1
        continue
    fi
    if ! cargo test --quiet --test spec --no-run >/dev/null 2>&1; then
        echo "FAIL $name: does not compile"
        failed=1
    elif cargo test --quiet --test spec engine_matches >/dev/null 2>&1; then
        echo "FAIL $name: the spec passes with this bug"
        failed=1
    else
        echo "ok   $name: caught"
    fi
    git checkout -- "${keep[@]}"
done
exit "$failed"
