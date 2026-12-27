"""The protected paths, for the guard hooks.

They come from xtask/protected-paths.txt, which every tool shares. Import
this and call `load` inside a hook's `main`, where any error blocks the tool
call: a hook that crashes while it is being imported exits 1, which doesn't.
"""
from pathlib import Path
from typing import Dict, List, Optional

LIST = Path(__file__).resolve().parents[2] / "xtask" / "protected-paths.txt"


def load(locked: bool) -> List[str]:
    """Every path protected now. Raises if the list is missing or malformed."""
    sections: Dict[str, List[str]] = {"[always]": [], "[after-lock]": []}
    current: Optional[List[str]] = None
    try:
        text = LIST.read_text(encoding="utf-8")
    except (OSError, ValueError) as err:
        raise ValueError(f"cannot read the protected paths in {LIST}: {err}") from err
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("["):
            if line not in sections:
                raise ValueError(f"{LIST.name}: unknown section `{line}`")
            current = sections[line]
        elif current is None:
            raise ValueError(f"{LIST.name}: `{line}` comes before any section")
        else:
            current.append(line)
    if not all(sections.values()):
        raise ValueError(f"{LIST.name}: a section is missing or empty")
    return sections["[always]"] + (sections["[after-lock]"] if locked else [])
