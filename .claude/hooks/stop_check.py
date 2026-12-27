#!/usr/bin/env python3
"""Stop hook: run `just done` before the agent finishes (docs/testing.md).

What to check, and when to skip it, is decided in xtask/scripts/done.py,
which works the same for people and for other agents.

If checks fail, exit code 2 sends the agent back to fix them. The
`stop_hook_active` flag prevents an endless loop: on the second attempt the
agent may stop and must report the failure instead.
"""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path


def main() -> None:
    try:
        data = json.load(sys.stdin)
    except (json.JSONDecodeError, ValueError):
        sys.exit(0)

    if data.get("stop_hook_active"):
        sys.exit(0)

    root = Path(os.environ.get("CLAUDE_PROJECT_DIR") or data.get("cwd") or ".")
    if not (root / "justfile").exists() or shutil.which("just") is None:
        sys.exit(0)  # harness not built yet (early Phase 0)

    try:
        result = subprocess.run(
            ["just", "done"], cwd=root, capture_output=True, text=True, timeout=900, check=False
        )
    except subprocess.TimeoutExpired:
        print("just done timed out after 15 minutes; report this to the human.", file=sys.stderr)
        sys.exit(2)
    except OSError as err:
        print(f"Could not run just done: {err}", file=sys.stderr)
        sys.exit(0)

    if result.returncode != 0:
        output = (result.stdout + "\n" + result.stderr).strip().splitlines()
        tail = "\n".join(output[-60:])
        print(
            "just done failed. Fix it before finishing, or report the failure "
            f"to the human if you can't:\n{tail}",
            file=sys.stderr,
        )
        sys.exit(2)
    sys.exit(0)


if __name__ == "__main__":
    main()
