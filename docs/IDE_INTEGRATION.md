# 明镜比对 ClearDiff · 开发工具与版本控制集成指南 / IDE & VCS Integration Guide

> 支持一键接入 **Git / TortoiseGit / VS Code / JetBrains IDEs (IDEA, WebStorm, PyCharm, CLion, Rider, GoLand) / Subversion (SVN & TortoiseSVN)**。  
> 在 ClearDiff 桌面端「偏好设置 → 开发工具集成」中也可一键复制针对本机安装路径生成的完整命令。

---

## 1. Git (`git difftool` / `git mergetool`)

在 ClearDiff 桌面端「Git 比较工作台 → 配置 Git 外部工具」可一键写入 `~/.gitconfig`，或手动执行：

```bash
git config --global diff.tool cleardiff
git config --global difftool.cleardiff.cmd '"/path/to/ClearDiff" "$LOCAL" "$REMOTE"'
git config --global difftool.prompt false

git config --global merge.tool cleardiff
git config --global mergetool.cleardiff.cmd '"/path/to/ClearDiff" "$LOCAL" "$REMOTE" "$BASE" "$MERGED"'
git config --global mergetool.cleardiff.trustExitCode true
```

## 2. JetBrains IDEs (IntelliJ IDEA / WebStorm / PyCharm / CLion / GoLand / Rider)

1. 打开 **Settings / Preferences → Tools → Diff & Merge → External Diff Tools**；
2. 勾选 **Use external diff tool**：
   - **Path to executable**: `/path/to/ClearDiff`（Windows 如 `C:\Program Files\ClearDiff\ClearDiff.exe`）
   - **Parameters (Diff)**: `%1 %2`
3. 勾选 **Use external merge tool**：
   - **Path to executable**: 同上
   - **Parameters (3-way Merge)**: `%1 %2 %3 %4`（分别对应 Left / Right / Base / Output）

## 3. VS Code

在 `.vscode/tasks.json` 或外部差异插件（如 External Diff）中配置：

```json
{
  "command": "ClearDiff",
  "args": ["${file}", "${input:compareWith}"]
}
```

或在终端直接对当前工作区发起对比与无头报告：

```bash
ClearDiff --kind git --report pr-diff.html . HEAD
```

## 4. TortoiseGit

打开 **TortoiseGit → Settings → Diff Viewer** 选择 **External**：

```text
"C:\Program Files\ClearDiff\ClearDiff.exe" %base %mine
```

打开 **Merge Tool** 选择 **External**：

```text
"C:\Program Files\ClearDiff\ClearDiff.exe" %mine %theirs %base %merged
```

## 5. Subversion (SVN / TortoiseSVN)

- **TortoiseSVN**：打开 **Settings → External Programs → Diff Viewer** 选择 **External**，填入：
  ```text
  "C:\Program Files\ClearDiff\ClearDiff.exe" %base %mine
  ```
  **Merge Tool** 选择 **External**，填入：
  ```text
  "C:\Program Files\ClearDiff\ClearDiff.exe" %mine %theirs %base %merged
  ```
- **命令行 SVN**：
  ```bash
  svn diff --diff-cmd ClearDiff
  ```

## 6. 从 Beyond Compare / WinMerge 迁移会话与过滤规则

在 ClearDiff 桌面端 **「偏好设置 → 迁移导入」** 点击「导入 Beyond Compare / WinMerge 配置」，支持直接选择：
- Beyond Compare 导出的 **`BCSessions.xml`**（自动导入文件夹/文本/三路合并/表格/十六进制/图片会话与 `FileMasks` 过滤预设）；
- WinMerge 项目文件 **`.WinMerge`** 与过滤规则文件 **`.flt`**（自动转换为 ClearDiff 会话与过滤预设）。
