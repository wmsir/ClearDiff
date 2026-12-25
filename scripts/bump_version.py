#!/usr/bin/env python3
"""
Single-source version synchronization tool for ClearDiff.

Keeps all 8 version files in lockstep:
  1. Cargo.toml                           ([workspace.package] version)
  2. src-tauri/tauri.conf.json            (version)
  3. ui/package.json                      (version)
  4. ui/package-lock.json                 (version & packages[""].version)
  5. harmony-pc/AppScope/app.json5        (versionName & versionCode)
  6. harmony-pc/entry/oh-package.json5    (version)
  7. harmony-pc/entry/src/main/ets/bridge/HarmonyBridge.ets (appVersion)
  8. server/license_server.mjs            (SERVER_VERSION)

Usage:
  python scripts/bump_version.py --check
  python scripts/bump_version.py 1.0.17
"""
from __future__ import annotations

import argparse
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")


def parse_semver(raw: str) -> tuple[int, int, int]:
    m = SEMVER_RE.match(raw.strip())
    if not m:
        raise ValueError(f"Expected MAJOR.MINOR.PATCH (e.g. 1.0.17), got: {raw!r}")
    return int(m.group(1)), int(m.group(2)), int(m.group(3))


def compute_version_code(major: int, minor: int, patch: int) -> int:
    return major * 10000 + minor * 100 + patch


def read_versions() -> dict[str, str]:
    versions: dict[str, str] = {}

    cargo_text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"', cargo_text)
    versions["Cargo.toml"] = m.group(1) if m else "<missing>"

    tauri_json = json.loads((ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
    versions["src-tauri/tauri.conf.json"] = str(tauri_json.get("version", "<missing>"))

    ui_pkg = json.loads((ROOT / "ui" / "package.json").read_text(encoding="utf-8"))
    versions["ui/package.json"] = str(ui_pkg.get("version", "<missing>"))

    ui_lock = json.loads((ROOT / "ui" / "package-lock.json").read_text(encoding="utf-8"))
    lock_top = str(ui_lock.get("version", "<missing>"))
    lock_root = str(ui_lock.get("packages", {}).get("", {}).get("version", "<missing>"))
    versions["ui/package-lock.json"] = lock_top if lock_top == lock_root else f"{lock_top} / {lock_root}"

    app_json5 = (ROOT / "harmony-pc" / "AppScope" / "app.json5").read_text(encoding="utf-8")
    vn = re.search(r'"versionName"\s*:\s*"([^"]+)"', app_json5)
    vc = re.search(r'"versionCode"\s*:\s*(\d+)', app_json5)
    versions["harmony-pc/AppScope/app.json5"] = (
        f"{vn.group(1)} (code={vc.group(1)})" if vn and vc else "<missing>"
    )

    entry_oh = (ROOT / "harmony-pc" / "entry" / "oh-package.json5").read_text(encoding="utf-8")
    ev = re.search(r'"version"\s*:\s*"([^"]+)"', entry_oh)
    versions["harmony-pc/entry/oh-package.json5"] = ev.group(1) if ev else "<missing>"

    bridge_ets = (
        ROOT / "harmony-pc" / "entry" / "src" / "main" / "ets" / "bridge" / "HarmonyBridge.ets"
    ).read_text(encoding="utf-8")
    bv = re.search(r"readonly\s+appVersion\s*:\s*string\s*=\s*'([^']+)'", bridge_ets)
    versions["harmony-pc/.../HarmonyBridge.ets"] = bv.group(1) if bv else "<missing>"

    srv_mjs = (ROOT / "server" / "license_server.mjs").read_text(encoding="utf-8")
    sv = re.search(r"export\s+const\s+SERVER_VERSION\s*=\s*'([^']+)'", srv_mjs)
    versions["server/license_server.mjs"] = sv.group(1) if sv else "<missing>"

    return versions


def check_versions() -> int:
    versions = read_versions()
    base = versions["Cargo.toml"]
    try:
        major, minor, patch = parse_semver(base)
    except ValueError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    expected_code = compute_version_code(major, minor, patch)
    expected_harmony = f"{base} (code={expected_code})"

    ok = True
    for file_label, val in versions.items():
        expected = expected_harmony if file_label.endswith("app.json5") else base
        mark = "OK" if val == expected else "MISMATCH"
        if val != expected:
            ok = False
        print(f"[{mark:8}] {file_label:36} -> {val} (expected {expected})")

    return 0 if ok else 1


def write_versions(new_version: str) -> int:
    major, minor, patch = parse_semver(new_version)
    new_code = compute_version_code(major, minor, patch)

    # 1. Cargo.toml
    cargo_path = ROOT / "Cargo.toml"
    cargo_text = cargo_path.read_text(encoding="utf-8")
    updated_cargo, n = re.subn(
        r'(?ms)(^\[workspace\.package\].*?^version\s*=\s*")([^"]+)(")',
        rf"\g<1>{new_version}\g<3>",
        cargo_text,
        count=1,
    )
    if n != 1:
        raise RuntimeError("Failed to update [workspace.package].version in Cargo.toml")
    cargo_path.write_text(updated_cargo, encoding="utf-8", newline="\n")

    # 2. src-tauri/tauri.conf.json
    tauri_path = ROOT / "src-tauri" / "tauri.conf.json"
    tauri_text = tauri_path.read_text(encoding="utf-8")
    updated_tauri, n = re.subn(
        r'("version"\s*:\s*")([^"]+)(")',
        rf"\g<1>{new_version}\g<3>",
        tauri_text,
        count=1,
    )
    if n != 1:
        raise RuntimeError("Failed to update version in src-tauri/tauri.conf.json")
    tauri_path.write_text(updated_tauri, encoding="utf-8", newline="\n")

    # 3. ui/package.json
    pkg_path = ROOT / "ui" / "package.json"
    pkg_text = pkg_path.read_text(encoding="utf-8")
    updated_pkg, n = re.subn(
        r'("version"\s*:\s*")([^"]+)(")',
        rf"\g<1>{new_version}\g<3>",
        pkg_text,
        count=1,
    )
    if n != 1:
        raise RuntimeError("Failed to update version in ui/package.json")
    pkg_path.write_text(updated_pkg, encoding="utf-8", newline="\n")

    # 4. ui/package-lock.json
    lock_path = ROOT / "ui" / "package-lock.json"
    lock_data = json.loads(lock_path.read_text(encoding="utf-8"))
    lock_data["version"] = new_version
    if "" in lock_data.get("packages", {}):
        lock_data["packages"][""]["version"] = new_version
    lock_path.write_text(
        json.dumps(lock_data, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
        newline="\n",
    )

    # 5. harmony-pc/AppScope/app.json5
    app_path = ROOT / "harmony-pc" / "AppScope" / "app.json5"
    app_text = app_path.read_text(encoding="utf-8")
    app_text, n1 = re.subn(
        r'("versionName"\s*:\s*")([^"]+)(")',
        rf"\g<1>{new_version}\g<3>",
        app_text,
        count=1,
    )
    app_text, n2 = re.subn(
        r'("versionCode"\s*:\s*)(\d+)',
        rf"\g<1>{new_code}",
        app_text,
        count=1,
    )
    if n1 != 1 or n2 != 1:
        raise RuntimeError("Failed to update versionName/versionCode in harmony-pc/AppScope/app.json5")
    app_path.write_text(app_text, encoding="utf-8", newline="\n")

    # 6. harmony-pc/entry/oh-package.json5
    entry_path = ROOT / "harmony-pc" / "entry" / "oh-package.json5"
    entry_text = entry_path.read_text(encoding="utf-8")
    entry_text, n = re.subn(
        r'("version"\s*:\s*")([^"]+)(")',
        rf"\g<1>{new_version}\g<3>",
        entry_text,
        count=1,
    )
    if n != 1:
        raise RuntimeError("Failed to update version in harmony-pc/entry/oh-package.json5")
    entry_path.write_text(entry_text, encoding="utf-8", newline="\n")

    # 7. harmony-pc/entry/src/main/ets/bridge/HarmonyBridge.ets
    bridge_path = ROOT / "harmony-pc" / "entry" / "src" / "main" / "ets" / "bridge" / "HarmonyBridge.ets"
    bridge_text = bridge_path.read_text(encoding="utf-8")
    bridge_text, n = re.subn(
        r"(readonly\s+appVersion\s*:\s*string\s*=\s*')([^']+)(')",
        rf"\g<1>{new_version}\g<3>",
        bridge_text,
        count=1,
    )
    if n != 1:
        raise RuntimeError("Failed to update appVersion in HarmonyBridge.ets")
    bridge_path.write_text(bridge_text, encoding="utf-8", newline="\n")

    # 8. server/license_server.mjs
    srv_path = ROOT / "server" / "license_server.mjs"
    srv_text = srv_path.read_text(encoding="utf-8")
    srv_text, n = re.subn(
        r"(export\s+const\s+SERVER_VERSION\s*=\s*')([^']+)(')",
        rf"\g<1>{new_version}\g<3>",
        srv_text,
        count=1,
    )
    if n != 1:
        raise RuntimeError("Failed to update SERVER_VERSION in server/license_server.mjs")
    srv_path.write_text(srv_text, encoding="utf-8", newline="\n")

    print(f"Updated all 8 version files to v{new_version} (HarmonyOS versionCode={new_code}).")
    return check_versions()


def main() -> int:
    parser = argparse.ArgumentParser(description="Synchronize ClearDiff version across all targets.")
    parser.add_argument("version", nargs="?", help="New semantic version (e.g. 1.0.17)")
    parser.add_argument("--check", action="store_true", help="Verify all version files are in sync")
    args = parser.parse_args()

    if args.check or not args.version:
        return check_versions()
    return write_versions(args.version)


if __name__ == "__main__":
    sys.exit(main())
