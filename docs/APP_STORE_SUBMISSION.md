# ClearDiff — Mac App Store Submission & Localization Guide

This document describes how **ClearDiff (`cn.fwpt.cleardiff`)** is engineered, localized, signed, and packaged to satisfy Apple's **App Store Review Guidelines**, **macOS App Sandbox**, **Apple Privacy Manifest (`PrivacyInfo.xcprivacy`)**, and **Human Interface Guidelines**.

---

## 1. App Store Technical Compliance Checklist

| Requirement | Implementation in Repository |
| :--- | :--- |
| **Bundle Identifier** | `cn.fwpt.cleardiff` ([`src-tauri/tauri.conf.json`](../src-tauri/tauri.conf.json)) |
| **Universal Binary (Apple Silicon + Intel)** | `--target universal-apple-darwin` in [`build-macos-appstore`](../.github/workflows/release.yml) |
| **Minimum macOS Version** | `11.0` (Big Sur+) |
| **App Sandbox Entitlements** | [`src-tauri/Entitlements.mas.plist`](../src-tauri/Entitlements.mas.plist) (`app-sandbox`, `files.user-selected.read-write`, `files.bookmarks.app-scope`, `network.client`, `print`; no `network.server`) |
| **Security-Scoped Bookmarks** | [`src-tauri/src/macos_bookmarks.rs`](../src-tauri/src/macos_bookmarks.rs) creates `NSURLBookmarkCreationWithSecurityScope` bookmarks for every picked/opened/saved path and restores them via `startAccessingSecurityScopedResource` on relaunch |
| **No License Keys / Copy Protection (Guideline 2.4.5(vi) & 3.1.1)** | Entire commercial license card, `.cdlic` import, token paste, and external pricing/checkout links are completely hidden and disabled in MAS builds (`--features mac-app-store`). Future paid tiers on MAS will use Apple StoreKit In-App Purchase exclusively |
| **No Self-Updater (Guideline 2.4.5(iv) / 2.5.2)** | `--features mac-app-store` + [`src-tauri/tauri.mas.conf.json`](../src-tauri/tauri.mas.conf.json): `createUpdaterArtifacts: false`, `tauri-plugin-updater` not loaded, `check_for_update_cmd` disabled, all updater UI controls hidden |
| **Sandbox-Compatible Tooling** | External `/usr/bin/git` CLI workbench and `~/.gitconfig` registration are hidden and disabled in MAS builds; portable bundle-sibling writes and localhost TCP IPC are disabled (file opens use native Apple Events `RunEvent::Opened`) |
| **Apple Privacy Manifest (Spring 2024+)** | [`src-tauri/PrivacyInfo.xcprivacy`](../src-tauri/PrivacyInfo.xcprivacy) bundled at `Contents/Resources/PrivacyInfo.xcprivacy` |
| **Export Compliance Encryption Flag** | `ITSAppUsesNonExemptEncryption = false` in [`src-tauri/Info.plist`](../src-tauri/Info.plist) (standard OS TLS/HTTPS only) |
| **Native macOS Menu Bar (HIG)** | Native `App`, `Edit` (`Cmd+C/V/X/A/Z`), `View`, and `Window` menus localized in [`src-tauri/src/lib.rs`](../src-tauri/src/lib.rs) |
| **Zero Telemetry in MAS Builds (Guideline 5.1.1/5.1.2)** | Anonymous version heartbeat is completely disabled in MAS builds (and strictly opt-in / OFF by default on all other platforms) |
| **Global 11-Language Localization + RTL** | Default `locale: "auto"` detects macOS system language across 11 languages (`en`, `zh-Hans`, `zh-Hant`, `hi`, `es`, `ar` with RTL, `fr`, `bn`, `pt-BR`, `ru`, `id`) with native `.lproj/InfoPlist.strings` bundles |

---

## 2. App Store Connect Metadata (Localized)

### Basic Configuration
- **Bundle ID**: `cn.fwpt.cleardiff`
- **Primary Category**: Developer Tools (`public.app-category.developer-tools`)
- **Secondary Category**: Productivity
- **Age Rating**: `4+` (No objectionable content, no ads, no gambling, no user-generated public feeds)
- **Pricing**: Free (completely free & self-contained on the Mac App Store; no external license keys, no external payment links)
- **URLs**:
  - **Privacy Policy URL**: `https://fwpt.cn/cleardiff-privacy.html`
  - **Support URL**: `https://fwpt.cn/cleardiff-docs.html`

### English (U.S.) — `en-US` (Primary Development Language)
- **Name**: `ClearDiff`
- **Subtitle** (30 chars max): `File, Folder & Text Diff Merge`
- **Promotional Text**:
  > Compare folders, source code, Office/PDF documents, spreadsheets, hex bytes, and images — 100% locally offline with native Rust performance.
- **Description**:
  > ClearDiff is a fast, native, offline-first file and folder comparison and synchronization workbench built with Rust for developers, engineers, and power users.
  >
  > KEY FEATURES
  > • Folder Compare, Sync & 3-Way Folder Merge: Recursively compare directories and ZIP/TAR/7Z archives by timestamp, size, binary, CRC/SHA-256, or rules. Preview every copy/delete action before syncing.
  > • Text Compare & 3-Way Text Merge: Syntax-highlighted side-by-side diff with character-level inline highlights, >64 MB chunked streaming comparison, encoding & line-ending conversion, and interactive conflict resolution.
  > • Office & PDF Text Compare: Read-only text extraction for Word (.docx/.doc), PDF (including password-protected PDFs), PowerPoint (.pptx/.ppt), ODT, and RTF documents.
  > • Patch Preview & Apply: Inspect and apply Unified Diff / Git patch files with fuzz matching.
  > • Table & Excel Compare: Key-column or smart row-aligned comparison for CSV, TSV, JSON, and Excel (.xlsx/.xls/.ods) sheets with numeric tolerance.
  > • Hex & Picture Compare: Paged binary diff with multi-type data inspector, plus pixel-level diff maps, swipe curtain, and onion-skin overlay for images.
  > • Remote Compare (User-Initiated): Connect directly to your own FTP/FTPS, SFTP (with SSH SHA-256 host key fingerprint verification), WebDAV, or S3-compatible servers with credentials stored in macOS Keychain.
  > • Privacy First: All comparisons run 100% locally inside the macOS App Sandbox. No account or login is required, and zero analytics or tracking are collected.
- **Keywords** (100 chars max):
  `diff,merge,compare,folder sync,text diff,hex editor,csv,excel,pdf compare,developer tools`

### Chinese (Simplified) — `zh-Hans`
- **Name**: `明镜比对 ClearDiff`
- **Subtitle**: `专业文件目录与文本对比合并`
- **Promotional Text**:
  > 一次覆盖文件夹对比同步、代码文本与超大文件分段比较、Office/PDF 正文比对、表格、十六进制与图片像素比对，核心计算在沙盒内纯本地离线完成。
- **Keywords**:
  `文件对比,文件夹比较,代码合并,文本差异,目录同步,表格对比,十六进制,图片对比,开发工具`

### Chinese (Traditional) — `zh-Hant`
- **Name**: `明鏡比對 ClearDiff`
- **Subtitle**: `專業檔案目錄與文字比對合併`
- **Promotional Text**:
  > 涵蓋資料夾比對同步、程式碼文字與超大檔案分段比較、Office/PDF 正文比對、表格、十六進位與圖片像素比對，核心運算於沙盒內純本機離線完成。
- **Keywords**:
  `檔案比對,資料夾比較,程式碼合併,文字差異,目錄同步,表格比對,十六進位,圖片比對,開發工具`

---

## 3. App Privacy Nutrition Labels

Configure App Store Connect → **App Privacy** strictly matching [`src-tauri/PrivacyInfo.xcprivacy`](../src-tauri/PrivacyInfo.xcprivacy):

- **Do you or your third-party partners collect data from this app?**: **Yes** (strictly optional user-submitted feedback account only; core comparison collects **zero** data).
- **Tracking**: **No** (no IDFA, no cross-app tracking, no ad SDKs, no analytics SDKs).
- **Data Types Linked to User** (only when the user voluntarily signs into optional FWPT OneID to submit tracked feedback):
  1. **Contact Info → Email Address** — Purpose: *App Functionality*.
  2. **Contact Info → Name** — Purpose: *App Functionality*.
  3. **User Content → Other User Content** — Purpose: *App Functionality*.
- **Account Deletion**: Self-service permanent account deletion is built directly into **Feedback & Account → Account Security** (Guideline 5.1.1(v)).

---

## 4. App Sandbox Entitlements Justification (for App Review)

| Entitlement | Justification |
| :--- | :--- |
| `com.apple.security.app-sandbox` | Required for Mac App Store apps. |
| `com.apple.security.files.user-selected.read-write` | Core app functionality: users explicitly pick files/folders via macOS Open/Save dialogs or drag-and-drop to compare, edit, merge, sync, and export HTML/CSV/Patch reports. |
| `com.apple.security.files.bookmarks.app-scope` | Used by `src-tauri/src/macos_bookmarks.rs` to persist security-scoped bookmarks so Saved Sessions and Recent Comparisons reopen cleanly after app restart. |
| `com.apple.security.network.client` | Used exclusively for user-initiated Remote Compare (direct FTP/FTPS/SFTP/WebDAV/S3 connections to user's own servers) or optional FWPT OneID feedback submission. |
| `com.apple.security.print` | Allows printing comparison reports from the workbench. |

---

## 5. App Review Notes Template

Paste into **App Store Connect → App Review Information → Notes**:

> **No account or license key required**: ClearDiff is completely free and self-contained on the Mac App Store. All core comparison, sync, 3-way merge, Office/PDF extraction, table, hex, and picture workbench features operate 100% locally offline inside the App Sandbox without signing in.
>
> **Quick test walkthrough**:
> 1. Launch ClearDiff — the interface automatically matches macOS system language (11 languages including English, Simplified/Traditional Chinese, Spanish, French, Arabic RTL, Hindi, Bengali, Portuguese, Russian, Indonesian).
> 2. On the Home tab, click **"Try Interactive Demo"** on any card (e.g. Folder Compare, Text Compare, 3-Way Text Merge, Table Compare, Hex Compare, or Picture Compare) to immediately verify full comparison functionality.
> 3. Optionally pick two local files or folders, save a session, quit and relaunch ClearDiff, and reopen the saved session to verify macOS Security-Scoped Bookmarks persistence.
>
> **Optional Feedback Account & Deletion (Guideline 5.1.1(v))**: The optional FWPT OneID sign-in inside the Feedback dialog is strictly for submitting tracked feedback and viewing replies. Permanent in-app account deletion is available under Feedback → Account Security.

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
cd ui && npm ci && npm run build && cd ..
./ui/node_modules/.bin/tauri build \
  --target universal-apple-darwin \
  --bundles app \
  --features mac-app-store \
  -c src-tauri/tauri.mas.conf.json

APP="target/universal-apple-darwin/release/bundle/macos/ClearDiff.app"
cp /path/to/ClearDiff_MAS.provisionprofile "$APP/Contents/embedded.provisionprofile"
codesign --force --deep --options runtime --timestamp \
  --entitlements src-tauri/Entitlements.mas.plist \
  --sign "3rd Party Mac Developer Application: <Name> (<TEAM_ID>)" \
  "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

productbuild \
  --component "$APP" /Applications \
  --sign "3rd Party Mac Developer Installer: <Name> (<TEAM_ID>)" \
  "ClearDiff-mac-app-store.pkg"
```
