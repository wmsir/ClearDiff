# 明镜比对 ClearDiff — 跨平台商业级文件与目录对比合并工具

**ClearDiff（明镜比对）** 是一款基于 **Rust + Tauri v2 + Vue 3 + HarmonyOS 5 ArkTS** 打造的跨平台专业文件与目录对比合并工作台，由 **包头市青山区精诚科创网络科技工作室（FWPT.CN）** 独立研发，原生面向 **macOS (Apple Silicon & Intel)**、**Windows (x64 & ARM64)**、**Linux (x64 & ARM64)** 与 **鸿蒙 PC (HarmonyOS 5 / API 15+)** 四大桌面平台，并提供完整无头命令行（CI/脚本自动化）、企业 IT 策略锁与离线 Ed25519 商业证书体系。

> 产品官网与国内镜像下载：https://fwpt.cn/cleardiff.html ｜ 自建帮助文档站：https://fwpt.cn/cleardiff-docs.html ｜ 更新日志：[CHANGELOG.md](./CHANGELOG.md) ｜ 企业部署指南：[docs/ENTERPRISE_DEPLOYMENT.md](./docs/ENTERPRISE_DEPLOYMENT.md) ｜ 信创打包指南：[docs/XINCHUANG_PACKAGING.md](./docs/XINCHUANG_PACKAGING.md) ｜ IDE 集成：[docs/IDE_INTEGRATION.md](./docs/IDE_INTEGRATION.md) ｜ 最终用户许可协议：[EULA.md](./EULA.md) ｜ 第三方开源声明：[THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md)

## 核心功能一览

1. **文件夹比较 (Folder Compare)**
   - 多核并行（`rayon`）递归目录扫描与对比，支持 **时间戳+大小 / 二进制逐字节 / CRC32 / SHA-256 / 文本规则** 5 种对比标准。
   - **全格式压缩包虚拟目录对比**：直接打开 `.zip` / `.jar` / `.war` / `.ear` / `.apk` / `.tar` / `.tar.gz` / `.tgz` / `.gz` / `.7z` 当作文件夹展开对比，且支持压缩包内条目直开文本、表格、十六进制与图片对比。
   - **重命名 / 移动文件检测**、**已保存过滤预设 (Filter Presets)**、**安全回收站删除**（默认移至系统回收站/废纸篓，偏好设置支持按需切换永久删除）。
   - 专业语义着色、树形折叠展开、**平铺文件视图 (Flatten View)**、实时快速搜索、**7 列点击排序**、批量快捷勾选（选差异 / 选仅左 / 选仅右 / 选较新 / 反选 / `Shift+Click` 连续多选）、通配符过滤掩码（如 `*.ts;*.rs;-node_modules`）、双向复制、重命名、删除、时间戳同步、复制完整路径、系统资源管理器定位与 **HTML / CSV 报告导出**。

2. **文件夹同步 (Folder Sync)**
   - 5 种经典同步预设：**更新右侧 (L→R)**、**更新左侧 (R→L)**、**镜像到右侧**、**镜像到左侧**、**双向智能更新**。
   - 安全的 **预演清单 (Dry-Run Preview)**，支持自定义对比标准与过滤掩码、按项勾选、默认回收站安全清理及执行报告保留展示。

3. **三方文件夹合并 (3-Way Folder Merge)**
   - 左 (Left) / 基准 (Base) / 右 (Right) 三方目录并行扫描对比 + 输出目录合并计划。
   - 自动合并无冲突修改、识别可自动三路合并的文本文件、高亮冲突项并支持逐项覆写动作（采用左/右/基准/删除/三路文本合并/跳过），一键双击或从冲突报告直连 **三路文本合并** 解决冲突。

4. **文本比较 (Text Compare)**
 - **办公文档与 PDF 正文比对（含加密 PDF 口令、页眉页脚/批注与演讲者备注）**：直接打开 `.docx` / `.docm` / `.doc` / `.odt` / `.rtf` / `.pptx` / `.ppt` / `.odp` / `.pdf` 提取正文（DOCX 同步提取页眉、页脚与批注，PPTX 同步提取演讲者备注；桌面端支持弹窗输入密码解密加密 PDF 及超时防卡死保护）。提取结果只读防误覆，支持另存为文本；桌面端与鸿蒙/Web 端共享黄金样本一致性校验。
 - **100k+ 行虚拟滚动与 pathological 保护**：共享虚拟列表引擎支持超大文件流畅滚动与换行测量；Rust 引擎内置 Myers/Patience 超时与内联预算保护。
   - **移动块检测 (Moved-Block Detection)**：青绿色语义高亮识别在文件内上下移动的代码块，支持连带高亮与一键跳转至目标位置。
   - Myers / Patience 逐行对齐 + **词级 / 字符级内联差异高亮** + 20+ 编程语言轻量语法着色。
   - **SVG 贝塞尔曲线差异连接带**、**并排 (Side-by-Side) / 统一 (Unified) 视图切换**、**折叠未变更代码块**（自动保留 ±3 行上下文并支持单块一键展开）。
   - 中间经典 **`→` / `←` 差异块与单行一键复制箭头**、**双击单元格原地行编辑**、完整撤销/重做栈 (`Ctrl+Z` / `Ctrl+Y`)、软换行切换、可点击差异缩略图（Overview Minimap）。
   - **剪贴板快速对比 (`Ctrl+Shift+V`)** 与 **结构化语义格式化**（JSON 格式化、JSON 键排序对比、XML 格式化、按行排序/去重、去除行尾空白）。
   - **行书签 (`F2` / `Shift+F2` / `Ctrl+F2`，编辑后自动重映射)**、**快速跳转行号 (`Ctrl+G`)**、查找（含区分大小写 `Aa`）/ 替换、底部经典 **当前行字符级上下对齐检视栏**。
   - **纯 Rust 多编码引擎**（`encoding_rs` + `chardetng`）：自动识别与无损转换 `UTF-8`、`UTF-8 BOM`、`GB18030/GBK`、`UTF-16 LE/BE`、`Shift_JIS`、`Big5`、`Windows-1252` 以及 `LF / CRLF / CR` 换行符。
   - 丰富对比规则：忽略大小写、空白规则（严格/行首/行尾/数量变化/全部）、忽略空行、忽略注释、忽略数字变化、自定义忽略正则表达式；支持 Unified `.patch` 与交互式 HTML 对比报告导出，一键直开 **补丁应用视图**。

5. **三路文本合并 (3-Way Text Merge)**
   - 左 (Ours) / 基准 (Base) / 右 (Theirs) 三窗同步展示 + 底部实时合并输出，完整保留原文件编码、换行符与 BOM。
   - 自动合并无冲突修改，高亮冲突块，一键选择 **采用左侧 / 采用右侧 / 保留基准 / 左+右 / 右+左**，支持冲突跳转 (`F7`)、自由编辑保护与保存 (`Ctrl+S`)。

6. **补丁应用与预览 (Patch Apply · Unified Diff / Git Patch)**
   - 解析单文件 / 多文件 Unified Diff 与 Git `.patch` / `.diff` 文件（桌面端支持直接双击 `.patch`/`.diff` 关联打开）。
   - 支持 **模糊上下文匹配 (Fuzz 0..N)**、**偏移动态对齐**、**忽略空白** 与 **反向补丁 (Reverse)**，在内置并排差异视图中实时预览应用结果、逐块展示已应用/被拒绝的 hunk 原因，并保留原编码/EOL 保存或另存为。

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

10. **专业 Git 代码对比与提交审查工作台 (Git Compare)**
    - 原生对比本地 Git 仓库的 **本地分支 / 远程分支 / 标签 / 储藏 (`Stash`) / 单次提交（含根提交）/ 暂存区 (`INDEX`) / 工作区 (`WORKING_TREE`)**。
    - 支持 **三点合并基对比 (`A...B` / `git merge-base`)**、**按消息/作者/哈希检索提交 (`--all` 全分支开关)**、从文件历史 **以任意历史版本打开只读快照查看器**，以及 **单文件暂存/取消暂存 (`git add` / `git restore --staged`)**。
    - 内置目录树（单层目录压缩）/ 平铺视图、**Git Blame 逐行提交色带**、**合并冲突检测与一键三路合并解决**、二进制/图片文件一键跳转专用对比器、Patch & HTML 报告导出以及一键配置全局 `git difftool / mergetool`（`trustExitCode=false` 安全配置）。

11. **自动化、企业管控、离线授权与跨平台生态**
    - **完整无头 CLI 自动化（CI / 脚本集成）**：无需 GUI 窗口即可执行文档/目录/文本/表格/二进制/图片/Git 对比报告、无头目录同步（`--sync`）、三路文本与目录合并（`--merge`）、打补丁（`--apply-patch`）及商业授权状态巡检（`--license-status`）。
    - **Ed25519 离线商业证书与企业管控**：支持 `.cdlic` / `CLEARDIFF1.` 纯离线公钥验签、机器级 `policy.json` 安全策略锁（锁定禁联更新、禁用永久删除、限制文件大小上限）与防篡改 SHA-256 哈希链本地操作审计日志（`audit.jsonl`）。
    - **加密签名一键更新与国内高速镜像**：优先查询国内 `fwpt.cn` 镜像并自动与 GitHub Releases 交叉校验防旧清单滞后；内置 Tauri v2 Ed25519 签名校验实现客户端内一键下载安装更新（可在偏好设置或 `policy.json` 中彻底关闭）。
    - **外部工具迁移与主流 IDE 集成**：支持一键导入 Beyond Compare (`BCSessions.xml`) 与 WinMerge (`.WinMerge` / `.flt`) 会话和过滤规则；内置 VS Code、JetBrains IDE、SVN、TortoiseGit 与 Git Difftool/Mergetool 一键复制配置。
    - **外部修改自动刷新、崩溃诊断与完整双语工作台**：400ms 防抖自动刷新外部变更、2 MB 本地滚动日志与一键导出诊断包（已屏蔽捕获异常误报）、100% 集中化双语 i18n、浅色/深色/护眼绿主题与全键盘命令面板 (`Ctrl+K`)。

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

# 办公文档与加密 PDF 正文对比
ClearDiff --report contract.html --kind document contract_v1.docx contract_v2.docx
ClearDiff --report pdf.html --kind document --pdf-password "secret" spec_v1.pdf spec_v2.pdf

# 无头文件夹同步、三路合并与补丁应用
ClearDiff --sync update-lr --dry-run --rules sha256 src/ dst/
ClearDiff --merge ours.ts base.ts theirs.ts --output merged.ts --conflict-policy fail
ClearDiff --apply-patch fix.patch target.rs --output target.patched.rs

# 商业授权离线核验与导入
ClearDiff --license-status
ClearDiff --activate-license /path/to/license.cdlic

# CI 门禁静默比对：退出码 0 = 完全一致，1 = 存在差异，2 = 参数或执行错误
ClearDiff --quiet --exit-code expected.json actual.json
```

常用 `--rules` 规则项（逗号分隔）：
- 文本：`ignore-case`、`ignore-ws`、`ignore-ws-change`、`ignore-leading-ws`、`ignore-trailing-ws`、`ignore-blank-lines`、`ignore-comments`、`ignore-numbers`、`strict-eol`、`patience`、`unimportant=<regex>`
- 目录：`timestamp`、`binary`、`crc32`、`sha256`、`rules`
- 表格 / 图片：`key=<col>[+<col>]`、`tolerance=<num>`、`ignore-alpha`

## 文件大小与性能边界 (File Size & Performance Limits)

为避免超大文件导致内存溢出（OOM）或界面卡顿，各引擎设有明确且可预期的安全边界：

| 模块 / 场景 | 安全上限 / 策略 | 超限行为与建议 |
| :--- | :--- | :--- |
| **文本比较 / 三路合并** | 单文件默认 `64 MB`（桌面端偏好设置或企业策略 `policy.json` 可调范围 `16–512 MB`）；Myers/Patience 差异计算含超时与内联预算保护 | 超限或二进制文件建议改用「十六进制比较」或通过无头 CLI 处理 |
| **表格比较 (CSV/JSON/Excel)** | 单文件 `128 MB`，单表最多 `500,000` 行；行列双虚拟化渲染 | 超大数据集建议先拆分或筛选关键工作表后再对比 |
| **十六进制比较** | 无硬性体积上限（256 KB 分块流式扫描 + 分页渲染） | 适合任意大小的固件、镜像与二进制文件 |
| **压缩包虚拟目录** | 支持 `.zip`/`.tar`/`.tar.gz`/`.gz`/`.7z`，内置防压缩炸弹（Zip-Slip & 解压字节/条目上限）保护 | 超大压缩包建议解压至本地目录后进行文件夹对比 |
| **鸿蒙 PC 原生文件桥** | 单文件读写上限 `64 MB`（受系统沙箱内存策略约束） | 大二进制文件建议在桌面端使用十六进制对比 |
| **浏览器拖拽回退模式** | 单文本文件 `32 MB` | 桌面端优先使用原生路径直读，不受此限 |

## 便携模式与数据目录 (Portable Mode & Data Directory)

- **Windows 绿色便携版**：运行文件名包含 `portable` 的可执行文件（如 `ClearDiff-*-windows-x64-portable.exe`），或在 `ClearDiff.exe` 同目录下放置空的 `.cleardiff-portable` 标记文件，所有会话、设置与日志将自动存储在同目录 `cleardiff-workspace/` 中，不写入 `%APPDATA%`。
- **macOS 标准数据目录**：默认固定存放在 `~/Library/Application Support/cn.fwpt.cleardiff`，移动 `.app` 位置（如从「下载」拖入「应用程序」）不会丢失任何设置或会话；如需强制便携，可在 `.app` 同级目录显式放置 `.cleardiff-portable` 标记文件。
- **Linux 标准数据目录**：遵循 XDG 规范（`$XDG_DATA_HOME/cn.fwpt.cleardiff` 或 `~/.local/share/cn.fwpt.cleardiff`），亦支持同目录 `.cleardiff-portable` 标记文件。

## 更新日志 (Changelog)

完整历史版本更新记录（`v1.0.0` – 最新版本）已统一维护在 [**CHANGELOG.md**](./CHANGELOG.md) 中，GitHub Releases 发版说明亦由该文件自动提取同步。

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
├── src-tauri/             # Tauri v2 桌面原生宿主（无头 CLI 引擎 + 本地诊断日志 + 外部文件监听 + 安全外链 + 原生拖拽）
├── ui/                    # Vue 3.5 + TypeScript + Vite 6 桌面工作台（含虚拟列表、单元测试与 Web/鸿蒙引擎）
├── harmony-pc/            # HarmonyOS 5 (API 15+ 2in1) ArkTS + ArkWeb + CoreFileKit 原生工程
├── docs/                  # 鸿蒙 PC 上架指南、企业离线与批量部署手册 (ENTERPRISE_DEPLOYMENT.md)
├── scripts/               # 版本同步 (bump_version.py)、开源声明生成 (generate_notices.py)、鸿蒙前端同步
└── .github/workflows/     # GitHub Actions 跨平台测试 (Linux/Windows/macOS) 与多端打包发布流水线
```

## GitHub Actions 自动打包发布与版本管理

使用统一版本号同步脚本（一步同步 `Cargo.toml`、`tauri.conf.json`、`ui/package.json`、`ui/package-lock.json`、`harmony-pc/AppScope/app.json5` 与 `harmony-pc/entry/oh-package.json5`）：

```bash
python scripts/bump_version.py --check          # 校验 6 处版本号完全一致
python scripts/bump_version.py 1.0.17           # 一键升级版本号并同步 versionCode
```

推送 `v*` 标签（如 `git tag v1.3.0 && git push origin v1.3.0`）或在 GitHub Actions 页面手动触发 `Build & Release ClearDiff`，即可在云端自动并行编译并发布全平台安装包：
- **Windows x64 & ARM64**：NSIS 安装包 (`.exe`，含 EULA 与当前用户/所有用户双安装模式)、企业级 MSI 安装包 (`.msi`)、免安装单文件绿色便携版 (`.exe`)
- **macOS**：Apple Silicon (`arm64.dmg`) & Intel (`x64.dmg`)
- **Linux**：x86_64 & ARM64 (`.deb` / `.rpm` / `.AppImage`)，基于 Ubuntu 22.04（`glibc 2.35+` / `webkit2gtk-4.1`）构建（存量 UOS 20 / 银河麒麟 V10 / 龙芯见 [docs/XINCHUANG_PACKAGING.md](./docs/XINCHUANG_PACKAGING.md)）
- **鸿蒙 PC (HarmonyOS 5 / API 15+)**：预构建 ArkTS 工程源码包 (`harmonyos-pc-project.zip`)，配合仓库内置 `scripts/build_cleardiff_harmony_app.py` 一键签名打包
- **统一校验与签名更新清单**：`SHA256SUMS.txt` 与 `latest.json`（Tauri v2 Ed25519 一键更新清单）

---

## 📄 开源协议、商业授权与贡献者协议 / License & CLA

> Required Notice: Copyright (c) 2026 包头市青山区精诚科创网络科技工作室 (FWPT.CN) (https://fwpt.cn/cleardiff.html)

本项目采用 **「源码可见 · 禁止商用 + 商业授权 / 收益分成」** 双协议模式：

- **非商业使用**：源码基于 [PolyForm Noncommercial License 1.0.0](./LICENSE) 开放，允许个人学习、研究与非商业自用，**严禁任何未经授权的商业使用、商用分发、SaaS 托管或广告/内购/订阅变现**（`v1.0.16` 及之前历史版本永久保留发布时的 MIT 许可）。
- **商业授权与在线购置**：个人商业 Pro **¥29/年**（满 3 年自动升级永久）或 **¥79 永久买断**，团队商业版 **¥199/席位（含无头 CLI）**，企业站点与信创定制按需报价。支持官网 [https://fwpt.cn/cleardiff.html#pricing](https://fwpt.cn/cleardiff.html#pricing) 微信/支付宝自助下单自动签发 Ed25519 离线 `.cdlic` 证书，详见 [COMMERCIAL-LICENSE.md](./COMMERCIAL-LICENSE.md) 与 [EULA.md](./EULA.md)（版权方：**包头市青山区精诚科创网络科技工作室（FWPT.CN）**，邮箱：`admin@fwpt.cn`）。
- **贡献者协议**：提交 Pull Request 前请先查阅 [CLA.md](./CLA.md)。
- **第三方开源组件声明**：详见 [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md)。
