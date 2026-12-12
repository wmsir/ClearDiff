# 明镜比对 ClearDiff 企业内网、安全管控与批量部署指南

> 适用对象：企业 IT 运维管理员、研发效能团队、内网/离线机房与国产信创部署负责人  
> 商业授权与企业定制支持：`admin@fwpt.cn` ｜ 官方文档站：https://fwpt.cn/cleardiff-docs.html ｜ 产品官网：https://fwpt.cn/cleardiff.html

---

## 一、Windows 静默安装与批量分发（x64 / ARM64 · MSI / NSIS / GPO / SCCM）

### 1. 企业 MSI 安装包（推荐用于 AD GPO / SCCM / Intune）

ClearDiff Release 产物包含 Windows x64 标准 Windows Installer `.msi` 安装包（`ClearDiff_<version>_x64_en-US.msi`），支持全静默安装与全机器部署（Windows ARM64 设备请使用下方 `arm64-setup.exe /S /allusers` 或 `arm64-portable.exe`）：

```powershell
# Windows x64 全机器静默安装（写入 Program Files，所有用户可用，不弹窗、不自动重启）
msiexec /i "ClearDiff_1.3.0_x64_en-US.msi" /qn ALLUSERS=1 /norestart /l*v "%TEMP%\cleardiff-install.log"

# 静默卸载
msiexec /x "ClearDiff_1.3.0_x64_en-US.msi" /qn /norestart
```

- **AD 组策略（GPO）部署**：在「计算机配置 → 策略 → 软件设置 → 软件安装」中新建程序包，指向共享 UNC 路径下的 `.msi` 并选择「已分配（Assigned）」。
- **Microsoft SCCM / Intune**：创建 Application → Windows Installer (`*.msi`)，自动读取 ProductCode 探测规则，安装命令使用 `msiexec /i ... /qn ALLUSERS=1 /norestart`。

### 2. Windows NSIS 安装包（支持当前用户 / 所有用户双模式）

`ClearDiff_<version>_x64-setup.exe` 与 `ClearDiff_<version>_arm64-setup.exe` 均已开启 `installMode: "both"`：

```powershell
# 静默安装给所有用户（需管理员权限）
.\ClearDiff_1.3.0_x64-setup.exe /S /allusers

# 静默安装给当前用户
.\ClearDiff_1.3.0_x64-setup.exe /S /currentuser
```

---

## 二、离线 Ed25519 商业授权证书批量分发（`license.cdlic`）

ClearDiff 商业授权使用 **Ed25519 离线数字签名证书（`.cdlic` / `CLEARDIFF1.` 令牌）**，客户端内置只读公钥在本地 100% 离线验签，**绝不联网校验服务器或回传机器信息**。

企业 IT 管理员只需通过 GPO / SCCM / Ansible / MDM 将统一采购的团队或站点证书预置到下列机器级目录即可为全机所有用户静默激活：

| 操作系统 | 机器级默认路径（优先级高于个人目录） | 环境变量覆盖（最高优先级） |
| :--- | :--- | :--- |
| **Windows** | `C:\ProgramData\cn.fwpt.cleardiff\license.cdlic` | `CLEARDIFF_LICENSE_PATH` |
| **macOS** | `/Library/Application Support/cn.fwpt.cleardiff/license.cdlic` | `CLEARDIFF_LICENSE_PATH` |
| **Linux / 信创** | `/etc/cleardiff/license.cdlic` | `CLEARDIFF_LICENSE_PATH` |

命令行核验与脚本激活：
```bash
# 核验当前机器商业授权状态（输出 JSON / 可读文本，可用于合规巡检脚本）
ClearDiff --license-status

# 在 CI 或部署脚本中静默导入 .cdlic 证书
ClearDiff --activate-license /etc/cleardiff/license.cdlic
```

---

## 三、企业 IT 策略配置锁（`policy.json`）

为了满足涉密内网、金融与政企终端安全管控要求，ClearDiff 在启动时会只读加载机器级企业策略文件 `policy.json`。策略中设为 `true` 或非空的字段会**自动覆盖并锁定用户偏好设置**（界面中将显示「受企业策略锁定」徽章，终端普通用户无法自行更改）：

- **Windows**：`C:\ProgramData\cn.fwpt.cleardiff\policy.json`
- **macOS**：`/Library/Application Support/cn.fwpt.cleardiff/policy.json`
- **Linux / 信创**：`/etc/cleardiff/policy.json`
- **环境变量覆盖**：`CLEARDIFF_POLICY_PATH=/custom/path/policy.json`

完整 `policy.json` 示例：
```json
{
  "organizationName": "XX 科技集团研发中心",
  "disableUpdateChecks": true,
  "disablePermanentDelete": true,
  "requireCommercialLicense": true,
  "enableAuditLog": true,
  "auditLogPath": "/var/log/cleardiff/audit.jsonl",
  "maxTextFileMb": 128,
  "updateEndpointUrl": ""
}
```

| 策略字段 | 类型 | 说明 |
| :--- | :--- | :--- |
| `organizationName` | `string` | 在界面标题栏/关于页与偏好设置中展示的受管组织名称 |
| `disableUpdateChecks` | `boolean` | 设为 `true` 后强制关闭一切更新检查请求并锁定开关，确保 100% 物理隔离零外联 |
| `disablePermanentDelete` | `boolean` | 设为 `true` 后强制禁止“绕过回收站直接永久删除”选项与 CLI `--permanent-delete` |
| `requireCommercialLicense` | `boolean` | 设为 `true` 后若终端未检测到有效 Ed25519 商业证书，将在界面展示醒目的组织合规横幅 |
| `enableAuditLog` | `boolean` | 设为 `true` 后强制开启防篡改哈希链本地操作审计日志（终端用户不可关闭） |
| `auditLogPath` | `string` | 可选自定义 `audit.jsonl` 输出路径（留空则存入应用数据目录 `audit/audit.jsonl`） |
| `maxTextFileMb` | `number` | 强制统一或限制单文本文件最大读取上限（范围 `16–512` MB，默认 `64` MB） |
| `updateEndpointUrl` | `string` | 可选内网自建镜像更新清单 URL（用于内网私有分发更新） |

---

## 四、防篡改本地操作审计日志（SHA-256 哈希链 `audit.jsonl`）

当用户在「偏好设置」或企业 IT 通过 `policy.json` 开启审计日志后，ClearDiff 会对所有文件写操作（文本保存、文件夹同步、三方文件夹合并、文件删除、授权变更）以 **JSON Lines** 追加记录到 `audit.jsonl`。

每条日志均包含时间戳、操作人（系统登录名）、操作动作、目标路径摘要、执行结果，以及串联上一条记录的 **`prevHash` + `entryHash`（SHA-256 哈希链）**：
- 任何对历史日志行的删改、插入或篡改都会立即破坏哈希链完整性；
- 管理员可在「偏好设置 → 企业策略与操作审计」中一键点击 **「校验哈希链完整性」** 实时查验是否完整可信。

---

## 五、纯离线 / 物理隔离内网的 WebView2 Runtime 准备

Windows 11 默认已预装 Microsoft Edge WebView2 Runtime；对于未预装 WebView2 的 **Windows 10 / Windows Server 2019/2022 离线内网终端**：

1. **方案 A（推荐，体积极小）**：先通过 GPO/SCCM 静默下发微软官方 Evergreen Standalone Installer：
   ```powershell
   .\MicrosoftEdgeWebView2RuntimeInstallerX64.exe /silent /install
   ```
   随后正常分发 ClearDiff `.msi` 或 `-setup.exe`，全程零外网访问。
2. **方案 B（单包内嵌离线 WebView2）**：使用本仓库内置覆盖配置 `src-tauri/tauri.enterprise-offline.conf.json` 通过 GitHub Actions（`workflow_dispatch`）或内网编译机构建自带离线 WebView2 的单包（安装包体积约增加 ~127 MB）。

---

## 六、绿色便携模式与内网禁联

- **绿色便携分发**：分发 `ClearDiff-<version>-windows-x64-portable.exe` / `arm64-portable.exe`，或在 `ClearDiff.exe` 同目录放置空文件 `.cleardiff-portable`，全部配置、证书与日志自动存于同目录 `cleardiff-workspace/`。
- **物理内网禁联**：推荐部署 `policy.json`（`"disableUpdateChecks": true`）彻底锁定零外联。

---

## 七、Linux 与国产信创环境（统信 UOS / 银河麒麟 / 龙芯）

- 标准 GitHub Actions 发布的 Linux `x86_64` 与 `arm64` 安装包（`.deb` / `.rpm` / `.AppImage`）基于 **Ubuntu 22.04** 构建（要求 `glibc >= 2.35` 与 `libwebkit2gtk-4.1`）。
- 针对存量 **统信 UOS 20 / 银河麒麟 V10 / 龙芯 LoongArch64** 的编译基线、应用商店 `/opt/apps/cn.fwpt.cleardiff` 打包规范与信创定制交付说明，请完整参阅 **[docs/XINCHUANG_PACKAGING.md](./XINCHUANG_PACKAGING.md)**。

---

## 八、完整无头 CLI（Headless CI/CD 自动化）

ClearDiff 桌面二进制内置完整无头 CLI，无需 X11 / Wayland / GUI 即可集成至 GitLab CI、Jenkins、GitHub Actions 等自动化流水线：

```bash
# 1. 门禁比对：退出码 0=一致，1=存在差异，2=执行错误
ClearDiff --quiet --exit-code expected/ actual/

# 2. 办公文档与加密 PDF 正文比对（DOCX 含页眉页脚与批注、PPTX 含备注、加密 PDF 支持口令）
ClearDiff --report contract-diff.html --kind document contract_v1.docx contract_v2.docx
ClearDiff --report pdf-diff.html --kind document --pdf-password "secret" spec_v1.pdf spec_v2.pdf

# 3. 无头文件夹同步（支持预演 --dry-run，五种同步模式）
ClearDiff --sync update-lr --dry-run --rules sha256 src/ dst/
ClearDiff --sync mirror-lr --exclude "node_modules,.git" src/ dst/

# 4. 无头三路文本/目录合并（conflict-policy: markers | ours | theirs | fail）
ClearDiff --merge ours.ts base.ts theirs.ts --output merged.ts --conflict-policy fail
ClearDiff --merge dir_ours/ dir_base/ dir_theirs/ --output dir_out/

# 5. 无头 Unified/Git 补丁应用（支持 --dry-run 与输出重定向）
ClearDiff --apply-patch fix.patch target.rs --output target.patched.rs

# 6. Git 引用差异与商业证书巡检
ClearDiff --report pr.patch --kind git /workspace/repo main..HEAD
ClearDiff --license-status
```

> **IDE / 版本控制集成**：配置 VS Code、JetBrains IDE、SVN、TortoiseGit 与 Git Difftool/Mergetool 请见 [docs/IDE_INTEGRATION.md](./IDE_INTEGRATION.md)。  
> **商业授权提示**：将 ClearDiff 及其无头 CLI 用于企业内部生产、批量终端分发或 CI/CD 流水线须具备团队版或企业站点商业授权，详见 [COMMERCIAL-LICENSE.md](../COMMERCIAL-LICENSE.md)。
