# 更新日志 / Changelog

本文件记录 **明镜比对 ClearDiff** 各版本的全部功能演进、稳定性修复与合规变更。GitHub Releases 发版说明亦由本文件通过 `scripts/extract_changelog.py` 自动提取生成。

---

## [Unreleased]

### 商业化、法律合规与品牌规范
- **统一版权与运营主体**：将 `Cargo.toml`、`tauri.conf.json`（`publisher` / `homepage` / `copyright`）、`COMMERCIAL-LICENSE.md`、`EULA.md`、`harmony-pc/AppScope/app.json5`、`harmony-pc/entry/oh-package.json5` 与官网法律文档全部统一为 **包头市青山区精诚科创网络科技工作室（FWPT.CN）**。
- **安装包 EULA、CLA 与第三方开源声明**：新增 `EULA.txt` / `EULA.md`（覆盖授权范围、不可转让、本地安全与责任上限、升级政策及 14 日退款政策）并接入 Tauri v2 `bundle.licenseFile`（NSIS / MSI 安装向导直接展示）；新增贡献者许可协议 `CLA.md` 与由锁文件自动生成的 `THIRD-PARTY-NOTICES.md`（覆盖 535 个 Rust Crates 与 114 个 npm 依赖）。
- **清理对外竞品文案与统一隐私政策**：全面移除 `README.md`、`release.yml` 与内置示例中的竞品商标表述；将桌面端（Windows / macOS / Linux）正式纳入隐私政策，统一所有端生效日期为 `2026 年 12 月 7 日`，并在桌面端新增首次启动隐私与更新检查告知条，以及「关于」窗口内置《隐私政策》《EULA》《第三方开源声明》与官网/文档/反馈入口。

### 分发、安装与数据路径修复
- **修复 Windows 绿色便携版与 macOS 数据目录漂移**：
  - Windows / Linux 凡运行文件名含 `portable` 的单文件绿色版（如 `ClearDiff-*-windows-x64-portable.exe`）或同目录存在 `.cleardiff-portable` 标记，均自动将数据存放在程序旁 `cleardiff-workspace/`，不再误写 `%APPDATA%`；
  - macOS 默认固定使用 `~/Library/Application Support/cn.fwpt.cleardiff`，移动 `.app` 位置不再丢失会话与设置（仅在显式放置 `.cleardiff-portable` 时启用便携模式）。
- **国内更新源优先 + 更新通道**：升级 `updater.ts` 优先请求国内镜像 `https://fwpt.cn/downloads/cleardiff/latest.json`，不可达时自动回退 GitHub Releases，并支持在偏好设置中切换 `Stable` / `Beta` 通道。
- **企业安装与 `.diff` / `.patch` 文件关联**：NSIS 安装模式升级为 `both`（支持当前用户/所有用户），WebView2 默认改为 `embedBootstrapper` 并提供 `tauri.enterprise-offline.conf.json` 离线包配置与 `docs/ENTERPRISE_DEPLOYMENT.md`（静默安装 / GPO / SCCM 文档）；新增 `.diff` / `.patch` 系统文件关联及单参数直接打开「补丁应用」视图。
- **版本单一数据源与鸿蒙文档对齐**：新增 `scripts/bump_version.py` 一步同步 6 处版本号并接入 CI 校验，前端通过 Vite `__APP_VERSION__` 消除写死兜底版本号；全仓统一鸿蒙 PC 最低版本表述为 **HarmonyOS 5 / API 15+ (`5.0.3(15)`)**，明确说明标准 `hvigorw` 构建路径。

### 稳定性、诊断与跨平台测试
- **崩溃报告、本地滚动日志与一键导出诊断信息**：将 Release `panic` 策略调整为 `unwind`（让 `cleardiff-git` 等线程 `catch_unwind` 兜底真正生效）、启用 `release_max_level_info`；新增 `src-tauri/src/diagnostics.rs`（2 MB 滚动日志 + panic 钩子写本地崩溃堆栈，不含任何用户文件内容）与「关于 → 导出诊断信息」按钮（零自动上报）。
- **补齐 CI 全量测试与跨平台矩阵**：在 `ci.yml` / `release.yml` 中移除 `--exclude cleardiff-app`（让 `src-tauri` 全部 CLI/命令/监听/右键/诊断/路径单测真正运行），升级 `ci.yml` 为 **Ubuntu / Windows / macOS 三端测试矩阵**，并新增前端原生 `node:test` 单元测试覆盖更新器与格式化核心逻辑。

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
