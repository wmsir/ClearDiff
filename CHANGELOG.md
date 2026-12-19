# 更新日志 / Changelog

本文件记录 **明镜比对 ClearDiff** 各版本的全部功能演进、稳定性修复与合规变更。GitHub Releases 发版说明亦由本文件通过 `scripts/extract_changelog.py` 自动提取生成。

---

## [1.5.4] - 2026-12-20

### 安全加固、性能深度优化与界面细节打磨
- **远程协议与网络传输安全加固**：
  - WebDAV 与 S3 远程对比禁用跨站自动重定向，防止鉴权凭证随重定向泄露，并限制远程目录列表响应体与输入控制字符；
  - 账户、更新检查与授权核验接口全部补充响应体大小上限与重定向安全限制。
- **日志脱敏与防误泄敏感信息**：本地滚动日志与「导出诊断信息」报告新增敏感凭据自动脱敏，自动抹除访问令牌、基础认证串、链接内嵌账号密码与商业授权令牌，并改为尾部定长读取以降低内存占用。
- **审计日志、授权与界面渲染性能优化**：
  - 本地操作审计日志追加改为尾部 O(1) 定位读取，链路校验改为流式逐行读取，授权与审计等耗时磁盘操作全面移出主线程；
  - 文本与 Git 差异对比升级为 2,500 行 LRU 语法高亮缓存，修复零宽正则查找导致的空白高亮节点膨胀，新增嵌套量词正则防卡死（ReDoS）拦截，并降低差异连接带重绘开销。
- **授权服务端安全响应头与防爆破限流**：全接口补齐安全响应头，对管理接口鉴权失败实施独立 IP 滑动窗口限流与异常详情脱敏。
- **视觉工艺细节统一**：优化首页快速上手卡片、文件夹内容差异行、补丁差异块卡片与图片元数据差异行的边框与底色层次，实现全应用零视觉规范告警。

---

## [1.5.2] - 2026-12-19

### 关键体验修复、顶部导航重构与性能优化
- **修复桌面端点击窗口关闭按钮无法退出的问题**：补齐窗口关闭与销毁权限，并在存在未保存编辑时增加防重复弹窗保护，确保无未保存修改时一键即时关闭，有未保存修改时确认放弃后可靠退出。
- **去除启动期更新条款打扰，默认静默开启自动更新检查**：首次打开桌面版不再弹出更新/隐私确认横幅，自动在后台静默检查官方更新通道；偏好设置全面升级为三页签布局（「常规与外观」「更新与集成」「隐私与条款」），支持在设置内直接开关自动更新、立即检查更新并随时查阅完整隐私政策、用户许可协议与第三方开源声明。
- **重构顶部应用栏布局，彻底消除遮挡与截断**：将原有易溢出的单行居中按钮栏重构为三区工作台布局（左侧品牌标识 + 中部核心高频入口与分组「更多模式」下拉菜单 + 右侧精简工具栏），并在多种窗口宽度及 17 国语言下分级自适应，杜绝文字被左侧标题遮挡或截断。
- **全面排除启动与运行期性能隐患**：
  - 恢复历史会话标签页改为按需惰性加载，后台未切换的标签页不再在启动瞬间同时扫描目录或读取大文件；
  - 去除标签状态与文件监听器的深度全量监听与高频同步磁盘写入，改为轻量签名防抖与去重；
  - 四大弹窗按需挂载，办公文档解析与多语言包拆分打包，降低冷启动解析开销；
  - 窗口拖拽与缩放尺寸持久化改用内存缓存 + 后台异步落盘，消除拖动窗口时的微卡顿。

---

## [1.5.0] - 2026-12-16

### Apple Mac App Store 深度合规与 macOS HIG 原生体验升级
- **彻底剥离商店版自更新器二进位符号（Guideline 2.4.5(ii)）**：将 `tauri-plugin-updater` 改为 Cargo 可选特性（`default = ["updater"]`），Mac App Store 构建（`--no-default-features --features mac-app-store`）在编译与链接阶段即零引入更新器插件，并在 CI / Release 流水线中通过 `strings` 自动校验确认二进制不含更新器符号。
- **App Sandbox 原生 API 替换与安全加固**：
  - macOS 端打开外部链接与「在访达中显示」全面改用原生 `objc2-app-kit` `NSWorkspace`（`openURL` / `activateFileViewerSelectingURLs`），彻底移除子进程调用 `/usr/bin/open`；
  - 商店版收紧 `tauri.mas.conf.json` CSP（移除 `api.github.com` 放行）、关闭 `hardenedRuntime` 与 `--options runtime` 以匹配 Mac App Store App Sandbox 签名规范，并在 `Info.plist` 补齐 `NSPrincipalClass = NSApplication`；
  - 商店版隐藏「意见反馈」中的商业授权分类（Guideline 3.1.1），并清理文件选择器过滤文案中的竞品简称。
- **macOS 原生菜单栏与程序坞（Dock）HIG 完整适配**：
  - 补全 6 组本地化原生菜单栏（`ClearDiff` 含 `偏好设置… ⌘,`、`文件`、`编辑`、`视图` 含命令面板/字号缩放/全屏、`窗口`、`帮助`），覆盖全部 11 种界面语言并在切换语言时实时热刷新菜单；
  - 接入 `RunEvent::Reopen`，点击 Dock 图标时自动取消最小化并唤回主窗口。
- **自动触发 Universal Mac App Store 打包**：`release.yml` 打 `v*` 标签发版时自动构建 `universal-apple-darwin` 沙盒包，并校验 11 套 `.lproj/InfoPlist.strings` 与零自更新器链接。

### 对标旗舰级竞品的 5 大核心比对能力升级
- **文本对比 — 手动行对齐（Align With...）**：支持右键将左侧指定行与右侧指定行强制对齐（单调不交叉多锚点，按锚点分段执行差异与行内字符高亮），并在工具栏实时显示锚点数量与一键清除，解决大段重构后自动对齐偏位问题。
- **文件夹对比 — 目录快照（`.cdsnap`）保存与离线漂移比对**：支持将任意目录树（可选并行计算 CRC32 与 SHA-256 哈希）原子保存为 `.cdsnap` 快照文件；打开 `.cdsnap` 即可像归档一样只读展开，与实时目录或另一份快照精准比对新增、删除与同大小篡改漂移。
- **图片对比 — 通道分离、非破坏性旋转翻转与双侧 RGB 直方图**：
  - 新增 `RGB` / `R` / `G` / `B` / `Alpha` / `Luminance` 色彩通道隔离视图；
  - 新增顺时针 `90°` 旋转、水平/垂直镜像翻转与一键还原，同步缩放、平移、卷帘拖拽与双侧像素取色坐标自动精确映射；
  - 新增可折叠双侧 256 级 RGB + 亮度 SVG 直方图面板（含均亮 Mean 与对比度 σ 指标）。
- **表格对比 — 列头点击排序与一键复制行/单元格**：点击任意列头支持数值感知三态排序（升序 / 降序 / 还原）；差异行和差异单元格悬停及工具栏新增一键 `L → R` / `R → L` 复制暂存，直接 `Ctrl/⌘+S` 写回 CSV/TSV。
- **十六进制对比 — 流式 CRC32 & SHA-256 文件校验和对比条**：单遍流式计算任意大文件的 CRC32 与 SHA-256（桌面端 Rust + 鸿蒙/Web 端同步支持），并排展示一致/不一致状态与点击一键复制哈希。

---

## [1.4.0] - 2026-12-15

### 安全加固、隐私合规与 Mac App Store 审核就绪
- **SFTP 服务器主机密钥指纹校验（TOFU + 防中间人攻击）**：彻底移除 `sftp.rs` 中的「接受任意主机密钥」策略；首次连接展示服务器 `SHA256:...` 指纹并由用户显式确认保存，后续连接自动比对已固定指纹，指纹变化时立即拒绝连接并触发安全告警。
- **Mac App Store 审核条款全面合规（Guideline 2.4.5(vi) & 3.1.1 & App Sandbox）**：
  - 实现真实 macOS 安全作用域书签（`NSURL` `WithSecurityScope` + `startAccessingSecurityScopedResource` / `stopAccessingSecurityScopedResource`，原子持久化于 `security_bookmarks.json`），确保沙盒重启后「收藏会话」与「最近记录」仍可正常打开；
  - 商店版彻底隐藏授权证书卡片、`.cdlic` 导入/令牌粘贴、外部购买/定价链接与状态栏授权入口，并同步清理 `docs/APP_STORE_SUBMISSION.md` 中的证书说明；
  - 商店版自动隐藏依赖外部 `git` 二进制与写入 `~/.gitconfig` 的 Git 工作台与 `git difftool` 入口。
- **系统凭据库 + 标准 AES-256-GCM AEAD 备用加密**：OneID 令牌与远程服务器凭据优先写入 Windows 凭据管理器 / macOS 钥匙串 / Linux Secret Service；便携模式令牌仅驻留内存不落盘；当系统凭据库不可用时，备用本地保险箱全面升级为标准 `AES-256-GCM` + `HKDF-SHA256` + CSPRNG（`CDVLT02`，向下兼容旧版 `CDVLT01` 并自动升级重封）。
- **隐私优先（默认关闭匿名统计）**：将 `allowAnonymousTelemetry` 默认值调整为 `false`（严格 opt-in，仅用户主动开启后生效）；彻底移除屏幕分辨率采集；用户关闭统计时主动清除本地 `fwpt_device_id`。

### 商业收费闭环与服务端防护
- **客户端应用内直购闭环（非商店桌面版）**：新增离线纯 SVG 二维码生成（`qrSvg.ts`）与 `LicenseCheckoutModal.vue`，支持在软件内直接选择方案 → 展示微信/支付宝二维码 → 自动轮询支付结果 → 自动导入并激活 Ed25519 授权证书 → 可选在线申领电子发票。
- **服务端主动退款、电子发票与防刷加固（`server/license_server.mjs` v1.4.0）**：
  - 新增微信 APIv3（`/v3/refund/domestic/refunds`）与支付宝 RSA2（`alipay.trade.refund`）后台主动退款接口，退款完成即时吊销对应授权并落盘台账；
  - 新增客户申请发票（`POST /api/v1/invoices/request`）、查询状态与管理员开票接口；
  - 下单、轮询、在线核验与发票接口统一接入按 IP 滑动窗口限流（返回 `429` + `Retry-After`）；服务端启动执行 Fail-Closed 强校验，强制核验私钥与客户端内置公钥严格配对后方允许启动。

### 11 国全球化语言、RTL 布局与多语言报告/右键菜单
- **全球 11 种界面语言与阿拉伯语 RTL**：完整支持 `English`、`简体中文`、`繁體中文`、`हिन्दी`、`Español`、`العربية`（自动切换 `dir="rtl"` 且代码/差异/路径保持 LTR）、`Français`、`বাংলা`、`Português (Brasil)`、`Русский`、`Bahasa Indonesia`；顶部栏新增 11 语言快速切换下拉菜单，同步补齐 11 套 macOS `.lproj/InfoPlist.strings` 与原生菜单栏翻译。
- **繁體中文深度校对**：全面审查并修正繁中术语（如「專案 / 檢視 / 視窗 / 支援 / 位元組 / 字元 / 列印 / 檔案 / 資料夾」等）并加入键级精准覆盖词表。
- **桌面端 4 大 HTML 报告与系统右键菜单全面本地化**：Rust 文本、文件夹、表格、Git 导出 HTML 报告均根据当前界面语言输出对应语言与 `lang`/`dir` 属性；Windows 注册表、macOS Automator 服务与 Linux KDE5/KDE6 右键菜单同步支持繁體中文及其他 10 种语言。

### 3 项核心性能跃升 & 9 项工作台体验升级
- **性能优化**：
  1. 鸿蒙 / Web 文本差异引擎采用前后缀快速裁剪 + `Int32Array` 行号驻留与定长 Patience 表，大文件比对提速约 2×；
  2. 表格无主键模式接入 Myers 序列行对齐（Rust 与 Web 双端同步），中间插入或删除一行后，后续未变行不再全部级联误报差异；
  3. 三方文件夹合并视图接入虚拟列表渲染（`useVirtualList`），大目录合并仅渲染可视区条目。
- **工作台体验 9 项升级**：主题跟随系统（`auto` 实时响应浅/深色切换）、字号快捷缩放（`Ctrl/⌘ +` / `-` / `0`）、启动恢复上次打开的标签页、记忆桌面窗口大小与位置（自动校验多屏边界防移出屏幕）、标签页拖拽排序、本地路径输入自动补全、偏好设置 JSON 一键导出/导入（遵守企业策略锁）、减少动画（支持偏好开关与系统 `prefers-reduced-motion`）、首页可关闭 3 步「快速上手」引导卡片。

### 远程对比与超大文本流式分段（含 v1.3.1–v1.3.3 演进）
- **远程对比引擎（`cleardiff-remote`）**：桌面端原生支持 FTP / FTPS、SFTP（含密码与私钥认证 + TOFU 主机指纹）、WebDAV 与 S3（含 MinIO Path-Style），远程凭据安全托管于系统凭据库。
- **GB 级超大文本流式分段对比**：超过配置阈值（默认 64 MB）的文件自动切换为按块流式窗口对比，支持上一块/下一块/跳至下一差异块浏览。
- **FWPT OneID 账号与意见反馈中心**：支持注册/登录/提交反馈/查看官方回复与自助永久注销账号，同步更新《隐私政策》账号章节与数据留存期限。

---

## [1.3.0] - 2026-12-12

### 离线 Ed25519 商业授权闭环、明码标价与全平台签名发布
- **客户端纯离线 Ed25519 商业授权证书（`.cdlic` / `CLEARDIFF1.` 令牌）**：新增 Rust `ed25519-dalek`（桌面端与 CLI）及 WebCrypto Ed25519（鸿蒙 PC / Web 端）双端零外网只读公钥验签；支持用户级与机器级（`ProgramData` / `/etc/cleardiff` / `/Library/Application Support` / `CLEARDIFF_LICENSE_PATH`）自动加载；「关于」页与底部状态栏展示持有人、版本档位、席位数、到期时间与离线导入/粘贴入口，未授权商用场景采用温和非阻塞提示。
- **独立零依赖自助发证服务端（`server/license_server.mjs`）**：内置明码标价方案（个人 Pro ¥29/年且累计满 3 年自动升级永久买断、个人 Pro ¥79 永久买断、团队版 ¥199/席位含无头 CLI），支持微信/支付宝订单创建、HMAC 支付回调自动签发与退款吊销，完整配套单元测试与 Dockerfile。
- **更新机制全面升级（Tauri v2 签名一键更新 + 防国内旧清单屏蔽新版）**：接入 `tauri-plugin-updater` 并在客户端内置 Ed25519 更新验签公钥，支持客户端内带进度一键校验安装更新；修复当国内镜像 `latest.json` 落后于 GitHub Releases 时直接误报“已是最新版”的问题，自动交叉比对回退。
- **多平台与发行流水线扩容**：新增 **Windows ARM64**（`aarch64-pc-windows-msvc`）NSIS / MSI / 便携版构建；`release.yml` 落地条件式 Windows Authenticode `.pfx` + `signtool` 签名、macOS Developer ID 签名与 Apple 公证、Tauri updater `.sig` 签名与自动生成统一 `latest.json`（仅在未签名构建显示 `xattr -cr`）；仓库内直接内置 `scripts/build_cleardiff_harmony_app.py` 与 `docs/XINCHUANG_PACKAGING.md`。
- **透明商业条款与信创说明**：在严格保留 `PolyForm Noncommercial License 1.0.0` 原文前提下，更新 `COMMERCIAL-LICENSE.md`、`EULA.md`/`EULA.txt`/`EULA.rtf` 与鸿蒙 PC 上架指南，明确党政高校/信创定制交付边界与鸿蒙版免费无内购引流定位。

### 引擎可靠性、加密 PDF、双端黄金样本与完整无头 CLI
- **PDF 解析防卡死与彻底消除崩溃误报**：桌面端 `extract_pdf` 改由受控超时（默认 15s）和并发上限（4 路）的专用工作线程执行，防止畸形 PDF 无限卡死；引入线程局部 `with_suppressed_panic_hook`，确保 `catch_unwind` 兜底捕获解析异常时不再向本地诊断日志写入误报“崩溃报告”。
- **加密 PDF 口令解密与文档细节增强**：桌面端接入 `lopdf` 原生解密，遇到加密 PDF 返回结构化标记并在文本对比视图自动弹出密码输入框重试（CLI 同步支持 `--pdf-password`）；桌面端 Rust 与鸿蒙/Web JS 引擎同步新增 **Word `.docx` 页眉/页脚/批注** 与 **PPTX 演讲者备注** 提取。
- **跨引擎黄金样本一致性回归测试**：新增 `tests/fixtures/documents/` 共享样本集（`.docx` / `.pptx` / `.odt` / `.rtf` / `.pdf` + `expected.json`），在 Rust `cargo test` 与前端 `node --test` 中双端逐字节校验输出一致。
- **无头 CLI 全面对齐商业卖点**：新增 `--kind document`、`--pdf-password`、无头文件夹同步（`--sync update-lr|update-rl|mirror-lr|mirror-rl|two-way` + `--dry-run`）、无头三路文本与目录合并（`--merge` + `--conflict-policy markers|ours|theirs|fail`）、无头补丁应用（`--apply-patch`）以及 `--license-status` / `--activate-license`。

### 企业管控、迁移导入、IDE 集成与前端工程化
- **企业 IT 策略配置锁（`policy.json`）与防篡改哈希链审计日志（`audit.jsonl`）**：支持管理员通过机器级 `policy.json` 锁定禁联更新、禁用永久删除、统一文本大小上限（16–512 MB 可调）与强制开启 SHA-256 哈希链操作审计日志，并在偏好设置支持一键完整性校验。
- **外部配置迁移与主流 IDE/VCS 集成**：新增 Beyond Compare (`BCSessions.xml`) 与 WinMerge (`.WinMerge` / `.flt`) 会话与过滤规则一键导入；新增 `docs/IDE_INTEGRATION.md` 与「关于」页一键复制 VS Code、JetBrains IDE、SVN、TortoiseGit 与 Git 集成配置命令。
- **前端工程治理与 100% 国际化归口**：引入 ESLint (`eslint.config.mjs`) 并接入 CI；彻底清零前端全仓所有内联 `isEn ?` / `activeLocale === 'en-US' ?` 写法（150+ 处全部迁入集中式 `ui/src/i18n/index.ts`），新增自动化单元测试强制守护中英词典 100% 键对齐与零内联三元表达式。

---

## [1.2.0] - 2026-12-10

### 全格式办公文档与 PDF 正文比对（含老旧 `.doc`/`.ppt`）
- **Word / PDF / 演示文稿直接进入正文对比**：完整支持 `.docx` / `.docm` / `.doc` / `.dot` / `.odt` / `.rtf`、`.pdf`、`.pptx` / `.pptm` / `.ppt` / `.odp` 合同、标书与修订稿按正文看逐行与字符级差异，不再误送进十六进制；纯离线支持 OLE2/CFBF 老旧 `.doc`（Word 97–2003 含中文 UTF-16LE 与伪装为 `.doc` 的 RTF/HTML/DOCX）和 `.ppt` 幻灯片正文提取。
- **跨格式与文件夹按规则正文比对**：修复 `.txt` 与 `.pdf`/`.doc` 跨格式打开误判二进制的问题；文件夹「按规则对比（Rules-Based）」自动提取双侧办公文档正文参与对比，忽略纯保存时间与 ZIP/RTF 元数据变动；文件夹快捷预览文档上限提升至 16 MB，Git 审查同步支持办公文档正文查看。
- **提取精度、安全与只读防误覆**：修复中文 RTF `\uN` 回退乱码、UTF-16 代理对与 `\field{\fldrslt}` 超链接丢失，跳过 Word `<mc:Fallback>` 重复文本框并保留 ODF CDATA；新增鸿蒙/Web 端 PDF `/ToUnicode` 中文 CMap 解析与 16 MB/48 MB/64 MB 防解压炸弹上限；全端严格禁止将纯文本覆盖写回原办公文档（三方文件夹合并与 `.patch` 导出同步保护）。

### 引擎稳定性、桌面端、鸿蒙 PC 与工作台全面打磨
- **鸿蒙/Web 引擎跃进**：以线性空间 Myers O(ND) + Patience 差异算法替代 O(N×M) 矩阵，消除 3,000–30,000+ 行大文件对比与三路合并退化；新增 `isProbablyBinary` 嗅探、GB18030/GBK 自动识别、真实目录重命名检测、>64 MB 流式 SHA-256 查重与 20+ 语言语法高亮。
- **鸿蒙 PC 原生体验加固**：升级 `handleNativeDrop` UTD 继承链识别与 `module.json5` 24 项文件关联（涵盖 PDF/Word/PPT/Excel/ZIP），目录扫描改为异步分批让出防 `THREAD_BLOCK_6S` 卡死，禁止误删已授权根目录并加固 UUID 原子写盘。
- **桌面端与工作台 P0/P1 修复**：补齐 macOS `RunEvent::Opened` 文件关联、单文件启动自动预填、单实例 IPC `PING/PONG` 校验；修复三路合并 `Ctrl+F` 抢焦点写坏输出与新增撤销/重做及未解决冲突跳转；修复十六进制 `Shift+F7` 死循环与窗口级快捷键；支持 Git 冲突一键「标记已解决并暂存」；修复文件夹键盘上下左右键导航与中文行横向滚动截断；文本对比新增 `Ctrl+H`、正则/全词与逐项替换，命令面板支持检索已保存会话与历史记录。

### 商业发布与合规入口
- 新增安全漏洞报告渠道 `SECURITY.md`、GitHub Issue 模板、macOS 公证 / Windows 签名说明 `docs/RELEASE_SIGNING.md` 及中英双语华为 AGC 鸿蒙电脑一键上架素材包。

---

## [1.1.0] - 2026-12-08

### 商业化、法律合规与品牌规范
- **统一版权与运营主体**：将 `Cargo.toml`、`tauri.conf.json`、`COMMERCIAL-LICENSE.md`、`EULA.md`、`harmony-pc/AppScope/app.json5`、`harmony-pc/entry/oh-package.json5` 与官网法律文档全部统一为 **fwpt.cn**。
- **安装包 EULA、CLA 与第三方开源声明**：新增 `EULA.rtf` / `EULA.txt` / `EULA.md`（覆盖授权范围、不可转让、本地安全与责任上限、升级政策及 14 日退款政策）并接入 Tauri v2 `bundle.licenseFile`（解决 Windows WiX MSI 编码页 `LGHT0311` 与 NSIS 中文乱码问题）；新增 `CLA.md` 与 `THIRD-PARTY-NOTICES.md`（覆盖 535 个 Rust Crates 与 114 个 npm 依赖），鸿蒙端提供精准无冗余的离线合规声明。
- **清理对外竞品文案与统一隐私政策**：全面移除代码注释、文档与界面中的竞品商标表述；统一全平台隐私政策生效日期为 `2026 年 12 月 7 日`，桌面端新增首次启动隐私与更新检查告知条（用户确认前不发起任何后台更新请求），「关于」窗口内置《隐私政策》《EULA》《第三方开源声明》与官网/文档/反馈入口。

### 数据安全、引擎可靠性与全平台修复
- **全引擎原子落盘与防数据损坏**：新增 `cleardiff_core::atomic_write_bytes`（同目录临时文件 + `sync_all` + 原子重命名），全量覆盖文本保存、表格写回、压缩包提取、文件夹复制/同步/三方合并、报告导出及会话存储；十六进制原位编辑支持写入失败自动回滚；损坏的 `sessions.json` 自动备份 `.corrupt.<ts>.bak` 再恢复，全部会话存储写命令改为事务化提交；鸿蒙 PC `writeFileBase64` 同步升级原子写盘并严格区分取消保存与 I/O 失败。
- **修复 Windows OneDrive / 云文件 / WOF 误拦**：修正 Windows `is_symlink_or_reparse` 误把所有 `FILE_ATTRIBUTE_REPARSE_POINT` 视为符号链接的问题，彻底恢复 Windows 10/11 OneDrive 桌面/文档目录、iCloud 与 WOF 压缩文件在目录对比、同步、合并与 Git 审查中的正常访问。
- **防 OOM 与死循环加固**：表格引擎新增 `.xlsb` 压缩预算校验与列数/总单元格上限（4,096 列 / 1,000 万格），限制虚拟路径与 Git `blame`/blob 输出读取上限，为图片解码缓存增加 256 MB 内存上限；修复十六进制重同步扫描在文件并发截断时的死循环与 `parse_tz_offset_secs` / `apply_unified_patch_with` 边界溢出风险；补齐压缩包目标符号链接校验与文件夹同步永久删除策略强校验。
- **无头 CLI 与系统集成升级**：修复 CLI 相对路径（`../` 与 `~/`）、`--rules strict-eol`、Git 三点合并基 `A...B` 及表格 HTML/CSV 报告；修复 Linux AppImage 菜单与 Git 工具临时挂载路径失效、Windows 根目录 `D:\` 转义、NSIS/右键菜单中英语言同步、macOS `pbs -flush` 刷新、Linux KDE5/KDE6 双路径菜单，以及单实例启动期 IPC 缓冲防丢与 `instance.json` 防误删。
- **前端工作台与鸿蒙 PC 关键体验修复**：
  - 危险操作确认框默认聚焦「取消」且不拦截按钮上的回车键，杜绝误按回车确认删除，并补齐 `Tab` 焦点陷阱与无障碍对话框属性；
  - 鸿蒙 PC / 离线端目录视图诚实标注「永久删除（无回收站）」，50,000 条/32 层截断显式告警并自动禁用镜像同步删除防误删；
  - 修复鸿蒙 PC 桌面右键「设为左侧对比项（`setAsLeftCompare`）」、图片/媒体拖放 `.allowDrop`、剪贴板「粘贴」弹窗、UTF-16/BOM/CR 文本保存、另存为 URI 回绑、GB18030 中文 ZIP 文件名、`./` 路径与 CJK 拼音 `<rPh>` Excel 解析、`ignoreBlankLines`、深层优先删除、CSV 未加引号双引号与图片差异图桌面原生另存；
  - 补齐 `exportReport` 国际化键与图标、文本/三路合并/补丁/表格/十六进制/三方目录合并的切换防丢确认与 `Ctrl+S`/`F3`/`Esc` 快捷键细节。

### 分发、安装、诊断与跨平台 CI
- **修复 Windows 绿色便携版与 macOS 数据目录漂移**：便携版自动写入同目录 `cleardiff-workspace/`，macOS 固定存入 `~/Library/Application Support/cn.fwpt.cleardiff`。
- **国内更新源优先 + 更新通道**：`updater.ts` 优先请求 `https://fwpt.cn/downloads/cleardiff/latest.json`（自动回退 GitHub Releases），支持 `Stable` / `Beta` 通道切换；提供企业离线 WebView2 配置与 `docs/ENTERPRISE_DEPLOYMENT.md`，支持 `.diff` / `.patch` 文件关联。
- **崩溃日志、一键导出诊断信息与 3 端严格 CI**：Release 启用 `panic = "unwind"` 与本地 2 MB 滚动日志/崩溃栈记录（零自动上报）及「关于 → 导出诊断信息」；全平台 CI 在 Ubuntu / Windows / macOS 三端全部运行 `cargo test --workspace` + `cargo clippy --all-targets -- -D warnings` + `scripts/bump_version.py --check` + `npm test`。

---

## [1.0.16] - 2026-12-06
- **鸿蒙 PC 底层稳定性与数据落盘安全**：
  - 启动期持久化文件授权（`FILE_ACCESS_PERSIST`）改为全异步等待激活，消除冷启动瞬间访问「最近对比 / 已保存会话」触发 `EACCES` 的竞态；撤回隐私同意时逐项兼容 RW→RO 撤销并停用临时授权。
  - 文件写入升级为循环补写全量字节 + `fsync` 落盘，杜绝短写与取消保存静默丢稿；加固窗口尺寸记忆并在渲染异常退出时自动解除关窗拦截锁死。
- **编辑安全、深色模式质感与工作台全局打磨**：
  - 修复补丁应用 `Ctrl+Shift+S` 另存为误覆盖原文件、大补丁（>512 KB）卡顿与手动编辑误丢失；修复表格切换分隔符/表头设置导致写回错乱，草稿同步记忆表格选项；统一 `TextMergeView` 搜索高亮、自由编辑区搜索与放弃关闭草稿清理。
  - 修复深色模式边框反转与搜索高亮刺眼问题；顶部导航补齐「文件夹同步」与动态主题图标，状态栏升级为单标签独立状态 + 快捷切换胶囊；全视图补齐「交换左右」、十六进制差异摘要（`.txt`）与图片差异图（`.png`）导出、命令面板标签/会话全指令与完整英文隐私协议。

## [1.0.15] - 2026-12-04
- **鸿蒙 PC 持久化文件授权、窗口状态记忆与未保存关窗保护**：声明 `ohos.permission.FILE_ACCESS_PERSIST` 自动持久化/激活并在撤回隐私同意时撤销授权；记忆窗口尺寸与最大化状态；接入 `windowWillClose` 未保存关窗拦截；补齐表格草稿恢复、多视图 `Ctrl+F` / 右键快捷菜单与大文件安全引导。

## [1.0.14] - 2026-12-02
- **数据安全与性能稳定性**：十六进制原位安全写入、超 16 MB 大文件分块比对与冲突保护、压缩包索引去重缓存与可取消并发扫描、Excel 中文/时长日期解析、全引擎双语提示。

## [1.0.7 - 1.0.13] - 2026-11-25 ~ 2026-12-01
- **鸿蒙 PC（HarmonyOS 5 / API 15+ `2in1`）原生应用打磨与 AGC 12 项合规红线落地**：新增原生 ArkTS 首次启动隐私同意闸门、严格离线 CSP、系统右键/分享/拖拽多文件夹与单文件两步对比、深浅色与系统语言自动跟随、`CodeLinter` 0 缺陷与自由窗口分屏适配。
- **持续修复与细节打磨**：补齐草稿崩溃恢复 (`useDraftRecovery`)、文本/表格/十六进制原地编辑写回稳定性优化、目录差异冒泡统计与快速预览抽屉体验升级。

## [1.0.6] - 2026-11-20
- **全链路安全加固（Rust / Tauri / Git / 压缩包 / 鸿蒙 PC / 前端）**：Git 调用禁用外部钩子/监视器、防符号链接/NTFS 联接点逃逸、防 Unified Patch OOM 与 XML 深递归 DoS、防压缩炸弹与 CSV 公式注入、Shell 回环 IPC 常量时间令牌校验与鸿蒙路径白名单。
- **后端与前端性能优化**：12 个计算 crate 启用 `opt-level = 3`、流式压缩包单遍哈希、8 KB 局部哈希过滤、10 大工作区视图按需懒加载与 `shallowRef` 虚拟化。

## [1.0.5] - 2026-11-16
- **未保存修改防误丢与专业标签页管理**：6 大可编辑视图实时 `dirty` 标记、关闭前确认、标签右键菜单、`Ctrl+Shift+T` 恢复已关标签；文件夹对比新增「展开差异目录」「手动配对对比」「新建文件夹」与 Markdown 差异清单复制；文本对比新增只读锁与最近记录清空/会话 JSON 导入导出。

## [1.0.4] - 2026-11-12
- **统一品牌弹窗与原生剪贴板**：桌面端迁移至 Rust `arboard` 原生剪贴板并拦截 WebView2 弹窗，全仓替换原生 `confirm`/`prompt` 为品牌对话框宿主。
- **系统右键菜单直接对比（Windows / macOS / Linux）**：新增选中 2 项直接对比与跨目录两步对比右键集成；文件夹对比默认升级为多线程流式二进制内容对比并新增底部实时预览抽屉。

## [1.0.3] - 2026-11-08
- **无头 CLI 自动化、外部修改监听与核心引擎跃进**：新增 CI 无头报告导出命令、外部文件修改自动刷新、100k+ 行虚拟滚动、移动块检测、补丁应用视图、三方文件夹合并、多格式压缩包虚拟目录、表格/十六进制/图片/Git 全面增强。

## [1.0.2] - 2026-11-04
- **专业 Git 代码对比与提交审查工作台**：目录树（压缩单层目录）/平铺视图、单次提交/储藏对比、SVG 贝塞尔连接带、Git Blame、单文件历史与冲突一键三路解决；新增左右分屏拖拽引擎与默认浅色商务主题。

## [1.0.1] - 2026-11-02
- 新增 Git 对比模块、剪贴板快速对比、JSON/XML 结构化格式化、文件夹平铺/排序/查重与原生拖拽。

## [1.0.0] - 2026-11-01
- 首个跨平台正式版发布，覆盖 Windows / macOS / Linux / HarmonyOS PC。
