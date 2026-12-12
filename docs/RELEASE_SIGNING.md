# 发行签名、公证与一键更新清单 / Release Signing & Signed Updater

ClearDiff 的 `.github/workflows/release.yml` 已完整接入 **Windows Authenticode 签名**、**macOS Developer ID 签名与公证**、**Tauri v2 Ed25519 更新签名（minisign）** 以及 **自动生成统一 `latest.json` 更新清单** 的条件执行流水线：
- 当仓库 Secrets 中配置了对应证书/私钥时，CI 自动签名、公证、验证签名并在 Release 中移除未签名提示；
- 当某平台商业证书尚未配置时，流水线仍可安全回退产出社区未签名包，绝不阻断发版。

---

## 一、Tauri v2 内置一键更新加密签名（Ed25519 / minisign）

ClearDiff 客户端内置 `tauri-plugin-updater` 并在 `src-tauri/tauri.conf.json` 中固化了只读 Ed25519 公钥。为使每次发版自动生成 `.sig` 签名文件并写入 `latest.json` 的 `platforms` 字段，只需在 GitHub 仓库 Secrets 中配置：

- `TAURI_SIGNING_PRIVATE_KEY`：Tauri updater 私钥内容（由 `npx @tauri-apps/cli signer generate` 生成，切勿提交到仓库）
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`：私钥口令（如无口令可留空）

启用后：
1. `release.yml` 在 Windows (`x64` / `arm64`)、macOS (`aarch64` / `x86_64`) 与 Linux (`amd64` / `arm64`) 上自动启用 `createUpdaterArtifacts` 并产出对应的 `.sig` 签名；
2. `release` 汇总任务自动收集所有平台 `.sig` 内容与 `fwpt.cn` 国内镜像直链，生成同时兼容 **Tauri v2 一键签名更新** 与 **经典版本提示** 的统一 `latest.json`；
3. 客户端点击「一键更新」时自动校验 Ed25519 签名，任何被篡改的安装包均会被拒绝安装。

---

## 二、Windows Authenticode 代码签名（x64 + ARM64）

1. 采购 OV 或 EV 代码签名证书并导出 `.pfx`（切勿将 `.pfx` 或口令提交至仓库）。
2. 在 GitHub 仓库 Secrets 中配置：
   - `WINDOWS_CERTIFICATE`：`.pfx` 文件的 Base64 编码字符串
   - `WINDOWS_CERTIFICATE_PASSWORD`：`.pfx` 导出密码
3. `release.yml` 检测到上述 Secrets 后会自动执行：
   - 解码导入证书至 `Cert:\CurrentUser\My` 并提取 Thumbprint；
   - 通过 `tauri.signing.conf.json` 自动将指纹注入 `bundle.windows.certificateThumbprint`（`digestAlgorithm: "sha256"`，RFC 3161 时间戳 `http://timestamp.digicert.com`），为 NSIS `.exe` 与 WiX `.msi` 签名；
   - 调用 Windows SDK `signtool.exe sign` 为绿色便携版 `*-portable.exe` 签名，并执行 `signtool verify /pa /v` 二次验签。

---

## 三、macOS Developer ID 签名与 Apple 公证（Notarization）

1. 加入 Apple Developer Program 并申请 **Developer ID Application** 证书（导出 `.p12`）。
2. 在 GitHub 仓库 Secrets 中配置：
   - `APPLE_CERTIFICATE`：`.p12` 文件的 Base64 编码
   - `APPLE_CERTIFICATE_PASSWORD`：`.p12` 密码
   - `APPLE_SIGNING_IDENTITY`：证书全名，例如 `Developer ID Application: Studio Name (TEAMID)`
   - `APPLE_ID`：Apple ID 邮箱
   - `APPLE_PASSWORD`：App 专用密码（App-Specific Password）
   - `APPLE_TEAM_ID`：10 位 Team ID
3. `release.yml` 检测到上述 Secrets 后会自动：
   - 创建临时钥匙串导入证书并启用 `tauri build` 原生签名与公证；
   - 执行 `codesign --verify --deep --strict` 核验签名；
   - Release 正文动态检测 `MACOS_SIGNED` 状态：已签名公证时不显示 `xattr -cr` 提示，仅在未公证社区构建中保留说明。

---

## 四、国内镜像自动同步与校验

使用工作区发布同步脚本 `scripts/release_cleardiff.py` 可一键完成：
1. 校验 7 处版本号同步；
2. 推送标签触发 GitHub Actions 全平台构建；
3. 自动拉取全部安装包、`SHA256SUMS.txt` 与 `latest.json` 并逐一校验 SHA-256 哈希；
4. 上传至国内主站 `https://fwpt.cn/downloads/cleardiff/` 并实时验证 HTTPS 可达性与 `latest.json` 版本号。

---

## 五、鸿蒙 PC（HarmonyOS PC）签名

鸿蒙 PC 的 `.app`（AGC 上架包）与 `.hap`（安装验收包）必须通过华为 AppGallery Connect 正式发布证书签名。本仓库现已内置完整构建与签名脚本：

```bash
# 仅验证未签名 Release 构建、CodeLinter 与 app_check_tool.jar 扫描
python scripts/build_cleardiff_harmony_app.py --tools-dir /path/to/command-line-tools --allow-unsigned

# 使用 AGC 正式 .p7b/.cer/.p12 签出并验签上架包
python scripts/build_cleardiff_harmony_app.py --tools-dir /path/to/command-line-tools --secrets-dir /path/to/harmony-secrets
```

详见 [docs/HARMONYOS_PC_PUBLISHING_GUIDE.md](./HARMONYOS_PC_PUBLISHING_GUIDE.md)。

---

## 六、发布前自动与人工核对清单

- `python scripts/bump_version.py --check` 7 处版本号完全一致
- `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`node --test server/license_server.test.mjs`、`cd ui && npm run lint && npm test && npm run build` 全部通过
- 安装包内附带最新 `EULA.md` / `EULA.rtf` / `THIRD-PARTY-NOTICES.md`
- 发行包同步至 `https://fwpt.cn/downloads/cleardiff/`，且 `latest.json` 与 `SHA256SUMS.txt` 与当前 Release 一致
- 首次启动隐私告知在用户确认前零外网请求
