#!/usr/bin/env python3
"""PostToolUse hook: format Rust code after an edit. Never blocks."""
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

    target = (data.get("tool_input") or {}).get("file_path") or ""
    root = Path(os.environ.get("CLAUDE_PROJECT_DIR") or data.get("cwd") or ".")
    if not target.endswith(".rs") or not (root / "Cargo.toml").exists():
        sys.exit(0)
    if shutil.which("cargo") is None:
        sys.exit(0)
    try:
        subprocess.run(
            ["cargo", "fmt", "--all"],
            cwd=root,
            capture_output=True,
            timeout=60,
            check=False,
        )
    except (subprocess.SubprocessError, OSError):
        pass
    sys.exit(0)


if __name__ == "__main__":
    main()
