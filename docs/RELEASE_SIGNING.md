# 发行签名与公证 / Release Signing

当前 GitHub Actions 默认产出**未签名**安装包，保证没有证书时流水线仍能发布。正式商业分发需要在仓库 Secrets 配好证书后再签名，否则 Windows SmartScreen 与 macOS Gatekeeper 会拦截首次打开。

## Windows Authenticode

1. 使用 EV 或 OV 代码签名证书，导出为 `.pfx`。
2. 在仓库 Secrets 中设置：
   - `WINDOWS_CERTIFICATE`：pfx 的 Base64
   - `WINDOWS_CERTIFICATE_PASSWORD`
3. 发布工作流在 `tauri build` 之前导入证书到 `Cert:\CurrentUser\My`，并在 `src-tauri/tauri.conf.json` 的 `bundle.windows.certificateThumbprint` 填入指纹，`digestAlgorithm` 使用 `sha256`，时间戳使用 `http://timestamp.digicert.com`。
4. 签名后用 `signtool verify /pa /v ClearDiff.exe` 检查，再计算 `SHA256SUMS.txt`。

不要把 pfx 或密码提交到仓库。

## macOS Developer ID 与公证

1. 使用 Apple Developer 的 Developer ID Application 证书。
2. Secrets：
   - `APPLE_CERTIFICATE`：p12 的 Base64
   - `APPLE_CERTIFICATE_PASSWORD`
   - `APPLE_SIGNING_IDENTITY`：例如 `Developer ID Application: Example (TEAMID)`
   - `APPLE_ID`、`APPLE_PASSWORD`（App 专用密码）、`APPLE_TEAM_ID`
3. 导入钥匙串后执行 `tauri build`。Tauri 会在上述环境变量齐全时签名并公证。
4. 用 `spctl --assess --type execute -v /Applications/ClearDiff.app` 与 `stapler validate` 确认公证票据已钉上。

未公证的社区构建仍可按发行说明执行 `xattr -cr /Applications/ClearDiff.app` 后打开。这项说明只适用于未签名包，不能代替公证。

## 鸿蒙 PC

`.hap` / `.app` 必须用华为开发者证书在 DevEco Studio 或 `hvigorw` 中签名后再上传 AGC。仓库里的 `harmonyos-pc-project.zip` 是待签名工程，不是上架包。

## 发布前核对

- `python scripts/bump_version.py --check` 七处版本号一致
- `cargo test --workspace` 与 `ui` 下 `npm test`、`npm run build` 通过
- 安装包内带上 `EULA.md`、`THIRD-PARTY-NOTICES.md` 与 `SHA256SUMS.txt`
- 更新清单 `https://fwpt.cn/downloads/cleardiff/latest.json` 的版本、下载页与通道和 GitHub Release 一致
- 首次启动隐私告知在用户确认前不会请求更新
