# 明镜比对 ClearDiff · 华为鸿蒙电脑（HarmonyOS PC / `2in1`）应用市场上架与验收指南

> 本文档面向 **华为 AppGallery Connect（AGC）** 鸿蒙电脑应用发布与 **工信部鸿蒙 APP 备案**，提供可直接复制填写的商店资料、12 项最新上架红线自检结果、自动化验证报告以及实机/云测验收步骤。
>
> - **工程目录**：`harmony-pc/`
> - **标准构建命令**：`cd ui && npm run build && cd .. && node scripts/build-harmony.mjs` 后在 `harmony-pc/` 中运行 `hvigorw assembleApp`（维护者本地多仓自动化封装脚本位于上级工作区 `../scripts/build_cleardiff_harmony_app.py`，不在独立开源仓库内）
> - **当前版本**：`v1.1.0`（`versionCode: 10100`，`compatibleSdkVersion: 5.0.3(15)` 即 **HarmonyOS 5 / API 15+**，基于 **HarmonyOS 6.1.1 / API 24** 官方工具链验证 Release 编译及 `app_check_tool.jar` 静态扫描通过）
> - **华为 `CodeLinter` 静态扫描**：`No defects found in your code.`（0 Errors / 0 Warnings / 0 Suggestions）
> - **华为 `hvigorw` ArkTS 严格编译**：0 Errors / 0 Warnings，产出轻量级 `.hap`（1.19 MB）/ `.app`（1.19 MB）
> - **自动化安全与离线回归校验**：严格离线 CSP（零外部网络请求），并通过维护者本地 Playwright 鸿蒙桥接冒烟验证（`800×560` / `1400×900` / `1920×1080` 多窗口零控制台错误 / 零 CSP 违规；该回归脚本位于维护者私有测试夹具中）

---

## 一、AGC「新建应用」基础信息（逐项复制）

| AGC 表单字段 | 推荐填写内容 | 说明 / 核对要点 |
|---|---|---|
| **应用平台 / 类型** | `HarmonyOS应用` | 纯血鸿蒙应用（非 Android APK） |
| **支持设备** | `PC/2in1` | 与 `harmony-pc/entry/src/main/module.json5` 中 `"deviceTypes": ["2in1"]` 严格一致 |
| **应用名称** | `明镜比对 ClearDiff` | 与 `AppScope` `app_name` 及 `entry` `EntryAbility_label` 严格一致 |
| **应用包名（Bundle Name）** | `cn.fwpt.cleardiff` | 与 `AppScope/app.json5`、`tauri.conf.json` 全端统一 |
| **应用分类** | `应用` → 一级：`实用工具` → 二级：`效率`（若含「开发工具」可优先选） | 专业文件与代码比对效率工具 |
| **默认语言** | `简体中文` | 内置简体中文 / English 双语切换 |
| **Profile 名称** | `cleardiff_release`（类型：`发布`） | **不勾选任何受限 ACL 权限**（仅声明常规系统授予权限 `FILE_ACCESS_PERSIST`，零网络与敏感权限） |

---

## 二、AGC「应用信息」展示文案与链接（直接复制）

### 1. 网址与联系方式

| 表单字段 | 直接复制填写 |
|---|---|
| **官方网站** | `https://fwpt.cn/cleardiff.html` |
| **隐私政策网址** | `https://fwpt.cn/cleardiff-privacy.html` |
| **用户协议 / 服务条款网址** | `https://fwpt.cn/cleardiff-terms.html` |
| **客服 / 技术支持邮箱** | `admin@fwpt.cn` |
| **开发者 / 运营主体** | `包头市青山区精诚科创网络科技工作室` |
| **ICP 主体备案号** | `陕ICP备2026025219号` |

### 2. 一句话简介（≤ 80 字）

```text
纯本地离线专业文件与目录对比合并工作台，覆盖文件夹、三方合并、文本、表格、二进制与图片像素比对。
```

### 3. 应用详细介绍（无夸大违禁词、无竞品及站外导流，可直接复制）

```text
明镜比对 ClearDiff 是一款专为华为鸿蒙电脑（HarmonyOS PC / 2in1）打造的纯本地离线文件、代码与目录对比合并工作台。免注册、免登录、零网络与敏感权限申请、零广告与第三方追踪 SDK，所有比对与合并计算均完全在本地完成。

【核心功能亮点】
1. 文件夹比较、同步与三方合并
- 递归对比双侧目录，支持时间戳+大小、二进制内容及文本规则比对，醒目提示内容差异文件与含差异子目录，内置单击即看的底部实时行级快速预览抽屉；
- 支持单向更新、镜像同步与双向智能同步，执行前生成完整动作清单并支持逐项勾选；
- 支持左 / 基准 / 右三方文件夹合并，自动合并无重叠文本变更并高亮冲突项。

2. 文本比较、三路文本合并与补丁应用
- 并排/统一双视图、字符级内联差异高亮、语法着色、SVG 贝塞尔曲线差异连接带与代码块移动检测，支持单块一键同步、只读防误改锁与多编码读写；
- 三路文本合并同步展示左 / 基准 / 右与实时合并结果，支持冲突块一键裁决；
- 支持解析 Unified Diff / Git 补丁文件，提供模糊上下文匹配与结果预览导出。

3. 表格、十六进制、图片对比与效率工具
- 表格比较：支持 CSV / TSV / JSON 主键对齐、表头对齐、数值容差及单元格原地编辑写回；
- 十六进制比较：分页高性能二进制字节级比对、差异跳转与字节修改；
- 图片比较：像素级容差差异图、左右同步缩放、卷帘对比、透明度叠加与尺寸/哈希元数据比对；
- 内置 SHA-256 重复文件查找器、剪贴板快速对比（Ctrl+Shift+V）及会话收藏导入导出。

4. 鸿蒙 PC 原生体验与极致隐私保护
- 原生适配鸿蒙电脑自由窗口、分屏与全屏模式，支持在桌面或文件管理器选中 2 个文件夹或 2 个文件后右键「更多 → 使用明镜比对对比」（或「分享 → 明镜比对 ClearDiff」）一键启动对比，也支持单选设为左侧后跨目录右键另一项两步对比；
- 严格遵循纯本地离线与最小化原则：未申请网络权限（INTERNET）及任何敏感权限，仅声明常规系统授予权限持久化记住您主动选择过的文件/目录授权，以便重启后直接打开最近记录。
```

### 4. 新版本更新说明（`v1.1.0`）

```text
明镜比对 ClearDiff v1.1.0 鸿蒙电脑正式版更新亮点：
1. 全面增强多格式专业比对：新增多工作表 Excel 表格对比与日期数值容差核对、ZIP 压缩包虚拟目录展开对比，以及文本未保存草稿自动防丢恢复；
2. 鸿蒙电脑多任务体验升级：启动页、隐私确认页与工作台全面支持实时跟随系统深浅色主题，支持 800×560 起自由窗口、50% 分屏与全键盘焦点导航；
3. 桌面极速直达对比：支持在文件管理器多选 2 个文件夹或文件后右键「更多 / 分享 → 明镜比对 ClearDiff」或直接拖入窗口一键启动对比，也支持跨目录单选两步配对；
4. 极致离线隐私合规：全程纯本地离线计算，零网络与敏感权限、免登录、零广告，支持应用内离线复查协议及一键撤回隐私同意并清理全部本地缓存。
```

### 5. 搜索关键词 / 应用标签（参考填写）

```text
文件对比,目录比较,文本对比,代码合并,三路合并,差异对比,表格对比,二进制对比,效率工具
```

---

## 三、视觉素材清单（已按华为 AGC 标准全部生成）

> **一站式直接上传文件夹**：已将全部图标、5 张精美海报截图（含 `1920×1080` 推荐版、`1280×720` 标准严检版与纯真实界面原图备用）、可复制上架填写清单（`.md` / `.txt`）以及可视化一键复制预览画廊统一整理至 **`harmony-pc/huawei-agc-upload/`**，直接打开该目录即可对照上传与填写。

### 1. 应用图标（直角纯底色 RGB PNG，无透明边、无预裁圆角）

| 文件名 | 尺寸 | 仓库路径 | 用途 |
|---|---|---|---|
| `cleardiff_icon_1024x1024.png` | `1024 × 1024` (RGB) | `harmony-pc/store-assets/cleardiff_icon_1024x1024.png` | **AGC 商店推荐主图标** |
| `cleardiff_icon_216x216.png` | `216 × 216` (RGB) | `harmony-pc/store-assets/cleardiff_icon_216x216.png` | AGC 216 规格备用图标 |
| `foreground.png` + `background.png` | `1024 × 1024` | `harmony-pc/AppScope/resources/base/media/` | 鸿蒙分层桌面图标（已编译入包） |
| `start_icon.png` | `256 × 256` | `harmony-pc/entry/src/main/resources/base/media/` | 鸿蒙冷启动图标（通过 `CodeLinter` 性能规范） |

### 2. PC / `2in1` 商店截图（4 张标准 `1920 × 1080` 高清横屏 PNG）

存放目录：`harmony-pc/store-assets/pc/`

| 文件名 | 分辨率 | 展示画面与核心卖点 |
|---|---|---|
| `pc_01_home_harmony.png` | `1920 × 1080` | **鸿蒙 PC 专属工作台主页**：清新明亮主题、10 大专业对比合并模式卡片与一键示例入口 |
| `pc_02_folder_compare.png` | `1920 × 1080` | **文件夹对比与底部实时预览**：内容差异告警条、目录差异数角标与单击即看的行级快速预览 |
| `pc_03_text_compare.png` | `1920 × 1080` | **并排代码与文本差异对比**：字符级内联高亮、SVG 贝塞尔连接带、语法着色与逐块合并箭头 |
| `pc_04_privacy_compliance.png` | `1920 × 1080` | **最小权限离线与隐私合规窗口**：内置《隐私政策》《用户协议》离线全文、运营主体公示与一键撤回同意 |

---

## 四、版本属性、年龄分级、隐私声明与 12 项红线自检

### 1. 版本基础属性与年龄分级

| 表单字段 | 填写内容 |
|---|---|
| **版本号 / VersionCode** | `1.1.0` / `10100` |
| **收费模式** | `免费`（无内购 IAP） |
| **是否包含广告** | `否`（无开屏/横幅/插屏广告） |
| **发布国家/地区** | `中国大陆` |
| **是否需要登录使用** | **否（全功能免登录离线可用）** |
| **内容/年龄分级** | 所有敏感内容问卷均选「无」，建议分级 **`3+`（全年龄）** |

### 2. 系统权限与个人信息收集声明（最小必要权限 + 零数据收集）

- **系统权限声明**：仅声明 1 项常规系统授予权限 `ohos.permission.FILE_ACCESS_PERSIST`（`system_grant`、`normal` 级别，无需受限 ACL 签名），专门用于持久化记住用户主动选择过的文件/文件夹授权以便重启后直接打开最近对比与已保存会话；未申请 `ohos.permission.INTERNET`、剪贴板后台读取、通讯录、位置、相机、麦克风或全盘存储权限。
- **个人信息收集清单（隐私标签）**：**不收集任何个人信息**（纯本地离线工具，无账号体系、无服务器数据上传）。
- **第三方 SDK 清单**：**无**。

### 3. 华为 HarmonyOS PC 上架 12 项合规红线自检（已全部在代码层落实并通过验证）

| 序号 | 华为 AGC 审核核查项 | 本工程落实位置与验证结果 | 状态 |
|---|---|---|---|
| 1 | 首次启动明示弹出《隐私政策》与《用户协议》，无默认勾选 | `harmony-pc/entry/src/main/ets/pages/Index.ets` 原生 `PrivacyConsentGate` | ✅ 已通过 |
| 2 | 提供对等「同意并继续」与「暂不同意并退出」（拒绝优雅退出） | `Index.ets` 双等宽按钮，`declinePrivacy()` 调用 `ctx.terminateSelf()` | ✅ 已通过 |
| 3 | 用户点击同意前**严格零联网、零数据收集、不加载主界面** | 同意前不挂载 `<Web>` 且不暴露 `writePrivacyAcceptedInternal` 给 JS | ✅ 已通过 |
| 4 | 隐私政策与用户协议支持应用内随时离线复查 | `Index.ets` + `ui/src/components/Modals.vue` 均内置完整条款全文 | ✅ 已通过 |
| 5 | 支持用户随时**撤回隐私同意**并清理本地数据 | 顶栏「隐私与关于」→「撤回隐私同意」清除 `localStorage`、`sessions.json`、授权句柄与 WebView 缓存并切回首次确认页 | ✅ 已通过 |
| 6 | 不得含站外更新检测或第三方安装包（`.apk`/GitHub）导流 | 鸿蒙运行时彻底禁用更新检查与入口，CSP 与 `onInterceptRequest` 阻断一切外网 HTTP/HTTPS，`.hap` 静态扫描 0 `.apk` 残留 | ✅ 已通过 |
| 7 | 仅申请最小必要权限，无冗余权限与受限 ACL | 仅声明 1 项 `system_grant` 常规权限 `ohos.permission.FILE_ACCESS_PERSIST`（零网络/零敏感权限/零受限 ACL），撤回同意自动撤销全部授权 | ✅ 已通过 |
| 8 | 禁止 WebView 调试、明文外联、敏感日志泄露与 JS 桥越权 | `setWebDebuggingAccess(false)`、严格离线 CSP、`onlineImageAccess(false)`、`fileAccess(false)`、`hilog` 路径全量 `%{private}s`、`javaScriptProxy` 锁定 `https://app.cleardiff.local` | ✅ 已通过 |
| 9 | 鸿蒙 PC（`2in1`）自由窗口/分屏/全屏与 HiDPI 适配 | `deviceTypes: ["2in1"]`、`supportWindowMode` 三模式、按 `densityPixels` 缩放初始窗口、`minWindowWidth: 800` / `minWindowHeight: 560`（实测零水平溢出） | ✅ 已通过 |
| 10 | 本地文件访问使用系统原生 Picker 且防止沙箱/符号链接越权 | `@kit.CoreFileKit` `DocumentViewPicker` 单次授权 + `HarmonyBridge` 路径白名单与逐段 `lstatSync` 符号链接阻断 + 64 MB 读写上限 | ✅ 已通过 |
| 11 | 全部可见功能按钮真实可用、无「需要桌面客户端」死胡同、无浏览器原生弹窗 | 10 大工作台（含三方文件夹合并、表格写回、重命名/建目录）与文件关联 `viewData` 全部打通，全软件统一品牌弹窗 | ✅ 已通过 |
| 12 | 华为官方 `CodeLinter`、`hvigorw` ArkTS 严格编译与 E2E 验收通过 | `CodeLinter` 0 缺陷、`hvigorw` 0 Error / 0 Warning、Playwright 17 项 E2E 0 错误 / 0 外网请求 | ✅ 已通过 |

---

## 五、AGC「给审核人员的备注」填写模板（直接复制）

```text
尊敬的华为应用市场审核老师，您好！

「明镜比对 ClearDiff」鸿蒙电脑客户端为纯本地离线文件与目录对比合并工具，免注册、免登录、零网络与敏感权限申请（仅声明系统常规权限 `FILE_ACCESS_PERSIST` 持久化记住用户主动选择过的文件/目录授权）、零广告与第三方 SDK。方便您快速验收的核心路径如下：

1. 首次启动隐私合规验证：
- 打开应用将首先展示原生《隐私政策》与《用户协议》确认页（可切换直接离线查阅完整全文）；点击「暂不同意并退出」将优雅退出应用。
- 进入工作台后，点击右上角「隐私与关于」或底部状态栏「隐私政策与合规」，可随时复查条款并测试「撤回隐私同意」（立即清空全部本地会话与缓存并退回首次确认页）。

2. 零准备一键体验全部 10 大比对合并功能：
- 主页 10 个核心会话卡片（文件夹比较、文件夹同步、三方文件夹合并、文本比较、三路文本合并、补丁应用、表格比较、十六进制比较、图片比较、Git 演示工作台）右上角均内置【示例】按钮，无需准备本地测试文件即可一键体验完整功能。
- 在任意会话点击「浏览...」可调用鸿蒙系统原生文件/目录选择器（DocumentViewPicker）比对本机真实文件与文件夹；亦可在系统文件管理器中右键 .txt/.md/.json/.csv/.patch 文件选择「打开方式 → 明镜比对 ClearDiff」直接载入。

如有任何审核疑问，欢迎联系：admin@fwpt.cn，感谢您的审核与支持！
```

---

## 六、真机 / 华为模拟器 / AGC 云测试终验与签名发布步骤

> **环境说明**：本机已安装华为官方 Command Line Tools `6.1.1.460`（SDK API 24），已完成 `CodeLinter` 静态检查、`hvigorw` 真实 ArkTS 严格编译打包与包体结构核验，但本机未下载鸿蒙 PC 虚拟机系统镜像（`Emulator.exe -list` 为空）。提交 AGC 审核前，建议通过下方任意一种方式完成 1 次最终实机/云端点击冒烟测试：

1. **签出正式 `.app` 与 `.hap`**：
   - 在华为 AGC 创建 `cn.fwpt.cleardiff` 应用并申请发布 Profile（`.p7b`，**不勾选任何 ACL**），放入 `C:\project\fwpt\secrets\harmony\cleardiff\`（可自动复用上级目录 `secrets\harmony\` 中已有的发布 `.p12` 与 `.cer`）。
   - 执行一键构建签名脚本：
     ```powershell
     python C:\project\fwpt\scripts\build_cleardiff_harmony_app.py --tools-dir C:\harmony-tools
     ```
   - 产物输出在 `C:\project\fwpt\secrets\harmony\cleardiff\release\`：
     - `ClearDiff-v1.1.0-harmony-pc-signed.app`（上传华为 AGC 正式上架）
     - `ClearDiff-v1.1.0-harmony-pc-signed.hap`（安装至真机/模拟器/AGC 云测试验收）
2. **可选终验方式（三选一）**：
   - **华为 AGC 云测试 / 云调试（免买设备、免装模拟器，推荐）**：登录 AppGallery Connect →「质量 → 云调试 / 云测试」选择 **MateBook / 2in1 鸿蒙 PC 云真机**，上传 `ClearDiff-v1.1.0-harmony-pc-signed.hap`，验证冷启动隐私页、深浅色切换、点同意进主页、体验示例、调起系统文件选择器、桌面多选文件夹右键/拖拽对比与撤回隐私同意。
   - **DevEco Studio 本地 `Huawei_2in1` 模拟器**：在 DevEco Studio 的 `Device Manager` 中下载 HarmonyOS 5/6 `2in1` 系统镜像并启动虚拟设备，通过 `hdc install ClearDiff-v1.1.0-harmony-pc-signed.hap` 安装实测。
   - **华为鸿蒙 PC 真机**：开启开发者模式并用 `hdc install` 安装 `*-signed.hap` 实测。
3. **工信部鸿蒙 APP 备案**：
   - 主体备案号 `陕ICP备2026025219号`，平台选 `HarmonyOS`，软件包名填 `cn.fwpt.cleardiff`；若复用现有发布证书，公钥与证书 MD5/SHA-256 指纹与现有已备案鸿蒙应用一致。
