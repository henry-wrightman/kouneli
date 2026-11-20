#!/usr/bin/env python3
"""PreToolUse hook: block agent edits to protected paths and secret files.

Exit code 2 blocks the tool call and shows stderr to the agent.
Paths in ALWAYS are protected from the start. Paths in AFTER_LOCK become
protected once the human creates `.harness-locked` at the end of Phase 0.
"""
import json
import os
import re
import sys
from pathlib import Path

ALWAYS = ["spec/", "AGENTS.md", "CLAUDE.md", ".claude/", ".harness-locked"]
AFTER_LOCK = [
    "xtask/", ".github/", "deny.toml", "clippy.toml", "rust-toolchain.toml",
    "justfile", ".cargo/", "Cargo.toml", ".gitleaks.toml", ".gitleaksignore",
    # The Android build's approved dependencies and their checksums (ADR 0008).
    "android/gradle/", "android/settings.gradle.kts", "android/gradle.properties",
    "android/gradlew", "android/gradlew.bat",
]
NAME = "guard_paths"
SECRET_SUFFIXES = (".key", ".pem")
SECRET_MARKERS = ("wallet", "validator_key", "identity.bin")
WORKTREE_PREFIX = re.compile(r"^\.claude/worktrees/[^/]+/")

def block(message: str) -> None:
    print(message, file=sys.stderr)
    sys.exit(2)


def is_protected(rel: str, prefixes: list[str]) -> bool:
    for prefix in prefixes:
        if prefix.endswith("/"):
            if rel.startswith(prefix) or rel == prefix.rstrip("/"):
                return True
        elif rel == prefix:
            return True
    return False


def is_secret(rel: str) -> bool:
    name = Path(rel).name.lower()
    if name == ".env" or name.startswith(".env."):
        return True
    if name.endswith(SECRET_SUFFIXES):
        return True
    return any(marker in name for marker in SECRET_MARKERS)


def main() -> None:
    try:
        data = json.load(sys.stdin)
    except (json.JSONDecodeError, ValueError):
        block("guard_paths: could not read hook input, blocking to be safe.")
        return

    tool_input = data.get("tool_input") or {}
    target = tool_input.get("file_path") or tool_input.get("notebook_path")
    if not target:
        sys.exit(0)

    root = Path(os.environ.get("CLAUDE_PROJECT_DIR") or data.get("cwd") or ".").resolve()
    path = Path(target)
    if not path.is_absolute():
        path = root / path
    try:
        rel = path.resolve().relative_to(root).as_posix()
    except ValueError:
        sys.exit(0)  # outside this project; not ours to police

    # Worktrees live under .claude/worktrees/<name>/; judge their files
    # relative to the worktree's own root, not the main checkout.
    tree_root = root
    match = WORKTREE_PREFIX.match(rel)
    if match:
        tree_root = root / match.group(0)
        rel = rel[match.end():]

    protected = list(ALWAYS)
    if (root / ".harness-locked").exists() or (tree_root / ".harness-locked").exists():
        protected += AFTER_LOCK

    if is_secret(rel):
        block(f"Blocked: {rel} looks like a secret or key file. Never write secrets (AGENTS.md).")
    if is_protected(rel, protected):
        block(
            f"Blocked: {rel} is a protected path. Describe the change you want "
            "to the human instead of making it (AGENTS.md, hard rule 1)."
        )
    sys.exit(0)


if __name__ == "__main__":
    try:
        main()
    except SystemExit:
        raise
    except Exception as err:  # A crash exits 1, which doesn't block: fail closed instead.
        block(f"{NAME}: internal error ({err!r}), blocking to be safe.")
