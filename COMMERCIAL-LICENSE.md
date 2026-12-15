# 商业授权、明码标价与信创企业服务协议 / Commercial License & Pricing

> Required Notice: Copyright (c) 2026 包头市青山区精诚科创网络科技工作室 (FWPT.CN) (https://fwpt.cn/cleardiff.html)

## 中文说明

### 1. 统一版权运营主体与双协议授权模式
本软件 **明镜比对 ClearDiff**（`cn.fwpt.cleardiff`）由 **包头市青山区精诚科创网络科技工作室（FWPT.CN，统一社会信用代码：`92150204MA7N301753`）** 独立开发并合法持有全部知识产权，采用 **「源码可见 · 非商用免费 + 明码标价商业授权」** 双协议模式：

- **非商业许可（PolyForm Noncommercial 1.0.0 原文）**：本仓库默认严格依据 [PolyForm Noncommercial License 1.0.0](./LICENSE) 授权。源码公开可见，允许个人学习、学术研究、非营利机构及严格无商业目的的个人自用、修改与非商业分发（分发时须保留 `LICENSE` 与上方 `Required Notice`）。
  - **历史版本说明**：`v1.0.16` 及此前历史发布版本永久适用其发布时所附 MIT 许可；本许可变更仅适用于后续发布版本。
- **商业使用须取得书面/电子数字证书授权**：凡涉及任何直接或间接商业目的的使用，均**不在** `LICENSE` 授权范围内，包括但不限于：
  1. 企业、商业组织或营利性机构将其用于内部研发、测试、运维、合同标书比对或办公生产；
  2. 在商业项目交付、CI/CD 自动化流水线中使用无头 CLI；
  3. 将本软件或其修改版本用于商业产品集成、二次封装、OEM/白标分发，或通过广告、内购、订阅、付费下载等方式获取商业收益。

---

### 2. 明码标价与在线自助购置（微信 / 支付宝付款即发离线证书）

在官网 [https://fwpt.cn/cleardiff.html#pricing](https://fwpt.cn/cleardiff.html#pricing) 支持个人与团队 **在线下单（微信支付 / 支付宝）**，付款确认后系统自动签发 **Ed25519 离线数字签名授权证书（`.cdlic` / `CLEARDIFF1.` 令牌）**，客户端内置公钥 **100% 离线验签激活**，全程无需联网校验服务器。

| 版本档位 | 公开价格 | 适用对象与设备数 | 核心权益 |
| :--- | :--- | :--- | :--- |
| **个人非商业版** | **¥0**（免费） | 个人学习、非商业自用、学术研究 | 依据 PolyForm Noncommercial 1.0.0 免费使用全平台基础与桌面能力 |
| **个人商业 Pro（年付）** | **¥29 / 年** | 独立开发者、自由职业者商业项目（本人最多 **3 台** 设备） | 个人商业合规电子证书（`.cdlic`）、Windows/macOS/Linux/鸿蒙全端适用、**累计续费满 3 年自动升级为永久买断授权** |
| **个人商业 Pro（永久买断）** | **¥79 永久** | 独立开发者、商业办公个人用户（本人最多 **3 台** 设备） | 一次买断永久使用 `v1.x` 全系列更新 + 1 年跨大版本升级维护期 + Ed25519 离线数字证书 |
| **团队商业版（含无头 CLI）** | **¥199 / 席位（永久）** | 企业研发团队、测试/CI 流水线（按人/席位永久买断） | 含企业内部商用授权、**无头 CLI 商业许可**（`--kind document` / `--sync` / `--merge` / `--apply-patch`）、企业 IT 策略锁 (`policy.json`) 与哈希链操作审计 (`audit.jsonl`)、可开具正规发票与优先支持 |
| **企业站点授权与信创定制** | **按需报价** | 中大型企业、物理隔离内网、国产信创采购单位 | 无限席位或部门站点证书、OEM/白标或收益分成合作、统信 UOS 20 / 银河麒麟 V10 / 龙芯 LoongArch64 专属适配包、互认证报告与专属 SLA 技术支持 |

> **温和合规提示与退款吊销说明**：ClearDiff 商业授权验证默认采用 **「客户端离线 Ed25519 验签 + 温和提示、不恶意强制锁死日常功能」** 机制，充分尊重开发者与企业物理隔离内网环境；联网桌面端同时提供 **可选的在线证书状态/吊销核验**（手动触发或偏好设置自愿开启，校验服务端 Ed25519 签名回执）。订单退款后对应 `licenseId` 将立即记入官方吊销清单，无论设备是否联网均不得继续用于商业生产或企业入账审计。企业合规审计可在「关于」窗口或 CLI 执行 `ClearDiff --license-status` 直接核验授权主体、席位数、到期日与 Ed25519 签名指纹。

---

### 3. 党政机关、高校、公立科研机构与信创采购特别说明

我们严格保留 [PolyForm Noncommercial License 1.0.0](./LICENSE) 协议原文不作删改。依据 PolyForm 协议标准条款，**政府机关、各级学校、公立科研机构、公共卫生与公共安全机构**在其非营利/公共事务职能范围内使用开源基础版可依法享受非商业免费许可。

针对上述单位在 **信创项目验收、内网安全合规与长期运维** 中的实际采购需求，我们通过 **商业技术支持与企业交付合同** 提供以下增值交付与入账凭证：
1. **国产信创专属构建与适配**：针对存量统信 UOS 20、银河麒麟 V10、龙芯 LoongArch64 提供实机编译打包、应用商店规范 `.deb` 及第三方适配互认证支持（详见 [docs/XINCHUANG_PACKAGING.md](./docs/XINCHUANG_PACKAGING.md)）；
2. **企业内网安全管控套装**：协助部署 GPO/SCCM/MDM 批量离线包、预置企业策略锁（`policy.json` 强制禁联外网、禁止永久删除）、防篡改哈希链审计日志（`audit.jsonl`）；
3. **正式入账与原厂服务**：提供加盖公章的原厂授权与服务确认书、正规税务发票、Ed25519 离线合规证书与明确 SLA 响应保障。

---

### 4. 鸿蒙 PC（HarmonyOS PC）版商业与分发定位

- ClearDiff 鸿蒙 PC 版（`cn.fwpt.cleardiff`）在华为应用市场（AppGallery Connect）定位为 **「免费、无应用内购买（无 IAP）、零网络权限」引流与普惠版本**，个人非商业用户可免费畅用。
- 企业或已购商业授权用户在鸿蒙 PC 上用于商业办公时，同样无需联网激活，直接在鸿蒙版 **「关于 → 导入离线商业证书」** 中导入/粘贴官网签发的 `.cdlic` / `CLEARDIFF1.` 离线证书，即可通过内置 WebCrypto Ed25519 离线核验并展示完整合规授权信息。

---

### 5. 联系方式与在线购置
- **在线购买与自动发证**：https://fwpt.cn/cleardiff.html#pricing
- **在线工单与企业询价**：https://fwpt.cn/cleardiff.html#support
- **版权与运营主体**：包头市青山区精诚科创网络科技工作室（FWPT.CN，统一社会信用代码：`92150204MA7N301753`）
- **授权与商务邮箱**：`admin@fwpt.cn`

> 最终用户许可条款、3 年自动转永久细则、升级政策与 14 日退款政策详见 [EULA.md](./EULA.md)；外部代码贡献者须遵守 [CLA.md](./CLA.md)。

---

## English Notice

### 1. Licensor & Dual-Licensing Model
**ClearDiff** (`cn.fwpt.cleardiff`) is developed and owned by **Baotou Qingshan Jingcheng Kechuang Network Technology Studio (FWPT.CN)** (USCC: `92150204MA7N301753`) under a **Source-Available Noncommercial + Transparent Commercial Licensing** model:

- **Noncommercial Use**: Licensed verbatim under [PolyForm Noncommercial License 1.0.0](./LICENSE) (`v1.0.16` and earlier remain MIT). Free for personal study, academic research, nonprofit organizations, and qualifying government/public-sector noncommercial use per PolyForm's terms.
- **Commercial Use**: Requires a valid Commercial License certificate (`.cdlic`, offline Ed25519 signed).

### 2. Transparent Pricing (Online Checkout at `https://fwpt.cn/cleardiff.html#pricing`)
- **Personal Noncommercial**: **¥0** (PolyForm Noncommercial 1.0.0).
- **Personal Pro (Annual)**: **¥29 / year** (up to 3 personal devices; automatically upgrades to a perpetual license after 3 cumulative paid years).
- **Personal Pro (Perpetual)**: **¥79 one-time** (up to 3 personal devices, all `v1.x` updates + 1-year major upgrade protection).
- **Team Commercial (Perpetual)**: **¥199 / seat** (includes headless CI/CD CLI rights, enterprise IT `policy.json`, tamper-evident `audit.jsonl`, official invoice, and priority support).
- **Enterprise Site / Custom Xinchuang Builds / OEM**: Custom quote (`admin@fwpt.cn`).

### 3. HarmonyOS PC Positioning
The Huawei AppGallery HarmonyOS PC edition is distributed free with zero IAP and zero network permissions, and supports importing offline Ed25519 `.cdlic` commercial certificates locally inside the About dialog for enterprise compliance verification.
