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
   - Myers / Patience 逐行对齐 + **词级 / 字符级内联差异高亮** + 20+ 编程语言轻量语法着色。
   - **IntelliJ IDEA 风格 SVG 贝塞尔曲线连接带**、**并排 (Side-by-Side) / 统一 (Unified) 视图切换**、**折叠未变更代码块**（自动保留 ±3 行上下文并支持单块一键展开）。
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

8. **IntelliJ IDEA 级 Git 代码对比与提交审查工作台 (Git Compare)**
   - 原生对比任意本地 Git 仓库的 **本地分支 / 远程分支 / 标签 / 储藏 (`Stash`) / 单次提交 (`<sha>^` vs `<sha>`，含根提交) / 暂存区 (`INDEX`) / 工作区 (`WORKING_TREE`)**。
   - 左侧可拖拽分栏支持 **目录树（含 IDEA 单层目录路径压缩 Compact Middle Packages）** 与 **平铺视图** 切换、状态筛选（`M / A / D / R / U`）、提交历史点击即审查；右侧内嵌 IDEA 级并排/统一 Diff、SVG 贝塞尔连接带、工作区直接编辑与 `Ctrl+S` 保存、`Alt+← / Alt+→` 文件步进与 `F7` 跨文件无缝导航。
   - 内置 **Git Blame 逐行提交归属色带**、**单文件提交历史抽屉 (`git log --follow`)**、**合并冲突检测横幅 + 一键三路合并解决冲突（读取 `:1:` Base / `:2:` Ours / `:3:` Theirs 并直接写回工作区）**、二进制/图片文件一键跳转专用对比器、单文件检出恢复、`git diff` Patch & HTML 报告导出以及一键配置全局 `git difftool / mergetool`。

9. **效率工具、分屏拖拽与商业化体验**
   - **SHA-256 重复文件查找器**：按体积分桶 + 多核并行流式 SHA-256，精准定位冗余副本并支持一键比对或删除释放空间。
   - **左右分屏精准拖拽（OS 原生 + Web/鸿蒙回退）**：拖入单个文件/目录时全屏浮层自动区分 **左半屏（放入左侧）** 与 **右半屏（放入右侧）**，支持 HiDPI 屏幕精准坐标换算与重复标签页去重；拖入 2 项立即并排对比、拖入 3 项开启三路合并。
   - **CLI 直连启动**：`ClearDiff <left> <right> [base] [output]` 自动识别会话类型，无缝集成 `git difftool` / `git mergetool`。
   - **默认浅色商务主题 (Light)**：采用柔和纯净的空白占位填充与高对比代码排版，同步提供深色极客 (Dark) / 护眼豆沙绿 (Eyecare) 主题、简体中文 / English 双语切换、全局命令面板 (`Ctrl+K`) 与 8 大模块 **一键体验示例**。

## 更新日志 (Changelog)

### v1.0.2
- **IntelliJ IDEA 级 Git 代码对比与提交审查工作台 (`cleardiff-git` + `GitCompareView` + `IdeaDiffPane`)**：
  - 全面重构 Git 对比界面为 IDEA 风格可拖拽主从分栏：左侧提供 **目录树（支持 Compact Middle Packages 单层目录压缩）**、平铺列表、实时检索、状态筛选与提交历史单击即查（含根提交与 `stash@{n}` 储藏引用）。
  - 右侧新增专业级 `IdeaDiffPane`：支持 **SVG 贝塞尔曲线连接带**、**并排 / 统一视图切换**、**折叠未变更代码**、**Git Blame 逐行提交色带**、**单文件历史抽屉 (`git log --follow`)**、工作区实时编辑保存 (`Ctrl+S`)、`Alt+←/→` 文件切换与 `F7` 跨文件差异跳转。
  - 新增 **合并冲突横幅与一键三路合并解决冲突**（自动读取 Git `:1:`/`:2:`/`:3:` 三阶段内容打开三路合并标签页并直存工作区），同时支持 Git 二进制/图片版本直接通过十六进制或图片对比器打开。
- **文本比较视觉与交互升级 (`TextCompareView`)**：新增 **并排 / 统一视图切换**、**折叠未变更代码块**、**SVG 贝塞尔连接带**，以及规则抽屉直接开关 **词级内联差异** 与 **忽略数字**。
- **全场景左右分屏拖拽引擎 (`DropZoneOverlay` + `App.vue` + 全 8 视图响应式联动)**：修复拖拽到已有标签页不触发加载及重复生成空白标签页的问题；新增全屏 **左半屏 / 右半屏** 精准投放指示浮层、HiDPI 物理像素坐标换算、防抖去重与 Web/鸿蒙 HTML5 拖拽回退。
- **默认浅色商务主题与柔和视觉打磨**：桌面端（Rust / WebView / CSS）与鸿蒙 PC 启动页统一默认启用 **浅色商务主题 (`light`)**，消除冷启动黑闪，并将高噪点斜纹占位替换为柔和静谧的浅色/深色/护眼纯色块。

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

推送 `v*` 标签（如 `git tag v1.0.2 && git push origin v1.0.2`）或在 GitHub Actions 页面手动触发 `Build & Release ClearDiff`，即可在云端自动并行编译并发布全平台安装包：
- **Windows x64**：NSIS 安装包 (`.exe`)、MSI 安装包 (`.msi`)、免安装绿色便携版 (`.exe`)
- **macOS**：Apple Silicon (`arm64.dmg`) & Intel (`x64.dmg`)
- **Linux**：x86_64 & ARM64 (`.deb` / `.rpm` / `.AppImage`)
- **鸿蒙 PC**：预构建 ArkTS 工程包 (`harmonyos-pc-project.zip`)
- **统一校验清单**：`SHA256SUMS.txt`
