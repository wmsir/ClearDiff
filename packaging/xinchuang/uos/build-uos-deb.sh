#!/usr/bin/env bash
set -euo pipefail

# Build a UnionTech UOS App Store compliant .deb package (/opt/apps/cn.fwpt.cleardiff)
# Usage:
#   ./build-uos-deb.sh --binary /path/to/ClearDiff [--version 1.6.3] [--arch amd64|arm64|loong64] [--icon /path/to/128x128.png] [--out-dir dist-xinchuang]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"

APP_ID="cn.fwpt.cleardiff"
BINARY_PATH=""
VERSION=""
RAW_ARCH="$(uname -m)"
ICON_PATH="${REPO_ROOT}/src-tauri/icons/128x128.png"
ICON_32_PATH="${REPO_ROOT}/src-tauri/icons/32x32.png"
ICON_256_PATH="${REPO_ROOT}/src-tauri/icons/128x128@2x.png"
OUT_DIR="${REPO_ROOT}/dist-xinchuang/uos"

usage() {
  cat <<'EOF'
Usage: build-uos-deb.sh --binary <path> [options]

Options:
  --binary <path>    Path to the compiled ClearDiff binary (required)
  --version <ver>    Package version (default: read from Cargo.toml)
  --arch <arch>      Debian architecture: amd64 | arm64 | loong64 (default: host arch)
  --icon <path>      Path to 128x128 PNG icon
  --out-dir <dir>    Output directory (default: dist-xinchuang/uos)
  -h, --help         Show this help
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --binary)
      BINARY_PATH="${2:?Missing value for --binary}"
      shift 2
      ;;
    --version)
      VERSION="${2:?Missing value for --version}"
      shift 2
      ;;
    --arch)
      RAW_ARCH="${2:?Missing value for --arch}"
      shift 2
      ;;
    --icon)
      ICON_PATH="${2:?Missing value for --icon}"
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

normalize_deb_arch() {
  case "$1" in
    x86_64|amd64|x64) echo "amd64" ;;
    aarch64|arm64) echo "arm64" ;;
    loongarch64|loong64) echo "loong64" ;;
    *)
      echo "Unsupported UOS architecture: $1 (expected amd64, arm64, or loong64)" >&2
      exit 1
      ;;
  esac
}

if [ -z "$BINARY_PATH" ] || [ ! -f "$BINARY_PATH" ]; then
  echo "Error: --binary must point to an existing ClearDiff executable." >&2
  exit 1
fi

if [ -z "$VERSION" ]; then
  VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^version *= *"\([^"]*\)"/\1/p;}' "${REPO_ROOT}/Cargo.toml" | head -n 1)"
fi
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.~+-][0-9A-Za-z._-]+)?$ ]]; then
  echo "Error: invalid package version '$VERSION'." >&2
  exit 1
fi

DEB_ARCH="$(normalize_deb_arch "$RAW_ARCH")"
mkdir -p "$OUT_DIR"

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/cleardiff-uos-stage.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

APP_ROOT="${STAGE_DIR}/opt/apps/${APP_ID}"
mkdir -p \
  "${STAGE_DIR}/DEBIAN" \
  "${APP_ROOT}/files/bin" \
  "${APP_ROOT}/entries/applications" \
  "${APP_ROOT}/entries/icons/hicolor/128x128/apps"

install -m 0755 "$BINARY_PATH" "${APP_ROOT}/files/bin/ClearDiff"

if [ -f "$ICON_PATH" ]; then
  install -m 0644 "$ICON_PATH" "${APP_ROOT}/entries/icons/hicolor/128x128/apps/${APP_ID}.png"
fi
if [ -f "$ICON_32_PATH" ]; then
  mkdir -p "${APP_ROOT}/entries/icons/hicolor/32x32/apps"
  install -m 0644 "$ICON_32_PATH" "${APP_ROOT}/entries/icons/hicolor/32x32/apps/${APP_ID}.png"
fi
if [ -f "$ICON_256_PATH" ]; then
  mkdir -p "${APP_ROOT}/entries/icons/hicolor/256x256/apps"
  install -m 0644 "$ICON_256_PATH" "${APP_ROOT}/entries/icons/hicolor/256x256/apps/${APP_ID}.png"
fi

# Render UOS /opt/apps/cn.fwpt.cleardiff/info metadata
sed \
  -e "s/__VERSION__/${VERSION}/g" \
  -e "s/__ARCH__/${DEB_ARCH}/g" \
  "${SCRIPT_DIR}/info.template.json" > "${APP_ROOT}/info"
chmod 0644 "${APP_ROOT}/info"

cat > "${APP_ROOT}/entries/applications/${APP_ID}.desktop" <<EOF
[Desktop Entry]
Type=Application
Version=1.0
Name=ClearDiff
Name[zh_CN]=明镜比对 ClearDiff
GenericName=File & Folder Compare
GenericName[zh_CN]=文件与目录对比合并工具
Comment=Offline file, folder, table, hex, picture, and Git compare & merge tool
Comment[zh_CN]=跨平台离线文件、目录、表格、十六进制、图片与 Git 对比合并工具
Exec=/opt/apps/${APP_ID}/files/bin/ClearDiff %F
Icon=${APP_ID}
Terminal=false
Categories=Development;Utility;
MimeType=text/x-diff;text/x-patch;
StartupWMClass=ClearDiff
X-Deepin-Vendor=user-custom
EOF
chmod 0644 "${APP_ROOT}/entries/applications/${APP_ID}.desktop"

INSTALLED_KB="$(du -sk "${STAGE_DIR}/opt" | awk '{print $1}')"

cat > "${STAGE_DIR}/DEBIAN/control" <<EOF
Package: ${APP_ID}
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: fwpt.cn <admin@fwpt.cn>
Homepage: https://fwpt.cn/cleardiff.html
Depends: libgtk-3-0, libwebkit2gtk-4.1-0 | libwebkit2gtk-4.0-37, libayatana-appindicator3-1 | libappindicator3-1, ca-certificates
Description: ClearDiff — Offline File, Folder, Table, Hex, Picture & Git Compare Tool
 ClearDiff is a desktop comparison and synchronization suite supporting
 Folder Compare, Folder Sync, 3-Way Folder Merge, Text Compare, 3-Way Text
 Merge, Patch Apply, Table/Excel Compare, Hex Binary Compare, Picture Compare,
 and Git Branch/Commit Compare.
EOF

cat > "${STAGE_DIR}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ -x /usr/bin/update-desktop-database ]; then
  /usr/bin/update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi
if [ -x /usr/bin/gtk-update-icon-cache ]; then
  /usr/bin/gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor 2>/dev/null || true
fi
EOF
chmod 0755 "${STAGE_DIR}/DEBIAN/postinst"

cat > "${STAGE_DIR}/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if [ -x /usr/bin/update-desktop-database ]; then
  /usr/bin/update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi
EOF
chmod 0755 "${STAGE_DIR}/DEBIAN/postrm"

OUT_DEB="${OUT_DIR}/${APP_ID}_${VERSION}_uos_${DEB_ARCH}.deb"
if dpkg-deb --help 2>&1 | grep -q -- '--root-owner-group'; then
  dpkg-deb --root-owner-group --build "$STAGE_DIR" "$OUT_DEB"
else
  dpkg-deb --build "$STAGE_DIR" "$OUT_DEB"
fi

sha256sum "$OUT_DEB" > "${OUT_DEB}.sha256"
echo "Built UOS package: ${OUT_DEB}"
cat "${OUT_DEB}.sha256"
