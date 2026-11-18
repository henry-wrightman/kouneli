#!/usr/bin/env python3
"""Stop hook: run `just quick` before the agent finishes (docs/testing.md).

`just quick` is format, lints, harness checks and the changed crates' unit
tests: a minute or two. The full suite runs once per pull request
(`just check`, `just gate`), not at every stop. A tree that already passed
`just quick` isn't checked again.

If checks fail, exit code 2 sends the agent back to fix them. The
`stop_hook_active` flag prevents an endless loop: on the second attempt the
agent may stop and must report the failure instead.
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Optional


def fingerprint(root: Path) -> Optional[str]:
    """A hash of HEAD, the uncommitted changes and the untracked files."""
    h = hashlib.sha256()
    try:
        for args in (["rev-parse", "HEAD"], ["diff", "HEAD", "--binary"]):
            h.update(subprocess.run(["git", *args], cwd=root, capture_output=True, check=True).stdout)
        untracked = subprocess.run(
            ["git", "ls-files", "--others", "--exclude-standard", "-z"],
            cwd=root, capture_output=True, check=True,
        ).stdout.split(b"\0")
    except (OSError, subprocess.CalledProcessError):
        return None
    for name in filter(None, untracked):
        h.update(name)
        try:
            h.update((root / name.decode()).read_bytes())
        except OSError:
            pass
    return h.hexdigest()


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

    stamp = root / "target" / ".quick-green"
    before = fingerprint(root)
    if before is not None and stamp.exists() and stamp.read_text() == before:
        sys.exit(0)  # nothing changed since the last green run

    try:
        result = subprocess.run(
            ["just", "quick"],
            cwd=root,
            capture_output=True,
            text=True,
            timeout=900,
            check=False,
        )
    except subprocess.TimeoutExpired:
        print("just quick timed out after 15 minutes; report this to the human.", file=sys.stderr)
        sys.exit(2)
    except OSError as err:
        print(f"Could not run just quick: {err}", file=sys.stderr)
        sys.exit(0)

    if result.returncode != 0:
        output = (result.stdout + "\n" + result.stderr).strip().splitlines()
        tail = "\n".join(output[-60:])
        print(
            "just quick failed. Fix it before finishing, or report the failure "
            f"to the human if you can't:\n{tail}",
            file=sys.stderr,
        )
        sys.exit(2)
    if before is not None and fingerprint(root) == before:
        stamp.parent.mkdir(parents=True, exist_ok=True)
        stamp.write_text(before)
    sys.exit(0)


if __name__ == "__main__":
    main()
