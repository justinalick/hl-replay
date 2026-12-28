#!/usr/bin/env bash
# Check that every place that states the package version agrees, and, when
# a tag is given, that the tag is that version.
#
#   scripts/check_version.sh          # the nine version strings agree
#   scripts/check_version.sh v0.1.2   # and the tag names that version
#
# The release workflow runs this before anything is uploaded. Prints the
# version on success.
set -euo pipefail
cd "$(dirname "$0")/.."

# The first `version = "..."` line of a manifest is the package's own.
manifest() { sed -n 's/^version = "\([^"]*\)".*/\1/p' "$1" | head -n 1; }
# The version a lock file records for a package: Cargo.lock, or the one
# named second.
locked() {
    awk -v name="name = \"$1\"" '
        $0 == name { getline; gsub(/^version = "|"$/, ""); print; exit }
    ' "${2:-Cargo.lock}"
}

crate=$(manifest Cargo.toml)
status=0
check() {
    if [ "$2" != "$crate" ]; then
        echo "error: $1 says '$2', Cargo.toml says '$crate'" >&2
        status=1
    fi
}

[ -n "$crate" ] || { echo "error: no version in Cargo.toml" >&2; exit 1; }
check "python/Cargo.toml" "$(manifest python/Cargo.toml)"
check "the hyperghost dependency in python/Cargo.toml" \
    "$(sed -n 's/^hyperghost = .*version = "\([^"]*\)".*/\1/p' python/Cargo.toml)"
check "python/pyproject.toml" "$(manifest python/pyproject.toml)"
check "python/hyperghost/__init__.py" \
    "$(sed -n 's/^__version__ = "\([^"]*\)".*/\1/p' python/hyperghost/__init__.py)"
check "hyperghost in Cargo.lock" "$(locked hyperghost)"
check "hyperghost-py in Cargo.lock" "$(locked hyperghost-py)"
# The cross-check crate is outside the workspace and keeps its own lock
# file; a stale one fails `cargo build --locked` there.
check "hyperghost in xval/Cargo.lock" "$(locked hyperghost xval/Cargo.lock)"
check "CITATION.cff" "$(sed -n 's/^version: *"\{0,1\}\([^"]*\)"\{0,1\} *$/\1/p' CITATION.cff)"
if [ $# -ge 1 ]; then
    check "the tag $1" "${1#v}"
    case "$1" in v[0-9]*) ;; *) echo "error: the tag '$1' does not start with v and a digit" >&2; status=1 ;; esac
fi
[ "$status" -eq 0 ] && echo "$crate"
exit "$status"
