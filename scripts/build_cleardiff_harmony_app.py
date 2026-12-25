#!/usr/bin/env python3
r"""
Build, statically lint, and sign 明镜比对 ClearDiff HarmonyOS PC release packages (.app / .hap).

Requires Huawei Command Line Tools for HarmonyOS (hvigorw / ohpm / hap-sign-tool.jar).

Usage:
  # 1. Build unsigned Release .app / .hap + run CodeLinter & app_check_tool.jar
  python scripts/build_cleardiff_harmony_app.py --tools-dir /path/to/command-line-tools --allow-unsigned

  # 2. First-time ECDSA secp256r1 release keystore (.p12) + CSR (.csr) generation for Huawei AGC
  python scripts/build_cleardiff_harmony_app.py --tools-dir /path/to/command-line-tools --init-keystore

  # 3. Build & sign official Release .app / .hap (auto-verifies signature)
  python scripts/build_cleardiff_harmony_app.py --tools-dir /path/to/command-line-tools --secrets-dir /path/to/harmony-secrets
"""
from __future__ import annotations

import argparse
import getpass
import hashlib
import json
import os
import pathlib
import re
import secrets
import shutil
import subprocess
import sys
import tempfile

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
UI_DIR = REPO_ROOT / "ui"
HARMONY_DIR = REPO_ROOT / "harmony-pc"
BUILD_PROFILE = HARMONY_DIR / "build-profile.json5"
APP_JSON5 = HARMONY_DIR / "AppScope" / "app.json5"


def resolve_secrets_dir(explicit: str | None) -> pathlib.Path:
    if explicit:
        return pathlib.Path(explicit).expanduser().resolve()
    env_dir = os.environ.get("CLEARDIFF_HARMONY_SECRETS_DIR", "").strip()
    if env_dir:
        return pathlib.Path(env_dir).expanduser().resolve()
    # Support optional sibling monorepo layout (`../secrets/harmony/cleardiff`) when present,
    # otherwise fall back to an ignored repo-local `.harmony-signing/` directory.
    sibling = REPO_ROOT.parent / "secrets" / "harmony" / "cleardiff"
    if sibling.is_dir():
        return sibling
    return REPO_ROOT / ".harmony-signing"


def find_tools_dir(explicit_dir: str | None) -> pathlib.Path | None:
    candidates: list[str] = []
    if explicit_dir:
        candidates.append(explicit_dir)
    for env_key in ("HARMONY_CLI_HOME", "DEVECO_SDK_HOME", "COMMANDLINE_TOOLS_HOME"):
        val = os.environ.get(env_key, "").strip()
        if val:
            candidates.append(val)
    home = pathlib.Path.home()
    if os.name == "nt":
        candidates.extend([
            r"C:\harmony-tools",
            r"C:\command-line-tools",
            r"D:\harmony-tools",
            str(home / "Downloads" / "command-line-tools"),
            str(home / "Downloads" / "commandline-tools-windows"),
            r"C:\Program Files\Huawei\DevEco Studio\tools",
        ])
    else:
        candidates.extend([
            str(home / "harmony-tools"),
            str(home / "command-line-tools"),
            "/opt/command-line-tools",
            "/Applications/DevEco-Studio.app/Contents/tools",
        ])

    for raw in candidates:
        root = pathlib.Path(raw)
        if not root.is_dir():
            continue
        for sub in ("", "command-line-tools"):
            base = (root / sub) if sub else root
            if (base / "bin" / "hvigorw.bat").is_file() or (base / "bin" / "hvigorw").is_file():
                return base
    return None


def read_app_version() -> tuple[str, int]:
    ver = "1.3.0"
    code = 10300
    if APP_JSON5.is_file():
        txt = APP_JSON5.read_text(encoding="utf-8")
        mv = re.search(r'"versionName"\s*:\s*"([^"]+)"', txt)
        mc = re.search(r'"versionCode"\s*:\s*(\d+)', txt)
        if mv:
            ver = mv.group(1)
        if mc:
            code = int(mc.group(1))
    return ver, code


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def resolve_java(tools_dir: pathlib.Path) -> str:
    exe = "java.exe" if os.name == "nt" else "java"
    for rel in (
        pathlib.Path("tool") / "jdk" / "bin" / exe,
        pathlib.Path("jbr") / "bin" / exe,
    ):
        cand = tools_dir / rel
        if cand.is_file():
            return str(cand)
    return shutil.which("java") or "java"


def resolve_sign_jar(tools_dir: pathlib.Path) -> pathlib.Path:
    sign_jar = tools_dir / "sdk" / "default" / "openharmony" / "toolchains" / "lib" / "hap-sign-tool.jar"
    if not sign_jar.is_file():
        raise FileNotFoundError(f"Huawei hap-sign-tool.jar not found: {sign_jar}")
    return sign_jar


def run_redacted(cmd: list[str], env: dict[str, str] | None = None, step_name: str = "command") -> None:
    """Run signing/keystore commands while redacting sensitive password arguments and output on error."""
    proc = subprocess.run(cmd, env=env, capture_output=True, text=True)
    if proc.returncode != 0:
        secret_flags = {"-keyPwd", "-keystorePwd", "-storePassword", "-keyPassword"}
        redacted: list[str] = []
        secret_values: list[str] = []
        mask_next = False
        for arg in cmd:
            if mask_next:
                if arg:
                    secret_values.append(arg)
                redacted.append("***REDACTED***")
                mask_next = False
            else:
                redacted.append(arg)
                if arg in secret_flags:
                    mask_next = True
        stderr_tail = (proc.stderr or proc.stdout or "").strip()[-800:]
        for sec in secret_values:
            stderr_tail = stderr_tail.replace(sec, "***REDACTED***")
        raise RuntimeError(
            f"[Harmony] {step_name} failed (exit={proc.returncode})\n"
            f"  cmd: {' '.join(redacted)}\n"
            f"  detail: {stderr_tail}"
        )


def strip_json5_comments_and_trailing_commas(raw: str) -> str:
    """Minimal JSON5 -> JSON sanitizer for HarmonyOS build-profile.json5 (strips //, /* */, trailing commas)."""
    out: list[str] = []
    i = 0
    n = len(raw)
    in_str: str | None = None
    while i < n:
        ch = raw[i]
        if in_str:
            out.append(ch)
            if ch == "\\" and i + 1 < n:
                out.append(raw[i + 1])
                i += 2
                continue
            if ch == in_str:
                in_str = None
            i += 1
            continue
        if ch in ('"', "'"):
            in_str = ch
            out.append(ch)
            i += 1
            continue
        if ch == "/" and i + 1 < n and raw[i + 1] == "/":
            nl = raw.find("\n", i + 2)
            i = n if nl < 0 else nl
            continue
        if ch == "/" and i + 1 < n and raw[i + 1] == "*":
            end = raw.find("*/", i + 2)
            i = n if end < 0 else end + 2
            continue
        out.append(ch)
        i += 1
    no_comments = "".join(out)
    return re.sub(r",(\s*[}\]])", r"\1", no_comments)


def restrict_file_acl(path: pathlib.Path) -> None:
    if os.name != "nt":
        try:
            os.chmod(path, 0o600)
        except OSError:
            pass
        return
    user = os.environ.get("USERNAME")
    if not user:
        return
    try:
        subprocess.run(
            ["icacls", str(path), "/inheritance:r", "/grant:r", f"{user}:(R,W)"],
            capture_output=True,
            check=False,
        )
    except OSError:
        pass


def atomic_write_text(path: pathlib.Path, content: str) -> None:
    fd, tmp_path = tempfile.mkstemp(prefix=".tmp_", dir=str(path.parent))
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as f:
            f.write(content)
        os.replace(tmp_path, str(path))
    finally:
        if os.path.exists(tmp_path):
            try:
                os.unlink(tmp_path)
            except OSError:
                pass


def find_unique_ext(directory: pathlib.Path, ext: str) -> pathlib.Path | None:
    matches = sorted(
        p for p in directory.iterdir()
        if p.is_file() and p.name.lower().endswith(ext)
    )
    if len(matches) > 1:
        raise RuntimeError(
            f"Multiple {ext} files found in {directory}; keep only the active one: {[str(m) for m in matches]}"
        )
    return matches[0] if matches else None


def init_keystore(tools_dir: pathlib.Path, secrets_dir: pathlib.Path) -> None:
    secrets_dir.mkdir(parents=True, exist_ok=True)
    p12 = secrets_dir / "cleardiff_release.p12"
    csr = secrets_dir / "cleardiff_release.csr"
    cred_path = secrets_dir / "README_CREDENTIALS.txt"
    if p12.is_file():
        print(f"[Harmony] Keystore already exists, skipping: {p12}")
        return

    sign_jar = resolve_sign_jar(tools_dir)
    java_bin = resolve_java(tools_dir)
    alias = os.environ.get("CLEARDIFF_HARMONY_KEY_ALIAS", "").strip() or "cleardiff_release"
    alphabet = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789"
    store_pwd = os.environ.get("CLEARDIFF_HARMONY_STORE_PWD") or "".join(secrets.choice(alphabet) for _ in range(20))
    key_pwd = os.environ.get("CLEARDIFF_HARMONY_KEY_PWD") or store_pwd

    print("[Harmony] Generating ECDSA secp256r1 release keystore (.p12) ...", flush=True)
    run_redacted(
        [
            java_bin, "-jar", str(sign_jar), "generate-keypair",
            "-keyAlias", alias,
            "-keyAlg", "ECC",
            "-keySize", "NIST-P-256",
            "-keystoreFile", str(p12),
            "-keyPwd", key_pwd,
            "-keystorePwd", store_pwd,
        ],
        step_name="generate-keypair",
    )
    restrict_file_acl(p12)

    print("[Harmony] Generating CSR (.csr) for Huawei AppGallery Connect ...", flush=True)
    run_redacted(
        [
            java_bin, "-jar", str(sign_jar), "generate-csr",
            "-keyAlias", alias,
            "-subject", "C=CN,O=FWPT,OU=ClearDiff,CN=ClearDiff Release",
            "-signAlg", "SHA256withECDSA",
            "-keystoreFile", str(p12),
            "-keyPwd", key_pwd,
            "-keystorePwd", store_pwd,
            "-outFile", str(csr),
        ],
        step_name="generate-csr",
    )

    atomic_write_text(
        cred_path,
        "# ClearDiff HarmonyOS Release Signing Credentials (NEVER commit to git)\n"
        f"Bundle Name : cn.fwpt.cleardiff\n"
        f"Key Alias   : {alias}\n"
        f"Store Pass  : {store_pwd}\n"
        f"Key Pass    : {key_pwd}\n"
        f"Keystore    : {p12}\n"
        f"CSR File    : {csr}\n",
    )
    restrict_file_acl(cred_path)
    print(f"[DONE] Generated keystore and CSR:\n  - {p12}\n  - {csr}\n  - {cred_path}")
    print("Upload cleardiff_release.csr to Huawei AppGallery Connect to obtain release .cer and .p7b files.")


def parse_credentials(secrets_dir: pathlib.Path) -> dict[str, str] | None:
    if not secrets_dir.is_dir():
        return None
    p7b = find_unique_ext(secrets_dir, ".p7b")
    if not p7b:
        return None

    search_dirs = [secrets_dir]

    for base in search_dirs:
        p12 = find_unique_ext(base, ".p12")
        cer = find_unique_ext(base, ".cer")
        if not p12 or not cer:
            continue

        store_pwd = os.environ.get("CLEARDIFF_HARMONY_STORE_PWD", "").strip()
        key_pwd = os.environ.get("CLEARDIFF_HARMONY_KEY_PWD", "").strip()
        alias = os.environ.get("CLEARDIFF_HARMONY_KEY_ALIAS", "").strip()

        cred_path = base / "README_CREDENTIALS.txt"
        if cred_path.is_file():
            txt = cred_path.read_text(encoding="utf-8")
            if not store_pwd:
                m_pass = re.search(r"Store Pass\s*:\s*(\S+)", txt)
                if m_pass:
                    store_pwd = m_pass.group(1).strip()
            if not key_pwd:
                m_kpass = re.search(r"Key Pass\s*:\s*(\S+)", txt)
                key_pwd = m_kpass.group(1).strip() if m_kpass else store_pwd
            if not alias:
                m_alias = re.search(r"Key Alias\s*:\s*(\S+)", txt)
                if m_alias:
                    alias = m_alias.group(1).strip()

        if not store_pwd and sys.stdin.isatty():
            store_pwd = getpass.getpass(f"[Harmony] Enter keystore password ({p12.name}): ").strip()
            key_pwd = key_pwd or store_pwd

        if not store_pwd:
            continue

        return {
            "storeFile": str(p12).replace("\\", "/"),
            "storePassword": store_pwd,
            "keyAlias": alias or "cleardiff_release",
            "keyPassword": key_pwd or store_pwd,
            "signAlg": "SHA256withECDSA",
            "profile": str(p7b).replace("\\", "/"),
            "certpath": str(cer).replace("\\", "/"),
        }
    return None


def clean_build_caches() -> None:
    for rel in (".hvigor", "build", pathlib.Path("entry") / "build", "oh_modules"):
        p = HARMONY_DIR / rel
        if p.is_dir():
            shutil.rmtree(p, ignore_errors=True)
    lock_file = HARMONY_DIR / "oh-package-lock.json5"
    if lock_file.is_file():
        try:
            lock_file.unlink()
        except OSError:
            pass


def main() -> int:
    parser = argparse.ArgumentParser(description="Build & sign ClearDiff HarmonyOS PC .app/.hap")
    parser.add_argument("--tools-dir", help="Path to unzipped Huawei Command Line Tools for HarmonyOS")
    parser.add_argument("--secrets-dir", help="Directory containing AGC .p7b/.cer/.p12 signing materials")
    parser.add_argument("--out-dir", help="Output directory for built .app/.hap packages")
    parser.add_argument("--skip-web", action="store_true", help="Skip frontend build & rawfile/web sync")
    parser.add_argument("--skip-lint", action="store_true", help="Skip Huawei CodeLinter check")
    parser.add_argument("--allow-unsigned", action="store_true", help="Allow unsigned output when AGC credentials are absent")
    parser.add_argument("--keep-cache", action="store_true", help="Keep hvigor/oh_modules cache after packaging")
    parser.add_argument("--init-keystore", action="store_true", help="Generate release .p12 + .csr and exit")
    args = parser.parse_args()

    secrets_dir = resolve_secrets_dir(args.secrets_dir)
    tools_dir = find_tools_dir(args.tools_dir)
    if not tools_dir:
        print(
            "[ERROR] Huawei Command Line Tools for HarmonyOS (hvigorw) not found.\n"
            "Pass --tools-dir /path/to/command-line-tools or set HARMONY_CLI_HOME.",
            file=sys.stderr,
        )
        return 2

    print(f"[Harmony] Using Command Line Tools: {tools_dir}", flush=True)

    if args.init_keystore:
        init_keystore(tools_dir, secrets_dir)
        return 0

    creds = parse_credentials(secrets_dir)
    if not creds and not args.allow_unsigned:
        print(
            f"[ERROR] Signing credentials (.p7b + .p12 + .cer) not found under {secrets_dir}.\n"
            "Pass --allow-unsigned to verify unsigned Release packaging, or provide --secrets-dir.",
            file=sys.stderr,
        )
        return 3

    if not args.skip_web:
        print("[Harmony] Building ClearDiff frontend & syncing rawfile/web ...", flush=True)
        npm_bin = "npm.cmd" if os.name == "nt" else "npm"
        subprocess.run([npm_bin, "run", "build"], cwd=str(UI_DIR), check=True)
        subprocess.run(["node", str(REPO_ROOT / "scripts" / "build-harmony.mjs")], cwd=str(REPO_ROOT), check=True)

    ver, ver_code = read_app_version()
    print(f"[Harmony] App version: v{ver} (versionCode={ver_code})", flush=True)

    orig_profile = BUILD_PROFILE.read_text(encoding="utf-8")
    profile_mutated = False
    try:
        profile_obj = json.loads(strip_json5_comments_and_trailing_commas(orig_profile))
        if profile_obj.get("app", {}).get("signingConfigs"):
            profile_obj["app"]["signingConfigs"] = []
            atomic_write_text(BUILD_PROFILE, json.dumps(profile_obj, ensure_ascii=False, indent=2) + "\n")
            profile_mutated = True

        env = os.environ.copy()
        bin_dir = tools_dir / "bin"
        extra_paths = [str(bin_dir)]
        for extra in (
            tools_dir / "tool" / "node",
            tools_dir / "sdk" / "default" / "openharmony" / "previewer" / "common" / "bin",
        ):
            if extra.is_dir():
                extra_paths.append(str(extra))
        env["PATH"] = os.pathsep.join(extra_paths) + os.pathsep + env.get("PATH", "")
        env["DEVECO_SDK_HOME"] = str(tools_dir / "sdk")

        def resolve_bin(name: str) -> pathlib.Path | None:
            for cand_name in ([f"{name}.bat", name] if os.name == "nt" else [name]):
                cand = bin_dir / cand_name
                if cand.is_file():
                    return cand
            return None

        hvigorw = resolve_bin("hvigorw")
        if not hvigorw:
            raise FileNotFoundError(f"hvigorw not found in {bin_dir}")

        ohpm = resolve_bin("ohpm")
        if ohpm:
            print("[Harmony] Installing ohpm dependencies ...", flush=True)
            subprocess.run([str(ohpm), "install", "--all"], cwd=str(HARMONY_DIR), env=env, check=True)

        codelinter = resolve_bin("codelinter")
        if not args.skip_lint and codelinter:
            print("[Harmony] Running Huawei CodeLinter compliance check ...", flush=True)
            lint_proc = subprocess.run(
                [str(codelinter), str(HARMONY_DIR)],
                cwd=str(HARMONY_DIR),
                env=env,
                capture_output=True,
                text=True,
            )
            lint_out = (lint_proc.stdout or "") + "\n" + (lint_proc.stderr or "")
            if "No defects found in your code." in lint_out:
                print("[Harmony] CodeLinter: No defects found in your code. (PASS)", flush=True)
            else:
                print(lint_out, file=sys.stderr, flush=True)
                raise RuntimeError(f"Huawei CodeLinter found defects (exit={lint_proc.returncode})")

        print("[Harmony] Cleaning previous hvigor build cache ...", flush=True)
        subprocess.run([str(hvigorw), "clean", "--no-daemon"], cwd=str(HARMONY_DIR), env=env, check=True)

        print("[Harmony] Building Release .hap & .app via hvigorw ...", flush=True)
        subprocess.run(
            [
                str(hvigorw),
                "assembleApp",
                "--mode", "project",
                "-p", "product=default",
                "-p", "buildMode=release",
                "--no-daemon",
            ],
            cwd=str(HARMONY_DIR),
            env=env,
            check=True,
        )

        hap_outputs = HARMONY_DIR / "entry" / "build" / "default" / "outputs" / "default"
        app_outputs = HARMONY_DIR / "build" / "outputs" / "default"

        unsigned_haps = sorted(p for p in hap_outputs.iterdir() if p.name.endswith("-unsigned.hap"))
        unsigned_apps = sorted(p for p in app_outputs.iterdir() if p.name.endswith("-unsigned.app"))
        if not unsigned_apps:
            raise RuntimeError(f"No *-unsigned.app found in {app_outputs}")

        out_dir = pathlib.Path(args.out_dir).expanduser().resolve() if args.out_dir else (secrets_dir / "release")
        out_dir.mkdir(parents=True, exist_ok=True)

        src_app = unsigned_apps[0]
        src_hap = unsigned_haps[0] if unsigned_haps else None

        dst_unsigned_app = out_dir / f"ClearDiff-v{ver}-harmony-pc-unsigned.app"
        shutil.copy2(src_app, dst_unsigned_app)
        print(
            f"[DONE] Unsigned .app: {dst_unsigned_app} "
            f"({dst_unsigned_app.stat().st_size} bytes, sha256={sha256_file(dst_unsigned_app)})",
            flush=True,
        )

        if src_hap:
            dst_unsigned_hap = out_dir / f"ClearDiff-v{ver}-harmony-pc-unsigned.hap"
            shutil.copy2(src_hap, dst_unsigned_hap)
            print(
                f"[DONE] Unsigned .hap: {dst_unsigned_hap} "
                f"({dst_unsigned_hap.stat().st_size} bytes, sha256={sha256_file(dst_unsigned_hap)})",
                flush=True,
            )

        check_jar = tools_dir / "sdk" / "default" / "openharmony" / "toolchains" / "lib" / "app_check_tool.jar"
        java_bin = resolve_java(tools_dir)
        if check_jar.is_file() and java_bin:
            scan_dir = tempfile.mkdtemp(prefix="cleardiff_app_check_")
            try:
                print("[Harmony] Running Huawei app_check_tool.jar on Release .app ...", flush=True)
                subprocess.run(
                    [
                        java_bin, "-jar", str(check_jar),
                        "--input", str(src_app),
                        "--out-path", scan_dir,
                        "--stat-duplicate", "true",
                        "--stat-file-size", "512",
                        "--stat-suffix", "true",
                    ],
                    env=env,
                    check=True,
                )
                print("[Harmony] Huawei app_check_tool.jar scan passed!", flush=True)
            finally:
                shutil.rmtree(scan_dir, ignore_errors=True)

        if creds:
            sign_jar = resolve_sign_jar(tools_dir)

            def sign_and_verify(in_file: pathlib.Path, out_file: pathlib.Path, sign_code: str) -> None:
                sign_cmd = [
                    java_bin, "-jar", str(sign_jar), "sign-app",
                    "-keyAlias", creds["keyAlias"],
                    "-signAlg", creds["signAlg"],
                    "-mode", "localSign",
                    "-appCertFile", creds["certpath"],
                    "-profileFile", creds["profile"],
                    "-inFile", str(in_file),
                    "-keystoreFile", creds["storeFile"],
                    "-outFile", str(out_file),
                    "-keyPwd", creds["keyPassword"],
                    "-keystorePwd", creds["storePassword"],
                    "-signCode", sign_code,
                ]
                print(f"[Harmony] Signing {in_file.name} -> {out_file.name} ...", flush=True)
                run_redacted(sign_cmd, env=env, step_name=f"sign-app({out_file.name})")

                tmp_cert = out_file.with_suffix(out_file.suffix + ".verify.cer")
                tmp_prof = out_file.with_suffix(out_file.suffix + ".verify.p7b")
                try:
                    verify_cmd = [
                        java_bin, "-jar", str(sign_jar), "verify-app",
                        "-inFile", str(out_file),
                        "-outCertchain", str(tmp_cert),
                        "-outProfile", str(tmp_prof),
                    ]
                    run_redacted(verify_cmd, env=env, step_name=f"verify-app({out_file.name})")
                finally:
                    for tmp_f in (tmp_cert, tmp_prof):
                        if tmp_f.exists():
                            try:
                                tmp_f.unlink()
                            except OSError:
                                pass

            dst_app = out_dir / f"ClearDiff-v{ver}-harmony-pc-signed.app"
            sign_and_verify(src_app, dst_app, sign_code="0")
            print(
                f"[DONE] Signed & verified .app: {dst_app} "
                f"({dst_app.stat().st_size} bytes, sha256={sha256_file(dst_app)})",
                flush=True,
            )

            if src_hap:
                dst_hap = out_dir / f"ClearDiff-v{ver}-harmony-pc-signed.hap"
                sign_and_verify(src_hap, dst_hap, sign_code="1")
                print(
                    f"[DONE] Signed & verified .hap: {dst_hap} "
                    f"({dst_hap.stat().st_size} bytes, sha256={sha256_file(dst_hap)})",
                    flush=True,
                )
        else:
            print(
                f"\n[NEXT] Place Huawei AGC release credentials (.p7b + .cer + .p12) in:\n"
                f"       {secrets_dir}\n"
                f"       Then rerun without --allow-unsigned to produce signed & verified .app/.hap packages.",
                flush=True,
            )
        return 0
    finally:
        if profile_mutated:
            atomic_write_text(BUILD_PROFILE, orig_profile)
        if not args.keep_cache:
            clean_build_caches()


if __name__ == "__main__":
    sys.exit(main())
