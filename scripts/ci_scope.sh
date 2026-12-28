#!/usr/bin/env bash
# Decide which CI jobs a change needs. Reads the changed paths, one per line,
# on standard input and prints two lines for $GITHUB_OUTPUT:
#
#   code=true|false   false when only documentation changed
#   os=[...]          the systems for the test and wheel jobs, as JSON
#
#   git diff --name-only HEAD^1 HEAD | scripts/ci_scope.sh
#
# The account runs few Mac jobs at once, so a pull request gets one only when
# it touches something that differs on a Mac: file watching, the atomic file
# writes, the local binary feed and the `serve` command that starts it (Unix
# sockets, with parts only Linux has), dependencies, or CI itself. A release
# changes Cargo.toml, so its pull request always runs every system. So does
# every push to main, which does not use this script.
set -euo pipefail

code=false
mac=false
while IFS= read -r path; do
    case "$path" in
    docs/* | *.md) continue ;;
    esac
    code=true
    case "$path" in
    src/live.rs | src/live/* | src/server.rs | src/monitor.rs | \
        src/hftbacktest/staging.rs | tests/*live* | tests/monitor.rs | tests/server_fixture.rs | \
        src/native.rs | src/native/* | tests/native_alloc.rs | examples/native_latency.rs | \
        src/cli/mod.rs | \
        Cargo.toml | Cargo.lock | python/Cargo.toml | python/pyproject.toml | \
        .github/workflows/ci.yml | scripts/ci_scope.sh | scripts/check_wheel_cli.py)
        mac=true
        ;;
    esac
done

echo "code=$code"
if $mac; then
    echo 'os=["ubuntu-latest","macos-latest","windows-latest"]'
else
    echo 'os=["ubuntu-latest","windows-latest"]'
fi
