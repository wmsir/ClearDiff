# ClearDiff — Mac App Store Submission & Localization Guide

This document describes how **ClearDiff (`cn.fwpt.cleardiff`)** is engineered, localized, signed, and packaged to satisfy Apple's **App Store Review Guidelines**, **macOS App Sandbox**, **Apple Privacy Manifest (`PrivacyInfo.xcprivacy`)**, and **Human Interface Guidelines**.

---

## 1. App Store Technical Compliance Checklist

| Requirement | Implementation in Repository |
| :--- | :--- |
| **Bundle Identifier** | `cn.fwpt.cleardiff` ([`src-tauri/tauri.conf.json`](../src-tauri/tauri.conf.json)) |
| **Universal Binary (Apple Silicon + Intel)** | `--target universal-apple-darwin` in [`build-macos-appstore`](../.github/workflows/release.yml) |
| **Minimum macOS Version** | `11.0` (Big Sur+) |
| **App Sandbox Entitlements** | [`src-tauri/Entitlements.mas.plist`](../src-tauri/Entitlements.mas.plist) (`app-sandbox`, `files.user-selected.read-write`, `files.bookmarks.app-scope`, `network.client`, `print`) |
| **No Self-Updater (Guideline 2.4.5(iv) / 2.5.2)** | `--features mac-app-store` + [`src-tauri/tauri.mas.conf.json`](../src-tauri/tauri.mas.conf.json): `createUpdaterArtifacts: false`, `tauri-plugin-updater` not loaded, `check_for_update_cmd` disabled, all updater UI controls hidden |
| **No External Purchase Steering (Guideline 3.1.1)** | External web checkout links ("Buy Online") hidden when `distributionChannel === 'macAppStore'` |
| **No Out-of-Sandbox Writes / TCP IPC** | Portable bundle-sibling writes disabled, Finder Services registration disabled, single-instance localhost TCP listener skipped (uses native macOS Apple Events `RunEvent::Opened`) |
| **Apple Privacy Manifest (Spring 2024+)** | [`src-tauri/PrivacyInfo.xcprivacy`](../src-tauri/PrivacyInfo.xcprivacy) bundled at `Contents/Resources/PrivacyInfo.xcprivacy` |
| **Export Compliance Encryption Flag** | `ITSAppUsesNonExemptEncryption = false` in [`src-tauri/Info.plist`](../src-tauri/Info.plist) (standard OS TLS/HTTPS & Ed25519 signature verification only) |
| **Native macOS Menu Bar (HIG)** | Native `App`, `Edit` (`Cmd+C/V/X/A/Z`), `View`, and `Window` menus localized to `en`, `zh-Hans`, `zh-Hant` in [`src-tauri/src/lib.rs`](../src-tauri/src/lib.rs) |
| **Zero Telemetry in MAS Builds (Guideline 5.1.1/5.1.2)** | Anonymous version heartbeat is completely disabled in MAS builds |
| **Automatic OS Locale Detection + 3 Locales** | Default `locale: "auto"` detects macOS system language (`en-US`, `zh-CN`, `zh-TW`), with native `.lproj/InfoPlist.strings` bundles and zero Chinese leakage in English mode |

---

## 2. App Store Connect Metadata (Localized)

### Basic Configuration
- **Bundle ID**: `cn.fwpt.cleardiff`
- **Primary Category**: Developer Tools (`public.app-category.developer-tools`)
- **Secondary Category**: Productivity
- **Age Rating**: `4+` (No objectionable content, no ads, no gambling, no user-generated public feeds)
- **Pricing**: Free (noncommercial personal/academic use under PolyForm Noncommercial 1.0.0; existing offline enterprise/commercial `.cdlic` licenses can be imported via File → About)
- **URLs**:
  - **Privacy Policy URL**: `https://fwpt.cn/cleardiff-privacy.html`
  - **Support URL**: `https://fwpt.cn/cleardiff-docs.html`
  - **Marketing URL**: `https://fwpt.cn/cleardiff.html`

### English (U.S.) — `en-US` (Primary Development Language)
- **Name**: `ClearDiff`
- **Subtitle** (30 chars max): `File, Folder & Git Diff Merge`
- **Promotional Text**:
  > Compare folders, source code, Office/PDF documents, spreadsheets, hex bytes, images, and Git branches — 100% locally offline with native Rust performance.
- **Description**:
  > ClearDiff is a fast, native, offline-first comparison and synchronization workbench built with Rust for developers, engineers, and power users.
  >
  > KEY FEATURES
  > • Folder Compare, Sync & 3-Way Folder Merge: Recursively compare directories and ZIP/TAR/7Z archives by timestamp, size, binary, CRC/SHA-256, or rules. Preview every copy/delete action before syncing.
  > • Text Compare & 3-Way Text Merge: Syntax-highlighted side-by-side diff with character-level inline highlights, >64 MB chunked streaming comparison, encoding & line-ending conversion, and interactive conflict resolution.
  > • Office & PDF Text Compare: Read-only text extraction for Word (.docx/.doc), PDF (including password-protected PDFs), PowerPoint (.pptx/.ppt), ODT, and RTF documents.
  > • Patch Preview & Apply: Inspect and apply Unified Diff / Git patch files with fuzz matching.
  > • Table & Excel Compare: Key-column aligned comparison for CSV, TSV, JSON, and Excel (.xlsx/.xls/.ods) sheets with numeric tolerance.
  > • Hex & Picture Compare: Paged binary diff with multi-type data inspector, plus pixel-level diff maps, swipe curtain, and onion-skin overlay for images.
  > • Git Review Workbench: Inspect branches, commits, stashes, blame annotations, file history, and resolve merge conflicts in 3-way view.
  > • Remote Compare (User-Initiated): Connect directly to your own FTP/FTPS, SFTP, WebDAV, or S3-compatible servers with credentials stored in macOS Keychain.
  > • Privacy First: All comparisons run 100% locally on your Mac. No account or login is required.
- **Keywords** (100 chars max):
  `diff,merge,compare,folder sync,git,text diff,hex editor,csv,excel,pdf compare,developer tools`

### Chinese (Simplified) — `zh-Hans`
- **Name**: `明镜比对 ClearDiff`
- **Subtitle**: `专业文件目录与代码对比合并`
- **Promotional Text**:
  > 一次覆盖文件夹对比同步、代码文本与超大文件分段比较、Office/PDF 正文比对、表格、十六进制、图片及 Git 分支审查，核心计算纯本地离线完成。
- **Keywords**:
  `文件对比,文件夹比较,代码合并,文本差异,目录同步,Git,表格对比,十六进制,图片对比,开发工具`

### Chinese (Traditional) — `zh-Hant`
- **Name**: `明鏡比對 ClearDiff`
- **Subtitle**: `專業檔案目錄與程式碼比對合併`
- **Promotional Text**:
  > 涵蓋資料夾比對同步、程式碼文字與超大檔案分段比較、Office/PDF 正文比對、表格、十六進位、圖片與 Git 分支審查，核心運算純本機離線完成。
- **Keywords**:
  `檔案比對,資料夾比較,程式碼合併,文字差異,目錄同步,Git,表格比對,十六進位,圖片比對,開發工具`

---

## 3. App Privacy Nutrition Labels

Configure App Store Connect → **App Privacy** strictly matching [`src-tauri/PrivacyInfo.xcprivacy`](../src-tauri/PrivacyInfo.xcprivacy):

- **Do you or your third-party partners collect data from this app?**: **Yes** (strictly optional user-submitted account/feedback only; core comparison collects **zero** data).
- **Tracking**: **No** (no IDFA, no cross-app tracking, no ad SDKs, no analytics SDKs).
- **Data Types Linked to User** (only when the user voluntarily creates/signs in to optional FWPT OneID for tracked feedback):
  1. **Contact Info → Email Address** — Purpose: *App Functionality* (optional account & feedback notifications).
  2. **Contact Info → Name** — Purpose: *App Functionality* (optional username).
  3. **User Content → Other User Content** — Purpose: *App Functionality* (voluntary feedback submissions).
- **Account Deletion**: Self-service permanent account deletion is built directly into **Feedback & Account → Account Security** (satisfies Apple Guideline 5.1.1(v)).

---

## 4. App Sandbox Entitlements Justification (for App Review)

| Entitlement | Justification |
| :--- | :--- |
| `com.apple.security.app-sandbox` | Required for Mac App Store apps. |
| `com.apple.security.files.user-selected.read-write` | Core app functionality: users explicitly pick files/folders via macOS Open/Save dialogs or drag-and-drop to compare, edit, merge, sync, and export HTML/CSV/Patch reports. |
| `com.apple.security.files.bookmarks.app-scope` | Allows reopening user-approved Saved Sessions and Recent Comparisons cleanly across restarts. |
| `com.apple.security.network.client` | Used exclusively for user-initiated Remote Compare (direct FTP/FTPS/SFTP/WebDAV/S3 connections to user's own servers), optional FWPT OneID feedback submission, or manual commercial license verification. |
| `com.apple.security.print` | Allows printing comparison reports from the workbench. |

---

## 5. App Review Notes Template

Paste into **App Store Connect → App Review Information → Notes**:

> **No account required**: All core comparison, sync, merge, document/PDF extraction, table, hex, picture, and Git workbench features operate 100% locally offline without signing in.
>
> **Quick test walkthrough**:
> 1. Launch ClearDiff — the interface automatically matches macOS system language (English, Simplified Chinese, or Traditional Chinese) and can be switched anytime in the top bar or Preferences.
> 2. On the Home tab, click **"Try Interactive Demo"** on any card (e.g. Folder Compare, Text Compare, 3-Way Text Merge, Table Compare, Hex Compare, or Picture Compare) to immediately test real comparison views without preparing sample files.
> 3. Optionally drop any two local files or folders into the window (or use Browse buttons) to verify macOS sandbox file selection and diff/merge functionality.
>
> **Optional Account & Deletion (Guideline 5.1.1(v))**: The optional FWPT OneID sign-in inside the Feedback dialog is strictly for users who wish to submit tracked feedback and view replies. Permanent in-app account deletion is provided under Feedback → Account Security.

---

## 6. Building, Signing & Uploading via GitHub Actions or Local macOS

### Option A: Automated GitHub Actions (`release.yml`)
Configure the following repository secrets in GitHub Settings → Secrets and variables → Actions:
- `APPLE_MAS_CERTIFICATE`: Base64-encoded `.p12` containing both **3rd Party Mac Developer Application** and **3rd Party Mac Developer Installer** certificates.
- `APPLE_MAS_CERTIFICATE_PASSWORD`: Export password for the `.p12`.
- `APPLE_MAS_APP_IDENTITY`: e.g. `3rd Party Mac Developer Application: <Your Name> (<TEAM_ID>)`.
- `APPLE_MAS_INSTALLER_IDENTITY`: e.g. `3rd Party Mac Developer Installer: <Your Name> (<TEAM_ID>)`.
- `APPLE_MAS_PROVISIONING_PROFILE`: Base64-encoded Mac App Store `.provisionprofile` for `cn.fwpt.cleardiff`.

Trigger **Actions → Build & Release ClearDiff → Run workflow** with `build_mas = true` and download `cleardiff-macos-appstore/ClearDiff-<version>-mac-app-store.pkg`.

### Option B: Local macOS Build & Upload with Transporter
```bash
# 1. Build frontend & Universal MAS .app bundle
cd ui && npm ci && npm run build && cd ..
./ui/node_modules/.bin/tauri build \
  --target universal-apple-darwin \
  --bundles app \
  --features mac-app-store \
  -c src-tauri/tauri.mas.conf.json

APP="target/universal-apple-darwin/release/bundle/macos/ClearDiff.app"

# 2. Embed Mac App Store provisioning profile & codesign with App Sandbox entitlements
cp /path/to/ClearDiff_MAS.provisionprofile "$APP/Contents/embedded.provisionprofile"
codesign --force --deep --options runtime --timestamp \
  --entitlements src-tauri/Entitlements.mas.plist \
  --sign "3rd Party Mac Developer Application: <Name> (<TEAM_ID>)" \
  "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

# 3. Package signed installer .pkg for App Store Connect
productbuild \
  --component "$APP" /Applications \
  --sign "3rd Party Mac Developer Installer: <Name> (<TEAM_ID>)" \
  "ClearDiff-mac-app-store.pkg"

# 4. Upload to App Store Connect (via Apple Transporter app or xcrun altool)
xcrun altool --upload-package "ClearDiff-mac-app-store.pkg" \
  --type macos \
  --apple-id "<APPLE_ID>" \
  --password "<APP_SPECIFIC_PASSWORD>" \
  --bundle-id "cn.fwpt.cleardiff"
```
