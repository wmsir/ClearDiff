# 明镜比对 ClearDiff (v1.11.0) — 跨平台商业级文件与目录对比合并工作台

**ClearDiff（明镜比对）** 是一款由 **fwpt.cn** 独立研发的跨平台纯本地离线专业文件与目录对比合并工作台，全面覆盖 **Windows (x64 & ARM64)**、**macOS (Apple Silicon & Intel，含 Mac App Store 沙盒版)**、**Linux (x64 & ARM64，含统信 UOS / 银河麒麟 / 龙芯信创适配)** 与 **鸿蒙 PC 及平板 (HarmonyOS 5 / API 15+)** 四大平台，内置 **12 大核心比对与合并模块**、**17 种全球语言（含阿拉伯语 RTL）**、完整无头命令行自动化、企业可视化离线策略配置器、浮动许可池、防篡改审计日志与离线 Ed25519 商业证书体系。

> 产品官网与国内镜像下载：https://fwpt.cn/cleardiff.html ｜ 自建帮助文档站：https://fwpt.cn/cleardiff-docs.html ｜ 更新日志：[CHANGELOG.md](./CHANGELOG.md) ｜ 企业部署指南：[docs/ENTERPRISE_DEPLOYMENT.md](./docs/ENTERPRISE_DEPLOYMENT.md) ｜ 信创打包指南：[docs/XINCHUANG_PACKAGING.md](./docs/XINCHUANG_PACKAGING.md) ｜ IDE 集成：[docs/IDE_INTEGRATION.md](./docs/IDE_INTEGRATION.md) ｜ 最终用户许可协议：[EULA.md](./EULA.md) ｜ 第三方开源声明：[THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md)

## 12 大核心比对与合并模块一览

1. **文件夹比较 (Folder Compare)**
   - 多核并行递归扫描与对比，支持 **时间戳+大小 / 二进制逐字节 / CRC32 / SHA-256 / 文本与文档规则** 5 种对比标准，支持 **夏令时（DST）±1 小时偏差忽略**、**自定义时区偏移（-24 至 +24 小时）**、**POSIX 可执行权限位**、**符号链接目标** 以及 **文件扩展属性（xattr）与 Windows NTFS 备用数据流（ADS）** 差异识别。
   - **空间分布、重复文件分析与目录骨架复制**：内置 **空间分布与重复文件分析（Folder Insights）**，基于 SHA-256 自动查找重复文件内容、按可回收空间排序并支持定位或安全清理，同步提供按扩展名空间分布、最大目录排行与最大文件榜单；支持 **仅复制空目录骨架（Copy Folder Structure Only）**（左右双向一键复制目录层级而不复制文件）。
   - **高级文件名对齐、批量治理与可视化批处理脚本**：支持 **文件名对齐覆写规则（Alignment Overrides）**（如 `*.gif` → `*.png`、`v1_*` → `v2_*`）、右键 **手动配对对齐（Align With...）**、默认开启 **Unicode NFC/NFD 文件名规范化**、**忽略目录结构（Ignore Folder Structure）**、**文件内容关键词包含/排除过滤**、跨目录文件移动、按相对路径复制与批量重命名；内置 **可视化批处理脚本编辑器与运行器**（内置四大常用模板，支持 `%1`/`%2` 参数与 Dry-Run 演练模式）。
   - **目录快照（`.cdsnap`）与联动下钻 HTML 报告包**：支持生成便携 `.cdsnap` 目录快照进行离线漂移比对；支持导出 **联动可下钻 HTML 报告包**（主目录汇总页自带跳转链接，点击任意差异文件即可打开同包内独立并排差异详情页），同步支持 CSV 与整目录多文件 `.patch` 导出。

2. **文件夹同步与三方文件夹合并 (Folder Sync & 3-Way Folder Merge)**
   - **文件夹同步**：内置 5 种同步预设（更新右侧、更新左侧、镜像到右侧、镜像到左侧、双向智能更新），提供安全预演清单（Dry-Run）、**复制后 SHA-256 哈希完整性自动复验**、**独立 HTML 同步计划与执行报告导出**、覆盖或删除前 **自动时间戳备份目录**、POSIX 权限同步与回收站保护，支持本地、远程与 **双端远程断点续传直连同步**。
   - **三方文件夹合并**：左 (Left) / 基准 (Base) / 右 (Right) 三方并行扫描与合并计划，自动合入无冲突修改，高亮冲突项并支持逐项覆写动作或双击直连三路文本合并；内置 **便携设备 / MTP** 一键发现与快速挂载。

3. **文本比较、编辑、双路/三路合并、Markdown 预览、红线报告与行详情检视器 (Text Compare, Merge, Markdown Preview & Redline)**
   - **高性能大文本引擎**：支持 **Myers / Patience / Histogram** 三大差异算法、100k+ 行虚拟滚动，以及 **GB 级超大文本稀疏锚点流式分段对比**（前部增删不引发错位，支持跨窗口流式搜索、流式窗口直接编辑与 `Ctrl+S` 原地落盘写回，以及全量差异补丁导出）。
   - **语法元素重要性与精细忽略规则**：新增 **语法元素重要性规则**（独立忽略字符串字面量、编程语言与 SQL 关键字、变量与标识符重命名及一键 **「代码结构优先」** 预设），叠加 **忽略固定字符列范围**、**忽略单行/多行定界块**、**等价替换规则**、**单行会话手动忽略**、**右键手动行对齐（Align With...）** 与快捷噪声忽略预设。
   - **行/选区级精细复制、按行去重、Markdown 渲染预览与红线报告**：支持 **`Alt+点击` 差异块仅复制单行** 与 **「复制当前行 / 复制选中行」** 左右定向同步、**按行去重**（保留原顺序，支持单侧/双侧）、**安全 Markdown 并排渲染差异预览**（块级高亮、同步滚动与源码行跳转），以及 **合同/文档级红线修订 HTML 报告（Redline）** 导出。
   - **底部「行详情（Line Details）」字符+十六进制检视器**：针对当前焦点行提供双排逐字符对齐与 **UTF-8 十六进制字节对齐视图**，自动检测并标示零宽字符（ZWSP/ZWNJ/ZWJ/BOM）、不间断空格（NBSP）、制表符/换行符差异及形近异形字（Homoglyphs）。
   - **专业编辑与双路/三路/结构化语义合并**：移动块检测、SVG 曲线差异连接带、同步代码折叠、行书签、宏录制、`Ctrl+D` 多光标替换、自动 `.bak` 备份、结构化规范化排序与多编码无损读写；支持 **双路文本合并**、增强版 **三路文本合并** 及 **JSON / YAML / XML / TOML 树结构三路语义自动合并**（键乱序零冲突）。

4. **代码语义结构大纲对比 (Code Semantic Structure Outline)**
   - 跨位置解析函数、类、方法与规则块级语义大纲，精准区分代码块移动、重命名、逻辑修改与纯注释/格式变更；支持一键隐藏纯格式噪声并点击大纲直达对应代码行。

5. **独立补丁可视化审阅与工程目录批量应用 (Standalone Patch Viewer & Directory Batch Apply)**
   - **免源文件独立 `.patch`/`.diff` 审阅**：无需本地原文件即可直接将 Unified Diff / Git 补丁渲染为按文件分组的左右并排差异视图（展示新增/修改/删除/重命名状态与行内高亮）。
   - **单文件与工程目录级批量应用**：支持模糊上下文（Fuzz）、偏移动态对齐、忽略空白与反向补丁（Reverse），支持对整个项目目录执行多文件原子批量应用（涵盖新建/修改/删除/重命名），任一文件冲突自动原子回滚并逐块展示拒绝原因。

6. **表格、数据库、电子表格、HTML/Markdown 表格与三路表格合并 (Table / SQLite / Excel / JSONL / 3-Way Table Merge)**
   - 原生支持 **CSV / TSV / 定宽文本（Fixed-Width）/ JSON / JSONL（NDJSON）/ SQLite 3 数据库文件（`.db`/`.sqlite`/`.sqlite3`）/ Markdown 表格 / HTML 网页多表格 / Excel（`.xlsx`/`.xlsm`/`.xls`/`.xlsb`）/ OpenDocument（`.ods`）**，行列双虚拟化流畅处理 500,000 行大表。
   - **数值列统计汇总与三路表格合并**：新增 **数值列统计汇总条**（实时展示左合计、右合计、差值 Δ、均值与最小/最大值）以及 **三路表格合并（基准 / 左侧 / 右侧）**（自动合入无冲突修改，冲突格支持 `F7`/`Shift+F7` 跳转、采用左/右/基准或原地编辑，支持逐行包含勾选与多格式导出）；提供多表总览角标、对比前确定性排序、多主键对齐、按列类型与容差规则及公式比对模式。
   - **多格式原地编辑、公式写回与合并单元格坐标平移**：支持 **CSV / TSV / Excel（`.xlsx`/`.xlsm` 保留样式与图表，支持 `=...` 公式单元格原地写回，插删行列时自动平移/缩放合并单元格区域与工作表边界）/ `.ods` / JSON 数组** 单元格原地编辑与整行整列增删写回，支持 `.xls`/`.xlsb` 编辑后另存为 `.xlsx`，支持公式安全 CSV 与 HTML 报告导出。

7. **十六进制二进制比对、多编码文本列、深度分析抽屉与结构模板 (Hex Binary Compare & Analysis Drawer)**
   - 256 KB 分块流式扫描无硬性体积上限，支持 8/16/32 字节每行、插入/删除滑动窗口重同步对齐、**「仅显示差异行」折叠视图**、**右侧文本预览列多编码切换** 及单遍流式校验和对比条。
   - **二进制深度分析抽屉（Binary Analysis）**：内置整文件与当前选区 **CRC32 / MD5 / SHA-1 / SHA-256 多算法哈希并排校验**、**分块香农信息熵分布柱状图**（标注 7.5 压缩/加密阈值并支持点击直跳偏移）以及 **可读字符串提取与差异筛选**。
   - 支持 **Hex / ASCII 查找与替换**（等长原地替换与不等长原子替换，可选 `.bak` 备份）、字节插入/删除、完整撤销重做栈、`1/2/4/8 B` 字节分组、常量字节选区填充、**64 位实时多类型数据检视器**、**二进制结构模板树**（PE/ELF/Mach-O/PNG/ZIP/PDF/Protobuf）以及 **可执行文件版本** 与 **音频标签元数据** 并排对比器。

8. **图片像素、三路图片对比、SSIM/PSNR 指标与专业设计格式 (Picture Compare & 3-Way Image Diff)**
   - 原生支持 **PNG / JPEG / WebP / GIF / BMP / ICO / TIFF / SVG / Photoshop `.psd`（8/16 位灰度、RGB/RGBA、CMYK 及无合并预览图时的多图层透明混合合成）/ HEIC / HEIF / AVIF**，支持 EXIF 方向自动转正与动态 GIF/WebP、多页 TIFF 逐帧切换。
   - **三路图片对比与客观画质量化**：新增 **三路图片对比（基准 / 左侧 / 右侧）** 同步工作台（支持 `基准↔左` / `基准↔右` / `左↔右` 差异对切换、可调透明度差异叠加层与独立差异图窗格）、**SSIM 结构相似度与 PSNR 峰值信噪比** 量化指标，以及 **自包含单文件 HTML 图片对比报告** 导出。
   - 提供容差像素差异图（热力图 / 灰度底+红标 / 高亮标记 / 人眼感知色差）、并排同步缩放（2%–1600%）、放大镜（Loupe）、卷帘、透明叠加、闪烁对比（Blink）、X/Y 自动对齐、色彩通道分离、非破坏性旋转翻转、双侧 RGB 直方图、600%+ 像素网格、忽略替换色对、RGBA/`#HEX` 取色器与 EXIF 元数据比对抽屉。

9. **办公文档富格式、PDF 逐页视觉对比、离线 OCR 与外部格式转换器 (Office, PDF Visual, Local OCR & Converters)**
   - 直接打开 `.docx` / `.docm` / `.doc` / `.odt` / `.rtf` / `.pptx` / `.ppt` / `.odp` / `.pdf` 提取正文（同步提取 DOCX 页眉/页脚/批注与 PPTX 演讲者备注，支持加密 PDF 口令解密与超时防卡死保护）；开启「样式与媒体」后可比对标题层级、字体样式、合并单元格结构与内嵌图片 SHA-256 指纹。
   - 内置 **PDF 逐页视觉像素对比**（并排、差异高亮、叠图与逐页变化占比统计），配备 **离线自研 PDF 矢量与正文页面光栅化渲染兜底**（零外部依赖开箱即用，并支持自定义外部渲染器路径）与 **纯本地离线 OCR**（桌面端与鸿蒙 PC 原生系统识别双覆盖，零云端上传）。
   - **外部文件格式转换管线**：内置 Jupyter 笔记本（`.ipynb`）代码与 Markdown 单元格提取转换器，并提供 `.plist`、`.class`、`.db` 与 `.pb` 等安全命令行转换预设（无 Shell 拼接、带超时与字节上限保护），支持按扩展名自定义扩展。

10. **内置专业 Git 代码审查工作台与交互式提交拓扑图 (Built-in Git Workbench & Commit Topology Graph)**
    - 原生对比本地/远程分支、标签、储藏（Stash）、单次提交（含根提交）、三点合并基（`A...B`）、暂存区与工作区；新增 **交互式多泳道提交拓扑图（Commit Topology Graph）**，可视化展示分支分叉与合并脉络，支持按哈希/提交说明/作者/分支标签/合并提交快速筛选，单击查看提交详情、**`Shift+单击` 任意两点提交直接对比差异**。
    - 内置 **无外部依赖 Git 仓库包解析引擎（完整支持 Packfile `.idx`/`.pack` 与 `OFS_DELTA`/`REF_DELTA` 增量还原）**，桌面端与鸿蒙 PC 端均可直接读取经 `git gc` 打包的真实本地仓库。
    - 支持 **完整分支管理（新建/切换/删除）、远端 Fetch / Pull / Push、分支合并与中止、提交拣选（Cherry-Pick）与冲突文件一键标记已解决**，同时支持单文件与单块 Hunk 部分暂存、直接提交与修订提交（Amend）、Stash 全周期管理、Git LFS 指针识别、子模块差异面板、Git Blame 逐行提交色带、历史版本快照与全局 `git difftool / mergetool` 一键配置。

11. **Windows 注册表 `.reg` 与实时注册表对比 (Windows Registry Compare)**
    - 跨平台原生解析与序列化 `.reg` 文件（UTF-16LE BOM、UTF-8、REGEDIT4、折行续行、键/值删除标记及 `REG_SZ` / `REG_EXPAND_SZ` / `REG_DWORD` / `REG_QWORD` / `REG_MULTI_SZ` / `REG_BINARY` 全部类型），支持在四大平台上直接对比、编辑与保存 `.reg` 文件（可选 `.bak` 备份）。
    - Windows 端额外支持对比 **实时注册表配置单元（`reg://HKCU\...` / `HKLM\...` 等）**，内置深度与条目数安全上限，支持对 `HKCU` 用户分支执行受控写回（自动拦截系统高危根路径删除）。

12. **12 协议远程对比与全格式压缩包原地批量编辑 (12-Protocol Remote & Archive Compare)**
    - **12 种远程协议全覆盖**：原生支持 **SFTP（多跳 ProxyJump 跳板机隧道、系统 `ssh-agent` 免密签名认证、TOFU 主机指纹与 SSH 配置/`known_hosts` 导入）/ FTP / FTPS / WebDAV / S3（AWS 配置导入）/ 5 大主流云盘（OneDrive、Dropbox、Google Drive、阿里云盘、百度网盘，全面支持本地回环 OAuth 2.0 PKCE 登录与 `refresh_token` 静默续期）/ 局域网 SMB（`smb://`）/ SVN（`svn://`/`https://`）**；凭据由系统凭据库加密托管。
    - 远程路径全面打通 **大文件分块流式范围读取（Range Read）**、目录同步、三方合并、`.cdsnap` 快照、远程目录树交互浏览、扫描中途即时取消、双击直开文本/表格/图片/十六进制对比、远程新建目录/重命名/时间戳同步/递归复制与双端断点续传；鸿蒙 PC 端同步提供 WebDAV 与主流云盘原生网络桥接。
    - **全格式压缩包虚拟目录与原子批量编辑**：原生展开 `.zip` / `.jar` / `.war` / `.ear` / `.apk` / `.tar` / `.tar.gz` / `.tgz` / `.tar.xz` / `.tar.bz2` / `.tar.zst` / `.gz` / `.7z` / **`.rar`（只读展开与提取）** 与 **多层嵌套压缩包**，支持加密 ZIP/7z 口令解锁、压缩包比对模式切换（展开目录 / 单体二进制 / 办公正文），以及 **加密 ZIP 原地写回、单遍原子批量 ZIP 写入（含左右压缩包直拷）与 `.tar`/`.tar.gz`/`.7z` 批量原地编辑**（支持写/删/重命名/新建目录与 `.bak` 备份）。

## 工作台个性化、开发生态与企业级治理

- **个性化定制、模块化架构与 17 国语言**：支持 **自定义快捷键绑定**、**自定义差异配色板**、**保存自动 `.bak` 备份**、命名多标签工作区、浅色/深色/护眼绿/跟随系统主题、**17 种全球界面语言（含阿拉伯语 RTL 自适应）**、全键盘命令面板（`Ctrl+K`）与桌面/鸿蒙双端外部文件修改自动监听刷新；前端核心对比视图完成模块化重构，长文档与大目录切换更稳健流畅。
- **IDE / 版本控制集成、包管理器分发与外部配置迁移**：仓库内置完整的 **VS Code 独立扩展（`.vsix` 自动打包校验）** 与 **JetBrains IDE 插件工程（自动构建校验）**，并提供就绪的 **Winget / Homebrew Cask / Flatpak** 官方分发清单；偏好设置内置 TortoiseGit、TortoiseSVN、SVN、VS Code、JetBrains 与 Git 一键检测配置向导（修改前自动创建 `.cleardiff.bak` 备份并支持一键恢复）；支持外部对比工具会话与过滤规则一键导入迁移。
- **企业级离线授权、可视化策略配置、浮动许可池与合规审计**：支持 **Ed25519 离线商业证书（`.cdlic` / `CLEARDIFF1.`）**、**企业内网浮动许可池**（全局后台心跳自动续租、退出应用自动优雅释放席位）、签名吊销列表（CRL）、**企业离线策略（`policy.json`）可视化配置器**、防篡改 SHA-256 哈希链本地操作审计日志（`audit.jsonl`，支持在偏好设置中直接浏览审计明细表与一键校验），以及国内镜像签名一键更新（离线策略下可彻底静默零外联）。
- **跨平台覆盖与全球商业闭环**：支持 Windows x64/ARM64（NSIS / MSI / 便携版 / Winget）、macOS Apple Silicon/Intel（DMG + Mac App Store 沙盒版 / Homebrew Cask）、Linux amd64/arm64（`.deb` / `.rpm` / `.AppImage` / Flatpak + 统信 UOS / 银河麒麟 / 龙芯 LoongArch64 信创套件）、鸿蒙 PC 与平板（HarmonyOS 5 / API 15+，含原生系统 OCR、本地文件监听、WebDAV/云盘网络桥接、真实本地 Git 仓库读取、官方应用内购买桥接与 `.cdsnap`/`.cdlic`/`.reg` 文件关联）。

## 命令行与 CI 无头自动化 (CLI & Scripting)

### GUI 启动模式
```bash
# 自动识别会话类型（文本 / 文件夹 / 表格 / 十六进制 / 图片 / 注册表 / 三路合并）
ClearDiff <left> <right> [base] [output]

# 传入以 '-' 开头的文件名时使用 '--' 分隔
ClearDiff -- -old.txt new.txt
```

### 无头 CI / 脚本模式（不打开图形窗口）
```bash
# 1. 生成文本 / 目录 / 表格 / 十六进制 / 图片 / Git / 注册表差异报告
ClearDiff --report diff.html left.ts right.ts
ClearDiff --report changes.patch --rules ignore-case,ignore-ws,histogram left.txt right.txt
ClearDiff --report folder.html --kind folder --rules sha256 --include "*.ts" --exclude "node_modules" dirA dirB
ClearDiff --report table.csv   --kind table  --rules key=0,tolerance=0.01 q3.csv q4.csv
ClearDiff --report hex.html    --kind hex    firmware_v1.bin firmware_v2.bin
ClearDiff --report pic.html    --kind picture --rules tolerance=4,ignore-alpha before.png after.png
ClearDiff --report pr.patch    --kind git    /path/to/repo main..feature/v1.11
ClearDiff --report reg.html    --kind registry old.reg new.reg

# 2. 联动可下钻文件夹 HTML 报告、扩展属性（xattr/ADS）、列忽略与对齐覆写规则
ClearDiff --report report-dir/index.html --kind folder --linked-html --rules sha256,xattr dirA dirB
ClearDiff --report log.html --rules ignore-cols=1-24 app_a.log app_b.log
ClearDiff --report aligned.html --kind folder --align "*.gif=*.png" dirA dirB

# 3. 办公文档富格式、加密 PDF、离线 OCR、代码语义与程序/音频元数据对比
ClearDiff --report contract.html --kind document --rich-doc contract_v1.docx contract_v2.docx
ClearDiff --report pdf.html      --kind document --pdf-password "secret" --ocr spec_v1.pdf spec_v2.pdf
ClearDiff --semantic old.ts new.ts
ClearDiff --report ver.html   --kind version app_old.exe app_new.exe
ClearDiff --report audio.csv  --kind audio   track_a.flac track_b.flac

# 4. CI 结构化输出（JSON / JUnit / SARIF）、远程路径、批处理脚本、会话与快照
ClearDiff --format sarif --report diff.sarif expected/ actual/
ClearDiff --format junit --report diff.xml   --kind folder dirA/ dirB/
ClearDiff --script nightly.cdscript ./release_v1 ./release_v2
ClearDiff --session "生产配置巡检" --report report.html
ClearDiff --snapshot ./dist --output release_1.11.cdsnap
ClearDiff --list-mtp

# 5. 无头文件夹同步（支持 remote://）、三路合并（含 JSON/YAML/XML/TOML 语义合并）与批量打补丁
ClearDiff --sync update-lr --dry-run --rules sha256 src/ dst/
ClearDiff --merge ours.ts base.ts theirs.ts --output merged.ts --conflict-policy fail
ClearDiff --merge ours.json base.json theirs.json --semantic-merge --output merged.json
ClearDiff --apply-patch fix.patch target.txt --output target.patched.txt
ClearDiff --apply-patch feature.patch ./project-root --format json

# 6. CI 门禁与商业授权离线巡检（退出码：0=一致，1=存在差异，2=参数或执行错误）
ClearDiff --quiet --exit-code expected.json actual.json
ClearDiff --license-status
ClearDiff --activate-license /path/to/license.cdlic
```

常用 `--rules` 规则项（逗号分隔）：
- 文本：`ignore-case`、`ignore-ws`、`ignore-ws-change`、`ignore-leading-ws`、`ignore-trailing-ws`、`ignore-blank-lines`、`ignore-comments`、`ignore-numbers`、`strict-eol`、`patience`、`histogram`、`ignore-cols=<start>-<end>`、`unimportant=<regex>`
- 目录：`timestamp`、`binary`、`crc32`、`sha256`、`rules`、`xattr`
- 表格 / 图片：`key=<col>[+<col>]`、`tolerance=<num>`、`ignore-alpha`

## 文件大小与性能边界 (File Size & Performance Limits)

为避免超大文件导致内存溢出或界面卡顿，各比对引擎设有明确且可预期的安全边界：

| 模块 / 场景 | 安全上限 / 策略 | 超限行为与建议 |
| :--- | :--- | :--- |
| **文本比较 / 三路合并** | 单文件默认 `64 MB`（桌面端偏好设置或企业策略 `policy.json` 可调 `16–512 MB`）；超出阈值自动切换 **GB 级稀疏锚点流式分段模式** | 支持跨窗口流式搜索、编辑与补丁导出；二进制文件建议使用十六进制比较 |
| **表格与数据库比较 (CSV/TSV/定宽/JSON/JSONL/SQLite/Markdown/Excel/ODS/HTML)** | 单文件 `128 MB`，单表最多 `500,000` 行；行列双虚拟化渲染 | 支持原生 SQLite 3 多表比对、数值列汇总与三路表格合并；超大数据集建议先拆分或筛选关键工作表 |
| **十六进制比较** | 无硬性体积上限（256 KB 分块流式扫描 + 分页渲染） | 适合任意大小的固件、镜像与二进制文件 |
| **压缩包虚拟目录** | 支持 `.zip`/`.tar.*`/`.gz`/`.7z`/`.rar` 及多层嵌套，内置防压缩炸弹（路径穿越与解压上限）保护 | 超大压缩包建议解压至本地目录后进行文件夹对比 |
| **注册表实时对比** | Windows 实时配置单元遍历深度上限 `8` 层、最多 `5,000` 键 / `25,000` 值 | 建议精确定位目标子键，或先导出 `.reg` 文件后对比 |
| **鸿蒙 PC / 平板端** | 单文件常规读写上限 `64 MB`（大文件自动分块流式传输） | 超大二进制镜像建议在桌面端使用十六进制对比 |

## 便携模式与数据目录 (Portable Mode & Data Directory)

- **Windows 绿色便携版**：运行文件名包含 `portable` 的可执行文件（如 `ClearDiff-1.11.0-windows-x64-portable.exe`），或在 `ClearDiff.exe` 同目录放置空的 `.cleardiff-portable` 标记文件，所有会话、设置与日志将自动存储在同目录 `cleardiff-workspace/` 中，不写入 `%APPDATA%`。
- **macOS 标准数据目录**：默认固定存放在 `~/Library/Application Support/cn.fwpt.cleardiff`，移动 `.app` 位置不会丢失任何设置或会话；如需强制便携，可在 `.app` 同级目录放置 `.cleardiff-portable` 标记文件。
- **Linux 标准数据目录**：遵循 XDG 规范（`$XDG_DATA_HOME/cn.fwpt.cleardiff` 或 `~/.local/share/cn.fwpt.cleardiff`），同样支持同目录 `.cleardiff-portable` 标记文件。

## 更新日志与版本管理

- 完整历史版本更新记录（`v1.0.0` – `v1.11.0`）统一维护在 [**CHANGELOG.md**](./CHANGELOG.md) 中，国内官网实时同步页见 [https://fwpt.cn/cleardiff-changelog.html](https://fwpt.cn/cleardiff-changelog.html)。
- 版本号一致性校验与同步脚本：
  ```bash
  python scripts/bump_version.py --check    # 校验全端清单版本号完全一致
  python scripts/bump_version.py 1.11.0     # 一键同步版本号与构建编号
  ```
- **官方全平台发行产物**（托管于 `https://fwpt.cn/downloads/cleardiff/`，附 `SHA256SUMS.txt` 与签名更新清单 `latest.json`）：
  - **Windows x64 & ARM64**：17 国语言 NSIS 安装包 (`.exe`)、企业静默 MSI 包 (`.msi`)、免安装单文件绿色便携版 (`.exe`) 及 Winget 1.6 清单（`packaging/winget/`）
  - **macOS**：Apple Silicon (`arm64.dmg`)、Intel (`x64.dmg`)、Mac App Store 通用沙盒包及 Homebrew Cask 清单（`packaging/homebrew/cleardiff.rb`）
  - **Linux**：x86_64 & ARM64 (`.deb` / `.rpm` / `.AppImage`)、Flatpak 清单（`packaging/flatpak/`），国产信创（统信 UOS 20 / 银河麒麟 V10 / 龙芯 LoongArch64）构建说明见 [docs/XINCHUANG_PACKAGING.md](./docs/XINCHUANG_PACKAGING.md)
  - **鸿蒙 PC 与平板 (HarmonyOS 5 / API 15+)**：预构建工程包 (`harmonyos-pc-project.zip`)，配合仓库内置 `scripts/build_cleardiff_harmony_app.py` 一键签名构建

---

## 📄 开源协议、商业授权与贡献者协议 / License & CLA

> Required Notice: Copyright (c) 2026 fwpt.cn (https://fwpt.cn/cleardiff.html)

本项目采用 **「源码可见 · 禁止商用 + 商业授权 / 收益分成」** 双协议模式：

- **非商业使用**：源码基于 [PolyForm Noncommercial License 1.0.0](./LICENSE) 开放，允许个人学习、研究与非商业自用，**严禁任何未经授权的商业使用、商用分发、SaaS 托管或广告/内购/订阅变现**（`v1.0.16` 及之前历史版本永久保留发布时的 MIT 许可）。
- **商业授权与在线购置**：个人商业 Pro **¥29/年**（累计满 3 年自动升级永久）或 **¥79 永久买断**，团队商业版 **¥199/席位（含无头 CLI）**，企业站点、浮动许可池与信创定制按需报价。支持官网 [https://fwpt.cn/cleardiff.html#pricing](https://fwpt.cn/cleardiff.html#pricing) 微信/支付宝及国际收银台自助下单自动签发 Ed25519 离线 `.cdlic` 证书，详见 [COMMERCIAL-LICENSE.md](./COMMERCIAL-LICENSE.md) 与 [EULA.md](./EULA.md)（版权方：**fwpt.cn**，邮箱：`admin@fwpt.cn`）。
- **贡献者协议**：提交代码贡献前请先查阅 [CLA.md](./CLA.md)。
- **第三方开源组件声明**：详见 [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md)。
