#!/usr/bin/env python3
"""
Extract a single version section from CHANGELOG.md for GitHub Release notes.

Usage:
  python scripts/extract_changelog.py 1.0.16
"""
from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def extract_section(changelog_text: str, version: str) -> str:
    clean_ver = version.strip().lstrip("vV")
    patterns = [
        rf"^##\s+\[{re.escape(clean_ver)}\][^\n]*\n(.*?)(?=^##\s+\[|\Z)",
        r"^##\s+\[Unreleased\][^\n]*\n(.*?)(?=^##\s+\[|\Z)",
    ]
    for pat in patterns:
        m = re.search(pat, changelog_text, re.M | re.S)
        if m:
            body = re.sub(r"(?:\r?\n)+\s*---\s*$", "", m.group(1).strip()).strip()
            if body:
                return body
    return "完整更新记录请查阅仓库中的 `CHANGELOG.md`。"


def main() -> int:
    version = sys.argv[1] if len(sys.argv) > 1 else "Unreleased"
    path = ROOT / "CHANGELOG.md"
    if not path.is_file():
        print("完整更新记录请查阅仓库中的 `CHANGELOG.md`。")
        return 0
    text = path.read_text(encoding="utf-8")
    print(extract_section(text, version))
    return 0


if __name__ == "__main__":
    sys.exit(main())
