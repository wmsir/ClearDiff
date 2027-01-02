# ClearDiff Plugin for JetBrains IDEs

适用于 **IntelliJ IDEA、PyCharm、WebStorm、GoLand、CLion、Rider、PhpStorm** 等 JetBrains 2023.3+ 全系 IDE 的 **明镜比对 ClearDiff** 集成插件。

Official JetBrains IDE plugin for **ClearDiff** supporting IntelliJ IDEA, PyCharm, WebStorm, GoLand, CLion, Rider, and other IntelliJ Platform 2023.3+ IDEs.

## 功能特性 / Features

- 在 Project 视图或编辑器右键菜单直接对比 2 个文件/文件夹。
- 选中 3 个文件或文件夹时一键启动 ClearDiff 三向合并，或在单个 Git 冲突文件上通过 `ClearDiff: 3-Way Merge`（`ClearDiff.MergeThreeWay`）自动提取 Base / Ours / Theirs 阶段并写回工作区文件。
- 支持「设为左侧对比项（Select Left Side）」与「与左侧项对比（Compare with Selected Left）」跨目录两步对比。
- 通过 `Settings -> Tools -> ClearDiff` 可配置自定义可执行路径，留空自动探测 Windows / macOS / Linux 安装目录。

## 从源码构建插件 / Building the Plugin

需要安装 JDK 17+，在当前目录执行：

```bash
./gradlew buildPlugin
```

构建完成后，在 `build/distributions/` 目录获取 `.zip` 插件包，然后在 JetBrains IDE 中依次点击：

`Settings / Preferences -> Plugins -> ⚙️ -> Install Plugin from Disk...` 导入安装并重启 IDE。

## 手动配置为外部对比 / 合并工具（无需安装插件） / Manual External Diff Tool Setup

除插件右键菜单外，也可以直接在 JetBrains IDE 中配置 ClearDiff 为默认外部 Diff / Merge 工具（ClearDiff 桌面端设置页亦提供一键写入 `diff.external.xml` 功能）：

1. 打开 `Settings / Preferences -> Tools -> Diff & Merge -> External Diff Tools`。
2. 勾选 **Use external diff tool**：
   - **Path to executable**：填写 ClearDiff 可执行路径，例如：
     - Windows：`C:\Program Files\ClearDiff\ClearDiff.exe`（或 `%LOCALAPPDATA%\Programs\ClearDiff\ClearDiff.exe`）
     - macOS：`/Applications/ClearDiff.app/Contents/MacOS/ClearDiff`
     - Linux：`/usr/bin/ClearDiff`（统信 UOS / 银河麒麟：`/opt/apps/cn.fwpt.cleardiff/files/bin/ClearDiff`）
   - **Parameters**：`-- %1 %2`
3. 勾选 **Use external merge tool**：
   - **Path to executable**：同上
   - **Parameters**：`-- %1 %2 %3 %4`
   - **Trust process exit code**：取消勾选

更多说明与客户端下载请访问：<https://fwpt.cn/cleardiff.html>
