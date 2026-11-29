#!/usr/bin/env python3
"""Stop hook: run `just quick` before the agent finishes (docs/testing.md).

`just quick` is format, lints, harness checks and the changed crates' unit
tests: a minute or two. The full suite runs once per pull request
(`just check`, `just gate`), not at every stop. A tree that already passed
isn't checked again.

When only Markdown outside `spec/` changed, the hook runs only the harness
checks that read Markdown: relative links (`check-docs`) and the PR size
(`check-size`). Format, lints and tests can't change with them. "Changed"
means since the last green run, or since the branch left `origin/main`;
the second trusts that `main` passed, as every merge to it runs the gate.
`spec/` is read by the architecture and size checks, so a change there runs
everything. A new check that reads Markdown must be added to LIGHT.

Nothing is written to git: files are hashed here, not added to its store.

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
from typing import Dict, List, Optional

LIGHT = [
    ["cargo", "xtask", "check-docs"],
    ["cargo", "xtask", "check-size", "--base", "auto"],
]


def git(root: Path, *args: str) -> Optional[str]:
    try:
        out = subprocess.run(["git", *args], cwd=root, capture_output=True, check=True, text=True)
    except (OSError, subprocess.CalledProcessError):
        return None
    return out.stdout


def snapshot(root: Path) -> Optional[dict]:
    """The branch's state: its base on `origin/main`, and a hash of every file
    that differs from the base, untracked files included."""
    base = git(root, "merge-base", "origin/main", "HEAD")
    tracked = base and git(root, "diff", "--name-only", "--no-renames", "-z", base.strip())
    untracked = git(root, "ls-files", "--others", "--exclude-standard", "-z")
    if not base or tracked is None or untracked is None:
        return None
    files: Dict[str, str] = {}
    for name in filter(None, (tracked + untracked).split("\0")):
        try:
            files[name] = hashlib.sha256((root / name).read_bytes()).hexdigest()
        except OSError:
            files[name] = "absent"
    return {"base": base.strip(), "files": files}


def docs_only(paths: List[str]) -> bool:
    return all(p.endswith(".md") and not p.startswith("spec/") for p in paths)


def light(now: dict, green: Optional[dict]) -> bool:
    """Whether only Markdown changed since the branch's base, or since the
    last green run on the same base."""
    if docs_only(list(now["files"])):
        return True
    if not green or green.get("base") != now["base"]:
        return False
    before, after = green.get("files", {}), now["files"]
    differ = [p for p in set(before) | set(after) if before.get(p) != after.get(p)]
    return docs_only(differ)


def read_stamp(stamp: Path) -> Optional[dict]:
    try:
        value = json.loads(stamp.read_text())
    except (OSError, ValueError):
        return None
    return value if isinstance(value, dict) and isinstance(value.get("files"), dict) else None


def run(root: Path, commands: List[List[str]]) -> subprocess.CompletedProcess:
    result = None
    for command in commands:
        result = subprocess.run(
            command, cwd=root, capture_output=True, text=True, timeout=900, check=False
        )
        if result.returncode != 0:
            break
    return result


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
    now = snapshot(root)
    green = read_stamp(stamp)
    if now is not None and green == now:
        sys.exit(0)  # nothing changed since the last green run

    cheap = now is not None and light(now, green)
    name = "the Markdown checks" if cheap else "just quick"
    try:
        result = run(root, LIGHT if cheap else [["just", "quick"]])
    except subprocess.TimeoutExpired:
        print(f"{name} timed out after 15 minutes; report this to the human.", file=sys.stderr)
        sys.exit(2)
    except OSError as err:
        print(f"Could not run {name}: {err}", file=sys.stderr)
        sys.exit(0)

    if result.returncode != 0:
        output = (result.stdout + "\n" + result.stderr).strip().splitlines()
        tail = "\n".join(output[-60:])
        print(
            f"{name} failed. Fix it before finishing, or report the failure "
            f"to the human if you can't:\n{tail}",
            file=sys.stderr,
        )
        sys.exit(2)
    if now is not None and snapshot(root) == now:
        stamp.parent.mkdir(parents=True, exist_ok=True)
        stamp.write_text(json.dumps(now, sort_keys=True))
    sys.exit(0)


if __name__ == "__main__":
    main()
