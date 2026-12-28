# ClearDiff Commercial Checkout & Ed25519 License Server

零第三方依赖的商业下单、自动签发与离线 Ed25519 授权证书服务端，支持多币种国际支付网关（微信支付 / 支付宝 / Stripe / Paddle / PayPal）、SQLite WAL 高并发持久化引擎、自动化证书邮件投递与用户自助授权找回 / 设备解绑。

## 商业定价档位（CNY / USD / EUR）

| 方案 ID | 币种 | 名称 | 价格 | 授权权益 |
| :--- | :--- | :--- | :--- | :--- |
| `pro_yearly` | CNY | 个人商业 Pro · 按年订阅 | **¥29 / 年** | 按用户授权（个人最多 3 台电脑），累计满 3 年自动升级永久版 |
| `pro_lifetime` | CNY | 个人商业 Pro · 永久买断 | **¥79** | 一次买断永久使用（个人最多 3 台电脑），含 v1.x 全系列更新与 1 年跨大版本维护 |
| `team_seat` | CNY | 团队商业版（含无头 CLI） | **¥199 / 席位** | 永久买断，支持 1–200 席位，含无头 CI/CD CLI 许可、企业策略管控与审计套件 |
| `pro_yearly_usd` / `pro_yearly_eur` | USD / EUR | Personal Pro · Yearly | **$4.99 / €4.99 / yr** | Per-user license (up to 3 personal machines), 3 years auto-upgrades to Lifetime |
| `pro_lifetime_usd` / `pro_lifetime_eur` | USD / EUR | Personal Pro · Lifetime | **$12.99 / €12.99** | One-time perpetual license with offline `.cdlic` certificate |
| `team_seat_usd` / `team_seat_eur` | USD / EUR | Team Commercial · Perpetual Seat | **$29.00 / €29.00 / seat** | Perpetual team seat including headless CI/CD CLI, enterprise policy & audit log |

支持 `GET /api/v1/plans?currency=CNY|USD|EUR|ALL` 按币种筛选定价目录。

## 快速命令

```bash
# 1. 运行单元测试
node --test server/license_server.test.mjs

# 2. 生成离线 Ed25519 密钥对（私钥仅保存在受保护目录）
node server/license_server.mjs --keygen > cleardiff_license_keys.json

# 3. 命令行直接签发企业/团队/个人离线 .cdlic 证书
node server/license_server.mjs --issue \
  --key-file /path/to/cleardiff_license_keys.json \
  --edition enterprise \
  --licensee "某某研发中心" \
  --email "it@example.cn" \
  --seats 0 \
  --out enterprise.cdlic

# 4. 启动 HTTP 服务（挂载至 Nginx /cleardiff-api/）
CLEARDIFF_LICENSE_KEY_FILE=/secrets/cleardiff_license_keys.json \
CLEARDIFF_ADMIN_TOKEN=your-strong-admin-token \
CLEARDIFF_WEBHOOK_SECRET=your-payment-hmac-secret \
CLEARDIFF_STORAGE_BACKEND=sqlite \
CLEARDIFF_FLOATING_LEASE_SEC=900 \
PORT=8790 \
node server/license_server.mjs
```

## SQLite WAL 持久化存储引擎（`server/storage.mjs`）

- 默认使用内置 SQLite 持久化引擎，自动在 `<CLEARDIFF_DATA_DIR>/cleardiff_licenses.db` 开启 `PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;`。
- 规范化索引表结构：`meta`、`orders`、`licenses`、`devices`、`seat_leases`、`invoices`、`webhook_events`、`recovery_codes`、`revoked`、`refunds`，所有写入按行事务落盘，彻底避免全账本同步重写阻塞事件循环。
- **零数据丢失自动迁移**：首次启动时若 SQLite 数据库为空且存在历史 `<dataDir>/ledger.json`（或 `cleardiff_ledger.json`），自动在单个事务内无损导入全部数据并将旧文件归档为 `<file>.migrated.bak`。
- **兼容降级**：可通过 `CLEARDIFF_STORAGE_BACKEND=json` 切换至原子异步 JSON 存储（旧版运行时不支持内置 SQLite 时亦会自动平滑降级）。

## 统一收银台与国际支付网关（`server/payment_gateways.mjs`）

- `POST /api/v1/checkout`（兼容 `POST /api/v1/orders/create`）— 支持 `paymentMethod: "wechat" | "alipay" | "stripe" | "paddle" | "paypal"` 与多币种方案校验。
- `POST /api/v1/checkout/paypal/capture` — 凭 `X-Order-Token` 捕获已完成授权的 PayPal 订单，严格校验币种与金额后自动签发 `.cdlic` 证书。
- `POST /api/v1/webhooks/stripe` — 校验 `Stripe-Signature`（`t=...,v1=...` HMAC-SHA256 恒时比对 + ±300s 防重放），严格校验 `currency` 与 `amount_total`，支付成功自动发证并异步发送邮件，退款自动吊销证书。
- `POST /api/v1/webhooks/paddle` — 校验 `Paddle-Signature`（`ts=...;h1=...` HMAC-SHA256 恒时比对 + ±300s 防重放），严格校验 `currency_code` 与 `grand_total`，自动发证 / 退款吊销。
- `POST /api/v1/webhooks/paypal` — 校验 PayPal 传输头、时间窗、受信任证书域名防 SSRF，并调用官方 `/v1/notifications/verify-webhook-signature` 验签，严格校验币种与金额。

| 网关 | 环境变量 |
| :--- | :--- |
| Stripe | `STRIPE_SECRET_KEY`、`STRIPE_WEBHOOK_SECRET`、`STRIPE_SUCCESS_URL`、`STRIPE_CANCEL_URL` |
| Paddle | `PADDLE_API_KEY`、`PADDLE_WEBHOOK_SECRET`、`PADDLE_ENV` (`live` \| `sandbox`)、`PADDLE_CHECKOUT_URL`、`PADDLE_PRICE_MAP_JSON` |
| PayPal | `PAYPAL_CLIENT_ID`、`PAYPAL_CLIENT_SECRET`、`PAYPAL_WEBHOOK_ID`、`PAYPAL_ENV` (`live` \| `sandbox`)、`PAYPAL_RETURN_URL`、`PAYPAL_CANCEL_URL` |

## 事务邮件投递与自助找回 / 设备解绑（`server/mailer.mjs`）

- **自动发证邮件**：任意支付渠道确认收款签发证书后，异步向订单联系邮箱发送带 `ClearDiff-License.cdlic` 附件的 MIME 多部分邮件，不阻塞 Webhook 响应。
- **传输方式优先级**：
  1. 原生 SMTP over TLS (465) 或 STARTTLS (587)（支持 `AUTH PLAIN` / `AUTH LOGIN`、超时保护、严格拦截 CRLF/NUL 邮件头注入）；环境变量：`CLEARDIFF_SMTP_HOST`、`CLEARDIFF_SMTP_PORT`、`CLEARDIFF_SMTP_USER`、`CLEARDIFF_SMTP_PASS`、`CLEARDIFF_SMTP_FROM`。
  2. HTTP 邮件 Webhook 回退（SSRF 校验 + `X-ClearDiff-Mail-Signature` HMAC-SHA256 签名）；环境变量：`CLEARDIFF_MAIL_WEBHOOK_URL`、`CLEARDIFF_MAIL_WEBHOOK_SECRET`。
  3. 两者均未配置时安全降级为无阻塞日志记录（`status: "skipped_unconfigured"`）。
- **用户自助找回与设备解绑 API**（全接口按 IP 与邮箱双重限流）：
  - `POST /api/v1/self-service/request-code` — 提交 `{ email }`，生成 6 位一次性验证码（10 分钟有效、SQLite 仅存 SHA-256 哈希、最多 5 次验证尝试）并发送邮件；响应严格防邮箱枚举（不泄露邮箱是否存在）。
  - `POST /api/v1/self-service/recover` — 提交 `{ email, code, resendEmail? }`，验码通过后返回该邮箱下全部有效授权、`.cdlic` 离线证书及已绑定设备 / 浮动席位列表（可选重发证书邮件）。
  - `POST /api/v1/self-service/unbind-device` — 提交 `{ email, code, licenseId, deviceId }`，校验邮箱归属权与验证码后立即解绑指定旧设备与浮动席位，并消费一次性验证码防重放。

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
