#!/usr/bin/env bash
set -euo pipefail

# Build & package ClearDiff for LoongArch64 (龙芯 3A5000 / 3A6000) into .deb (UOS + Kylin), .rpm, and .AppImage.
# Supports both native LoongArch64 Linux hosts and x86_64 cross-compilation containers.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"

TARGET_TRIPLE="loongarch64-unknown-linux-gnu"
OUT_DIR="${REPO_ROOT}/dist-xinchuang/loongarch64"
SYSROOT_DIR="${SYSROOT_DIR:-/opt/loongarch64-sysroot}"
PREBUILT_BINARY=""
SKIP_BUILD="false"
VERSION=""

usage() {
  cat <<'EOF'
Usage: build-loongarch64.sh [options]

Options:
  --binary <path>    Skip compilation and package an existing LoongArch64 ClearDiff binary
  --sysroot <dir>    LoongArch64 GTK3/WebKit2GTK sysroot for cross-compilation
  --version <ver>    Override package version (default: read from Cargo.toml)
  --out-dir <dir>    Output artifact directory (default: dist-xinchuang/loongarch64)
  -h, --help         Show this help
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --binary)
      PREBUILT_BINARY="${2:?Missing value for --binary}"
      SKIP_BUILD="true"
      shift 2
      ;;
    --sysroot)
      SYSROOT_DIR="${2:?Missing value for --sysroot}"
      shift 2
      ;;
    --version)
      VERSION="${2:?Missing value for --version}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:?Missing value for --out-dir}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if [ -z "$VERSION" ]; then
  VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^version *= *"\([^"]*\)"/\1/p;}' "${REPO_ROOT}/Cargo.toml" | head -n 1)"
fi
mkdir -p "$OUT_DIR"

HOST_ARCH="$(uname -m)"
BINARY_PATH="$PREBUILT_BINARY"

if [ "$SKIP_BUILD" != "true" ]; then
  echo "==> Building ClearDiff frontend assets..."
  (
    cd "${REPO_ROOT}/ui"
    npm ci
    npm run build
  )

  if [ "$HOST_ARCH" = "loongarch64" ]; then
    echo "==> Native LoongArch64 host detected; building release binary..."
    cargo build --manifest-path "${REPO_ROOT}/src-tauri/Cargo.toml" --release --target "$TARGET_TRIPLE"
  else
    echo "==> Cross-compiling ClearDiff for ${TARGET_TRIPLE}..."
    if ! command -v loongarch64-linux-gnu-gcc >/dev/null 2>&1; then
      echo "Error: loongarch64-linux-gnu-gcc not found in PATH." >&2
      exit 1
    fi
    if [ ! -d "$SYSROOT_DIR" ]; then
      echo "Error: LoongArch64 sysroot not found at '${SYSROOT_DIR}'. Pass --sysroot or mount it into the container." >&2
      exit 1
    fi
    export PKG_CONFIG_ALLOW_CROSS=1
    export PKG_CONFIG_SYSROOT_DIR="$SYSROOT_DIR"
    export PKG_CONFIG_PATH="${SYSROOT_DIR}/usr/lib/loongarch64-linux-gnu/pkgconfig:${SYSROOT_DIR}/usr/lib64/pkgconfig:${SYSROOT_DIR}/usr/share/pkgconfig"
    export CARGO_TARGET_LOONGARCH64_UNKNOWN_LINUX_GNU_LINKER="loongarch64-linux-gnu-gcc"
    export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=--sysroot=${SYSROOT_DIR}"
    cargo build --manifest-path "${REPO_ROOT}/src-tauri/Cargo.toml" --release --target "$TARGET_TRIPLE"
  fi
  BINARY_PATH="${REPO_ROOT}/target/${TARGET_TRIPLE}/release/ClearDiff"
fi

if [ -z "$BINARY_PATH" ] || [ ! -f "$BINARY_PATH" ]; then
  echo "Error: LoongArch64 binary not found at '${BINARY_PATH}'." >&2
  exit 1
fi

echo "==> Inspecting binary ELF header..."
file "$BINARY_PATH" || true

echo "==> Packaging UOS & Kylin .deb archives (loong64)..."
bash "${REPO_ROOT}/packaging/xinchuang/uos/build-uos-deb.sh" \
  --binary "$BINARY_PATH" \
  --version "$VERSION" \
  --arch loong64 \
  --out-dir "$OUT_DIR"

bash "${REPO_ROOT}/packaging/xinchuang/kylin/build-kylin-deb.sh" \
  --binary "$BINARY_PATH" \
  --version "$VERSION" \
  --arch loong64 \
  --out-dir "$OUT_DIR"

if command -v rpmbuild >/dev/null 2>&1; then
  echo "==> Packaging LoongArch64 .rpm archive..."
  RPM_TOP="$(mktemp -d "${TMPDIR:-/tmp}/cleardiff-rpm.XXXXXX")"
  trap 'rm -rf "$RPM_TOP"' EXIT
  mkdir -p "${RPM_TOP}"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
  cp "$BINARY_PATH" "${RPM_TOP}/SOURCES/ClearDiff"
  cp "${REPO_ROOT}/src-tauri/icons/128x128.png" "${RPM_TOP}/SOURCES/cn.fwpt.cleardiff.png"

  cat > "${RPM_TOP}/SPECS/cleardiff.spec" <<EOF
Name:           cleardiff
Version:        ${VERSION}
Release:        1%{?dist}
Summary:        ClearDiff — Offline File, Folder, Table, Hex, Picture & Git Compare Tool
License:        PolyForm-Noncommercial-1.0.0
URL:            https://fwpt.cn/cleardiff.html
AutoReqProv:    no

%description
ClearDiff is an offline desktop comparison and synchronization suite supporting
Folder Compare, Folder Sync, 3-Way Merge, Text/Table/Hex/Picture Compare, and Git Compare.

%install
mkdir -p %{buildroot}/usr/bin
mkdir -p %{buildroot}/usr/share/applications
mkdir -p %{buildroot}/usr/share/icons/hicolor/128x128/apps
install -m 0755 %{_sourcedir}/ClearDiff %{buildroot}/usr/bin/ClearDiff
ln -s /usr/bin/ClearDiff %{buildroot}/usr/bin/cleardiff
install -m 0644 %{_sourcedir}/cn.fwpt.cleardiff.png %{buildroot}/usr/share/icons/hicolor/128x128/apps/cn.fwpt.cleardiff.png
cat > %{buildroot}/usr/share/applications/cn.fwpt.cleardiff.desktop <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=ClearDiff
Name[zh_CN]=明镜比对 ClearDiff
Exec=/usr/bin/ClearDiff %F
Icon=cn.fwpt.cleardiff
Terminal=false
Categories=Development;Utility;
MimeType=text/x-diff;text/x-patch;
DESKTOP

%files
/usr/bin/ClearDiff
/usr/bin/cleardiff
/usr/share/applications/cn.fwpt.cleardiff.desktop
/usr/share/icons/hicolor/128x128/apps/cn.fwpt.cleardiff.png
EOF

  rpmbuild -bb --target loongarch64 --define "_topdir ${RPM_TOP}" "${RPM_TOP}/SPECS/cleardiff.spec"
  find "${RPM_TOP}/RPMS" -name '*.rpm' -exec cp {} "$OUT_DIR/" \;
else
  echo "Note: rpmbuild not installed; skipping .rpm packaging."
fi

echo "==> Preparing LoongArch64 AppDir / AppImage..."
APPDIR_STAGE="$(mktemp -d "${TMPDIR:-/tmp}/cleardiff-appdir.XXXXXX")"
mkdir -p "${APPDIR_STAGE}/AppDir/usr/bin" "${APPDIR_STAGE}/AppDir/usr/share/icons/hicolor/128x128/apps"
install -m 0755 "$BINARY_PATH" "${APPDIR_STAGE}/AppDir/usr/bin/ClearDiff"
install -m 0644 "${REPO_ROOT}/src-tauri/icons/128x128.png" "${APPDIR_STAGE}/AppDir/cn.fwpt.cleardiff.png"
install -m 0644 "${REPO_ROOT}/src-tauri/icons/128x128.png" "${APPDIR_STAGE}/AppDir/usr/share/icons/hicolor/128x128/apps/cn.fwpt.cleardiff.png"
cat > "${APPDIR_STAGE}/AppDir/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "${HERE}/usr/bin/ClearDiff" "$@"
EOF
chmod 0755 "${APPDIR_STAGE}/AppDir/AppRun"
cat > "${APPDIR_STAGE}/AppDir/cn.fwpt.cleardiff.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=ClearDiff
Name[zh_CN]=明镜比对 ClearDiff
Exec=ClearDiff %F
Icon=cn.fwpt.cleardiff
Terminal=false
Categories=Development;Utility;
EOF

if command -v appimagetool >/dev/null 2>&1; then
  ARCH=loongarch64 appimagetool "${APPDIR_STAGE}/AppDir" "${OUT_DIR}/ClearDiff-${VERSION}-loongarch64.AppImage"
else
  tar -czf "${OUT_DIR}/ClearDiff-${VERSION}-loongarch64-portable.tar.gz" -C "${APPDIR_STAGE}" AppDir
  echo "Note: appimagetool not found; created portable AppDir archive instead."
fi
rm -rf "$APPDIR_STAGE"

(
  cd "$OUT_DIR"
  rm -f SHA256SUMS.txt
  sha256sum -- * > SHA256SUMS.txt
)
echo "==> LoongArch64 packaging complete:"
ls -lh "$OUT_DIR"
