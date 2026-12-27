#!/usr/bin/env python3
"""PreToolUse hook for shell commands: block commands that bypass checks,
publish or deploy, rewrite history, or write to protected paths.

Exit code 2 blocks the command and shows stderr to the agent. This is a
fast local guard; branch protection and CI remain the real enforcement.
"""
import json
import os
import re
import sys
from pathlib import Path

# Protected (xtask/protected-paths.txt) but not looked for in commands. The
# root Cargo.toml would match every crate manifest, and tools/testing/ every
# `heavy.sh ... > log`; guard_paths and CODEOWNERS protect them.
# `.harness-locked` has a rule of its own below.
NOT_LOOKED_FOR = {"Cargo.toml", "tools/testing/", ".harness-locked"}
# Starts of listed paths, so that a glob or a missing slash still matches.
AFTER_LOCK_STARTS = [".gitleaks", "android/gradle"]
NAME = "guard_shell"
# Session worktrees live under .claude/worktrees/<name>/; judge their paths
# by the part after the worktree, so they aren't all treated as `.claude/`.
WORKTREE_PREFIX = re.compile(r"\.claude/worktrees/[^/\s'\"]+/")

FORBIDDEN = [
    (r"--no-verify\b", "skipping git hooks"),
    (r"\bgit\s+commit\b[^\n;&|]*\s-n\b", "skipping git hooks"),
    (r"\bgit\s+push\b[^\n;&|]*(--force\b|--force-with-lease\b|\s-f\b)", "force pushing"),
    (r"\bgit\s+push\b[^\n;&|]*\b(main|master)\b", "pushing to the default branch"),
    (r"\b(cargo|npm|pnpm|yarn)\s+publish\b", "publishing a package"),
    (r"\b(fly|flyctl)\s+deploy\b", "deploying"),
    (r"\bgit\s+config\b[^\n;&|]*\bcore\.hooksPath\b", "changing git hook settings"),
]

WRITE_OPS = re.compile(
    r"(\bsed\s+-[a-zA-Z]*i|\bperl\s+-[a-zA-Z]*i|(?<![0-9&-])>>?(?![&=])|\btee\b|\brm\b|\bmv\b|\bcp\b|"
    r"\btruncate\b|\btouch\b|\bln\b|\bchmod\b|\bgit\s+(rm|checkout|restore|mv)\b)"
)


def block(message: str) -> None:
    print(message, file=sys.stderr)
    sys.exit(2)


def main() -> None:
    try:
        data = json.load(sys.stdin)
    except (json.JSONDecodeError, ValueError):
        block("guard_shell: could not read hook input, blocking to be safe.")
        return

    command = (data.get("tool_input") or {}).get("command") or ""
    if not command:
        sys.exit(0)

    for pattern, reason in FORBIDDEN:
        if re.search(pattern, command):
            block(f"Blocked: this command involves {reason}. Ask the human first (AGENTS.md).")

    if ".harness-locked" in command and WRITE_OPS.search(command):
        block("Blocked: only the human may create or change .harness-locked.")

    root = Path(os.environ.get("CLAUDE_PROJECT_DIR") or data.get("cwd") or ".")
    from protected import load  # Here, so that a failure blocks: see protected.py.

    locked = (root / ".harness-locked").exists()
    protected = [path for path in load(locked) if path not in NOT_LOOKED_FOR]
    if locked:
        protected += AFTER_LOCK_STARTS

    command = WORKTREE_PREFIX.sub("", command)
    if WRITE_OPS.search(command):
        for prefix in protected:
            if prefix in command:
                block(
                    f"Blocked: this command may modify the protected path {prefix}. "
                    "Describe the change to the human instead (AGENTS.md, hard rule 1)."
                )
    sys.exit(0)


if __name__ == "__main__":
    try:
        main()
    except SystemExit:
        raise
    except Exception as err:  # A crash exits 1, which doesn't block: fail closed instead.
        block(f"{NAME}: internal error ({err!r}), blocking to be safe.")
