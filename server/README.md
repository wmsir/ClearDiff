# ClearDiff Commercial Checkout & Ed25519 License Server

零第三方依赖的 Node.js (≥ 20) 商业下单、自动签发与离线 Ed25519 授权证书服务端，与桌面端 `crates/cleardiff-core/src/license.rs` 签名格式完全一致。

## 商业定价档位

| 方案 ID | 名称 | 价格 | 授权权益 |
| :--- | :--- | :--- | :--- |
| `pro_yearly` | 个人商业 Pro · 按年订阅 | **¥29 / 年** | 按用户授权（个人最多 3 台电脑），累计满 3 年自动升级永久版 |
| `pro_lifetime` | 个人商业 Pro · 永久买断 | **¥79** | 一次买断永久使用（个人最多 3 台电脑），含 v1.x 全系列更新与 1 年跨大版本维护 |
| `team_seat` | 团队商业版（含无头 CLI） | **¥199 / 席位** | 永久买断，支持 1–200 席位，含无头 CI/CD CLI 许可、企业策略管控与审计套件 |

## 快速命令

```bash
# 1. 运行单元测试
node --test server/license_server.test.mjs

# 2. 生成离线 Ed25519 密钥对（私钥仅保存在受保护目录，公钥写入 crates/cleardiff-core/src/license.rs）
node server/license_server.mjs --keygen > cleardiff_license_keys.json

# 3. 命令行直接签发企业/团队/个人离线 .cdlic 证书
node server/license_server.mjs --issue \
  --key-file /path/to/cleardiff_license_keys.json \
  --edition enterprise \
  --licensee "某某信创研发中心" \
  --email "it@example.cn" \
  --seats 0 \
  --out enterprise.cdlic

# 4. 启动 HTTP 服务（挂载至 Nginx /cleardiff-api/）
CLEARDIFF_LICENSE_KEY_FILE=/secrets/cleardiff_license_keys.json \
CLEARDIFF_ADMIN_TOKEN=your-strong-admin-token \
CLEARDIFF_WEBHOOK_SECRET=your-payment-hmac-secret \
PORT=8790 \
node server/license_server.mjs
```
