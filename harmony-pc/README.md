# 明镜比对 ClearDiff · 鸿蒙 PC 原生工程（HarmonyOS 5+ / API 15+ `2in1`）

本目录为 **HarmonyOS 5+ (API 15+ / `5.0.3(15)`) Stage Model (`2in1`)** 原生工程，基于 **ArkTS + ArkWeb + `@kit.CoreFileKit`** 构建，严格遵循 **华为应用市场（AppGallery Connect）最新鸿蒙 PC 审核与隐私合规规范**。

## 已落实的鸿蒙 PC 原生与 AGC 合规特性

- **纯本地离线 · 最小权限原则**：`module.json5` 仅声明 1 项系统授予的 `ohos.permission.FILE_ACCESS_PERSIST`（零网络与敏感权限），不申请 `INTERNET` 或任何受限 ACL 权限；ArkWeb 内置严格离线 CSP（阻断一切外部 HTTP/HTTPS 请求，无站外下载导流），零广告、零第三方追踪 SDK。
- **首次启动原生隐私同意闸门**：在挂载工作台前由原生 ArkTS `PrivacyConsentGate` 完整展示《隐私政策》与《用户协议》（含离线全文与运营主体信息），提供对等「暂不同意并退出」与「同意并继续」按钮，并支持在应用内随时复查与一键「撤回隐私同意」。
- **鸿蒙 PC 桌面自由窗口与 HiDPI 适配**：`deviceTypes: ["2in1"]`，支持全屏、分屏与悬浮窗（最小窗口 `800 × 560`），启动时按 `display.getDefaultDisplaySync().densityPixels` 自适应缩放初始窗口，并支持渲染进程异常退出的自动恢复与熔断回退页。
- **原生用户授权与持久化文件/目录访问**：通过 `@kit.CoreFileKit` `DocumentViewPicker` 与 `ohos.permission.FILE_ACCESS_PERSIST` 仅持久化记住用户主动选择过的文件/目录授权以便重启后恢复最近记录，支持文件管理器「打开方式 → 明镜比对 ClearDiff」及右键/分享/拖拽直接对比，并在原生桥接层实施严格的路径白名单与防符号链接逃逸校验。
- **10 大比对合并工作台全功能打通**：完整支持文件夹比较（含重命名/新建文件夹）、文件夹同步、三方文件夹合并、文本比较、三路文本合并、补丁应用、表格比较（含原地编辑写回）、十六进制比较、图片比较、Git 演示工作台与 SHA-256 重复文件查找。
- **免费无内购定位 + 离线企业证书支持**：在华为应用市场定位为免费、无 IAP、零网络权限引流版；同时支持企业商业用户在「关于」窗口离线导入 `.cdlic` / `CLEARDIFF1.` Ed25519 数字证书，纯本地通过 WebCrypto 验签展示合规授权凭证。
- **1024×1024 分层图标与商店视觉素材**：`AppScope` 与 `entry` 均配备 `1024×1024` 分层前景/背景图标及 `256×256` 冷启动图标，`store-assets/` 预置 AGC 标准无圆角直角纯底色 `1024×1024` / `216×216` 商店图标与 `1920×1080` PC 商店截图。

## 华为应用内支付（Huawei IAP Kit）商业版预留桥接

工程已预置 `entry/src/main/ets/bridge/HuaweiIapBridge.ets`，默认通过编译期常量 `export const ENABLE_HUAWEI_IAP: boolean = false;` 彻底关闭，确保当前华为应用市场「免费、无内购、零网络权限」上架版本 100% 保持合规且不静态链接支付 SDK。

### 预置商品标识与能力接口

- `cn.fwpt.cleardiff.pro.yearly`（自动续期订阅，`HuaweiIapProductType.AUTORENEWABLE`）
- `cn.fwpt.cleardiff.pro.lifetime`（非消耗型永久买断，`HuaweiIapProductType.NONCONSUMABLE`）
- 导出接口：
  - `queryProProducts(context)` — 查询商业 Pro 商品价格与本地化信息
  - `purchaseProProduct(context, productId, developerPayload)` — 拉起华为支付并在成功后执行 `finishPurchase` 发货确认
  - `restorePurchases(context)` — 恢复当前华为账号已购的非消耗型与订阅权益
  - `verifyJwsReceiptHandoff(jwsCompact)` — 校验 JWS 三段式结构（拒绝 `alg: "none"` 与未知商品 ID），封装待服务端验签的回执对象（客户端绝不跳过服务端华为 AGC `x5c` 根证书链验签直接放行授权）

### 未来开启商业内购版的上线步骤

1. 在华为 AppGallery Connect 控制台开启「应用内支付服务（IAP Kit）」并创建上述两项商品 ID；
2. 在 `entry/src/main/module.json5` 的 `requestPermissions` 中按需补充 `ohos.permission.INTERNET` 并同步更新应用隐私政策声明；
3. 在应用初始化处基于 `@kit.IAPKit`（`iap.queryProducts` / `iap.createPurchase` / `iap.queryPurchases` / `iap.finishPurchase`）实现 `HuaweiIapKitAdapter` 并调用 `HuaweiIapBridge.registerKitAdapter(adapter)`；
4. 将 `HuaweiIapBridge.ets` 中的 `ENABLE_HUAWEI_IAP` 切换为 `true`，并对接授权服务端完成 JWS 证书链验签与 `CLEARDIFF1` 离线凭证签发。

## 命令行编译、合规扫描与签名（推荐）

### 方式 A：仓库内置一键构建、CodeLinter 扫描与签名脚本（推荐）

本仓库已直接内置 `scripts/build_cleardiff_harmony_app.py`（自动执行前端构建、`rawfile/web` 同步、华为 `CodeLinter` 静态检查、`hvigorw assembleApp`、`app_check_tool.jar` 扫描及 `hap-sign-tool.jar` 签名与验签）：

```bash
# 1. 编译并验证未签名 Release .app / .hap（含 CodeLinter 0 缺陷检查）
python scripts/build_cleardiff_harmony_app.py --tools-dir /path/to/command-line-tools --allow-unsigned

# 2. 首次初始化 ECDSA secp256r1 正式发布私钥库 (.p12) 与 CSR (.csr)
python scripts/build_cleardiff_harmony_app.py --tools-dir /path/to/command-line-tools --init-keystore --secrets-dir /path/to/harmony-secrets

# 3. 放入 AGC 发布的 .p7b/.cer/.p12 后一键签出并验签正式上架包
python scripts/build_cleardiff_harmony_app.py --tools-dir /path/to/command-line-tools --secrets-dir /path/to/harmony-secrets
```

### 方式 B：手动调用 `hvigorw`（或 DevEco Studio GUI）

在安装华为 DevEco Studio 或官方 Command Line Tools 后，先构建前端并同步至 `harmony-pc/entry/src/main/resources/rawfile/web/`，再调用 `hvigorw`：

```bash
# 1. 构建前端并同步至鸿蒙工程 rawfile/web
cd ui && npm ci && npm run build && cd ..
node scripts/build-harmony.mjs

# 2. 在 DevEco Studio 打开 harmony-pc/ 配置 AGC 签名后构建 Release .app/.hap
#    或使用命令行 hvigorw（需配置好 ohpm / hvigor 环境变量）
cd harmony-pc
hvigorw assembleApp --mode project -p product=default -p buildMode=release --no-daemon
```

完整 AGC 上架表单填写、工信部鸿蒙 APP 备案与 12 项审核红线清单见 [`docs/HARMONYOS_PC_PUBLISHING_GUIDE.md`](../docs/HARMONYOS_PC_PUBLISHING_GUIDE.md)。
