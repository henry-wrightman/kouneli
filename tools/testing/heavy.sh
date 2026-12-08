#!/usr/bin/env bash
# Runs a heavy test command under one lock shared by every Rust repository
# on this machine (Kouneli and Ithrane), so their full suites, interop runs and
# mutation runs queue instead of overlapping (docs/testing.md). macOS has no
# flock, so the lock is a directory: mkdir is atomic. A lock whose holder
# has gone is stale and taken over.
#
# Usage: tools/testing/heavy.sh <command> [args...]
set -euo pipefail

lock="${RUST_HEAVY_LOCK:-$HOME/.cache/rust-heavy.lock}"
mkdir -p "$(dirname "$lock")"

waited=0
until mkdir "$lock" 2>/dev/null; do
    holder="$(cat "$lock/pid" 2>/dev/null || true)"
    if [ -n "$holder" ] && ! kill -0 "$holder" 2>/dev/null; then
        rm -rf "$lock"
        continue
    fi
    if [ "$waited" -eq 0 ]; then
        echo "heavy: waiting for $(cat "$lock/what" 2>/dev/null || echo 'another run') (pid ${holder:-?})" >&2
    fi
    waited=1
    sleep 5
done
echo $$ > "$lock/pid"
echo "$(basename "$PWD"): $*" > "$lock/what"
trap 'rm -rf "$lock"' EXIT INT TERM

"$@"
