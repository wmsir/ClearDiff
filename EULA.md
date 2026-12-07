# 明镜比对 ClearDiff 最终用户许可协议（EULA）、升级与退款政策

> **生效日期 / Effective Date**：2026 年 12 月 7 日（December 7, 2026）  
> **版权与运营主体 / Licensor & Operator**：包头市青山区精诚科创网络科技工作室（统一社会信用代码：`92150204MA7N301753`，品牌：`FWPT.CN / 明镜比对 ClearDiff`）  
> **官方网站**：https://fwpt.cn/cleardiff.html ｜ **在线协议**：https://fwpt.cn/cleardiff-terms.html ｜ **隐私政策**：https://fwpt.cn/cleardiff-privacy.html  
> **技术支持与商务联系**：`admin@fwpt.cn`

---

## 一、授权范围与版本边界（License Scope）

1. **非商业免费使用（PolyForm Noncommercial 1.0.0）**  
   自本协议生效起，新发布版本默认依据 [LICENSE](./LICENSE)（PolyForm Noncommercial License 1.0.0）向个人学习、学术研究、非营利组织及严格无商业目的的个人用户免费开放源码与二进制安装包。  
   > **历史版本说明**：`v1.0.16` 及之前公开发布的历史版本永久保留其发布时所附带的 MIT 许可；许可调整仅约束后续新发布版本。

2. **商业使用与企业授权**  
   任何营利性组织或个人将本软件用于企业内部日常研发/运维/办公生产、商业项目交付、CI/CD 自动化流水线（无头 CLI）、商业打包分发、OEM/白标集成或通过广告/内购/订阅/付费下载变现的，均须事先取得版权方书面商业授权或签署收益分成合作协议（详见 [COMMERCIAL-LICENSE.md](./COMMERCIAL-LICENSE.md)）。

3. **禁止行为与转让限制**  
   - 未经书面许可，不得出租、转售、向未授权第三方共享商业授权凭证，不得去除或篡改版权标识及第三方开源许可声明。
   - 合法取得的商业单用户授权可在持有人本人更换电脑时申请换机迁移；未经版权方书面同意不得转让给其他自然人或法人主体。

---

## 二、本地文件操作安全提示与责任上限（Data Safety & Limitation of Liability）

1. **本地操作风险告知**  
   ClearDiff 为纯本地离线工具，其文件夹同步、镜像清理、三方文件夹合并、文本/表格/十六进制原地编辑保存、重命名及删除功能会直接写入或删除您主动选定的本地文件或目录。请在执行批量写操作前务必核对预览清单，并提前备份关键数据（桌面端删除默认进入操作系统回收站/废纸篓，但仍建议做好独立备份）。

2. **免责与责任上限**  
   本软件按“现状（AS IS）”提供，不附带任何明示或默示的适销性、特定用途适用性或零缺陷保证。在适用法律允许的最大范围内，版权方不对因用户误操作、硬件损坏、操作系统故障或不可抗力导致的间接损失、业务中断、利润损失或数据丢失承担赔偿责任。  
   对于已购商业授权用户，版权方在本协议项下承担的累计赔偿总额上限不超过该用户就当前授权周期实际向版权方支付的授权费用。

---

## 三、升级政策（Upgrade Policy）

- **同主版本免费升级**：同一主版本号内（例如 `v1.x.y`）的缺陷修复、安全更新与功能优化对当前已购商业授权用户免费提供。
- **跨主版本升级（Upgrade Protection）**：商业授权如包含 1 年升级维护期，在维护期内发布的跨主版本（如 `v2.0`）可免费升级；维护期满后，已购主版本仍可按对应授权类型继续使用，如需升级至更新主版本可按老客户续费折扣购置。
- **更新通道**：支持通过国内镜像站（`fwpt.cn`）与 GitHub Releases 获取稳定版（`stable`）或预览测试版（`beta`）更新提示；鸿蒙 PC 版仅通过华为应用市场官方渠道更新。

---

## 四、退款政策（Refund Policy）

1. **先验后买**：本软件提供完整的非商业免费评估体验，建议采购商业授权前在目标操作系统及真实样本数据上充分验证兼容性。
2. **14 日质量退款保障**：自商业订单付款之日起 **14 个自然日内**，若因本软件自身重大缺陷导致在官方支持的操作系统版本上无法安装、无法启动或核心功能无法运行，且经技术支持（`admin@fwpt.cn`）确认在 **7 个工作日内** 无法提供有效修复或可行规避方案的，您可凭订单编号与付款凭证申请 **100% 全额退款**。
3. **发票处理**：已开具发票的订单在申请退款前须按税务规定配合办理退票或红字冲销流程。

---

## 五、隐私保护与第三方开源声明（Privacy & Third-Party Notices）

- **隐私保护**：桌面端（Windows / macOS / Linux）与鸿蒙 PC 端均坚持 **100% 本地离线计算、零文件内容上传、零用户行为追踪**。桌面端仅在您未关闭“自动检查更新”时主动访问 `fwpt.cn` / GitHub Releases 公开版本元数据；本地故障日志仅在您主动点击「导出诊断信息」时生成并由您自行决定是否发送。详情见 [隐私政策](https://fwpt.cn/cleardiff-privacy.html)。
- **第三方开源组件**：本软件集成的 Rust Crates 与前端 npm 开源组件版权归原权利人所有，完整清单见 [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md)。

---

## 六、法律适用与争议解决（Governing Law）

本协议的订立、执行、解释与争议解决均适用中华人民共和国法律。如发生争议，双方应先友好协商解决；协商不成的，提交版权方所在地（内蒙古自治区包头市青山区）有管辖权的人民法院诉讼解决。

---

## English Summary

ClearDiff is developed and operated by **Baotou Qingshan Jingcheng Kechuang Network Technology Studio (FWPT.CN)** (USCC: `92150204MA7N301753`).

- **License Scope**: Personal, academic, and nonprofit noncommercial use is free under [PolyForm Noncommercial License 1.0.0](./LICENSE) (`v1.0.16` and earlier releases remain under MIT). Any commercial, enterprise, CI/CD, OEM, or monetized use requires a written Commercial License or Revenue-Sharing Agreement ([COMMERCIAL-LICENSE.md](./COMMERCIAL-LICENSE.md)). Commercial licenses are non-transferable without prior written consent.
- **Data Safety & Liability Cap**: Folder sync, 3-way merge, in-place save, rename, and delete modify local files you explicitly select. Always review previews and keep backups. The software is provided "AS IS"; aggregate liability for paid commercial licenses is capped at the license fees paid for the current term.
- **Upgrade Policy**: Minor and patch releases within the same major version (`v1.x`) are free. Major version upgrades (`v2.0+`) are included during active upgrade protection and discounted thereafter.
- **Refund Policy**: Full refund within 14 calendar days of purchase if a verified critical defect prevents installation or core operation on a supported OS and cannot be resolved within 7 business days.
- **Privacy & Notices**: 100% local offline processing with zero file upload or telemetry; desktop update checks (opt-out in Preferences) only query public release metadata (`fwpt.cn` / GitHub Releases). Full Privacy Policy: https://fwpt.cn/cleardiff-privacy.html. Open-source notices: [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md).
- **Governing Law**: Laws of the People's Republic of China. Support: `admin@fwpt.cn`.
