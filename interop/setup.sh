#!/bin/sh
# Installs the pinned reference Reticulum into its own virtual environment
# (ADR 0004): exact versions, checked hashes, wheels only. Prints the venv's
# Python, which the interop tests take from KOUNELI_INTEROP_PYTHON.
# Usage: interop/setup.sh [python]   (default: python3.12)
set -eu

python="${1:-python3.12}"
here=$(cd "$(dirname "$0")" && pwd)
venv="$here/../target/interop/venv"

if [ ! -x "$venv/bin/python" ]; then
    "$python" -m venv "$venv"
fi
"$venv/bin/python" -m pip install --quiet --disable-pip-version-check \
    --require-hashes --only-binary :all: --no-deps \
    -r "$here/requirements.txt"
# Every dependency is present, so the reference imports, at the pinned version.
"$venv/bin/python" -m pip check --disable-pip-version-check > /dev/null
"$venv/bin/python" -c "import RNS; assert RNS.__version__ == '1.6.0', RNS.__version__"
echo "$venv/bin/python"
