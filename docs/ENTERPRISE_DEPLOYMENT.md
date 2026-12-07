# 明镜比对 ClearDiff 企业内网与批量部署指南

> 适用对象：企业 IT 运维管理员、研发效能团队、内网/离线机房部署负责人  
> 商业授权与企业定制支持：`admin@fwpt.cn` ｜ 产品官网：https://fwpt.cn/cleardiff.html

---

## 一、Windows 静默安装与批量分发（MSI / NSIS / GPO / SCCM）

### 1. 企业 MSI 安装包（推荐用于 AD GPO / SCCM / Intune）

ClearDiff Release 产物中包含标准 Windows Installer `.msi` 包（`ClearDiff_<version>_x64_zh-CN.msi` / `en-US.msi`），支持全静默安装与全机器部署：

```powershell
# 全机器静默安装（写入 Program Files，所有用户可用，不弹出交互窗口，不自动重启）
msiexec /i "ClearDiff_1.0.16_x64_en-US.msi" /qn ALLUSERS=1 /norestart /l*v "%TEMP%\cleardiff-install.log"

# 静默卸载
msiexec /x "ClearDiff_1.0.16_x64_en-US.msi" /qn /norestart
```

- **AD 组策略（GPO）部署**：在「计算机配置 → 策略 → 软件设置 → 软件安装」中新建程序包，指向共享 UNC 路径下的 `.msi` 并选择「已分配（Assigned）」。
- **Microsoft SCCM / Endpoint Configuration Manager**：创建 Application → Windows Installer (`*.msi`)，自动读取 ProductCode 探测规则，安装命令使用上方 `msiexec /i ... /qn ALLUSERS=1 /norestart`。

### 2. Windows NSIS 安装包（支持当前用户 / 所有用户双模式）

`ClearDiff_<version>_x64-setup.exe` 已开启 `installMode: "both"`，既支持交互式选择「仅当前用户 / 所有用户」，也支持命令行静默参数：

```powershell
# 静默安装给所有用户（需管理员权限）
.\ClearDiff_1.0.16_x64-setup.exe /S /allusers

# 静默安装给当前用户
.\ClearDiff_1.0.16_x64-setup.exe /S /currentuser
```

---

## 二、纯离线 / 物理隔离内网的 WebView2 Runtime 准备

Windows 11 默认已预装 Microsoft Edge WebView2 Runtime；对于未预装 WebView2 的 **Windows 10 / Windows Server 2019/2022 离线内网终端**，提供以下两种无外网依赖方案：

### 方案 A（推荐，体积极小）：先下发微软官方 WebView2 离线安装包
1. 从微软官方下载 **Evergreen Standalone Installer (x64)**（`MicrosoftEdgeWebView2RuntimeInstallerX64.exe`）；
2. 在内网通过 GPO/SCCM 启动脚本先行静默安装：
   ```powershell
   .\MicrosoftEdgeWebView2RuntimeInstallerX64.exe /silent /install
   ```
3. 随后正常分发 ClearDiff `.msi` 或 `-setup.exe`，全程零外网访问。

### 方案 B：编译单包内嵌离线 WebView2 安装器（企业私有构建）
本仓库已内置企业离线覆盖配置文件 `src-tauri/tauri.enterprise-offline.conf.json`，可在 GitHub Actions（`workflow_dispatch`）或内网编译机通过以下命令产出自带完整离线 WebView2 安装器的单包（安装包体积约增加 ~127 MB）：

```powershell
.\ui\node_modules\.bin\tauri.cmd build --target x86_64-pc-windows-msvc --bundles nsis,msi -c src-tauri/tauri.enterprise-offline.conf.json
```

---

## 三、绿色便携模式与内网禁联（零外网请求）

1. **绿色便携分发**：
   - 直接分发 `ClearDiff-<version>-windows-x64-portable.exe`（文件名包含 `portable` 会自动激活便携模式），或在任意 `ClearDiff.exe` 同目录放置空文件 `.cleardiff-portable`。
   - 所有会话配置、过滤预设与本地日志将保存在同目录 `cleardiff-workspace/`，不写入 `%APPDATA%` 或注册表。
2. **完全禁止启动检查更新（物理内网推荐）**：
   - 在首次启动隐私提示条点击「关闭更新检查」，或在预置模板 `cleardiff-workspace/sessions.json`（或 `%APPDATA%\cn.fwpt.cleardiff\sessions.json`）中配置：
     ```json
     {
       "preferences": {
         "checkUpdates": false,
         "desktopPrivacyAck": true
       }
     }
     ```
   - 关闭后，ClearDiff 桌面端将 **100% 零外网连接**。

---

## 四、Linux 与国产信创环境说明

- **标准构建基线**：当前 GitHub Actions 发布的 Linux 安装包（`.deb` / `.rpm` / `.AppImage`，覆盖 `x86_64` 与 `arm64`）在 **Ubuntu 22.04** 环境中编译，运行时依赖 **`glibc >= 2.35`** 与 **`libwebkit2gtk-4.1`**。
- **国产信创发行版（统信 UOS / 银河麒麟）兼容性提示**：
  - 较新的 UOS / 麒麟版本（基于 Debian 12 / Ubuntu 22.04+ 内核库）可直接测试安装 `.deb` 或 `.AppImage`；
  - 存量 **UOS 20 / 银河麒麟 V10** 系统自带 `glibc` 与 `webkit2gtk-4.0` 版本较低，标准云端包可能因动态库版本不足无法直接运行，需在目标发行版容器/真机环境中实机验证或按企业项目定制编译。
  - **LoongArch64（龙芯）** 与厂商应用商店专用打包格式 / 互认证报告属于企业定制交付项，如需采购支持请联系 `admin@fwpt.cn`。

---

## 五、CI/CD 无头命令行（Headless CLI）集成

ClearDiff 桌面二进制内置无头 CLI，无需 X11 / Wayland / GUI 桌面即可直接用于 GitLab CI、Jenkins、GitHub Actions 等自动化流水线：

```bash
# 门禁比对：退出码 0=一致，1=存在差异，2=执行错误
ClearDiff --quiet --exit-code expected/ actual/

# 生成目录 / 文本 / 表格 / Git 差异 HTML 或 Patch 报告
ClearDiff --report diff-report.html --kind folder --rules sha256 --exclude "node_modules,target" release-a/ release-b/
ClearDiff --report pr.patch --kind git /workspace/repo main..HEAD
```

> **商业授权提示**：将 ClearDiff 及其无头 CLI 用于企业内部生产、批量终端分发或 CI/CD 流水线须事先取得商业授权，详见 [COMMERCIAL-LICENSE.md](../COMMERCIAL-LICENSE.md)。
