#!/usr/bin/env python3
"""`just done`: the checks a change needs before anyone, person or agent,
calls it finished (docs/testing.md).

That is `just quick`: format, lints, harness checks and the changed crates'
unit tests, a minute or two. The full suite runs once per pull request
(`just check`, `just gate`). A tree that already passed isn't checked again.

When only Markdown outside `spec/` changed, only the harness checks that read
Markdown run: relative links (`check-docs`), the agent guide's merge table
(`check-owners`), the PR size (`check-size`), and `check-lints`, which refuses
a symbolic link whatever its name. Format, Clippy and tests can't change with
them. "Changed" means since the last green run, or since the
branch left `origin/main`; the second trusts that `main` passed, as every
merge to it runs the gate. `spec/` is read by the architecture and size
checks, so a change there runs everything. A new check that reads Markdown
must be added to LIGHT.

Nothing is written to git: files are hashed here, not added to its store.
"""
import hashlib
import json
import subprocess
import sys
from pathlib import Path
from typing import Dict, List, Optional

ROOT = Path(__file__).resolve().parents[2]
STAMP = ROOT / "target" / ".quick-green"
FULL = [["just", "quick"]]
LIGHT = [
    ["cargo", "xtask", "check-docs"],
    ["cargo", "xtask", "check-owners"],
    ["cargo", "xtask", "check-lints"],
    ["cargo", "xtask", "check-size", "--base", "auto"],
]


def git(*args: str) -> Optional[str]:
    try:
        out = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, check=True, text=True)
    except (OSError, subprocess.CalledProcessError):
        return None
    return out.stdout


def snapshot() -> Optional[dict]:
    """The branch's state: its base on `origin/main`, and a hash of every file
    that differs from the base, untracked files included."""
    base = git("merge-base", "origin/main", "HEAD")
    tracked = base and git("diff", "--name-only", "--no-renames", "-z", base.strip())
    untracked = git("ls-files", "--others", "--exclude-standard", "-z")
    if not base or tracked is None or untracked is None:
        return None
    files: Dict[str, str] = {}
    for name in filter(None, (tracked + untracked).split("\0")):
        try:
            files[name] = hashlib.sha256((ROOT / name).read_bytes()).hexdigest()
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


def read_stamp() -> Optional[dict]:
    try:
        value = json.loads(STAMP.read_text())
    except (OSError, ValueError):
        return None
    return value if isinstance(value, dict) and isinstance(value.get("files"), dict) else None


def main() -> int:
    now = snapshot()
    green = read_stamp()
    # On a fork's own `main`, this can hide commits that were never tested.
    same = now is not None and not now["files"]
    if now is not None and green == now:
        why = "differs from origin/main, so no test ran" if same else "changed since the last green run"
        print(f"done: nothing {why}")
        return 0

    cheap = now is not None and light(now, green)
    for command in LIGHT if cheap else FULL:
        code = subprocess.run(command, cwd=ROOT, check=False).returncode
        if code != 0:
            print(f"done: `{' '.join(command)}` failed", file=sys.stderr)
            return 1
    if now is not None and snapshot() == now:
        STAMP.parent.mkdir(parents=True, exist_ok=True)
        STAMP.write_text(json.dumps(now, sort_keys=True))
    if same:
        print("done: nothing differs from origin/main, so only the light checks ran")
    elif cheap:
        print("done: only Markdown changed, and its checks passed")
    else:
        print("done: passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
