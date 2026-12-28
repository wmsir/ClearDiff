# ClearDiff 国产信创与低版本 Linux 兼容打包套件

本目录提供 **明镜比对 ClearDiff** 面向国产桌面操作系统与存量低 glibc Linux 环境的标准化打包脚本与容器定义，覆盖：

- **统信 UOS（Desktop V20 / V25）**：应用商店标准 `/opt/apps/cn.fwpt.cleardiff` 目录规范 `.deb` 打包脚本与 **如意玲珑（Linyaps）** 清单。
- **银河麒麟（KylinOS Desktop V10 SP1 / V11）**：商店规范 `.deb`、KySec 安全完整性清单（`kysec-manifest.json` + `DEBIAN/md5sums`）与可选包签名钩子。
- **龙芯 LoongArch64（3A5000 / 3A6000）**：交叉编译容器及 `.deb` / `.rpm` / `.AppImage` 一键打包脚本。
- **低版本 glibc（Debian 11 / glibc 2.31）**：面向存量政企信创环境的兼容性构建容器与 `GLIBC_2.31` 符号上限审计工具。

---

## 1. 统信 UOS 打包（`.deb` 与如意玲珑）

### 1.1 生成 UOS 应用商店 `.deb`

```bash
bash packaging/xinchuang/uos/build-uos-deb.sh \
  --binary /path/to/ClearDiff \
  --arch amd64 \
  --out-dir dist-xinchuang/uos
```

参数说明：
- `--arch` 支持 `amd64`、`arm64`、`loong64`。
- 脚本会自动按 `/opt/apps/cn.fwpt.cleardiff/` 结构写入 `info`（基于 `info.template.json`）、`entries/applications/cn.fwpt.cleardiff.desktop`、多尺寸应用图标与 `files/bin/ClearDiff`，并生成 `.sha256` 校验文件。

校验生成包：

```bash
dpkg-deb --info dist-xinchuang/uos/cn.fwpt.cleardiff_*_uos_*.deb
dpkg-deb --contents dist-xinchuang/uos/cn.fwpt.cleardiff_*_uos_*.deb
```

### 1.2 如意玲珑（Linyaps）打包

在已安装 `ll-builder` 的统信 UOS / deepin 环境中执行：

```bash
CLEARDIFF_BIN=/path/to/ClearDiff ll-builder build -f packaging/xinchuang/uos/linglong.yaml
ll-builder export -f packaging/xinchuang/uos/linglong.yaml
```

---

## 2. 银河麒麟 KylinOS 打包（`.deb` + KySec 清单）

```bash
bash packaging/xinchuang/kylin/build-kylin-deb.sh \
  --binary /path/to/ClearDiff \
  --arch arm64 \
  --out-dir dist-xinchuang/kylin
```

可选参数 `--sign-key <GPG_KEY_ID>` 会在系统存在 `debsigs` 或 `gpg` 时自动对产物执行签名。生成包内置 `/opt/apps/cn.fwpt.cleardiff/meta/kysec-manifest.json`（含主程序真实 SHA-256 摘要）及 `DEBIAN/md5sums`，满足麒麟安全管控与商店审核要求。

---

## 3. 龙芯 LoongArch64 打包（`.deb` / `.rpm` / `.AppImage`）

### 3.1 在龙芯原生主机上直接构建与打包

```bash
bash packaging/xinchuang/loongarch64/build-loongarch64.sh --out-dir dist-xinchuang/loongarch64
```

### 3.2 在 x86_64 主机上使用容器交叉编译

```bash
docker build \
  -f packaging/xinchuang/loongarch64/Dockerfile.loongarch64 \
  -t cleardiff-loongarch64 .

docker run --rm \
  -v "$PWD:/workspace" \
  -v "/path/to/loongarch64-sysroot:/opt/loongarch64-sysroot:ro" \
  cleardiff-loongarch64 --out-dir dist-xinchuang/loongarch64
```

若已有预编译的龙芯二进制文件，可直接跳过编译阶段仅打包：

```bash
bash packaging/xinchuang/loongarch64/build-loongarch64.sh \
  --binary /path/to/ClearDiff-loongarch64 \
  --out-dir dist-xinchuang/loongarch64
```

---

## 4. 低版本 glibc 2.31 兼容构建与符号验证

针对存量 UOS V20 / Kylin V10 SP1 / Debian 11 / Ubuntu 20.04 等 `glibc 2.31` 环境：

```bash
docker build \
  -f packaging/xinchuang/linux-compat/Dockerfile.glibc231 \
  -t cleardiff-glibc231 .

docker run --rm -v "$PWD:/workspace" cleardiff-glibc231
```

容器内置 `/usr/local/bin/check-glibc-ceiling <binary> 31`，通过 `objdump -T` 检查所有动态符号依赖不超过 `GLIBC_2.31`。

> 更多桌面版本下载与企业离线部署文档请访问：<https://fwpt.cn/cleardiff.html>
