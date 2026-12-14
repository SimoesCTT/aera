#!/usr/bin/env python3
"""Regenerate D56's deterministic project inventory and SHA-256 manifest."""
from __future__ import annotations

import hashlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
INVENTORY = ROOT / "PROJECT-FILE-INVENTORY.tsv"
CHECKSUMS = ROOT / "SHA256SUMS.txt"
EXCLUDED_DIRS = {".git", "target", "__pycache__", "linux-l3-d-d55-logs"}
EXCLUDED_NAMES = {INVENTORY.name, CHECKSUMS.name}


def digest(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def included_files() -> list[Path]:
    result = []
    for path in ROOT.rglob("*"):
        if not path.is_file():
            continue
        rel = path.relative_to(ROOT)
        if any(part in EXCLUDED_DIRS for part in rel.parts):
            continue
        if path.name in EXCLUDED_NAMES or path.suffix == ".pyc":
            continue
        if path.suffix == ".img":
            continue
        result.append(path)
    return sorted(result, key=lambda p: p.relative_to(ROOT).as_posix())


def main() -> None:
    files = included_files()
    rows = ["path\tsize_bytes\tsha256"]
    for path in files:
        rel = path.relative_to(ROOT).as_posix()
        rows.append(f"{rel}\t{path.stat().st_size}\t{digest(path)}")
    INVENTORY.write_text("\n".join(rows) + "\n", encoding="utf-8")

    # The checksum manifest covers the inventory, but cannot cover itself.
    checksum_files = files + [INVENTORY]
    CHECKSUMS.write_text(
        "".join(f"{digest(path)}  {path.relative_to(ROOT).as_posix()}\n" for path in checksum_files),
        encoding="utf-8",
    )
    print(f"[D56] Wrote inventory for {len(files)} project files.")
    print(f"[D56] SHA256SUMS.txt covers {len(checksum_files)} files (self-excluded).")


if __name__ == "__main__":
    main()
