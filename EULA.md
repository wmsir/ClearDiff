# 明镜比对 ClearDiff 最终用户许可协议（EULA）、升级与退款政策

> **生效日期 / Effective Date**：2026 年 12 月 12 日（December 12, 2026）  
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
   - 官网在线购买付款确认后将自动签发 **Ed25519 离线签名证书（`.cdlic` / `CLEARDIFF1.` 令牌）**，客户端内置只读公钥在本地离线验签，无需向外部授权服务器回传硬件指纹或账号信息。
   - **个人 Pro 年付满 3 年自动转永久**：同一持有人累计购置并实付满 3 个年度周期的个人 Pro 商业授权，将在第 3 年起自动升级为对应主版本永久买断授权（最多用于本人 3 台设备）。
   - **鸿蒙 PC 版说明**：华为应用市场上架的鸿蒙 PC 版为免费无内购（无 IAP）版本，企业商用时可直接离线导入官网签发的 `.cdlic` 商业证书用于合规核验。

3. **禁止行为与转让限制**  
   - 未经书面许可，不得出租、转售、公开分发或向未授权第三方共享商业授权证书（`.cdlic`），不得伪造授权证书或去除版权与第三方开源声明。
   - 合法取得的商业单用户授权可在持有人本人更换设备时迁移至本人新设备（个人 Pro 最多同时安装于本人 3 台设备）；未经版权方书面同意不得转让给其他自然人或法人主体。

---

## 二、本地文件操作安全、企业策略管控与责任上限（Safety & Liability Cap）

1. **本地操作风险告知**  
   ClearDiff 为纯本地离线工具，其文件夹同步、镜像清理、三方文件夹合并、文本/表格/十六进制原地编辑保存、重命名、打补丁及删除功能会直接写入或删除您主动选定的本地文件或目录。请在执行批量写操作前务必核对预览清单，并提前备份关键数据（桌面端删除默认进入操作系统回收站/废纸篓，但仍建议做好独立备份）。

2. **企业 IT 策略与本地操作审计**  
   企业 IT 管理员可通过机器级 `policy.json` 锁定关闭自动更新、禁用永久删除或强制开启防篡改哈希链本地审计日志（`audit.jsonl`）。所有审计日志均仅保存在本机或企业指定本地目录，绝不自动上传至版权方。

3. **免责与责任上限**  
   本软件按“现状（AS IS）”提供，不附带任何明示或默示的适销性、特定用途适用性或零缺陷保证。在适用法律允许的最大范围内，版权方不对因用户误操作、硬件损坏、操作系统故障或不可抗力导致的间接损失、业务中断、利润损失或数据丢失承担赔偿责任。  
   对于已购商业授权用户，版权方在本协议项下承担的累计赔偿总额上限不超过该用户就当前授权周期实际向版权方支付的授权费用。

---

## 三、升级政策与签名更新（Upgrade Policy）

- **同主版本免费升级**：同一主版本号内（例如 `v1.x.y`）的缺陷修复、安全更新与功能优化对当前已购商业授权用户免费提供。
- **跨主版本升级（Upgrade Protection）**：商业买断授权如包含 1 年升级维护期，在维护期内发布的跨主版本（如 `v2.0`）可免费升级；维护期满后，已购主版本仍可永久继续使用，如需升级至更新主版本可按老客户续费折扣购置。
- **加密签名一键更新**：桌面端支持通过国内镜像站（`fwpt.cn`）与 GitHub Releases 获取稳定版（`stable`）或预览测试版（`beta`）更新，并在检测到官方 Ed25519 签名更新清单后支持客户端内一键校验下载安装；用户可随时在偏好设置中关闭自动检查更新。鸿蒙 PC 版仅通过华为应用市场官方渠道更新。

---

## 四、退款政策（Refund Policy）

1. **先验后买**：本软件提供完整的非商业免费评估体验，建议采购商业授权前在目标操作系统及真实样本数据上充分验证兼容性。
2. **14 日质量退款保障**：自商业订单付款之日起 **14 个自然日内**，若因本软件自身重大缺陷导致在官方支持的操作系统版本上无法安装、无法启动或核心功能无法运行，且经技术支持（`admin@fwpt.cn`）确认在 **7 个工作日内** 无法提供有效修复或可行规避方案的，您可凭订单编号与付款凭证申请 **100% 全额退款**（退款后对应 `.cdlic` 证书失效）。
3. **发票处理**：已开具发票的订单在申请退款前须按税务规定配合办理退票或红字冲销流程。

---

## 五、隐私保护与第三方开源声明（Privacy & Third-Party Notices）

- **隐私保护**：桌面端（Windows / macOS / Linux）与鸿蒙 PC 端均坚持 **100% 本地离线计算、零文件内容上传、零用户行为追踪**。桌面端仅在您未关闭“自动检查更新”时主动访问 `fwpt.cn` / GitHub Releases 公开版本元数据；本地滚动日志、诊断包与可选 `audit.jsonl` 审计日志仅保存在本机并完全由您掌控。详情见 [隐私政策](https://fwpt.cn/cleardiff-privacy.html)。
- **第三方开源组件**：本软件集成的 Rust Crates 与前端 npm 开源组件版权归原权利人所有，完整清单见 [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md) 或官网 [https://fwpt.cn/cleardiff-notices.html](https://fwpt.cn/cleardiff-notices.html)。

---

## 六、法律适用与争议解决（Governing Law）

本协议的订立、执行、解释与争议解决均适用中华人民共和国法律。如发生争议，双方应先友好协商解决；协商不成的，提交版权方所在地（内蒙古自治区包头市青山区）有管辖权的人民法院诉讼解决。

---

## English Summary

ClearDiff is developed and operated by **Baotou Qingshan Jingcheng Kechuang Network Technology Studio (FWPT.CN)** (USCC: `92150204MA7N301753`).

- **License Scope**: Personal, academic, nonprofit, and qualifying public-sector noncommercial use is free verbatim under [PolyForm Noncommercial License 1.0.0](./LICENSE) (`v1.0.16` and earlier remain MIT). Commercial, enterprise, CI/CD headless CLI, OEM, or monetized use requires a Commercial License (offline Ed25519 `.cdlic` certificate; Personal Pro ¥29/yr auto-upgrading to perpetual after 3 cumulative years or ¥79 perpetual; Team ¥199/seat perpetual; Enterprise custom — see [COMMERCIAL-LICENSE.md](./COMMERCIAL-LICENSE.md)).
- **Data Safety, Policy & Liability Cap**: Local sync, merge, patch, edit, and delete modify local files you choose. Optional enterprise `policy.json` and local hash-chained `audit.jsonl` stay strictly on-device. Software is provided "AS IS"; aggregate liability for paid licenses is capped at the fee paid for the current term.
- **Upgrade & Refund Policy**: Minor/patch releases within the same major version (`v1.x`) are free. Full refund within 14 calendar days if a verified critical defect prevents operation on a supported OS and cannot be resolved within 7 business days.
- **Privacy & Notices**: 100% local offline processing with zero file uploads or telemetry; optional signed update checks query `fwpt.cn` / GitHub Releases and can be disabled in Preferences or locked off by `policy.json`. Privacy: https://fwpt.cn/cleardiff-privacy.html. Notices: [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md).
- **Governing Law**: Laws of the People's Republic of China. Support: `admin@fwpt.cn`.
