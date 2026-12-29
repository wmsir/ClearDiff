#!/usr/bin/env python3
r"""
Validate and cross-compile ClearDiff's standalone HarmonyOS N-API / C-ABI native crate
(`crates/cleardiff-napi`) for HarmonyOS PC (`aarch64-unknown-linux-ohos`, etc.).

Modes:
  1. Static crate, ABI surface & HarmonyOS JSProxy parity verification (zero NDK needed):
       python scripts/build_cleardiff_harmony_napi.py --check

  2. Cross-compile `libcleardiff_napi.so` when `OHOS_NDK_HOME` is configured:
       python scripts/build_cleardiff_harmony_napi.py --target aarch64-unknown-linux-ohos
       python scripts/build_cleardiff_harmony_napi.py --target aarch64-unknown-linux-ohos --release
"""
from __future__ import annotations

import argparse
import os
import pathlib
import re
import shutil
import subprocess
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
ROOT_CARGO_TOML = REPO_ROOT / "Cargo.toml"
NAPI_CRATE_DIR = REPO_ROOT / "crates" / "cleardiff-napi"
NAPI_CARGO_TOML = NAPI_CRATE_DIR / "Cargo.toml"
NAPI_LIB_RS = NAPI_CRATE_DIR / "src" / "lib.rs"
HARMONY_BRIDGE_ETS = (
    REPO_ROOT / "harmony-pc" / "entry" / "src" / "main" / "ets" / "bridge" / "HarmonyBridge.ets"
)
HARMONY_INDEX_ETS = (
    REPO_ROOT / "harmony-pc" / "entry" / "src" / "main" / "ets" / "pages" / "Index.ets"
)

REQUIRED_CRATE_DEPS = (
    "cleardiff-core",
    "cleardiff-diff",
    "cleardiff-fs",
    "cleardiff-table",
    "cleardiff-hex",
    "cleardiff-media",
)

REQUIRED_ABI_ENTRYPOINTS = (
    "napi_diff_texts",
    "napi_merge_three_way_structured",
    "napi_compare_folders",
    "napi_compare_registry",
    "napi_compare_tables",
    "napi_compare_images",
    "napi_apply_archive_batch",
)

REQUIRED_HELPER_SYMBOLS = (
    "cleardiff_napi_abi_version",
    "cleardiff_napi_free_string",
)

REQUIRED_HARMONY_V110_METHODS = (
    "runHarmonyOcr",
    "watchLocalPaths",
    "unwatchLocalPaths",
    "harmonyHttpRequest",
)

TARGET_TO_OHOS_ABI = {
    "aarch64-unknown-linux-ohos": ("arm64-v8a", "aarch64-linux-ohos"),
    "x86_64-unknown-linux-ohos": ("x86_64", "x86_64-linux-ohos"),
    "armv7-unknown-linux-ohos": ("armeabi-v7a", "arm-linux-ohos"),
}


def verify_crate_and_abi() -> list[str]:
    errors: list[str] = []

    if not NAPI_CARGO_TOML.is_file():
        errors.append(f"Missing standalone Cargo.toml: {NAPI_CARGO_TOML}")
        return errors
    if not NAPI_LIB_RS.is_file():
        errors.append(f"Missing crate source: {NAPI_LIB_RS}")
        return errors

    cargo_txt = NAPI_CARGO_TOML.read_text(encoding="utf-8")
    lib_txt = NAPI_LIB_RS.read_text(encoding="utf-8")

    # 1. Confirm standalone crate isolation (must NOT be in root workspace members)
    if ROOT_CARGO_TOML.is_file():
        root_txt = ROOT_CARGO_TOML.read_text(encoding="utf-8")
        if re.search(r'"crates/cleardiff-napi"', root_txt):
            errors.append("Root Cargo.toml must NOT include 'crates/cleardiff-napi' in workspace members")
    if not re.search(r"(?m)^\[workspace\]\s*$", cargo_txt):
        errors.append("crates/cleardiff-napi/Cargo.toml must declare standalone [workspace]")

    # 2. Validate package name, cdylib crate-type, ohos-napi feature, and all 6 engine deps
    if not re.search(r'(?m)^name\s*=\s*"cleardiff-napi"\s*$', cargo_txt):
        errors.append("crates/cleardiff-napi/Cargo.toml missing name = \"cleardiff-napi\"")
    if not re.search(r'crate-type\s*=\s*\[[^\]]*"cdylib"[^\]]*\]', cargo_txt):
        errors.append("crates/cleardiff-napi/Cargo.toml must build crate-type \"cdylib\"")
    if not re.search(r'(?m)^ohos-napi\s*=', cargo_txt):
        errors.append("crates/cleardiff-napi/Cargo.toml missing optional feature 'ohos-napi'")
    for dep in REQUIRED_CRATE_DEPS:
        if not re.search(rf"(?m)^{re.escape(dep)}\s*=\s*\{{", cargo_txt):
            errors.append(f"crates/cleardiff-napi/Cargo.toml missing path dependency '{dep}'")

    # 3. Validate all 7 required C-ABI entrypoints + ohos-rs #[napi] wrappers + free/version helpers
    for fn_name in REQUIRED_ABI_ENTRYPOINTS:
        c_pat = rf'pub\s+(?:unsafe\s+)?extern\s+"C"\s+fn\s+{re.escape(fn_name)}\s*\('
        if not re.search(c_pat, lib_txt):
            errors.append(f"crates/cleardiff-napi/src/lib.rs missing C-ABI export '{fn_name}'")
        ohos_pat = rf"#\[napi\]\s*pub\s+fn\s+{re.escape(fn_name)}_ohos\s*\("
        if not re.search(ohos_pat, lib_txt):
            errors.append(f"crates/cleardiff-napi/src/lib.rs missing #[napi] binding '{fn_name}_ohos'")

    for helper in REQUIRED_HELPER_SYMBOLS:
        pat = rf'pub\s+(?:unsafe\s+)?extern\s+"C"\s+fn\s+{re.escape(helper)}\s*\('
        if not re.search(pat, lib_txt):
            errors.append(f"crates/cleardiff-napi/src/lib.rs missing ABI helper '{helper}'")

    # 4. Validate HarmonyBridge.ets & Index.ets JSProxy 47-method parity
    if HARMONY_BRIDGE_ETS.is_file() and HARMONY_INDEX_ETS.is_file():
        bridge_txt = HARMONY_BRIDGE_ETS.read_text(encoding="utf-8")
        index_txt = HARMONY_INDEX_ETS.read_text(encoding="utf-8")
        m_ml = re.search(r"methodList\s*:\s*\[([^\]]*)\]", index_txt, re.S)
        m_aml = re.search(r"asyncMethodList\s*:\s*\[([^\]]*)\]", index_txt, re.S)
        if not m_ml or not m_aml:
            errors.append("Index.ets missing javaScriptProxy methodList or asyncMethodList")
        else:
            ml = re.findall(r"'([A-Za-z0-9_]+)'", m_ml.group(1))
            aml = re.findall(r"'([A-Za-z0-9_]+)'", m_aml.group(1))
            for fn in REQUIRED_HARMONY_V110_METHODS:
                if fn not in ml:
                    errors.append(f"Index.ets methodList missing '{fn}'")
                if not re.search(rf"(?m)^\s{{2}}(?:async\s+)?{re.escape(fn)}\s*\(", bridge_txt):
                    errors.append(f"HarmonyBridge.ets missing public method '{fn}'")
            total = len(ml) + len(aml)
            if total != 47:
                errors.append(f"Expected 47 total Harmony JSProxy methods, found {total}")
    else:
        errors.append("HarmonyOS bridge source files not found under harmony-pc/")

    return errors


def resolve_ohos_ndk(explicit: str | None) -> pathlib.Path | None:
    candidates = []
    if explicit:
        candidates.append(explicit)
    for key in ("OHOS_NDK_HOME", "HARMONY_NDK_HOME", "DEVECO_SDK_HOME"):
        val = os.environ.get(key, "").strip()
        if val:
            candidates.append(val)
    for raw in candidates:
        base = pathlib.Path(raw).expanduser().resolve()
        for sub in (
            base,
            base / "native",
            base / "default" / "openharmony" / "native",
        ):
            llvm_dir = sub / "llvm" / "bin"
            sysroot = sub / "sysroot"
            if llvm_dir.is_dir() and sysroot.is_dir():
                return sub
    return None


def cross_build_ohos(
    target: str,
    release: bool,
    ndk_hint: str | None,
    out_dir: pathlib.Path | None,
    dry_run: bool,
) -> int:
    if target not in TARGET_TO_OHOS_ABI:
        print(
            f"[ERROR] Unsupported OHOS target '{target}'. Supported targets: {', '.join(TARGET_TO_OHOS_ABI)}",
            file=sys.stderr,
        )
        return 2

    abi_dir_name, clang_triple = TARGET_TO_OHOS_ABI[target]
    ndk_native = resolve_ohos_ndk(ndk_hint)
    if not ndk_native:
        print(
            "[ERROR] OHOS_NDK_HOME is not configured (or missing native/llvm & native/sysroot).\n"
            "Set OHOS_NDK_HOME=/path/to/openharmony/native (or pass --ndk-home) and retry,\n"
            "or run with --check for NDK-free crate & ABI surface validation.",
            file=sys.stderr,
        )
        return 3

    exe_suffix = ".exe" if os.name == "nt" else ""
    clang_bin = ndk_native / "llvm" / "bin" / f"clang{exe_suffix}"
    ar_bin = ndk_native / "llvm" / "bin" / f"llvm-ar{exe_suffix}"
    sysroot_dir = ndk_native / "sysroot"
    if not clang_bin.is_file():
        print(f"[ERROR] OHOS clang not found: {clang_bin}", file=sys.stderr)
        return 3

    env_key_upper = target.upper().replace("-", "_")
    env_key_lower = target.replace("-", "_")
    target_cflags = f"--target={clang_triple} --sysroot={sysroot_dir}"

    env = os.environ.copy()
    env[f"CC_{env_key_lower}"] = str(clang_bin)
    env[f"AR_{env_key_lower}"] = str(ar_bin)
    env[f"CFLAGS_{env_key_lower}"] = target_cflags
    env[f"CARGO_TARGET_{env_key_upper}_LINKER"] = str(clang_bin)
    env[f"CARGO_TARGET_{env_key_upper}_RUSTFLAGS"] = (
        f"-C link-arg=--target={clang_triple} -C link-arg=--sysroot={sysroot_dir}"
    )

    cmd = [
        "cargo",
        "build",
        "--manifest-path",
        str(NAPI_CARGO_TOML),
        "--target",
        target,
        "--features",
        "ohos-napi",
    ]
    if release:
        cmd.append("--release")

    profile_name = "release" if release else "debug"
    built_so = NAPI_CRATE_DIR / "target" / target / profile_name / "libcleardiff_napi.so"
    dest_dir = out_dir or (REPO_ROOT / "harmony-pc" / "entry" / "libs" / abi_dir_name)
    dest_so = dest_dir / "libcleardiff_napi.so"

    print(f"[OHOS N-API] Target       : {target} (ABI: {abi_dir_name})")
    print(f"[OHOS N-API] NDK Native   : {ndk_native}")
    print(f"[OHOS N-API] Command      : {' '.join(cmd)}")
    print(f"[OHOS N-API] Output .so   : {dest_so}")

    if dry_run:
        print("[OHOS N-API] Dry run requested; skipping cargo invocation.")
        return 0

    subprocess.run(cmd, cwd=str(REPO_ROOT), env=env, check=True)
    if not built_so.is_file():
        print(f"[ERROR] Expected shared library not produced: {built_so}", file=sys.stderr)
        return 4

    dest_dir.mkdir(parents=True, exist_ok=True)
    shutil.copy2(built_so, dest_so)
    print(f"[OHOS N-API] PASS: staged {dest_so} ({dest_so.stat().st_size} bytes)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Validate and build ClearDiff standalone HarmonyOS N-API native crate."
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Validate crate layout, ABI entrypoints, and HarmonyOS JSProxy parity without OHOS NDK",
    )
    parser.add_argument(
        "--target",
        default="aarch64-unknown-linux-ohos",
        help="Rust OHOS cross-compilation target triple (default: aarch64-unknown-linux-ohos)",
    )
    parser.add_argument("--release", action="store_true", help="Build in release profile")
    parser.add_argument("--ndk-home", help="Explicit path to OHOS NDK (overrides OHOS_NDK_HOME)")
    parser.add_argument("--out-dir", help="Destination directory for libcleardiff_napi.so")
    parser.add_argument("--dry-run", action="store_true", help="Print build configuration without compiling")
    args = parser.parse_args()

    errors = verify_crate_and_abi()
    if errors:
        print("[OHOS N-API] Verification FAILED:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(
        "[OHOS N-API] PASS: standalone crates/cleardiff-napi layout, "
        f"{len(REQUIRED_CRATE_DEPS)} engine deps, "
        f"{len(REQUIRED_ABI_ENTRYPOINTS)} C-ABI + #[napi] entrypoints, "
        "and 47/47 HarmonyOS JSProxy parity verified."
    )
    if args.check:
        return 0

    out_path = pathlib.Path(args.out_dir).expanduser().resolve() if args.out_dir else None
    return cross_build_ohos(
        target=args.target,
        release=args.release,
        ndk_hint=args.ndk_home,
        out_dir=out_path,
        dry_run=args.dry_run,
    )


if __name__ == "__main__":
    sys.exit(main())
