# ClearDiff for Visual Studio Code

在 VS Code 中直接调用 **明镜比对 ClearDiff** 进行文件、目录、剪贴板与 Git HEAD 版本的并排对比与三向合并。

Launch **ClearDiff** directly from Visual Studio Code to compare files, folders, clipboard text, and Git `HEAD` revisions side-by-side.

## 核心功能 / Features

- **选择并对比（Select for Compare / Compare with Selected）**：在资源管理器或编辑器右键菜单标记左侧文件或文件夹，再对任意目标发起并排对比。
- **多选直接对比（Compare Selected Files / Folders）**：在资源管理器中同时选中 2 个文件或文件夹直接发起对比，或选中 3 个项目直接发起三向合并。
- **与当前编辑器对比（Compare with Active Editor）**：快速将资源管理器中的任意文件与当前打开的编辑器文件进行差异比对。
- **与剪贴板对比（Compare with Clipboard）**：将剪贴板内容写入安全临时文件并与当前文件并排比对，扩展退出时自动清理临时文件。
- **与 Git HEAD 对比（Compare with Git HEAD）**：直接提取当前文件在 `HEAD` 中的版本并在 ClearDiff 中并排查看差异。
- **Git 冲突三向合并（3-Way Merge Git Conflict）**：直接无 Shell 提取冲突文件的 Git 暂存区三方版本（`:1:` Base、`:2:` Ours、`:3:` Theirs）并在 ClearDiff 三向合并视图中解决冲突并写回当前工作区文件。
- **跨平台自动识别**：自动检测 Windows、macOS 与 Linux（含统信 UOS / 银河麒麟安装路径）上的 ClearDiff 可执行程序，也可通过设置自定义路径。

## 安装与配置 / Installation & Settings

1. 前往官网下载安装 ClearDiff 桌面客户端：<https://fwpt.cn/cleardiff.html>
2. 打包或安装本扩展：
   ```bash
   npx @vscode/vsce package
   code --install-extension cleardiff-vscode-1.6.3.vsix
   ```
3. 如需手动指定 ClearDiff 路径，可在 VS Code 设置中配置：
   - `cleardiff.executablePath`：ClearDiff 可执行文件完整路径（留空则自动探测）。
   - `cleardiff.extraArgs`：传递给 ClearDiff 的附加启动参数（可选）。

## 命令列表 / Commands

| Command ID | 说明 / Description |
| :--- | :--- |
| `cleardiff.selectForCompare` | 设为左侧对比项 / Select file or folder as left side |
| `cleardiff.compareWithSelected` | 与已选左侧项目对比 / Compare with previously selected item |
| `cleardiff.compareSelectedPair` | 对比资源管理器中多选的 2 个或 3 个项目 / Compare 2 or 3 selected items |
| `cleardiff.compareWithActiveEditor` | 与当前活动编辑器文件对比 / Compare with active editor file |
| `cleardiff.compareWithClipboard` | 将当前文件与剪贴板内容对比 / Compare active file with clipboard |
| `cleardiff.compareWithGitHead` | 将当前文件与 Git HEAD 版本对比 / Compare active file with Git HEAD |
| `cleardiff.mergeConflict3Way` | 启动 Git 冲突三向合并（提取 Base/Ours/Theirs 并写回工作区文件）/ Launch 3-way Git conflict merge |
| `cleardiff.openSettings` | 打开 ClearDiff 扩展设置 / Open ClearDiff extension settings |

## 本地测试 / Local Testing

```bash
node --test test/extension.test.mjs
```
