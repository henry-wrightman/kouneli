#!/usr/bin/env bash
# Prints the workspace crates changed since `base` (default origin/main),
# committed or not, one per line (docs/testing.md).
set -euo pipefail

base="${1:-origin/main}"
from="$(git merge-base "$base" HEAD)"
{
    git diff --name-only "$from"
    git ls-files --others --exclude-standard
} | sed -n 's#^crates/\([^/]*\)/.*#\1#p' | sort -u
