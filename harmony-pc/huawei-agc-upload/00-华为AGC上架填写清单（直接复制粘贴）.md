# 明镜比对 ClearDiff（v1.2.0）华为 AGC 鸿蒙电脑上架填写清单

> 本文件夹已按 **华为 AppGallery Connect（AGC）鸿蒙电脑（HarmonyOS PC / 2in1）** 最新上架规范，将**中英双语填写文案、网址、合规说明与精修图标/海报截图**一站式整理完毕。
>
> - **可视化预览与一键复制**：双击同目录下的 **`05-素材预览画廊（双击浏览器打开总览全部图片）.html`**，可在浏览器直观预览全部图标、5 张精美海报与纯原图，并一键复制下方每个表单字段（含中/英双语）。
> - **当前发布版本**：`v1.2.0`（`versionCode: 10200`）
> - **支持设备与系统**：鸿蒙电脑 `PC/2in1`（兼容 `HarmonyOS 5.0.3 (API 15)` 及以上）

---

## 📁 本文件夹上传素材速查表

| 文件夹 / 文件 | 用途与 AGC 上传栏位 | 规格与自检结果 |
|---|---|---|
| `01-应用图标（上传AGC商店主图标）\` | **应用图标**（AGC 应用信息页） | 首选 **`01-AGC商店主图标_216x216.png`**（`216×216` 纯 RGB 无透明、直角无预裁圆角，≤ 500 KB）；同时备有 `512×512` 与 `1024×1024` 高清版，以及已内置于安装包的分层图标参考 |
| `02-PC应用截图-精美海报版_1920x1080（推荐直接上传）\` | **PC / 2in1 应用截图（推荐首选）** | 5 张 `1920×1080`（16:9）精美海报级真机展示图，纯 RGB PNG，单张远低于 5 MB 上限，按编号 `01` → `05` 顺序上传即可 |
| `03-PC应用截图-标准尺寸版_1280x720（兼容严检尺寸）\` | **PC / 2in1 应用截图（严检备选）** | 与上方完全相同的 5 张精美海报，精准缩放到华为标准 `1280×720`（16:9）RGB PNG；若控制台某栏位限制必须为 `1280×720`，直接传这一组 |
| `04-纯真实界面原图_1920x1080（无外框纯截图备用）\` | **纯软件界面原图（备用）** | 5 张无宣传文字与背景框的 `1920×1080` 纯净真机运行截图（RGB PNG），按需备用 |
| `05-素材预览画廊（双击浏览器打开总览全部图片）.html` | **离线总览 + 一键复制工具** | 双击用浏览器打开即可查看所有图片并点击「复制」快速填入 AGC 后台 |

---

## 一、AGC「新建应用」基础信息（直接复制）

| AGC 表单字段 | 直接复制填写内容 | 核对要点 |
|---|---|---|
| **应用平台 / 类型** | `HarmonyOS应用` | 纯血鸿蒙应用（非 Android APK） |
| **支持设备** | `PC/2in1` | 与工程 `deviceTypes: ["2in1"]` 严格一致 |
| **应用名称（简体中文）** | `明镜比对 ClearDiff` | 与包内应用名称一致 |
| **英文名称（如需）** | `ClearDiff` | 国际/英文名称 |
| **应用包名（Bundle Name）** | `cn.fwpt.cleardiff` | 与证书、Profile 及工信部备案包名完全一致 |
| **应用分类** | `应用` → 一级：`实用工具` → 二级：`效率` | 若列表含「开发工具」亦可优先选择 |
| **默认语言** | `简体中文` | 应用内置简体中文 / English 双语切换 |
| **发布 Profile 名称** | `cleardiff_release`（类型：发布） | **不要勾选任何受限 ACL 权限**（零网络/零敏感权限） |

---

## 二、AGC「应用信息」中文文案与网址（直接复制）

### 1. 网址与运营主体信息

| AGC 表单字段 | 直接复制填写内容 |
|---|---|
| **官方网站** | `https://fwpt.cn/cleardiff.html` |
| **隐私政策网址** | `https://fwpt.cn/cleardiff-privacy.html` |
| **用户协议 / 服务条款网址** | `https://fwpt.cn/cleardiff-terms.html` |
| **客服 / 技术支持邮箱** | `admin@fwpt.cn` |
| **应用内公示品牌与备案** | `FWPT.CN（陕ICP备2026025219号-1）` |
| **开发者主体核对提示** | 提审前请确保华为开发者账号认证主体、`https://fwpt.cn/cleardiff-privacy.html` 页面运营主体与应用内说明保持一致；纯本地单机离线无网络权限应用按 AGC 提示选择单机免备案声明或填写已获批的鸿蒙 APP 备案号 |

### 2. 一句话简介（按 AGC 字符上限二选一）

**标准版（60 字，推荐用于 80 字以内栏位）：**
```text
纯本地离线专业文件、代码与目录对比合并工作台，覆盖文件夹、三方合并、Word/PDF/PPT 文档、Excel 表格、二进制与图片比对。
```

**精炼版（29 字，适用于 30 字以内极简栏位）：**
```text
纯本地离线文件与代码对比合并工具，支持目录、Word/PDF、表格与图片。
```

### 3. 应用详细介绍（无夸大违禁词、无技术栈术语、无竞品及站外导流，整段直接复制）

```text
明镜比对 ClearDiff 是一款专为鸿蒙电脑打造的纯本地离线文件、代码与目录对比合并工作台。免注册、免登录、零网络权限、零广告与数据追踪，所有比对与合并计算均完全在您的本机完成，守护商业文档与源代码隐私安全。

【十大专业对比合并工作台（含 Git 审查演示工作台）】
1. 文件夹比较、双向同步与三方文件夹合并
- 高速递归扫描双侧目录，支持时间戳+大小、二进制内容、CRC32 与 SHA-256 校验规则，支持智能重命名检测，直观高亮内容差异文件与含差异子目录；
- 内置底部实时行级快速预览，单击差异文件（含 Word / PDF / PPT 文档正文）即可立刻浏览改动详情，支持全键盘上下左右键展开与切换；
- 支持 ZIP / JAR / APK 等压缩包虚拟展开直接对比，提供单向更新、镜像同步与双向智能同步（同步前可双击预览任意条目差异并逐项勾选动作）；
- 支持左 / 基准 / 右三方文件夹合并，自动合并无冲突文本变更并醒目提示冲突项。

2. 代码文本比对、Word/PDF/PPT 文档对比、三路合并及补丁应用
- 支持并排与统一双视图、字符级内联差异高亮、20+ 主流编程语言与配置语法着色、正则与全词查找替换、平滑差异连接带与代码块移动检测，支持单块一键同步、只读防误改锁、GB18030/UTF-8 多编码无损读写与未保存草稿自动防丢恢复；
- 支持直接对比 Word（DOCX/DOC/ODT/RTF）、PDF 与幻灯片（PPTX/PPT/ODP）正文文本差异（只读提取保护原文件，并支持随时切换十六进制检视）；
- 三路文本合并同屏呈现左侧、基准、右侧与实时合并结果，支持冲突块一键裁决、未解决冲突快速跳转与撤销/重做；
- 支持解析常见补丁（Patch / Diff）文件，提供模糊上下文匹配与应用预览导出。

3. 多工作表 Excel 表格、图片像素与十六进制对比
- 表格比较：支持 Excel（多工作表切换）、CSV、TSV 与 JSON，支持主键对齐、表头对齐、日期识别、数值容差、单元格原地编辑写回及导出对比报告；
- 图片比较：支持像素级容差差异图、左右同步缩放、卷帘对比、透明度叠加以及尺寸与文件哈希元数据核对；
- 十六进制比较：支持大文件分页二进制字节级检视、差异跳转、偏移直达与安全修改；
- 内置支持大文件流式校验的 SHA-256 重复文件查找器、剪贴板快速对比（Ctrl+Shift+V）、命令面板一键检索历史与会话，以及内置 Git 审查演示工作台。

4. 专为鸿蒙电脑打磨的桌面效率与隐私体验
- 原生适配自由窗口、50% 分屏、全屏、深浅色与护眼主题及全键盘导航，实时跟随系统深浅色切换；
- 支持在桌面或文件管理器选中 2 个文件夹或 2 个文件后右键「更多 → 使用明镜比对对比」（或「分享 → 明镜比对 ClearDiff」），也支持将文档、代码、图片或压缩包直接拖入窗口一键发起对比；
- 严格遵循纯本地离线与最小化原则：不申请网络权限与任何敏感隐私权限，应用内随时离线查阅《隐私政策》与《用户协议》，并支持一键撤回隐私同意与清空本地记录。
```

### 4. 搜索关键词 / 应用标签（直接复制）

```text
文件对比,目录比较,文本对比,代码合并,三路合并,Word对比,PDF对比,文档对比,表格对比,Excel对比,图片对比,十六进制,效率工具
```

---

## 三、AGC「版本信息」与审核合规填写（直接复制）

### 1. 版本基础属性与年龄分级

| AGC 表单字段 | 填写选择 |
|---|---|
| **版本号 / VersionCode** | `1.2.0` / `10200` |
| **付费模式** | `免费`（无应用内购买 IAP） |
| **是否包含广告** | `否`（无开屏、横幅、插屏或推送广告） |
| **发布国家 / 地区** | `中国大陆` |
| **是否需要登录 / 测试账号** | **不需要登录**（全功能离线免登录即开即用） |
| **内容 / 年龄分级问卷** | 全部敏感内容均选「无」，分级结果 **`3+`（全年龄）** |

### 2. 新版本更新说明（v1.2.0，直接复制）

```text
明镜比对 ClearDiff v1.2.0 鸿蒙电脑正式版更新亮点：
1. 新增全格式办公文档深度比对：支持直接对比 Word（DOCX/DOC/ODT/RTF）、PDF（含中文离线正文提取）与演示文稿（PPTX/PPT/ODP）正文文本，以及多工作表 Excel 数值容差核对、文件夹按规则文档正文对比与 ZIP 压缩包虚拟展开对比；
2. 全面升级大文件比对引擎与编辑效率：万行级代码精准对比与三路合并、自动识别 GB18030/UTF-8 编码、20+ 语言语法着色、正则/全词逐项查找替换、三路合并撤销重做与未保存草稿自动防丢；
3. 鸿蒙电脑原生交互升级：启动页、隐私页与工作台实时跟随系统深浅色，支持 800×560 起自由窗口与 50% 分屏，支持文件管理器多选右键「更多 / 分享 → 明镜比对 ClearDiff」或直接拖入文档/文件夹一键发起对比；
4. 极致离线隐私合规：全程纯本地离线计算，零网络与敏感权限、免登录、零广告，支持应用内离线复查协议及一键撤回隐私同意并清理全部本地缓存。
```

### 3. 权限使用说明、隐私标签与第三方 SDK

- **个人信息收集清单（隐私标签）**：选 **「不收集任何个人信息」**（纯本地离线工具，无账号体系，无任何数据上传服务器）。
- **第三方 SDK 清单**：**无**。
- **申请权限及用途说明**（仅 1 项常规系统授予权限，零网络权限、零敏感权限）：
  ```text
  ohos.permission.FILE_ACCESS_PERSIST（系统授予常规权限）：仅用于持久化保存用户通过系统文件选择器主动授权过的文件或文件夹访问权限，以便应用重启后直接打开「最近使用」或「已保存会话」中的项目。若用户撤回隐私同意或清空记录，应用将立即自动撤销所有持久化授权。
  ```

### 4. 给华为审核人员的备注（整段直接复制）

```text
尊敬的华为应用市场审核老师，您好！

「明镜比对 ClearDiff」鸿蒙电脑客户端为纯本地离线文件、代码与目录对比合并工具，免注册、免登录、零网络权限、零敏感隐私权限、零广告与第三方统计组件（仅声明常规系统授予权限 ohos.permission.FILE_ACCESS_PERSIST，用于持久化记住用户主动选择过的文件/目录授权以便重启后快捷重开）。方便您快速验收的核心操作路径如下：

1. 首次启动隐私合规验证：
- 首次打开应用即弹出《隐私政策》与《用户协议》明示确认页（支持直接切换完整离线条款全文，无默认勾选）；点击「暂不同意并退出」将优雅退出应用，同意前不加载工作台且无任何联网或本地数据写入。
- 进入工作台后，点击右上角「隐私与关于」或底部状态栏「隐私政策与合规」，可随时复查完整协议并测试「撤回隐私同意」（立即清空全部本地会话、草稿与持久化授权并退回首次确认页）。

2. 零准备一键体验全部核心比对合并功能：
- 主页 10 个核心工作台卡片（文件夹比较、文件夹同步、三方文件夹合并、文本与 Word/PDF/PPT 文档比较、三路文本合并、补丁应用、表格与 Excel 比较、十六进制比较、图片比较、Git 演示工作台）右上角均内置【示例】按钮，无需手动准备测试文件即可一键加载完整对比演示。
- 在任意会话点击「浏览...」即可调用鸿蒙系统原生文件/目录选择器比对本机真实文件与文件夹（含 DOCX/DOC/PDF/PPTX/PPT/RTF/XLSX/ZIP）；亦可在桌面或文件管理器中多选 2 个文件夹或文件后右键「更多 / 分享 → 明镜比对 ClearDiff」直接载入对比，或直接拖入应用窗口发起对比。

如有任何审核疑问，欢迎随时联系：admin@fwpt.cn，感谢您的审核与支持！
```

---

## 四、English Store Listing Copy（英文语言栏位直接复制，如开启多语言分发）

- **App Name (English)**：`ClearDiff`
- **One-liner (≤ 80 chars)**：
  ```text
  Offline file, folder, code, Word/PDF, Excel, hex & image diff and merge workbench.
  ```
- **Short Summary (≤ 30 chars)**：
  ```text
  Offline file & code diff tool.
  ```
- **Keywords (English)**：
  ```text
  file compare,folder diff,text diff,code merge,3-way merge,Word diff,PDF compare,Excel compare,hex diff,image diff,productivity
  ```
- **Full Description (English)**：
  ```text
  ClearDiff is a 100% local, offline file, code, document, and directory comparison and merge workbench crafted for HarmonyOS PC. No account login, zero network permissions, zero ads, and zero telemetry—every diff and merge calculation runs strictly on your device to protect your source code and confidential documents.

  [Core Workbenches]
  1. Folder Compare, Sync & 3-Way Folder Merge
  - Fast recursive directory comparison by timestamp/size, binary content, CRC32, or SHA-256 with rename detection and an instant bottom line-level quick preview drawer;
  - Virtual inspection inside ZIP/JAR/APK archives, plus Update, Mirror, and Smart Bidirectional Sync with full pre-execution action previews;
  - 3-Way Folder Merge (Left / Base / Right) with automatic non-conflicting text merge and clear conflict triage.

  2. Code, Text & Word/PDF/PPT Document Compare, 3-Way Merge & Patch Apply
  - Side-by-side and unified views with character-level inline highlights, 20+ language syntax highlighting, Regex/Whole-Word Find & Replace, moved-block detection, GB18030/UTF-8 encoding support, and crash-safe draft recovery;
  - Read-only body text extraction and comparison for Word (DOCX/DOC/ODT/RTF), PDF, and slide decks (PPTX/PPT/ODP), protecting original files from accidental overwrite;
  - 3-Way Text Merge with one-click conflict resolution, Undo/Redo, and next-unresolved jump, plus fuzzy Unified Diff / Git patch preview and export.

  3. Multi-Sheet Excel Table, Image Pixel & Hex Compare
  - Multi-sheet Excel, CSV, TSV, and JSON comparison with primary-key alignment, numeric tolerance, inline editing, and HTML/CSV report export;
  - Pixel-level tolerance diff maps, synchronized zoom, swipe curtain, opacity overlay, and file metadata checks for images;
  - Paginated binary Hex comparison with byte editing, offset jump, plus a streaming SHA-256 duplicate file finder and interactive Git review demo workbench.

  4. Built for HarmonyOS PC & Strict Privacy
  - Real-time light/dark/eye-care theme sync, freeform window resizing from 800×560, 50% split-screen, drag-and-drop, and right-click multi-select compare from File Manager;
  - Zero network or sensitive permissions; offline Privacy Policy & Terms built in with one-click consent withdrawal and local data cleanup.
  ```
- **What's New in v1.2.0 (English)**：
  ```text
  ClearDiff v1.2.0 for HarmonyOS PC:
  1. Added read-only body text comparison for Word (DOCX/DOC/ODT/RTF), PDF (including offline CJK text extraction), and slide decks (PPTX/PPT/ODP), alongside Rules-Based document folder diff, multi-sheet Excel numeric tolerance, and ZIP archive browsing;
  2. Upgraded large-file diff & 3-way merge engine for smooth multi-thousand-line accuracy, GB18030/UTF-8 auto-detection, 20+ language syntax highlighting, Regex/Whole-Word Find & Replace, and 3-way merge Undo/Redo;
  3. Enhanced HarmonyOS PC multitasking with real-time system dark mode, 800×560 freeform & split-screen layout, File Manager right-click multi-select compare, and drag-and-drop for documents, folders, and archives;
  4. Strict 100% offline privacy with zero network permissions, built-in offline legal docs, and one-click consent withdrawal.
  ```
- **Permission Justification (English)**：
  ```text
  ohos.permission.FILE_ACCESS_PERSIST (system-granted normal permission): Used solely to persist user-granted file or folder handles chosen through the system file picker so Recent Comparisons and Saved Sessions can reopen seamlessly after restart. All persisted grants are revoked immediately if the user clears history or withdraws privacy consent.
  ```

---

## 五、5 张海报截图顺序与展示说明（上传核对用）

上传目录推荐优先选择 `02-PC应用截图-精美海报版_1920x1080（推荐直接上传）\`（若后台要求 `1280×720` 则选择 `03-PC应用截图-标准尺寸版_1280x720（兼容严检尺寸）\`）：

1. **`01-工作台全景_10大专业对比模式`** — 明亮清爽主页全景，展示 10 大专业对比合并模式（含 Word/PDF/PPT 文档比对）、已保存会话、最近使用及右键直达卖点。
2. **`02-文件夹与压缩包对比_实时行级预览`** — 文件夹递归对比 + 内容差异冒泡角标 + 底部实时行级差异快速预览。
3. **`03-代码文本比对与三路合并_深色护眼主题`** — 深色极客主题文本/代码双栏比对，呈现字符级高亮、20+ 语言语法着色、正则查找替换与贝塞尔连接带。
4. **`04-Excel表格与图片像素_多格式全能比对`** — 多工作表 Excel 价格表核对主界面 + 右下浮层像素级图片容差差异图双场景展示。
5. **`05-纯本地离线运行_隐私合规透明可控`** — 左侧三大安全承诺卡片 + 右侧实机最新隐私合规弹窗（完整离线隐私政策、FWPT.CN 运营与备案公示、一键撤回隐私同意）。

---

## 六、安装包签名与工信部鸿蒙 APP 备案速查

1. **申请发布 Profile（`.p7b`）并签出正式 `.app` / `.hap`**：
   - 在 AGC 创建 `cn.fwpt.cleardiff` 后，下载发布 Profile（`.p7b`，不勾选受限 ACL）放入 `C:\project\fwpt\secrets\harmony\cleardiff\`（可自动复用上级目录 `secrets\harmony\` 已有发布 `.p12` 与 `.cer`）。
   - 执行签包命令（自动检查前端与 `CodeLinter` 并签出验签）：
     ```powershell
     python C:\project\fwpt\scripts\build_cleardiff_harmony_app.py --tools-dir C:\harmony-tools
     ```
   - 上传 AGC 的正式上架包：`C:\project\fwpt\secrets\harmony\cleardiff\release\ClearDiff-v1.2.0-harmony-pc-signed.app`
   - 用于 AGC 云调试/云测试或真机实测的安装包：`C:\project\fwpt\secrets\harmony\cleardiff\release\ClearDiff-v1.2.0-harmony-pc-signed.hap`
2. **工信部鸿蒙 APP 备案 / 单机免备案核对**：
   - 软件包名：`cn.fwpt.cleardiff` ｜ 平台：`HarmonyOS`
   - 若走纯本地单机无联网应用声明：本应用未申请 `ohos.permission.INTERNET` 且零外网通信，可按 AGC 控制台引导勾选单机不联网应用声明；若同步办理工信部鸿蒙 APP 备案，复用现有华为发布证书即可与现有主体备案证书指纹保持一致。
