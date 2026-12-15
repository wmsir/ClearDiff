# 明镜比对 ClearDiff 最终用户许可协议（EULA）、账号条款、升级与退款政策

> **生效日期 / Effective Date**：2026 年 12 月 13 日（December 13, 2026）  
> **版权与运营主体 / Licensor & Operator**：包头市青山区精诚科创网络科技工作室（统一社会信用代码：`92150204MA7N301753`，品牌：`FWPT.CN / 明镜比对 ClearDiff`）  
> **官方网站**：https://fwpt.cn/cleardiff.html ｜ **帮助文档**：https://fwpt.cn/cleardiff-docs.html ｜ **在线协议**：https://fwpt.cn/cleardiff-terms.html ｜ **隐私政策**：https://fwpt.cn/cleardiff-privacy.html  
> **技术支持与商务联系**：`admin@fwpt.cn`

---

## 一、授权范围、离线数字证书与版本边界（License Scope）

1. **非商业免费使用（PolyForm Noncommercial 1.0.0）**  
   新发布版本默认严格依据 [LICENSE](./LICENSE)（PolyForm Noncommercial License 1.0.0 原文）向个人学习、学术研究、非营利组织、政府/学校/公立科研非商业用途及严格无商业目的的个人用户免费开放源码与二进制安装包。  
   > **历史版本说明**：`v1.0.16` 及之前公开发布的历史版本永久保留其发布时所附带的 MIT 许可；许可调整仅约束后续新发布版本。

2. **商业授权、明码标价与离线 Ed25519 数字证书**  
   任何营利性组织或个人将本软件用于企业内部日常研发/运维/办公生产、商业项目交付、CI/CD 自动化流水线（无头 CLI）、商业打包分发、OEM/白标集成或通过广告/内购/订阅/付费下载变现的，均须取得商业授权（个人商业 Pro 年付 ¥29/年 或 永久买断 ¥79、团队商业版 ¥199/席位、企业站点与信创定制服务，详见 [COMMERCIAL-LICENSE.md](./COMMERCIAL-LICENSE.md)）。
   - 官网在线购买付款确认后将自动签发 **Ed25519 离线签名证书（`.cdlic` / `CLEARDIFF1.` 令牌）**，客户端内置只读公钥在本地离线验签，默认无需向外部授权服务器回传硬件指纹或账号信息。
   - **个人 Pro 年付满 3 年自动转永久**：同一持有人累计购置并实付满 3 个年度周期的个人 Pro 商业授权，将在第 3 年起自动升级为对应主版本永久买断授权（最多用于本人 3 台设备）。
   - **鸿蒙 PC 版说明**：华为应用市场上架的鸿蒙 PC 版为免费无内购（无 IAP）、零网络权限版本，企业商用时可直接离线导入官网签发的 `.cdlic` 商业证书用于合规核验。

3. **禁止行为与转让限制**  
   - 未经书面许可，不得出租、转售、公开分发或向未授权第三方共享商业授权证书（`.cdlic`），不得伪造授权证书或去除版权与第三方开源声明。
   - 合法取得的商业单用户授权可在持有人本人更换设备时迁移至本人新设备（个人 Pro 最多同时安装于本人 3 台设备）；未经版权方书面同意不得转让给其他自然人或法人主体。

---

## 二、FWPT OneID 账号与意见反馈服务条款（Optional Account & Feedback Terms）

1. **自愿注册原则**：FWPT OneID 通行证仅作为桌面端**可选**扩展服务用于意见反馈提交、官方回复追踪及跨 FWPT 平台协同。您无需注册或登录账号即可完整离线使用明镜比对全部核心对比、合并与报告能力；鸿蒙 PC 版不接入任何联网账号或反馈功能。
2. **账号安全与凭据保护**：注册 OneID 时您应提供真实有效的用户名与电子邮箱，并妥善保管密码。桌面端采用操作系统凭据库（Windows 凭据管理器 / macOS 钥匙串 / Linux 密钥环）安全存储登录令牌，便携模式仅驻留内存并在退出后清除；您不得借用、转让账号或利用意见反馈提交违法、侵权或垃圾内容。
3. **反馈内容授权**：为排查缺陷、改进产品并向您回复处理进度，您授权我们在合理范围内查阅与流转您主动提交的意见反馈及勾选附带的脱敏环境摘要。
4. **随时自助注销与数据保存期限**：您可随时在客户端「账号与反馈 → 账号安全 → 永久注销账号」自助永久注销，或发送邮件至 `admin@fwpt.cn` 协助注销。注销后登录令牌立即失效，个人账号资料及反馈中的个人标识在 **15 个工作日** 内永久删除或不可逆匿名化；完整数据保存期限表见 [隐私政策](https://fwpt.cn/cleardiff-privacy.html)。已合法购得的离线 `.cdlic` 商业证书与依法留存的订单/发票凭证不受账号注销影响。

---

## 三、本地及远程文件操作安全、企业策略管控与责任上限（Safety & Liability Cap）

1. **本地与远程操作风险告知**  
   ClearDiff 的文件夹同步、镜像清理、三方文件夹合并、文本/表格/十六进制原地编辑保存、重命名、打补丁、删除以及桌面端主动发起的远程对比与同步（FTP/FTPS、SFTP、WebDAV、S3）会直接写入或删除您主动选定的本地或远程目标文件。执行批量写操作前请务必核对预览清单并提前备份关键数据。

2. **企业 IT 策略与本地操作审计**  
   企业 IT 管理员可通过机器级 `policy.json` 锁定关闭自动更新（同时自动关闭匿名版本统计与在线证书核验）、禁用永久删除或强制开启防篡改哈希链本地审计日志（`audit.jsonl`）。所有审计日志均仅保存在本机或企业指定本地目录，绝不自动上传至版权方。

3. **免责与责任上限**  
   本软件按“现状（AS IS）”提供，不附带任何明示或默示的适销性、特定用途适用性或零缺陷保证。在适用法律允许的最大范围内，版权方不对因用户误操作、第三方远程服务故障、硬件损坏、操作系统故障或不可抗力导致的间接损失、业务中断、利润损失或数据丢失承担赔偿责任。  
   对于已购商业授权用户，版权方在本协议项下承担的累计赔偿总额上限不超过该用户就当前授权周期实际向版权方支付的授权费用。

---

## 四、升级政策、退款政策与证书吊销机制（Upgrade, Refund & Revocation）

- **同主版本免费升级**：同一主版本号内（例如 `v1.x.y`）的缺陷修复、安全更新与功能优化对当前已购商业授权用户免费提供；跨主版本升级按维护期政策执行。
- **14 日质量退款保障**：自商业订单付款之日起 **14 个自然日内**，若因本软件自身重大缺陷导致在官方支持的操作系统版本上无法安装、无法启动或核心功能无法运行，且经技术支持（`admin@fwpt.cn`）确认在 **7 个工作日内** 无法提供有效修复或可行规避方案的，您可凭订单编号与付款凭证申请 **100% 全额退款**（已开具发票的须配合办理红字冲销）。
- **退款吊销机制（离线边界 + 可选在线核验）**：退款完成后，服务端台账立即标记对应 `licenseId` 为已吊销（`Revoked`）并签发 Ed25519 签名吊销回执。纯离线/物理隔离环境不会强制联网校验；联网桌面端支持在「关于」窗口手动点击或通过偏好设置自愿开启定期在线核验，以同步识别并降级已吊销证书。无论设备是否联网，退款后均不得继续将该证书用于商业生产或合规审计，否则构成违约与侵权。

---

## 五、隐私保护、第三方开源声明与法律适用（Privacy, Notices & Governing Law）

- **隐私保护**：全部比对与合并功能 100% 本机计算、绝不上传文件内容；桌面端可选的 OneID 账号/反馈、签名更新、可选匿名版本活跃统计（可在偏好设置关闭）、可选在线吊销核验、直连远程对比及数据保存期限详载于 [隐私政策](https://fwpt.cn/cleardiff-privacy.html)。鸿蒙 PC 版严守零网络权限。
- **第三方开源组件**：完整清单见 [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md) 与 [https://fwpt.cn/cleardiff-notices.html](https://fwpt.cn/cleardiff-notices.html)。
- **法律适用与管辖**：本协议适用中华人民共和国法律；协商不成的，提交版权方所在地（内蒙古自治区包头市青山区）有管辖权的人民法院诉讼解决。

---

## English Summary

ClearDiff is developed and operated by **Baotou Qingshan Jingcheng Kechuang Network Technology Studio (FWPT.CN)** (USCC: `92150204MA7N301753`).

- **License Scope**: Personal, academic, nonprofit, and qualifying public-sector noncommercial use is free verbatim under [PolyForm Noncommercial License 1.0.0](./LICENSE) (`v1.0.16` and earlier remain MIT). Commercial, enterprise, CI/CD headless CLI, OEM, or monetized use requires an offline Ed25519 `.cdlic` Commercial License (Personal Pro ¥29/yr auto-upgrading to perpetual after 3 cumulative years or ¥79 perpetual; Team ¥199/seat perpetual; Enterprise custom).
- **Optional FWPT OneID Account & Feedback (Desktop Only)**: Core comparison & merge features require zero login. Desktop users may optionally sign in with FWPT OneID to submit tracked feedback and read official replies. Credentials are stored in the OS credential vault (RAM-only in portable mode, never written to USB drives). Self-service permanent deletion is available inside the app; personal data is purged or anonymized within 15 business days.
- **Data Safety, Remote Compare & Liability Cap**: Local sync, merge, patch, edit, delete, and user-initiated remote compare/sync (FTP/FTPS, SFTP, WebDAV, S3) modify targets you choose. Always review previews and keep backups. Aggregate liability for paid licenses is capped at fees paid for the current term.
- **Upgrades, Refunds & Revocation**: `v1.x` updates are free. Full refund within 14 calendar days for verified unresolved critical defects (within 7 business days). Refunded certificates are revoked in the official ledger; offline air-gapped clients are never forced online, while desktop clients support optional signed online revocation checks, and continued commercial use of a refunded license is prohibited.
- **Privacy & Governing Law**: Full retention schedule & disclosures at https://fwpt.cn/cleardiff-privacy.html. HarmonyOS PC edition requests zero network permissions. Governed by PRC law (`admin@fwpt.cn`).
