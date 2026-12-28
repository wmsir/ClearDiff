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
CLEARDIFF_FLOATING_LEASE_SEC=900 \
PORT=8790 \
node server/license_server.mjs
```

## 团队席位与企业浮动授权池 API

支持固定绑定（`mode: "fixed"`）与企业浮动席位租约（`mode: "floating"`，默认 15 分钟滑动过期，可通过 `CLEARDIFF_FLOATING_LEASE_SEC` 配置），自动定期回收超时失联的浮动租约：

- `POST /api/v1/seats/checkout` — 提交 `{ licenseToken | activationCode, deviceId, deviceName, appVersion, mode }`；校验签名与吊销状态，强制执行席位上限（满额返回 `HTTP 409` `{ error: "SEATS_EXHAUSTED", seatsTotal, seatsUsed, activeDevices }` 脱敏摘要），签发 Ed25519 签名租约（`CLEARDIFF_LEASE1.<payload>.<sig>`）。
- `POST /api/v1/seats/heartbeat` — 凭有效 `leaseToken` 或 `licenseToken` 续签活跃浮动租约的滑动到期时间。
- `POST /api/v1/seats/release` — 立即释放指定设备席位（须校验匹配的 `licenseId` + `deviceId` 与有效 `leaseToken` / `licenseToken`，防止未授权踢出他人席位）。
- `GET /api/v1/seats/status` — 凭 `X-License-Token`（返回脱敏设备摘要）或管理员 Bearer 鉴权（返回完整设备列表）查询席位使用概览。
- `POST /api/v1/admin/seats/revoke-device` — 管理员强制释放指定设备的席位占用。

## 离线可验签证书吊销列表（Signed CRL）

- `GET /api/v1/license/crl` — 返回 `{ version, generatedAt, revokedLicenseIds, signatureHex }`，使用服务端 Ed25519 私钥对规范化字符串 `CLEARDIFF_CRL1\n<version>\n<generatedAt>\n<id1>\n...` 签名；桌面客户端拉取后可完全离线验签并缓存于本地工作区（带单调递增 `version` 防回滚校验）。

## 电子发票（数电票）外部服务商适配器（`server/einvoice_adapter.mjs`）

未配置外部环境变量时，开票申请自动回退至既有 `pending_manual` 人工开票队列，零报错阻断。配置以下环境变量后，自动对开票请求进行 SSRF 安全校验、超时保护与 HMAC-SHA256 签名投递，并通过 `POST /api/v1/webhooks/einvoice` 回调自动回写发票号码、PDF/OFD 下载地址并标记已开具：

| 环境变量 | 说明 |
| :--- | :--- |
| `CLEARDIFF_EINVOICE_API_URL` | 数电票服务商开票接口 HTTPS 地址（强制禁止内网/环回/元数据 SSRF 地址） |
| `CLEARDIFF_EINVOICE_API_KEY` | 服务商接口密钥（`Authorization: Bearer` / `X-Api-Key`） |
| `CLEARDIFF_EINVOICE_HMAC_SECRET` | 请求出站签名与 `POST /api/v1/webhooks/einvoice` 回调验签共享 HMAC-SHA256 密钥 |
| `CLEARDIFF_EINVOICE_TAX_ID` | 销方纳税人识别号 |
| `CLEARDIFF_EINVOICE_TIMEOUT_MS` | 可选出站超时时间（毫秒，默认 `10000`） |
