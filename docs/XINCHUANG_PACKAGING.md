# 国产信创系统编译与商店打包指南（统信 UOS / 银河麒麟 / 龙芯 LoongArch）

> 适用对象：政企信创适配工程师、内网私有化构建管理员、国产操作系统桌面交付团队  
> 商务与信创定制构建支持：`admin@fwpt.cn` ｜ 官方文档站：https://fwpt.cn/cleardiff-docs.html

---

## 一、标准发行包与存量信创系统的兼容性边界

明镜比对 ClearDiff 开源 CI（GitHub Actions）自动发布的 Linux 安装包（`x86_64` 与 `arm64`，提供 `.deb` / `.rpm` / `.AppImage`）基于 **Ubuntu 22.04 LTS** 编译，其动态库基线为：

- `glibc >= 2.35`
- `libwebkit2gtk-4.1`（及 `libgtk-3-0` / `libayatana-appindicator3-1`）

下表如实说明不同信创发行版的直接安装兼容性与推荐构建方式：

| 发行版与架构 | 典型 `glibc` / WebKit 基线 | 标准云端包兼容性 | 推荐交付方式 |
| :--- | :--- | :--- | :--- |
| **统信 UOS 20（1050–1070）** (`x86_64` / `arm64`) | `glibc 2.28` / `webkit2gtk-4.0` | ❌ 无法直接运行（动态库版本低于基线） | 在 UOS 20 容器/实机中编译并按 `/opt/apps/cn.fwpt.cleardiff` 规范打商店 `.deb` |
| **银河麒麟 V10 SP1** (`x86_64` / `arm64`) | `glibc 2.31` / `webkit2gtk-4.0` | ❌ 无法直接运行 | 在 Kylin V10 容器/实机中编译并打 `.deb`（可选麒麟商店签名） |
| **OpenKylin 2.0 / 基于 Debian 12+ 的新一代 UOS** | `glibc >= 2.36` / `webkit2gtk-4.1` | ✅ 可直接安装标准 `.deb` 或 `.AppImage` | 直接使用 `fwpt.cn` 镜像站标准 Linux `amd64`/`arm64` 安装包 |
| **龙芯 LoongArch64** (`loongarch64-unknown-linux-gnu`) | Loongnix / UOS LoongArch / Kylin LoongArch | ❌ 需原生架构编译 | 在 LoongArch64 机器或官方交叉编译镜像中构建 |
| **飞腾 / 鲲鹏 ARM64（新内核）** | `glibc >= 2.35` | ✅ 可直接安装标准 `arm64` `.deb` / `.rpm` | 直接使用标准 Linux `arm64` 包（旧内核同上实机编译） |

---

## 二、在目标信创环境（UOS 20 / 银河麒麟 V10）中原生编译

若目标系统使用 `webkit2gtk-4.0`（而非 `4.1`），请确认已安装系统开发依赖（以 Debian/UOS/Kylin 为例）：

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential curl wget file pkg-config libssl-dev \
  libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
  libwebkit2gtk-4.1-dev || sudo apt-get install -y libwebkit2gtk-4.0-dev
```

随后安装 Rust 1.82+ 与 Node.js 20+，构建前端与桌面二进制：

```bash
# 1. 构建前端资源
cd ui && npm ci && npm run build && cd ..

# 2. 编译 Release 二进制（或使用 tauri build 生成标准 .deb/.rpm）
cargo build --release --manifest-path src-tauri/Cargo.toml
```

> **提示**：对于仅支持 `webkit2gtk-4.0` 且无法升级到 `4.1` 的极早期 UOS 20 / 银河麒麟 V10 终端，或需交付 **纯无头 CLI**（不依赖任何 GUI / WebKit），可单独以 `cargo build --release --bin ClearDiff` 配合定制特征或联系 `admin@fwpt.cn` 获取由官方维护机打包的专属信创适配版与互认证测试报告。

---

## 三、统信 UOS / 银河麒麟应用商店专用 `.deb` 打包规范

统信 UOS 应用商店与银河麒麟软件商店要求商业软件遵循 `/opt/apps/<appid>/` 目录隔离规范并提供 `info` 清单文件：

```text
cn.fwpt.cleardiff_<version>_<arch>/
├── DEBIAN/
│   └── control
└── opt/
    └── apps/
        └── cn.fwpt.cleardiff/
            ├── info
            ├── entries/
            │   ├── applications/
            │   │   └── cn.fwpt.cleardiff.desktop
            │   └── icons/
            │       └── hicolor/
            │           └── 256x256/apps/cn.fwpt.cleardiff.png
            └── files/
                ├── bin/ClearDiff
                ├── EULA.md
                └── THIRD-PARTY-NOTICES.md
```

### 1. `/opt/apps/cn.fwpt.cleardiff/info` 示例

```json
{
  "appid": "cn.fwpt.cleardiff",
  "name": "明镜比对 ClearDiff",
  "version": "1.3.0.0",
  "arch": ["amd64"],
  "permissions": {
    "autostart": false,
    "notification": false,
    "trayicon": false,
    "clipboard": true,
    "account": false,
    "bluetooth": false,
    "camera": false,
    "audio_record": false,
    "installed_apps": false
  }
}
```

### 2. 配套内网零外联策略（强烈推荐信创单位预置）

打包时可随企业分发脚本一并部署 `/etc/cleardiff/policy.json` 与 `/etc/cleardiff/license.cdlic`，实现：
- 强制锁定关闭自动更新检查（100% 物理隔离内网零外网请求）；
- 禁止永久删除操作（只允许安全回收站删除）；
- 强制开启防篡改 SHA-256 哈希链本地操作审计日志（`audit.jsonl`）。

完整策略字段说明见 [docs/ENTERPRISE_DEPLOYMENT.md](./ENTERPRISE_DEPLOYMENT.md)。

---

## 四、龙芯 LoongArch64 构建说明

1. 准备 LoongArch64 环境（Loongnix 20/25、UOS LoongArch 或官方 `loongarch64` Docker 镜像），安装 Rust `loongarch64-unknown-linux-gnu` 工具链（Rust 1.82+ 已内置 Tier 2 支持）。
2. 确保系统已安装 `libwebkit2gtk-4.1-dev`（或对应系统 WebKit 开发包）与 `libssl-dev`。
3. 依次运行 `cd ui && npm ci && npm run build` 与 `npx @tauri-apps/cli build --target loongarch64-unknown-linux-gnu --bundles deb`。
4. 验证全部核心测试通过：`cargo test --workspace`。

---

## 五、党政机关、高校与信创采购说明

- ClearDiff 默认遵循原版 **PolyForm Noncommercial License 1.0.0**（未修改原文），党政机关、学校、公立科研机构、公共卫生与公共安全机构在符合 PolyForm 非商业条款的前提下可免费使用开源基础版本。
- 面向信创项目验收、国产操作系统定制适配（UOS 20 / 银河麒麟 V10 / 龙芯 LoongArch64）、应用商店签名包、企业 IT 策略锁与审计合规包、原厂互认证报告、正规采购入账授权证书及 SLA 响应支持，均通过 **企业信创定制与技术支持服务合同** 交付，欢迎通过 [https://fwpt.cn/cleardiff.html#support](https://fwpt.cn/cleardiff.html#support) 或 `admin@fwpt.cn` 联系。
