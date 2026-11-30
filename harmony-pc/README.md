# 明镜比对 ClearDiff · 鸿蒙 PC 原生工程（HarmonyOS 5 / API 12+）

本目录为 **HarmonyOS 5 (API 12+) Stage Model (`2in1` / `tablet` / `phone`)** 原生工程，基于 **ArkTS + ArkWeb + `@kit.CoreFileKit`** 构建，专为鸿蒙 PC 桌面自由窗口与原生本地文件系统读写优化。

## 已内置的鸿蒙 PC 原生能力

- **桌面自由窗口适配**：`deviceTypes: ["2in1", "tablet", "phone"]`，鸿蒙 PC 默认 1400×900 自由窗口，支持全屏、分屏与悬浮窗。
- **原生文件与目录选择器**：通过 `@kit.CoreFileKit` `DocumentViewPicker` 支持单文件与目录选择（`DocumentSelectMode.FOLDER`），以及报告导出保存对话窗。
- **本地递归目录扫描与文件同步**：通过 `fileIo` (`listFileSync` / `statSync` / `copyFileSync` / `unlinkSync` / `rmdirSync`) 驱动文件夹比较、文件夹同步、文本比较、三路合并、表格比较、十六进制比较与图片比较全部 7 大会话。
- **原子级会话持久化**：通过 `window.__CLEARDIFF_HARMONY__.readStorage / writeStorage` 将收藏会话与用户偏好写入 `context.filesDir/ClearDiff-data/sessions.json`。

## 在 DevEco Studio / 命令行编译 `.hap` / `.app`

1. 若从源码仓库直接构建，请先在项目根目录同步前端构建产物（GitHub Release 发布的 `ClearDiff-*-harmonyos-pc-project.zip` 已预先打包好 `rawfile/web`，可直接跳过此步）：
   ```bash
   cd ui && npm ci && npm run build && cd ..
   node scripts/build-harmony.mjs
   ```
2. 使用 **DevEco Studio 5.0+** 打开 `harmony-pc/` 目录。
3. 在 `File → Project Structure → Signing Configs` 配置签名（调试可勾选自动签名，上架华为应用市场选择正式发布证书）。
4. 点击 `Build → Build Hap(s)/APP(s)` 生成 `.hap` 安装包或 `.app` 上架包。
