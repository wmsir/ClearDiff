# 明镜比对 ClearDiff — 跨平台商业级文件与目录对比合并工具

**ClearDiff** 是一款基于 **Rust + Tauri v2 + Vue 3 + HarmonyOS 5 ArkTS** 打造的商业级跨平台文件与目录对比合并套件，完整对标 Beyond Compare Pro 核心实用能力，原生面向 **macOS (Apple Silicon & Intel)**、**Windows (x64)**、**Linux (x64 & ARM64 信创)** 与 **鸿蒙 PC (HarmonyOS 5 / API 12+)** 四大桌面平台，并提供无头命令行（CI/脚本自动化）能力。

## 核心功能一览

1. **文件夹比较 (Folder Compare)**
   - 多核并行（`rayon`）递归目录扫描与对比，支持 **时间戳+大小 / 二进制逐字节 / CRC32 / SHA-256 / 文本规则** 5 种对比标准。
   - **全格式压缩包虚拟目录对比**：直接打开 `.zip` / `.jar` / `.war` / `.ear` / `.apk` / `.tar` / `.tar.gz` / `.tgz` / `.gz` / `.7z` 当作文件夹展开对比，且支持压缩包内条目直开文本、表格、十六进制与图片对比。
   - **重命名 / 移动文件检测**、**已保存过滤预设 (Filter Presets)**、**安全回收站删除**（默认移至系统回收站/废纸篓，偏好设置支持按需切换永久删除）。
   - Beyond Compare 语义着色、树形折叠展开、**平铺文件视图 (Flatten View)**、实时快速搜索、**7 列点击排序**、批量快捷勾选（选差异 / 选仅左 / 选仅右 / 选较新 / 反选 / `Shift+Click` 连续多选）、通配符过滤掩码（如 `*.ts;*.rs;-node_modules`）、双向复制、重命名、删除、时间戳同步、复制完整路径、系统资源管理器定位与 **HTML / CSV 报告导出**。

2. **文件夹同步 (Folder Sync)**
   - 5 种经典同步预设：**更新右侧 (L→R)**、**更新左侧 (R→L)**、**镜像到右侧**、**镜像到左侧**、**双向智能更新**。
   - 安全的 **预演清单 (Dry-Run Preview)**，支持自定义对比标准与过滤掩码、按项勾选、默认回收站安全清理及执行报告保留展示。

3. **三方文件夹合并 (3-Way Folder Merge · BC Pro)**
   - 左 (Left) / 基准 (Base) / 右 (Right) 三方目录并行扫描对比 + 输出目录合并计划。
   - 自动合并无冲突修改、识别可自动三路合并的文本文件、高亮冲突项并支持逐项覆写动作（采用左/右/基准/删除/三路文本合并/跳过），一键双击或从冲突报告直连 **三路文本合并** 解决冲突。

4. **文本比较 (Text Compare)**
   - **100k+ 行虚拟滚动与 pathological 保护**：共享虚拟列表引擎支持超大文件流畅滚动与换行测量；Rust 引擎内置 Myers/Patience 超时与内联预算保护。
   - **移动块检测 (Moved-Block Detection)**：青绿色语义高亮识别在文件内上下移动的代码块，支持连带高亮与一键跳转至目标位置。
   - Myers / Patience 逐行对齐 + **词级 / 字符级内联差异高亮** + 20+ 编程语言轻量语法着色。
   - **IntelliJ IDEA 风格 SVG 贝塞尔曲线连接带**、**并排 (Side-by-Side) / 统一 (Unified) 视图切换**、**折叠未变更代码块**（自动保留 ±3 行上下文并支持单块一键展开）。
   - 中间经典 **`→` / `←` 差异块与单行一键复制箭头**、**双击单元格原地行编辑**、完整撤销/重做栈 (`Ctrl+Z` / `Ctrl+Y`)、软换行切换、可点击差异缩略图（Overview Minimap）。
   - **剪贴板快速对比 (`Ctrl+Shift+V`)** 与 **结构化语义格式化**（JSON 格式化、JSON 键排序对比、XML 格式化、按行排序/去重、去除行尾空白）。
   - **行书签 (`F2` / `Shift+F2` / `Ctrl+F2`，编辑后自动重映射)**、**快速跳转行号 (`Ctrl+G`)**、查找（含区分大小写 `Aa`）/ 替换、底部经典 **当前行字符级上下对齐检视栏**。
   - **纯 Rust 多编码引擎**（`encoding_rs` + `chardetng`）：自动识别与无损转换 `UTF-8`、`UTF-8 BOM`、`GB18030/GBK`、`UTF-16 LE/BE`、`Shift_JIS`、`Big5`、`Windows-1252` 以及 `LF / CRLF / CR` 换行符。
   - 丰富对比规则：忽略大小写、空白规则（严格/行首/行尾/数量变化/全部）、忽略空行、忽略注释、忽略数字变化、自定义忽略正则表达式；支持 Unified `.patch` 与交互式 HTML 对比报告导出，一键直开 **补丁应用视图**。

5. **三路文本合并 (3-Way Text Merge)**
   - 左 (Ours) / 基准 (Base) / 右 (Theirs) 三窗同步展示 + 底部实时合并输出，完整保留原文件编码、换行符与 BOM。
   - 自动合并无冲突修改，高亮冲突块，一键选择 **采用左侧 / 采用右侧 / 保留基准 / 左+右 / 右+左**，支持冲突跳转 (`F7`)、自由编辑保护与保存 (`Ctrl+S`)。

6. **补丁应用与预览 (Patch Apply · BC Text Patch)**
   - 解析单文件 / 多文件 Unified Diff 与 Git `.patch` / `.diff` 文件。
   - 支持 **模糊上下文匹配 (Fuzz 0..N)**、**偏移动态对齐**、**忽略空白** 与 **反向补丁 (Reverse)**，在 `IdeaDiffPane` 中实时并排预览应用结果、逐块展示已应用/被拒绝的 hunk 原因，并保留原编码/EOL 保存或另存为。

7. **表格比较 (Table / Data Compare)**
   - 原生支持 **CSV / TSV / 分号分隔 / JSON / Excel (`.xlsx` / `.xls` / `.ods`)** 多工作表切换，采用行列双虚拟化流畅处理 50k+ 行大表。
   - 支持 **按表头名称对齐列 (Align by Header)**、**忽略指定列**、**多主键列排序与乱序对齐**、数值容差、原地单元格编辑保存，以及 **HTML / 公式安全 CSV 报告导出**。

8. **十六进制比较 (Hex Compare)**
   - 256KB 流式分块全量扫描 + 可选 **8 / 16 / 32 字节/行** 分页渲染 + **插入/删除滑动窗口重同步对齐 (Resync)**。
   - 支持 Shift+点击/拖拽选区并复制为 **Hex / C 数组 / Base64**、字节书签 (`Ctrl+B` / `F2`)、跨页流式上一/下一差异 (`F7`)、显式 Hex / ASCII 检索（支持环绕）、键盘直输半字节原地编辑保存，以及支持大端/小端切换的 **双侧实时多类型数据检视器**（`UInt8 / Int8 / Binary / UInt16 / UInt32 / Float32`）。

9. **图片比较 (Picture Compare)**
   - 支持 PNG / JPEG / WebP / GIF / BMP / ICO / TIFF。
   - 提供 **容差像素差异图**、**左右并排同步平移缩放**（光标锚定滚轮缩放 2%–1600%、拖拽平移、Fit / 1:1）、**卷帘对比 (Swipe Curtain)** 与 **透明叠加 (Onion-Skin Blend)** 四种模式。
   - 内置 **双侧 RGBA / `#HEX` 像素检视器与同步十字准星**、**差异像素包围框 (Diff Bounding Box) 叠加与一键定位**，以及基于纯 Rust `kamadak-exif` 的 **元数据与 EXIF 对比抽屉**。

10. **IntelliJ IDEA 级 Git 代码对比与提交审查工作台 (Git Compare)**
    - 原生对比本地 Git 仓库的 **本地分支 / 远程分支 / 标签 / 储藏 (`Stash`) / 单次提交（含根提交）/ 暂存区 (`INDEX`) / 工作区 (`WORKING_TREE`)**。
    - 支持 **IDEA 风格三点合并基对比 (`A...B` / `git merge-base`)**、**按消息/作者/哈希检索提交 (`--all` 全分支开关)**、从文件历史 **以任意历史版本打开只读快照查看器**，以及 **单文件暂存/取消暂存 (`git add` / `git restore --staged`)**。
    - 内置目录树（单层目录压缩）/ 平铺视图、**Git Blame 逐行提交色带**、**合并冲突检测与一键三路合并解决**、二进制/图片文件一键跳转专用对比器、Patch & HTML 报告导出以及一键配置全局 `git difftool / mergetool`（`trustExitCode=false` 安全配置）。

11. **自动化、工作台体验与跨平台生态**
    - **无头 CLI 自动化（CI / 脚本集成）**：无需打开 GUI 窗口即可生成 HTML / Patch / CSV 报告并返回标准退出码（见下方 CLI 文档）。
    - **外部修改自动刷新**：后台监听当前激活标签页的本地文件/目录变化（400ms 防抖、自动过滤 `.git/` 与自身写入），只读视图静默刷新、有未保存编辑时弹窗确认绝不静默覆盖。
    - **轻量版本更新检查**：启动时（可在偏好设置关闭）及手动「检查更新」查询 GitHub Releases 最新版本，以静谧横幅展示并安全调用系统浏览器打开外链。
    - **完整偏好设置与双语体验**：支持自定义代码字体族、字号、Tab 宽度、软换行、行号/空白符显示、各视图选项自动记忆、安全回收站开关、完整 `zh-CN / en-US` 双语界面、浅色(默认)/深色/护眼绿主题、全键盘导航命令面板 (`Ctrl+K`)、SHA-256 重复文件查找与左右分屏精准拖拽。

## 命令行与 CI 无头自动化 (CLI & Scripting)

### GUI 启动模式
```bash
# 自动识别会话类型（文本 / 文件夹 / 表格 / 十六进制 / 图片 / 三路文本或文件夹合并）
ClearDiff <left> <right> [base] [output]

# 传入以 '-' 开头的文件名时使用 '--' 分隔
ClearDiff -- -old.txt new.txt
```

### 无头 CI / 脚本模式（不打开图形窗口）
```bash
# 生成文本 HTML / Unified Patch / CSV 差异报告
ClearDiff --report diff.html left.ts right.ts
ClearDiff --report changes.patch --rules ignore-case,ignore-ws left.txt right.txt
ClearDiff --report - left.txt right.txt   # 输出到标准输出 stdout

# 目录对比导出 HTML 或 CSV（支持按内容/哈希与过滤掩码）
ClearDiff --report folder.html --kind folder --rules sha256 --include "*.rs,*.ts" --exclude "target,node_modules" dirA dirB
ClearDiff --report folder.csv  --kind folder --rules crc32 dirA dirB

# 表格对比（指定主键列与数值容差）
ClearDiff --report table.csv --kind table --rules key=0,tolerance=0.01,ignore-case q3.csv q4.csv

# 十六进制 / 图片对比报告
ClearDiff --report hex.html --kind hex firmware_v1.bin firmware_v2.bin
ClearDiff --report pic.html --kind picture --rules tolerance=4,ignore-alpha before.png after.png

# Git 引用对比导出 Patch / HTML / CSV
ClearDiff --report pr.patch --kind git /path/to/repo main..feature/v1.0.3
ClearDiff --report pr.html  --kind git /path/to/repo main feature/v1.0.3

# CI 门禁静默比对：退出码 0 = 完全一致，1 = 存在差异，2 = 参数或执行错误
ClearDiff --quiet --exit-code expected.json actual.json
```

常用 `--rules` 规则项（逗号分隔）：
- 文本：`ignore-case`、`ignore-ws`、`ignore-ws-change`、`ignore-leading-ws`、`ignore-trailing-ws`、`ignore-blank-lines`、`ignore-comments`、`ignore-numbers`、`strict-eol`、`patience`、`unimportant=<regex>`
- 目录：`timestamp`、`binary`、`crc32`、`sha256`、`rules`
- 表格 / 图片：`key=<col>[+<col>]`、`tolerance=<num>`、`ignore-alpha`

## 更新日志 (Changelog)

### v1.0.6
- **全链路安全加固（Rust / Tauri / Git / 压缩包 / 鸿蒙 PC / 前端）**：
  - **Git 与文件系统边界**：全部 `git` 调用强制禁用 `core.fsmonitor`、`core.hooksPath`、`diff.external`、`--no-textconv`、`protocol.ext.allow=never` 并启用 `GIT_LITERAL_PATHSPECS=1`；工作区文件读写、目录复制与三方合并全面阻断符号链接/NTFS 联接点逃逸，服务端强制校验合并源路径与 `permanent_delete` 策略，禁止删除文件系统根/用户主目录。
  - **解析器与解压防 DoS**：Unified Patch 解析严格校验 hunk 行数边界（杜绝 25 字节 OOM 崩溃）；XML 格式化限制 256 层深度并重构为单遍 `O(N)`；正则规则受限 NFA/DFA 预算；`.zip`/`.tar`/`.7z`/`.xlsx`/`.ods` 加入条目数与累计解压字节上限；CLI 与 Web CSV 导出全面防公式注入。
  - **桌面 IPC 与鸿蒙原生桥安全**：Shell 右键回环 IPC 限制 64 KB 行长、1.5s 超时、并发上限与常量时间令牌比对，前置分发防止 `--shell-compare` 被无头参数劫持；临时虚拟 Blob 迁移至私有 `0700`/`0600` 目录并在退出时清理；鸿蒙 PC `HarmonyBridge` 落地选择器授权路径白名单、64 MB 读写上限与 ArkWeb 严格源限定。
  - **前端安全**：单遍词法高亮消除哨兵冲突；JSON 排序防 `__proto__` 原型污染与超深递归；会话 JSON 导入实施 2 MB / 500 条上限与白名单校验。
- **后端计算与前端渲染全面性能优化**：
  - **Rust 引擎提速**：`Cargo.toml` 为 12 个计算/压缩/哈希/图像 crate 启用 `opt-level = 3`；`.tar`/`.tar.gz`/`.gz`/`.7z` 单遍流式计算 CRC32 + SHA-256 + 二进制嗅探；重命名/重复文件引入 8 KB 首尾局部哈希过滤；Git 仓库检视/分支对比并发执行与 `--porcelain` 增量缓存；十六进制重同步降至严格 `O(window)`；表格双侧并行载入与零拷贝比较；图片 4 槽 LRU 缓存 + `rayon` 行级并行像素对比 + 快速 PNG 编码；批量回收站删除与全异步 `spawn_blocking` Tauri 命令。
  - **Vue 3 前端优化**：10 大工作区视图与 `Modals` 改为 `defineAsyncComponent` 按需懒加载，`webEngine.ts` 在桌面端完全延迟分包；全视图大结果集切换 `shallowRef`；文本/Git 行高亮 1000 条缓存 + 预编译查找正则 + 32 MB 撤销栈内存预算；修复表格 `ResizeObserver`、后台标签 `F7` 串扰、拖拽句柄泄漏并全面接入 rAF 滚动节流与搜索防抖。

### v1.0.5
- **未保存修改防误丢 & 专业标签页体验 (`App.vue` + 6 大可编辑视图)**：
  - 全部可编辑视图（文本对比、三路合并、补丁应用、表格编辑、十六进制补丁、Git 工作区编辑）实时同步 `dirty` 标记，标签栏展示未保存琥珀色圆点，关闭标签或退出桌面窗口前弹窗二次确认。
  - 新增中键关标签、标签右键菜单（复制标签页 / 恢复刚关闭的标签 / 关闭当前 / 关闭其他 / 关闭右侧 / 关闭全部）、`Ctrl+Shift+T` 撤销关标签、`Ctrl+Tab` 循环切页与 `Ctrl+1–9` 序号直达；切换界面语言时自动刷新已注册的系统右键菜单语言。
- **文件夹对比高频实用能力 (`FolderCompareView.vue`)**：
  - 修复关闭底部快速预览或两侧一致时的空状态显示问题，并支持拖拽调整底部快速预览抽屉高度。
  - 新增「展开差异目录」（自动折叠所有完全一致的目录，仅展开含差异的目录链）、跨文件名「手动配对对比 (Compare To...)」、右键「新建文件夹」及一键「复制 Markdown 差异清单」。
- **文本对比只读锁与快捷评审 (`TextCompareView.vue`)**：
  - 左右面板支持一键只读锁定（`🔒` / `🔓`），拦截误编辑/粘贴/双向复制/批量替换；新增「从磁盘重新载入」、「另存为」、一键「复制 Markdown Diff 补丁」及差异行右键快捷菜单。
- **主页历史清理与会话导入导出 (`cleardiff-core` + `HomeView.vue`)**：
  - 新增 `delete_recent_cmd` / `clear_recents_cmd`，支持单条删除或一键清空最近对比历史；支持将已保存会话导出为 `.json` 并从 `.json` 批量导入。

### v1.0.4
- **零浏览器原生弹窗，全软件统一「明镜比对 ClearDiff」品牌提示**：
  - 桌面端剪贴板全部迁移至 Rust 原生 `arboard` (`read_clipboard_text_cmd` / `write_clipboard_text_cmd`)，配合 Windows WebView2 `PermissionRequested` 权限拦截与鸿蒙 ArkWeb `onPermissionRequest` 拦截，彻底消除 `http://tauri.localhost 想要 查看复制到剪贴板的文本和图像` 弹窗。
  - 构建统一品牌对话框宿主 (`AppDialogHost.vue` + `useAppDialog.ts`)，全面替换全仓 23 处 `window.confirm` / `window.prompt`，所有操作确认与输入提示均显示「明镜比对 ClearDiff」软件名与图标；原生系统文件/文件夹/保存对话框亦自动附加 `ClearDiff` 标题。
- **系统右键菜单直接对比（Windows / macOS / Linux）**：
  - 新增 `src-tauri/src/shell_integration.rs` 与 Windows NSIS 安装/卸载钩子 (`src-tauri/windows/hooks.nsh`)：选中 **2 个文件或 2 个文件夹** → 右键 → **「使用 ClearDiff 对比」** 即可直接进入对比（自动归并 Windows 多选并行进程，若 ClearDiff 已在运行则通过本机认证回环 IPC 置顶并在现有窗口新开对比标签页）。
  - 同步提供经典两步跨目录右键工作流（「ClearDiff: 设为左侧对比项」→ 动态生成「ClearDiff: 与「xxx」对比」），并在主页快捷工具与偏好设置中提供一键启用/移除开关（支持便携版、macOS Finder 快速操作、Linux Nautilus / KDE Dolphin）。
- **文件夹对比内容差异提示与体验大升级 (`cleardiff-fs` + `FolderCompareView`)**：
  - 默认比对规则升级为多线程流式 **文件内容对比 (`CompareCriteria::Binary`)**，精准识别同大小文件的内容改动并消除纯时间戳差异误报；在 Rust 与 Web 引擎中新增 `contentDiff`、`contentDiffFiles` 与目录级 `diffChildCount` 冒泡统计。
  - 状态栏「内容差异 / 左侧较新 / 右侧较新 / 仅左侧 / 仅右侧 / 相同」胶囊全部支持一键点击过滤；新增顶部差异告警横幅（支持「只看差异」、`F7`/`Shift+F7` 上/下一差异跳转、「打开差异对比」）、行内「对比」快捷按钮、大小差异高亮与单击即看的底部实时快速预览抽屉。

### v1.0.3
- **无头 CLI 自动化与平台增强 (`src-tauri/cli.rs`, `watcher.rs`, `updater.ts`)**：
  - 新增无头 CI 命令行：`ClearDiff --report <out.(html|patch|csv)|-> [--kind text|folder|table|hex|picture|git] [--rules ...] [--include ...] [--exclude ...] [--quiet] [--exit-code] <left> <right>`（退出码 `0` 一致 / `1` 差异 / `2` 错误），无需图形环境。
  - 新增 **外部文件修改自动刷新**（`notify` 监听当前标签页，400ms 防抖、忽略 `.git/` 与自身写入；未保存编辑前弹窗确认，绝不静默丢改动）。
  - 新增 **GitHub Releases 自动/手动更新检查** 与静谧顶部通知横幅（通过严格校验 `https://` URL 的 Rust 原生命令打开浏览器）。
  - 完善偏好设置（代码字体族、字号、Tab 宽度、软换行、行号/空白显示、时间戳容差、回收站/永久删除切换、自动刷新、自动检查更新及按视图记忆默认选项）、命令面板全键盘导航、主页「最近打开」收藏/置顶与窄屏自适应顶栏。
- **文本引擎大跃进 (`cleardiff-diff` + `TextCompareView` + `IdeaDiffPane` + `TextMergeView` + 新 `PatchApplyView`)**：
  - 全面引入 **100k+ 行虚拟滚动 (`useVirtualList`)**、O(可见块) SVG 贝塞尔连带与 Rust 差异超时/内联预算保护。
  - 新增 **移动块检测 (Moved-Block Detection)** 与青绿色连带高亮/一键跳转。
  - 新增 **补丁应用视图 (`PatchApplyView`)**：完整支持多文件 Unified Diff 解析、模糊匹配 (Fuzz)、偏移动态对齐、反向应用、预览与拒绝块诊断。
- **文件系统与压缩包引擎升级 (`cleardiff-fs` + `cleardiff-core` + `FolderCompareView` + `FolderSyncView` + 新 `FolderMergeView`)**：
  - 新增 **三方文件夹合并 (`FolderMergeView`)**（Beyond Compare Pro 级三路目录合并与冲突直连三路文本合并）。
  - 压缩包虚拟目录扩展至 `.tar` / `.tar.gz` / `.tgz` / `.gz` / `.7z` 及 `.zip`/`.jar`/`.war`，且支持压缩包条目直开文本/表格/十六进制/图片对比。
  - 新增 **重命名/移动检测**、**已保存过滤预设** 以及 **默认系统回收站/废纸篓安全删除**。
- **表格、十六进制、图片与 Git 四大视图商业级打磨 (`cleardiff-table|hex|media|git`)**：
  - **表格**：按表头名对齐列、忽略列、多主键排序、原地编辑保存、50k+ 行列双虚拟化与 HTML 报告。
  - **十六进制**：范围选择与 Hex/C/Base64 复制、字节书签、跨页流式差异跳转、8/16/32 字节行宽、滑动窗口插入/删除重同步对齐、键盘直输半字节与大/小端双侧检视器。
  - **图片**：光标锚定同步平移缩放、双侧 RGBA/`#HEX` 像素检视器与同步准星、差异像素包围框叠加，以及纯 Rust `kamadak-exif` 元数据/EXIF 对比表。
  - **Git**：IDEA 风格三点合并基对比 (`A...B`)、提交消息/作者/哈希检索、文件历史任意版本只读查看器与单文件 `git add` / `git restore --staged` 暂存控制。
- **全面安全与质量审计修复**：修复所有审计发现的 P0/P1/P2 问题（含路径逃逸/Zip-Slip/命令注入/CSV 公式注入/HTML XSS/资源管理器安全打开/大文件 OOM 防护/HarmonyOS URI 与 CSP 加固/全视图 `zh-CN`/`en-US` 双语补全与竞态保护）。

### v1.0.2
- **IntelliJ IDEA 级 Git 代码对比与提交审查工作台 (`cleardiff-git` + `GitCompareView` + `IdeaDiffPane`)**：目录树（Compact Middle Packages）、平铺视图、单次提交/储藏对比、SVG 贝塞尔曲线连接带、并排/统一视图、折叠未变更、Git Blame、单文件历史与合并冲突一键三路解决。
- **全场景左右分屏拖拽引擎 (`DropZoneOverlay`)** 与 **默认浅色商务主题 (`light`)**。

### v1.0.1
- 新增 Git 对比模块、剪贴板快速对比、JSON/XML 结构化格式化、文件夹平铺/排序/查重与原生拖拽。

### v1.0.0
- 首个商业级全平台正式版发布，覆盖 Windows / macOS / Linux / HarmonyOS PC。

## 工程架构

```text
cleardiff/
├── crates/
│   ├── cleardiff-core/    # 多编码读写、会话/预设存储、路径安全、压缩包探测与自动会话识别
│   ├── cleardiff-diff/    # Myers/Patience 文本对比、移动块检测、Unified Patch 解析应用、三路合并与报告
│   ├── cleardiff-fs/      # 并行目录比较、重命名检测、全格式压缩包虚拟目录、目录同步、三方文件夹合并与安全删除
│   ├── cleardiff-git/     # 原生 Git 检查、分支/合并基(A...B)/提交/储藏对比、提交检索、单文件暂存与 Difftool 配置
│   ├── cleardiff-table/   # CSV/TSV/JSON/Excel 表格比对、表头对齐、主键对齐、原地编辑保存与 HTML/CSV 报告
│   ├── cleardiff-hex/     # 流式大文件十六进制扫描、滑动窗口重同步对齐、跨页差异检索与字节补丁
│   └── cleardiff-media/   # 像素级容差图片比对、差异包围框与纯 Rust EXIF/元数据对比
├── src-tauri/             # Tauri v2 桌面原生宿主（无头 CLI 引擎 + 外部文件监听 + 安全外链 + 原生拖拽）
├── ui/                    # Vue 3.5 + TypeScript + Vite 6 商业桌面工作台（含虚拟列表与 Web/鸿蒙回退引擎）
├── harmony-pc/            # HarmonyOS 5 (API 12+ 2in1) ArkTS + ArkWeb + CoreFileKit 原生工程
└── .github/workflows/     # GitHub Actions 全平台自动校验与多端打包发布流水线
```

## GitHub Actions 自动打包发布

推送 `v*` 标签（如 `git tag v1.0.3 && git push origin v1.0.3`）或在 GitHub Actions 页面手动触发 `Build & Release ClearDiff`，即可在云端自动并行编译并发布全平台安装包：
- **Windows x64**：NSIS 安装包 (`.exe`)、MSI 安装包 (`.msi`)、免安装绿色便携版 (`.exe`)
- **macOS**：Apple Silicon (`arm64.dmg`) & Intel (`x64.dmg`)
- **Linux**：x86_64 & ARM64 (`.deb` / `.rpm` / `.AppImage`)
- **鸿蒙 PC**：预构建 ArkTS 工程包 (`harmonyos-pc-project.zip`)
- **统一校验清单**：`SHA256SUMS.txt`

---

## 📄 开源协议与商业授权 / License

> Required Notice: Copyright (c) 2026 FWPT.CN (wmsir) (https://fwpt.cn)

本项目采用 **「源码可见 · 禁止商用 + 商业授权 / 收益分成」** 双协议模式：

- **非商业使用**：源码基于 [PolyForm Noncommercial License 1.0.0](./LICENSE) 开放，允许个人学习、研究与非商业自用，**严禁任何未经授权的商业使用、商用分发、SaaS 托管或广告/内购/订阅变现**。
- **商业授权与分成合作**：如需商用部署、二次开发变现或游戏/产品联运，请先查阅 [COMMERCIAL-LICENSE.md](./COMMERCIAL-LICENSE.md) 并联系版权方 **FWPT.CN (wmsir)** 取得书面商业授权或签署收益分成合作协议（邮箱：`admin@fwpt.cn` ｜ 官网：https://fwpt.cn）。
