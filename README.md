# 明镜比对 ClearDiff — 跨平台商业级文件与目录对比合并工具

**ClearDiff** 是一款参考 **Pacer (Rust + Tauri v2 + Vue 3)** 工程架构打造的商业级跨平台文件与目录对比合并套件，完整复刻 Beyond Compare 核心实用能力，原生面向 **macOS (Apple Silicon & Intel)**、**Windows (x64)**、**Linux (x64 & ARM64 信创)** 与 **鸿蒙 PC (HarmonyOS 5 / API 12+)** 四大桌面平台。

## 核心功能一览

1. **文件夹比较 (Folder Compare)**
   - 多核并行（`rayon`）递归目录扫描与对比，支持 **时间戳+大小 / 二进制逐字节 / CRC32 / SHA-256 / 文本规则** 5 种对比标准。
   - **压缩包虚拟目录对比**：直接打开 `.zip` / `.jar` / `.war` 当作文件夹对比。
   - 完整 Beyond Compare 语义着色（差异红 / 左侧较新琥珀 / 右侧较新绿 / 仅左紫 / 仅右蓝 / 相同灰）、树形折叠展开、**平铺文件视图 (Flatten View)**、实时快速搜索、**7 列点击排序**、批量快捷勾选（选差异 / 选仅左 / 选仅右 / 选较新 / 反选 / `Shift+Click` 连续多选）、通配符过滤掩码（如 `*.ts;*.rs;-node_modules`）、双向复制、重命名、删除、时间戳同步、复制完整路径、系统资源管理器定位与 **HTML / CSV 报告导出**。

2. **文件夹同步 (Folder Sync)**
   - 5 种经典同步预设：**更新右侧 (L→R)**、**更新左侧 (R→L)**、**镜像到右侧**、**镜像到左侧**、**双向智能更新**。
   - 安全的 **预演清单 (Dry-Run Preview)**，清晰展示每项复制/覆盖/删除/冲突动作与传输体积，支持逐项勾选后执行。

3. **文本比较 (Text Compare)**
   - Myers / Patience 逐行对齐 + **字符级 / 词级内联差异高亮** + 20+ 编程语言轻量语法着色。
   - 中间经典 **`→` / `←` 差异块与单行一键复制箭头**、**双击单元格原地行编辑**、撤销/重做栈、软换行切换、右侧/左侧直接源码编辑、可点击差异缩略图（Overview Minimap）。
   - **剪贴板快速对比 (`Ctrl+Shift+V`)** 与 **结构化语义格式化**（JSON 格式化、JSON 键排序对比、XML 格式化、按行排序/去重、去除行尾空白）。
   - **行书签 (`F2` / `Shift+F2` / `Ctrl+F2`)**、**快速跳转行号 (`Ctrl+G`)**、查找匹配高亮与计数、底部经典 **当前行字符级上下对齐检视栏**。
   - **纯 Rust 多编码引擎**（`encoding_rs` + `chardetng`）：自动识别与无损转换 `UTF-8`、`UTF-8 BOM`、`GB18030/GBK`、`UTF-16 LE/BE`、`Windows-1252` 以及 `LF / CRLF / CR` 换行符。
   - 丰富对比规则：忽略大小写、空白规则（严格/行首/行尾/数量变化/全部）、忽略空行、忽略注释、忽略数字变化、自定义忽略正则表达式；支持查找替换、Unified `.patch` 与交互式 HTML 对比报告导出。

4. **三路文本合并 (3-Way Text Merge)**
   - 左 (Ours) / 基准 (Base) / 右 (Theirs) 三窗同步展示 + 底部实时合并输出。
   - 自动合并无冲突修改，高亮冲突块，一键选择 **采用左侧 / 采用右侧 / 保留基准 / 左+右 / 右+左**，支持冲突跳转、自由编辑输出与保存。

5. **表格比较 (Table / Data Compare)**
   - 原生支持 **CSV / TSV / 分号分隔 / JSON 数组 / Excel (`.xlsx` / `.xls` / `.ods`)** 多工作表切换。
   - 点击任意列头即可指定 **主键列对齐（支持乱序行匹配）**、数值容差（如 `0.001`）、忽略大小写与差异 CSV 导出。

6. **十六进制比较 (Hex Compare)**
   - 256KB 流式分块全量扫描 + 16 字节/行分页渲染，轻松应对大二进制文件。
   - 差异段跳转、十六进制偏移跳转、Hex/ASCII 序列检索、底部实时 **多类型数据检视器**（`UInt8 / Int8 / Binary / UInt16 / UInt32 / Float32`）以及双击字节原地编辑保存。

7. **图片比较 (Picture Compare)**
   - 支持 PNG / JPEG / WebP / GIF / BMP / ICO / TIFF。
   - 提供 **容差像素差异图**、**左右并排同步缩放**、**卷帘对比 (Swipe Curtain)** 与 **透明叠加 (Onion-Skin Blend)** 四种专业模式，实时展示尺寸、色彩空间、像素差异数与百分比。

8. **Git 分支 / 提交 / 工作区对比 (Git Compare)**
   - 原生对比任意本地 Git 仓库的 **本地分支 / 远程分支 / 标签 / 任意提交 / 暂存区 (`INDEX`) / 工作区 (`WORKING_TREE`)**（支持全部 9 种引用组合及未跟踪文件）。
   - 提供快捷预设（`HEAD ⇄ 工作区`、`HEAD ⇄ 暂存区`、`暂存区 ⇄ 工作区`、`HEAD~1 ⇄ HEAD`）、状态筛选、文件名过滤、行变 Diff Bar、提交历史抽屉、内置并排预览、双击打开完整文本对比标签页、单文件从左/右版本检出恢复、`git diff` Patch & HTML 报告导出以及一键配置全局 `git difftool / mergetool`。

9. **效率工具、拖拽与商业化体验**
   - **SHA-256 重复文件查找器**：按体积分桶 + 多核并行流式 SHA-256，精准定位冗余副本并支持一键比对或删除释放空间。
   - **系统原生文件拖拽**：直接拖入 2 个文件/目录自动识别会话开启对比、拖入 3 个文件开启三路合并、拖入 1 个 Git 仓库目录开启 Git 对比。
   - **CLI 直连启动**：`ClearDiff <left> <right> [base] [output]` 自动识别会话类型，无缝集成 `git difftool` / `git mergetool`。
   - 简体中文 / English 双语一键切换；深色极客 / 浅色商务 / 护眼豆沙绿三套主题；全局命令面板 (`Ctrl+K`)；内置 8 大模块 **一键体验示例** 开箱即用。

## 更新日志 (Changelog)

### v1.0.1
- **新增 Git 分支 / 提交 / 工作区对比 (`cleardiff-git` + `GitCompareView`)**：完整支持分支/标签/提交/暂存区/工作区任意两两对比、并排差异预览、双击直开文本对比、文件检出恢复、Patch & HTML 报告导出及一键配置全局 Git Difftool / Mergetool。
- **文本比较全面升级 (`cleardiff-diff` + `TextCompareView`)**：新增剪贴板快速对比 (`Ctrl+Shift+V`)、JSON/XML 结构化格式化与键排序对比、按行排序/去重、词级内联差异与忽略数字规则、双击行内联编辑、单行复制、行书签 (`F2`)、跳转行号 (`Ctrl+G`)、软换行与查找高亮计数。
- **文件夹比较效率增强 (`cleardiff-fs` + `FolderCompareView`)**：新增平铺文件视图 (Flatten View)、实时快速搜索、7 列可排序表头、批量快捷勾选与 `Shift+Click` 连续多选、右键重命名/复制完整路径、CSV 差异报告导出，以及多核并行 **SHA-256 重复文件查找器**。
- **工作台交互升级**：新增 Tauri v2 原生 OS 文件拖拽自动识别对比，同步升级鸿蒙 PC 预构建与 Web/HarmonyOS 全功能演示引擎。

### v1.0.0
- 首个商业级全平台正式版发布：覆盖文件夹比较、文件夹同步、文本比较、三路文本合并、表格/Excel 比较、十六进制比较与图片比较 7 大核心模块，支持 Windows / macOS / Linux / HarmonyOS PC 四端发布。

## 工程架构

```text
cleardiff/
├── crates/
│   ├── cleardiff-core/    # 多编码读写、会话存储、路径安全与自动会话探测
│   ├── cleardiff-diff/    # Myers/Patience 文本对比、词/字符内联高亮、JSON/XML 格式化、三路合并、Patch & HTML 报告
│   ├── cleardiff-fs/      # 并行目录比较、ZIP 虚拟目录、文件夹同步、CSV 导出与 SHA-256 重复文件查找
│   ├── cleardiff-git/     # 原生 Git 仓库检查、分支/提交/暂存区/工作区对比、检出与 Difftool 配置
│   ├── cleardiff-table/   # CSV/TSV/JSON/Excel (.xlsx/.xls) 表格与主键对齐引擎
│   ├── cleardiff-hex/     # 流式大文件十六进制扫描、分页读取、搜索与字节补丁
│   └── cleardiff-media/   # 像素级容差图片比对与差异热力图生成
├── src-tauri/             # Tauri v2 桌面原生宿主（Windows / macOS / Linux + CLI + 原生拖拽）
├── ui/                    # Vue 3.5 + TypeScript + Vite 6 商业桌面工作台（含鸿蒙/Web 引擎适配）
├── harmony-pc/            # HarmonyOS 5 (API 12+ 2in1) ArkTS + ArkWeb + CoreFileKit 原生工程
└── .github/workflows/     # GitHub Actions 全平台自动校验与多端打包发布流水线
```

## GitHub Actions 自动打包发布

推送 `v*` 标签（如 `git tag v1.0.1 && git push origin v1.0.1`）或在 GitHub Actions 页面手动触发 `Build & Release ClearDiff`，即可在云端自动并行编译并发布全平台安装包：
- **Windows x64**：NSIS 安装包 (`.exe`)、MSI 安装包 (`.msi`)、免安装绿色便携版 (`.exe`)
- **macOS**：Apple Silicon (`arm64.dmg`) & Intel (`x64.dmg`)
- **Linux**：x86_64 & ARM64 (`.deb` / `.rpm` / `.AppImage`)
- **鸿蒙 PC**：预构建 ArkTS 工程包 (`harmonyos-pc-project.zip`)
- **统一校验清单**：`SHA256SUMS.txt`
