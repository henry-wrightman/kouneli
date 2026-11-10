#!/bin/sh
# Runs every cargo-fuzz target in the workspace for the given number of seconds.
# Usage: fuzz.sh <seconds per target>
#
# Fuzz targets live in crates/<crate>/fuzz (spec §6, §15). Until the first
# parser lands there are none, and this exits successfully after saying so.
set -eu

seconds="$1"
nightly="nightly-2026-10-20"
cargo_fuzz_version="0.13.2"

# Plain assignments, not pipes or `for` lists, so `set -e` sees every failure.
found=$(find crates -mindepth 2 -maxdepth 2 -type d -name fuzz)
dirs=$(printf '%s\n' "$found" | sort)
if [ -z "$found" ]; then
    echo "No fuzz targets yet (crates/*/fuzz); nothing to run."
    exit 0
fi

rustup toolchain install "$nightly" --profile minimal
cargo +"$nightly" install cargo-fuzz --version "$cargo_fuzz_version" --locked

for dir in $dirs; do
    crate_dir=$(dirname "$dir")
    targets=$(cd "$crate_dir" && cargo +"$nightly" fuzz list)
    if [ -z "$targets" ]; then
        echo "error: $dir lists no fuzz targets" >&2
        exit 1
    fi
    for target in $targets; do
        echo "Fuzzing $crate_dir/$target for ${seconds}s"
        (cd "$crate_dir" && cargo +"$nightly" fuzz run "$target" -- -max_total_time="$seconds")
    done
done
