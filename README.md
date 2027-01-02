# 明镜比对 ClearDiff (v1.13.0) — 跨平台商业级文件与目录对比合并工作台

**ClearDiff（明镜比对）** 是一款由 **fwpt.cn** 独立研发的跨平台纯本地离线专业文件与目录对比合并工作台，全面覆盖 **Windows (x64 & ARM64)**、**macOS (Apple Silicon & Intel，含 Mac App Store 沙盒版)**、**Linux (x64 & ARM64，含统信 UOS / 银河麒麟 / 龙芯信创适配)** 与 **鸿蒙 PC 及平板 (HarmonyOS 5 / API 15+)** 四大平台，内置 **12 大核心比对与合并模块**、**17 种全球语言（含阿拉伯语 RTL）**、完整无头命令行自动化、企业可视化离线策略配置器、浮动许可池、防篡改审计日志与离线 Ed25519 商业证书体系。

> 产品官网与国内镜像下载：https://fwpt.cn/cleardiff.html ｜ 自建帮助文档站：https://fwpt.cn/cleardiff-docs.html ｜ 更新日志：[CHANGELOG.md](./CHANGELOG.md) ｜ 企业部署指南：[docs/ENTERPRISE_DEPLOYMENT.md](./docs/ENTERPRISE_DEPLOYMENT.md) ｜ 信创打包指南：[docs/XINCHUANG_PACKAGING.md](./docs/XINCHUANG_PACKAGING.md) ｜ IDE 集成：[docs/IDE_INTEGRATION.md](./docs/IDE_INTEGRATION.md) ｜ 最终用户许可协议：[EULA.md](./EULA.md) ｜ 第三方开源声明：[THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md)

## 12 大核心比对与合并模块一览

1. **文件夹比较 (Folder Compare)**
   - 多核并行递归扫描与对比，支持 **时间戳+大小 / 二进制逐字节 / CRC32 / SHA-256 / 文本与文档规则** 5 种对比标准，支持 **夏令时（DST）±1 小时偏差忽略**、**自定义时区偏移（-24 至 +24 小时）**、**Windows 文件属性（只读 R / 隐藏 H / 系统 S / 归档 A）**、**POSIX 可执行权限位**、**符号链接目标** 以及 **文件扩展属性（xattr）与 Windows NTFS 备用数据流（ADS）** 差异识别。
   - **空间分布、重复文件分析、校验清单与目录骨架复制**：内置 **空间分布与重复文件分析（Folder Insights）**，基于 SHA-256 自动查找重复文件内容、按可回收空间排序并支持定位或安全清理，同步提供按扩展名空间分布、最大目录排行与最大文件榜单；新增 **目录校验清单生成与核验（Checksum Manifest，SHA-256 / MD5 / CRC32）**；支持 **仅复制空目录骨架（Copy Folder Structure Only）**（左右双向一键复制目录层级而不复制文件）。
   - **高级文件名对齐、`.gitignore` 过滤、批量视觉回归画廊与摘要导出**：新增 **递归遵循 `.gitignore` 规则** 自动排除忽略路径、**批量视觉回归缩略图画廊（Image Regression Gallery）**（并行生成像素差异缩略图与平均 SSIM 并导出独立 HTML 画廊报告）及 **一键复制 Markdown / JSON 对比摘要**；支持 **文件名对齐覆写规则（Alignment Overrides）**（如 `*.gif` → `*.png`、`v1_*` → `v2_*`）、右键 **手动配对对齐（Align With...）**、默认开启 **Unicode NFC/NFD 文件名规范化**、**忽略目录结构（Ignore Folder Structure）**、**文件内容关键词包含/排除过滤**、跨目录文件移动、按相对路径复制与批量重命名；内置 **可视化批处理脚本编辑器与运行器**（内置四大常用模板，支持 `%1`/`%2` 参数与 Dry-Run 演练模式）。
   - **目录快照（`.cdsnap`）与联动下钻 HTML 报告包**：支持生成便携 `.cdsnap` 目录快照进行离线漂移比对；支持导出 **联动可下钻 HTML 报告包**（主目录汇总页自带跳转链接，点击任意差异文件即可打开同包内独立并排差异详情页），同步支持 CSV 与整目录多文件 `.patch` 导出。

2. **文件夹同步与三方文件夹合并 (Folder Sync & 3-Way Folder Merge)**
   - **有状态双向同步、零丢失冲突双副本、实时监控/定时同步与带宽控制**：内置 5 种同步预设（更新右侧、更新左侧、镜像到右侧、镜像到左侧、双向智能更新），支持 **零数据丢失冲突处理策略**（保留较新 / 保留较大 / **双方重命名保留副本 Rename Both**）、**有状态双向同步数据库**（持久化追踪同步基线并准确传播单侧删除）、**实时目录监控自动同步**（防抖触发与事件日志）、**定时自动同步**（1/5/15/30 分钟）、**传输限速（MB/s）与最大并发复制数调节**、**Windows RHSA 属性保留**，叠加安全预演（Dry-Run）、**复制后 SHA-256 哈希完整性复验**、**独立 HTML 同步报告**、自动时间戳备份目录、POSIX 权限同步与回收站保护，支持本地、远程与 **双端远程断点续传直连同步**。
   - **三方文件夹合并**：左 (Left) / 基准 (Base) / 右 (Right) 三方并行扫描与合并计划，自动合入无冲突修改，高亮冲突项并支持逐项覆写动作或双击直连三路文本合并；内置 **便携设备 / MTP** 一键发现与快速挂载。

3. **文本比较、编辑、双路/三路词级合并、行内批注、Markdown 预览与红线报告 (Text Compare, Merge, Comments & Redline)**
   - **高性能大文本引擎与多语法高亮**：支持 **Myers / Patience / Histogram** 三大差异算法、100k+ 行虚拟滚动、扩充 **12 种新编程语言与配置语法高亮**，以及 **GB 级超大文本稀疏锚点流式分段对比**（支持跨窗口流式搜索、**流式批量查找替换**、窗口直接编辑落盘、全量补丁导出与 **大文件三路分窗合并**）。
   - **语法元素重要性与精细忽略规则**：支持 **语法元素重要性规则**（独立忽略单行与 **多行字符串字面量**、编程语言与 SQL 关键字、变量与标识符重命名及一键 **「代码结构优先」** 预设），叠加 **忽略固定字符列范围**、**忽略单行/多行定界块**、**等价替换规则**、**单行会话手动忽略**、**右键手动行对齐（Align With...）** 与快捷噪声忽略预设。
   - **行内评审批注、同文件范围/剪贴板对比、行级复制与红线报告**：新增 **行内评审批注抽屉**（按文件对持久化保存，导出 HTML 与原生 Word `.docx` 修订时自动嵌入）、**同文件两段行号范围自对比**、**选中行/差异块与剪贴板即时对比**；支持 **`Alt+点击` 差异块仅复制单行** 与 **「复制当前行 / 复制选中行」**、**按行去重**、**安全 Markdown 并排渲染差异预览**，以及 **合同/文档级红线修订 HTML 报告** 与 **原生 Word（`.docx`）修订追踪红线文档导出**。
   - **底部「行详情（Line Details）」字符+十六进制检视器**：针对当前焦点行提供双排逐字符对齐与 **UTF-8 十六进制字节对齐视图**，自动检测并标示零宽字符（ZWSP/ZWNJ/ZWJ/BOM）、不间断空格（NBSP）、制表符/换行符差异及形近异形字（Homoglyphs）。
   - **专业编辑、跨格式配置对比、正则捕获组预览与三路合并聚焦降噪**：新增 **跨格式结构化配置语义对比（JSON / YAML / TOML / INI 键路径差异表与规范化源码视图）** 与 **正则捕获组（`$1`/`$2`、`$&`、`$$`）替换预览面板**；支持移动块检测、SVG 曲线差异连接带、同步代码折叠、行书签、宏录制、`Ctrl+D` 多光标替换、自动 `.bak` 备份、结构化规范化排序与多编码无损读写；支持 **双路文本合并**、增强版 **三路文本合并（含「仅看冲突块」聚焦过滤、正则自动消解规则、行内词级自动合并与三栏平滑贝塞尔曲线连线）** 及 **JSON / YAML / XML / TOML 树结构三路语义自动合并**（键乱序零冲突）。

4. **代码语义结构大纲对比 (Code Semantic Structure Outline)**
   - 跨位置解析函数、类、方法与规则块级语义大纲，精准区分代码块移动、重命名、逻辑修改与纯注释/格式变更；支持一键隐藏纯格式噪声并点击大纲直达对应代码行。

5. **独立补丁可视化审阅与工程目录批量应用 (Standalone Patch Viewer & Directory Batch Apply)**
   - **免源文件独立 `.patch`/`.diff` 审阅**：无需本地原文件即可直接将 Unified Diff / Git 补丁渲染为按文件分组的左右并排差异视图（展示新增/修改/删除/重命名状态与行内高亮）。
   - **单文件与工程目录级批量应用**：支持模糊上下文（Fuzz）、偏移动态对齐、忽略空白与反向补丁（Reverse），支持对整个项目目录执行多文件原子批量应用（涵盖新建/修改/删除/重命名），任一文件冲突自动原子回滚并逐块展示拒绝原因。

6. **表格、在线 PostgreSQL/MySQL 数据库、Apache Parquet、SQLite DDL 与三路表格合并 (Table / Live DB / Parquet / 3-Way Table Merge)**
   - 原生支持 **CSV / TSV / 定宽文本（Fixed-Width）/ Apache Parquet（`.parquet`）/ JSON / JSONL（NDJSON）/ SQLite 3 数据库文件（`.db`/`.sqlite`/`.sqlite3`）/ SQL `INSERT` 转储文件（`.sql`）/ Markdown 表格 / HTML 网页多表格 / Excel（`.xlsx`/`.xlsm`/`.xls`/`.xlsb`）/ OpenDocument（`.ods`）**，行列双虚拟化流畅处理 500,000 行大表。
   - **在线 PostgreSQL / MySQL 数据库直连、SQLite DDL 迁移与高阶分析**：新增 **在线 PostgreSQL 与 MySQL 数据库直连对比工作台**（密码仅驻留内存，支持 **库结构 Schema / DDL 深度对比**、**双向迁移 SQL 生成与导出** 以及 **实时表数据对比直入完整表格网格**）、**SQLite Schema DDL 对比与双向迁移 SQL 生成**、**表达式筛选**（`$1`/`$2` 列号或列名与逻辑/比较运算符）、**分组枢纽汇总（Group-By Pivot）**、**日期与货币/千分位标准化比对**、**多列优先级排序**、**数值列统计汇总条** 以及 **三路表格合并（基准 / 左侧 / 右侧）**（自动合入无冲突修改，冲突格支持 `F7`/`Shift+F7` 跳转、择优或原地编辑并多格式导出）。
   - **多格式原地编辑、公式写回与合并单元格坐标平移**：支持 **CSV / TSV / Excel（`.xlsx`/`.xlsm` 保留样式与图表，支持 `=...` 公式写回及插删行列合并单元格平移）/ `.ods` / JSON / JSONL / Markdown 表格** 原地编辑写回，支持 `.xls`/`.xlsb` 另存为 `.xlsx` 与公式安全 CSV / HTML 报告导出。

7. **十六进制三路合并、偏移对齐、通配符/正则查找、高级检视、代码导出与反汇编 (Hex 3-Way Merge, Offset Shift, Extended Inspector & Analysis)**
   - 256 KB 分块流式扫描无硬性体积上限，新增 **左右独立手动字节偏移锚点（`+N` / `+M`）**（精准对齐错位固件或协议包头）、**通配符 Hex（`??`）与 ASCII 正则查找**、**三路二进制对比与自动合并**（自动合入非冲突字节、冲突策略切换、逐字节覆写与合并导出）、**IPS / BPS 标准二进制补丁工作台**（`.bps` 任意体积 + 三重 CRC32 校验导出/应用）及按文件对持久化的 **偏移书签（`Ctrl+B`）**，同时支持 8/16/32 字节每行、滑动窗口重同步、「仅显示差异行」折叠、右侧多编码文本列与单遍流式校验条。
   - **二进制深度分析抽屉（Binary Analysis）与 5 格式代码片段导出**：覆盖整文件与选区 **CRC32 / MD5 / SHA-1 / SHA-256 哈希核验**、**分块香农信息熵分布柱状图**、**可读字符串差异筛选**、**扩展高级数据检视器（`f16` 半精度浮点、`FILETIME`、`GUID`、`RGB565` 颜色、`IPv4`/`IPv6`、`LEB128` 与 `b7..b0` 8-Bit 实时位翻转开关）**、**5 种格式代码片段导出（C 数组 / 字节切片 (u8) / Python 字节串 / Base64 / 十六进制转储）**、**自定义 JSON 结构模板编辑器** 以及 **多架构字节窗口反汇编视图（x86_64 / ARM64 / WASM）**。
   - 支持 **Hex / ASCII 查找与替换**、字节插入/删除、完整撤销重做栈、`1/2/4/8 B` 字节分组、常量字节填充、**64 位实时多类型数据检视器**、**14 种内置二进制格式结构模板树** 以及 **可执行文件版本** 与 **音频标签元数据** 并排对比器。

8. **图片像素、色盲无障碍模拟、视频逐帧对比与双侧音频波形对比 (Picture, Video Frame-by-Frame, Color-Blindness & Audio Waveform)**
   - 原生支持 **PNG / JPEG / WebP / GIF / BMP / ICO / TIFF / SVG / Photoshop `.psd`（多图层透明混合合成）/ HEIC / HEIF / AVIF**，支持 EXIF 方向自动转正、**ICC 色彩配置文件与通道位深度检测显示**、**色盲无障碍视觉模拟滤镜（红色盲 Protanopia / 绿色盲 Deuteranopia / 蓝色盲 Tritanopia / 全色盲 Achromatopsia）** 及多帧逐帧切换。
   - **双路视频逐帧像素对比**：新增 **MP4 / WebM / MOV / MKV / M4V / OGV 双路视频同步播放与逐帧像素差异对比**，支持同步时间轴、逐帧（±1/30s）与 ±1s 步进、倍速播放、当前帧像素差异叠加图、差异帧 PNG 导出以及分辨率/宽高比/时长/估算帧数元数据对比。
   - **ROI 局部对比、像素测距标尺、三路图像合成与客观指标**：新增 **矩形 ROI 局部裁剪对比**（支持画布框选与左右独立 ROI）、**像素测距标尺**（测量 ΔX / ΔY / 欧氏距离 / 角度）、**三路图片同步对比与三路合成 PNG 导出**（默认底图 + 区域覆盖规则）、**SSIM / PSNR 画质指标** 与自包含 HTML 图片对比报告。
   - **双侧音频波形与响度对比**：新增 **WAV / AIFF / MP3 / FLAC / M4A / OGG / AAC / OPUS 音频波形与响度可视化对比**，呈现双侧峰值/RMS 波形包络、相关性系数并高亮定位差异时间区间。
   - 提供容差像素差异图、并排同步缩放（2%–1600%）、放大镜（Loupe）、卷帘、透明叠加、闪烁对比（Blink）、X/Y 自动对齐、色彩通道分离、旋转翻转、RGB 直方图、600%+ 像素网格、忽略替换色对与 RGBA/`#HEX` 取色器。

9. **办公文档富格式（含 OFD/EPUB）、LibreOffice 高保真排版对比、文档结构元数据与 Word 原生修订 (Office, LibreOffice Visual Diff, Doc Structure & OCR)**
   - 直接打开 **`.docx` / `.docm` / `.doc` / `.odt` / `.rtf` / `.pptx` / `.ppt` / `.odp` / `.pdf` / `.ofd` / `.epub`** 提取正文与对比（同步提取 DOCX 页眉/页脚/批注与 PPTX 演讲者备注，支持加密 PDF 口令解密与超时防卡死保护）；支持 **导出原生 Word（`.docx`）修订追踪红线文档（内置样式化修订封面汇总表、层级标题保留与嵌入审阅批注）**、**文档结构与元数据对比（词数/字符数/页数/段落/表格/图片/批注指标差值、标题大纲差异、超链接变更与内嵌媒体哈希变化）** 与「样式与媒体」富格式比对。
   - 内置 **PDF 与办公文档（Office / OFD / EPUB / ODT / RTF）逐页视觉渲染对比**（自动检测本机 **LibreOffice** 升级高保真 PDF 排版渲染，未安装时平滑回退内置离线版式卡片），配备纯离线页面光栅化渲染兜底与 **纯本地离线 OCR**（桌面端与鸿蒙 PC 原生识别双覆盖，零云端上传）。
   - **外部文件格式转换管线**：内置 Jupyter 笔记本（`.ipynb`）提取转换器，并提供 `.plist`、`.class`、`.db` 与 `.pb` 等安全命令行转换预设，支持按扩展名自定义扩展。

10. **内置 Git 进阶工作台、交互式提交拓扑图与 SVN 工作台 (Git Advanced Workbench, Topology Graph & SVN)**
    - 原生对比本地/远程分支、标签、储藏（Stash）、单次提交、三点合并基（`A...B`）、暂存区与工作区；内置 **交互式多泳道提交拓扑图**（支持搜索筛选与 **`Shift+单击` 任意两点对比**）及 **无外部依赖 Git 仓库包解析引擎（完整支持 Packfile `.idx`/`.pack` 与 `OFS_DELTA`/`REF_DELTA` 增量还原）**。
    - **Git 进阶工作台与 SVN 版本工作台**：集成 **二分排错（Git Bisect）可视化步进器**（指定 Bad/Good 引用、Good/Bad/Skip 判定与自动定位 Culprit 提交）、**标签全生命周期管理**（创建附注/轻量标签、搜索筛选、推送远程与安全删除）、**邮件补丁序列工作台（`format-patch` 按范围导出与 `git am` 应用/中止）**、**Amend 提交修正（含 `--no-edit`）**、**交互式变基计划编排与冲突继续/中止**、**Reflog 引用操作日志与 HEAD 对比**、**关联 Worktrees 多工作树切换**、**在线 Pull / Merge Request 差异链接拉取审阅**，以及独立 **SVN 工作台（Log / Diff / Blame）**；同时完整覆盖分支管理、远端 Fetch/Pull/Push、合并/拣选、单块 Hunk 暂存、Stash、LFS、子模块、Blame 与全局 `git difftool / mergetool` 一键配置。

11. **Windows 注册表 `.reg` 与实时注册表对比 (Windows Registry Compare)**
    - 跨平台原生解析与序列化 `.reg` 文件（UTF-16LE BOM、UTF-8、REGEDIT4、折行续行、键/值删除标记及 `REG_SZ` / `REG_EXPAND_SZ` / `REG_DWORD` / `REG_QWORD` / `REG_MULTI_SZ` / `REG_BINARY` 全部类型），支持在四大平台上直接对比、编辑与保存 `.reg` 文件（可选 `.bak` 备份）。
    - Windows 端额外支持对比 **实时注册表配置单元（`reg://HKCU\...` / `HKLM\...` 等）**，内置深度与条目数安全上限，支持对 `HKCU` 用户分支执行受控写回（自动拦截系统高危根路径删除）。

12. **12 协议远程对比、S3 分片流式上传与全格式压缩包原子编辑 (12-Protocol Remote & Archive Compare)**
    - **12 种远程协议全覆盖**：原生支持 **SFTP（多跳 ProxyJump 跳板机隧道、系统 `ssh-agent` 免密签名认证、TOFU 主机指纹与 SSH 配置/`known_hosts` 导入）/ FTP / FTPS / WebDAV / S3（AWS 配置导入与大文件分片流式上传 Multipart Upload）/ 5 大主流云盘（OneDrive、Dropbox、Google Drive、阿里云盘、百度网盘，支持 OAuth 2.0 PKCE 登录与 `refresh_token` 静默续期）/ 局域网 SMB（`smb://`）/ SVN（`svn://`/`https://`）**；凭据由系统凭据库加密托管。
    - 远程路径全面打通 **大文件分块流式范围读取（Range Read）**、目录同步、三方合并、`.cdsnap` 快照、远程目录树交互浏览、扫描中途即时取消、双击直开文本/表格/图片/十六进制对比、远程新建目录/重命名/时间戳同步/递归复制与双端断点续传；鸿蒙 PC 端同步提供 WebDAV 与主流云盘原生网络桥接。
    - **全格式压缩包虚拟目录与原子批量编辑**：原生展开 `.zip` / `.jar` / `.war` / `.ear` / `.apk` / `.tar` / `.tar.gz` / `.tgz` / `.tar.xz` / `.tar.bz2` / `.tar.zst` / `.gz` / `.7z` / `.rar`（只读展开与提取）与 **多层嵌套压缩包**，支持加密 ZIP/7z 口令解锁、压缩包比对模式切换（展开目录 / 单体二进制 / 办公正文），以及 **单文件 `.gz` 原子回写、加密 ZIP 原地写回、单遍原子批量 ZIP 写入（含左右压缩包直拷）与 `.tar`/`.tar.gz`/`.tar.xz`/`.7z` 批量原子原地编辑**（支持写/删/重命名/新建目录与 `.bak` 备份）。

## 工作台个性化、多窗口分屏、开发生态与企业级治理

- **双会话分屏、对比两个已打开标签、独立窗口分离、个性化定制与 17 国语言**：新增 **「对比两个已打开标签（Compare Two Open Tabs）」** 快捷交叉对比弹窗与全面扩充的 **`Ctrl+K` 全键盘命令面板**；支持 **双会话分屏对照工作台**（主窗格 A / 副窗格 B 自由拖动比例、双击复位 50/50 与互换）与 **标签页分离为独立窗口（Tear-Off Window）**；支持 **自定义快捷键绑定**、**自定义差异配色板**、**保存自动 `.bak` 备份**、命名多标签工作区、浅色/深色/护眼绿/跟随系统主题、**17 种全球界面语言（3,761 条本地化词条，含阿拉伯语 RTL 自适应）** 与桌面/鸿蒙双端外部文件修改自动监听刷新。
- **IDE / 版本控制集成、Windows 11 右键菜单与包管理器分发**：新增 **Windows 11 现代一级右键菜单包导出**（自动生成清单与注册/卸载脚本）；仓库内置 **VS Code 独立扩展（`.vsix`）** 与 **主流多语言 IDE 外部对比/三路合并插件工程**，并提供就绪的 **Winget / Homebrew Cask / Flatpak** 官方分发清单；偏好设置内置 TortoiseGit、TortoiseSVN、SVN、VS Code、主流 IDE 三路合并与 Git 一键检测配置向导（修改前自动创建 `.cleardiff.bak` 备份并支持一键恢复）；支持外部对比工具会话与过滤规则一键导入迁移。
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
ClearDiff --report pr.patch    --kind git    /path/to/repo main..feature/v1.13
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
ClearDiff --snapshot ./dist --output release_1.13.cdsnap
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
| **文本比较 / 三路合并** | 单文件默认 `64 MB`（桌面端偏好设置或企业策略 `policy.json` 可调 `16–512 MB`）；超出阈值自动切换 **GB 级稀疏锚点流式分段模式** | 支持跨窗口流式搜索、流式批量替换、编辑、补丁导出与大文件三路分窗合并；二进制文件建议使用十六进制比较 |
| **表格与数据库比较 (CSV/TSV/定宽/Parquet/JSON/JSONL/SQLite/PostgreSQL/MySQL/SQL/Markdown/Excel/ODS/HTML)** | 单文件 `128 MB`，单表最多 `500,000` 行；行列双虚拟化渲染 | 支持在线 PostgreSQL / MySQL 库结构与表数据直连对比、原生 Apache Parquet、SQLite 3 多表与 DDL 迁移 SQL 对比、表达式筛选、分组汇总与三路表格合并 |
| **十六进制比较** | 无硬性体积上限（256 KB 分块流式扫描 + 分页渲染） | 适合任意大小的固件、镜像与二进制文件 |
| **压缩包虚拟目录** | 支持 `.zip`/`.tar.*`/`.gz`/`.7z`/`.rar` 及多层嵌套，内置防压缩炸弹（路径穿越与解压上限）保护 | 超大压缩包建议解压至本地目录后进行文件夹对比 |
| **注册表实时对比** | Windows 实时配置单元遍历深度上限 `8` 层、最多 `5,000` 键 / `25,000` 值 | 建议精确定位目标子键，或先导出 `.reg` 文件后对比 |
| **鸿蒙 PC / 平板端** | 单文件常规读写上限 `64 MB`（大文件自动分块流式传输） | 超大二进制镜像建议在桌面端使用十六进制对比 |

## 便携模式与数据目录 (Portable Mode & Data Directory)

- **Windows 绿色便携版**：运行文件名包含 `portable` 的可执行文件（如 `ClearDiff-1.13.0-windows-x64-portable.exe`），或在 `ClearDiff.exe` 同目录放置空的 `.cleardiff-portable` 标记文件，所有会话、设置与日志将自动存储在同目录 `cleardiff-workspace/` 中，不写入 `%APPDATA%`。
- **macOS 标准数据目录**：默认固定存放在 `~/Library/Application Support/cn.fwpt.cleardiff`，移动 `.app` 位置不会丢失任何设置或会话；如需强制便携，可在 `.app` 同级目录放置 `.cleardiff-portable` 标记文件。
- **Linux 标准数据目录**：遵循 XDG 规范（`$XDG_DATA_HOME/cn.fwpt.cleardiff` 或 `~/.local/share/cn.fwpt.cleardiff`），同样支持同目录 `.cleardiff-portable` 标记文件。

## 更新日志与版本管理

- 完整历史版本更新记录（`v1.0.0` – `v1.13.0`）统一维护在 [**CHANGELOG.md**](./CHANGELOG.md) 中，国内官网实时同步页见 [https://fwpt.cn/cleardiff-changelog.html](https://fwpt.cn/cleardiff-changelog.html)。
- 版本号一致性校验与同步脚本：
  ```bash
  python scripts/bump_version.py --check    # 校验全端清单版本号完全一致
  python scripts/bump_version.py 1.13.0     # 一键同步版本号与构建编号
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
