#!/usr/bin/env bash
# Seed bugs into the simulator and check that the executable spec catches
# each one (ROADMAP.md M13).
#
#   scripts/spec_mutants.sh
#
# Each patch in tests/spec/mutants/ breaks one rule of DESIGN.md section 7
# in the simulator. For each, the script applies it, runs tests/spec.rs, and
# reverts it. A mutant the spec does not catch, or a patch that no longer
# applies, fails the script. Both source files must have no local changes.
#
# The generated spec predates post-only priority (the 400 ms window,
# insertBefore adds, known rates, takers after the fee launch) and does not
# model it. The patches in tests/spec/priority-mutants/ break those rules;
# the targeted tests in src/sim.rs and tests/audit_0_5_4.rs must catch each.
# A mutant that does not compile also fails it: it proves nothing.
#
# The spec draws random cases. At the default 512, a few rare bugs (13) escape
# about one run in 2,000, so each mutant gets 4,096. A caught mutant stops at
# the first bad case, so this costs time only when one escapes.
set -euo pipefail
cd "$(dirname "$0")/.."

# Proptest saves each failing case next to the test; a mutant's failures
# must not land there.
keep=(src/sim.rs src/price_index.rs tests/spec.proptest-regressions)
if ! git diff --quiet -- "${keep[@]}"; then
    echo "simulator sources or the proptest regressions have local changes; commit or stash them first" >&2
    exit 2
fi
export PROPTEST_CASES=4096
trap 'git checkout -- "${keep[@]}"' EXIT

failed=0
for patch in tests/spec/mutants/*.patch tests/spec/priority-mutants/*.patch; do
    case "$patch" in
    */priority-mutants/*) build=(--lib --test audit_0_5_4) filter=() ;;
    *) build=(--test spec) filter=(engine_matches) ;;
    esac
    name=$(basename "$patch" .patch)
    if ! git apply "$patch"; then
        echo "FAIL $name: patch does not apply"
        failed=1
        continue
    fi
    if ! cargo test --quiet "${build[@]}" --no-run >/dev/null 2>&1; then
        echo "FAIL $name: does not compile"
        failed=1
    elif cargo test --quiet "${build[@]}" "${filter[@]}" >/dev/null 2>&1; then
        echo "FAIL $name: the tests pass with this bug"
        failed=1
    else
        echo "ok   $name: caught"
    fi
    git checkout -- "${keep[@]}"
done
exit "$failed"
