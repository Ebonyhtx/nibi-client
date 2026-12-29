# GPUI Phase 4 发布合规与产物门禁（W4-01 / W4-02 / W4-03 / W4-04 / W4-05）

> 状态：工具链、零 Node / 零 `curl` 门禁、纯 Rust Source Server 独立打包与云端 CI 安装包 E2E（`W4-01`/`W4-03` 自动化侧/`W4-05` 及 `W4-02`/`W4-04` 钩子）已落地（2026-12-29）；真机交互式窗口点验与生产更新 CDN 在线联调（`W4-02`/`W4-03` 真机侧）、付费 Windows Authenticode 证书购置与 macOS 公证（`W4-04` 证书侧）、并行灰度发布（`W4-06`）与旧 Electron 退役（`W4-07`）仍待后续执行。
> 分支：`feat/gpui-desktop`
> 关联文档：
>
> - [`gpui-desktop-migration-plan.md`](./gpui-desktop-migration-plan.md)（§5 Phase 4 与 G4 退出门禁）
> - [`gpui-auto-update-and-packaging.md`](./gpui-auto-update-and-packaging.md)（自动更新器、安装交接与打包配置）
> - [`gpui-phase4-default-switchover.md`](./gpui-phase4-default-switchover.md)（`W4-06` 并行灰度回滚与 `W4-07` 默认切流及旧壳退役门禁）
> - [`gpui-local-handoff.md`](./gpui-local-handoff.md)（本地实机构建、打包与人工点验交接）

## 1. 范围与职责边界

本文档定义 `apps/nibi-desktop-gpui` 在 Phase 4 发布前必须通过的四项工程门禁（`W4-01`、`W4-02`、`W4-04`、`W4-05`），确保在无外部 npm 依赖的前提下，所有发布产物、更新清单、SBOM 与许可声明同源且可独立验证（fail-closed）。

| 任务    | 范围                                                                                                                                   | 唯一权威/工具入口                                                                                                                                                              | 边界与未决项                                                             |
| ------- | -------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------ |
| `W4-01` | Windows NSIS（unsigned beta）、Linux 零 `curl`（`deb`/`rpm`/`pacman`/`AppDir`）暂存打包、自包含 GPUI 图标（`assets/icon.{ico,png}`）与纯 Rust `nibi-rs serve` Source Server 发行包 | [`scripts/gpui-desktop/package.mjs`](../../scripts/gpui-desktop/package.mjs)、[`scripts/gpui-desktop/package-source-server.mjs`](../../scripts/gpui-desktop/package-source-server.mjs)、[`.github/workflows/gpui-desktop-package.yml`](../../.github/workflows/gpui-desktop-package.yml) | macOS 安装包与 Squirrel.Mac 按既定策略延期                               |
| `W4-02` | 更新清单 `latest.yml`（Linux 同步 `latest-linux.yml`）、纯 Rust `reqwest`/`rustls` 流式下载、SHA-512/SHA-256 校验、强更 LKG 与安装交接 | `apps/nibi-desktop-gpui/src/{updater,force_update,update_install}.rs`                                                                                                          | 真实生产更新 CDN 在线联调待执行                                          |
| `W4-03` | 云端 CI 自动化安装包 E2E（Windows NSIS 静默安装/尊重已删桌面快捷方式的覆盖升级/同步 `_?=` 卸载保留用户文件与 `~/.nibi/v2`；Linux `.deb`/`.rpm`/`.pkg.tar.zst` 零 `curl` 与零 Node 静态检查 + `dpkg -i`/升级/`dpkg -r`） | [`scripts/gpui-desktop/verify-installer-e2e.mjs`](../../scripts/gpui-desktop/verify-installer-e2e.mjs)                                                                         | 真机交互式安装向导与生产更新源重启安装联调待实机完成                     |
| `W4-04` | Windows 两段式 Authenticode 签名与可选验签钩子（预签主程序与内核，后签 NSIS 安装包）                                                   | `buildWindowsNsis`（`NIBI_WINDOWS_SIGN_SCRIPT` / `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT`）                                                                                           | 预收入阶段不购买代码签名证书，默认 unsigned beta；证书仅放本机/CI Secret |
| `W4-05` | CycloneDX 1.5 SBOM、统一顶层与随包内核 `LICENSE` / `THIRD-PARTY-NOTICES.txt`、零 Node 暂存门禁（fail-closed 拒绝 `node`/`node.exe`/`*.cjs`）、发布说明三层同源与产物哈希门禁 | [`scripts/gpui-desktop/compliance.mjs`](../../scripts/gpui-desktop/compliance.mjs)                                                                                             | `packages/*` 遗留基线在 `W4-07` 前保留                                   |

## 2. 流水线架构与事件顺序

```mermaid
flowchart TD
    PkgJson["package.json (version single source)"]
    Changelog["CHANGELOG.md (user-facing notes)"]
    Locks["Cargo.lock (gpui + kernel)"]
    Deny["apps/nibi-desktop-gpui/deny.toml"]
    Tools["preinstalled_tools_licenses.json"]
    Vendor["kernel/vendor/THIRD-PARTY-NOTICES.txt"]

    Stage["stageGpuiBundle (LICENSE + unified THIRD-PARTY-NOTICES.txt + resources/rust-kernel/*)"]
    WinManifest["Windows .nibi-install-manifest (CRLF, no self-entry)"]
    Sign1["Stage 1 sign+verify (nibi-desktop-gpui.exe + nibi-rs.exe)"]
    Pack["Packager (NSIS / deb / rpm / pacman / AppImage)"]
    Sign2["Stage 2 sign+verify (*-setup.exe)"]
    Sbom["generateGpuiCycloneDxSbom (gpui-desktop-sbom.cdx.json)"]
    Sums["SHA256SUMS.txt (installers + SBOM)"]
    Yaml["latest.yml / latest-linux.yml (installers only, no SBOM)"]
    Gate["verifyGpuiReleaseCompliance (fail-closed gate)"]

    PkgJson --> Stage
    Locks --> Stage
    Deny --> Stage
    Tools --> Stage
    Vendor --> Stage
    Stage --> WinManifest
    WinManifest --> Sign1
    Sign1 --> Pack
    Pack --> Sign2
    Stage --> Pack
    Locks --> Sbom
    PkgJson --> Sbom
    Sign2 --> Sums
    Pack --> Sums
    Sbom --> Sums
    Sign2 --> Yaml
    Pack --> Yaml
    Changelog --> Yaml
    Stage --> Gate
    Sbom --> Gate
    Sums --> Gate
    Yaml --> Gate
    PkgJson --> Gate
    Changelog --> Gate
```

## 3. 四项核心设计

### 3.1 确定性 CycloneDX 1.5 SBOM（`W4-05`）

- 实现函数：`parseCargoLockPackages(lockfilePath)` 与 `generateGpuiCycloneDxSbom({ repoRoot, version })`（[`compliance.mjs`](../../scripts/gpui-desktop/compliance.mjs)）。
- 输入来源：同时读取 `apps/nibi-desktop-gpui/Cargo.lock` 与 `kernel/Cargo.lock` 的全部 `[[package]]` 条目（含 `name`、`version`、`source`、`checksum`）。
- 输出格式：`dist/gpui-desktop-sbom.cdx.json`：
  - `bomFormat: "CycloneDX"`、`specVersion: "1.5"`、`version: 1`；
  - `metadata.component` 为 `nibi-desktop-gpui`（`type: "application"`、`version` 对齐产品版本、`licenses: Apache-2.0`）；
  - `components[]` 跳过根应用自身（无 `source` 的 `nibi-desktop-gpui`），其余按 `name@version` 去重合并，并使用 UTF-16 字典序稳定排序（禁用依赖区域设置的 `localeCompare`）；
  - 每项包含 `purl: "pkg:cargo/<name>@<version>"`、存在 `checksum` 时写入 `hashes: [{ alg: "SHA-256", content: "<checksum>" }]`，并通过 `properties` 标记 `nibi:lockfiles`（`gpui`、`kernel` 或 `gpui,kernel`）；
  - **跨锁文件校验冲突 fail-closed**：同一 `name@version` 若在两份锁文件中出现不同的非空 `checksum`，直接抛错中止构建；
  - **字节级确定性**：不写入随机 `serialNumber` 或当前时间戳，同一提交与锁文件两次生成结果逐字节一致。
- 发布清单隔离：`gpui-desktop-sbom.cdx.json` **必须**写入 `SHA256SUMS.txt` 并作为 CI artifact 上传，但**禁止**出现在 `latest.yml` / `latest-linux.yml` 的 `files[]` 中（避免自动更新器误选 SBOM）。

### 3.2 统一许可与声明暂存（`W4-05`）

`stageGpuiBundle` 在生成 Windows `.nibi-install-manifest` **之前**写入两套声明文件：

1. `<stageDir>/LICENSE`（取仓库根 `LICENSE`，与 `kernel/LICENSE` 内容一致，缺失时回退 `kernel/LICENSE`）与 `<stageDir>/resources/rust-kernel/LICENSE`；
2. `<stageDir>/THIRD-PARTY-NOTICES.txt`（由 `buildGpuiThirdPartyNotices` 动态合成）与 `<stageDir>/resources/rust-kernel/THIRD-PARTY-NOTICES.txt`（原样拷贝 `kernel/vendor/THIRD-PARTY-NOTICES.txt`）。

顶层统一 `THIRD-PARTY-NOTICES.txt` 固定包含四段：

1. NIBI Desktop (GPUI) `v<version>` Apache-2.0 声明与从 `apps/nibi-desktop-gpui/deny.toml` 解析的许可白名单摘要；
2. `nibi-desktop-gpui` 与 `nibi-rs kernel` 两套锁文件的有序 Rust crate 清单；
3. `apps/nibi-desktop-gpui/assets/preinstalled_tools_licenses.json` 条目摘要（存在时）；
4. 完整嵌入的 `kernel/vendor/THIRD-PARTY-NOTICES.txt` 原文。

Windows 端随后调用 `generateWindowsInstallManifest(stageDir)`，确保顶层 `LICENSE` 与 `THIRD-PARTY-NOTICES.txt` 均进入 `.nibi-install-manifest`（且清单自身不自引用），卸载时遵循既有 ownership cleanup 安全删除。

### 3.3 Windows 两段式 Authenticode 签名与验签钩子（`W4-04`）

`buildWindowsNsis` 按严格顺序调用可选外部脚本（仅在环境变量非空且路径存在时执行；任一步非零退出码立即抛错中止打包）：

1. **Stage 1（NSIS 打包前）**：
   - 若设置 `NIBI_WINDOWS_SIGN_SCRIPT`：依次签署 `<stageDir>\nibi-desktop-gpui.exe` 与 `<stageDir>\resources\rust-kernel\nibi-rs.exe`；
   - 若设置 `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT`：依次验证上述两枚二进制签名。
2. **NSIS 构建**：调用 `makensis` 生成 `*-setup.exe`。
3. **Stage 2（NSIS 打包后）**：
   - 若设置 `NIBI_WINDOWS_SIGN_SCRIPT`：签署输出安装包 `*-setup.exe`；
   - 若设置 `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT`：验证输出安装包签名。

运维边界：预收入阶段默认 unsigned beta（不设置签名脚本，不提交任何私钥或证书到仓库）；后续购买 EV/OV 证书触发条件（公开收费或大规模学生分发前）到达时，只需在受保护本机/CI Secret 注入两个脚本路径即可接通两段签与强验签。

### 3.4 三层发布说明与哈希一致性门禁（`W4-02` / `W4-05`）

`verifyGpuiReleaseCompliance`（及 CLI 模式 `node scripts/gpui-desktop/compliance.mjs --verify-dist`）强制校验四类约束：

1. **三层发布说明同源**：
   - 第一层：`version` 与仓库根 `package.json` 的 `version` 完全一致（`requireVersionMatch` 默认开启）；
   - 第二层：复用 [`scripts/release/release-notes-core.mjs`](../../scripts/release/release-notes-core.mjs) 的 `validateChangelog(text, { currentVersion: version })` 通过结构、禁用词、顶部版本与节奏校验，且 `extractChangelogReleaseNotes` 存在目标版本正文；
   - 第三层：存在 `latest.yml`（Linux 同时校验 `latest-linux.yml`）时，其 `version` 等于目标版本，且 `releaseNotes` 经 `normalizeReleaseBody` 规整后与 `CHANGELOG.md` 提取正文逐字一致。
2. **暂存许可完整性与零 Node 门禁**：
   - `<stageDir>/LICENSE`、`THIRD-PARTY-NOTICES.txt` 与 `resources/rust-kernel/{LICENSE,THIRD-PARTY-NOTICES.txt}` 全部存在且非空；Windows 端 `.nibi-install-manifest` 必须列出顶层 `LICENSE` 与 `THIRD-PARTY-NOTICES.txt`，且不得列出自身；
   - 默认启用 fail-closed **零 Node 暂存检查**（`findForbiddenNodeArtifacts`）：扫描 `stageDir` 禁止出现 `node`、`node.exe` 或任意 `*.cjs` 文件，除非调用方显式传入 `allowLegacyNodeBundle: true`（CLI：`--allow-legacy-node-bundle`，对应 `package.mjs` 显式传入 `--dwf-bundle`）。
   - Linux 安装包模板（`deb/control.in`、`rpm/nibi-desktop-gpui.spec.in`、`pacman/PKGINFO.in`、`pacman/PKGBUILD.in`）零 `curl` 依赖，GPUI 图标优先取自 `apps/nibi-desktop-gpui/assets/icon.{ico,png}`，与旧 Electron 资产解耦。
3. **纯 Rust Source Server 发行包与 `W4-03` 安装包 E2E**：
   - [`package-source-server.mjs`](../../scripts/gpui-desktop/package-source-server.mjs) 将 `nibi-rs[.exe]`、`LICENSE` 与 `THIRD-PARTY-NOTICES.txt` 打包为标准 POSIX USTAR 归档 `nibi-rs-server-<os>-<arch>.tar.gz`（二进制显式 `0755` 权限、许可 `0644`），输出 `rust-source-server-release.json`（`schemaVersion: 1`、`engine: "nibi-rs"`、`zeroNode: true`、`archives[]`），并在 `--smoke` 下执行 `<nibi-rs> serve manifest` 校验 JSON 契约；
   - [`verify-installer-e2e.mjs`](../../scripts/gpui-desktop/verify-installer-e2e.mjs) 在云端 CI 自动化验证 Windows NSIS 静默安装/尊重快捷方式升级/同步 `_?=` 卸载与用户文件保留，以及 Linux `.deb`/`.rpm`/`.pkg.tar.zst` 零 `curl`/零 Node 与真实 `dpkg -i`/升级/`dpkg -r`。
4. **SBOM 基本契约**：`<distDir>/gpui-desktop-sbom.cdx.json` 存在、可解析为 JSON、`bomFormat === "CycloneDX"`、`specVersion === "1.5"`、`metadata.component.version === version` 且 `components.length >= 100`。
5. **哈希与清单一致性**：
   - `SHA256SUMS.txt` 每行满足 `<64位小写hex>  <扁平文件名>`（拒绝路径穿越），目标文件存在且实际 SHA-256 匹配，且必须包含 `gpui-desktop-sbom.cdx.json`；
   - `latest.yml`（及 Linux `latest-linux.yml`）每个 `files[]` 条目不得包含路径穿越或 `gpui-desktop-sbom.cdx.json`；目标文件存在或 `requireArtifacts` 为 `true` 时，校验磁盘字节 `size` 与 base64 `sha512` 完全匹配。

## 4. 命令与 CI 接入

```bash
# 运行全部 4 组打包、合规、Source Server 与安装 E2E 脚本单测（CI: gpui-desktop.yml Linux 矩阵）
node --test scripts/gpui-desktop/package.test.mjs scripts/gpui-desktop/compliance.test.mjs scripts/gpui-desktop/verify-installer-e2e.test.mjs scripts/gpui-desktop/package-source-server.test.mjs

# 打包并自动触发合规与零 Node 暂存门禁（无本地打包工具时仅跳过缺失格式并放宽安装包必需项）
node scripts/gpui-desktop/package.mjs --os linux --arch x64
node scripts/gpui-desktop/package.mjs --os windows --arch x64

# 独立验证发行目录（CI: gpui-desktop-package.yml Linux 与 Windows 任务）
node scripts/gpui-desktop/compliance.mjs --verify-dist --os linux --arch x64 --dist apps/nibi-desktop-gpui/dist --stage apps/nibi-desktop-gpui/dist/stage-linux-x64
node scripts/gpui-desktop/compliance.mjs --verify-dist --os windows --arch x64 --dist apps/nibi-desktop-gpui/dist --stage apps/nibi-desktop-gpui/dist/stage-windows-x64

# 打包独立纯 Rust Source Server（nibi-rs serve）并执行 manifest 冒烟
node scripts/gpui-desktop/package-source-server.mjs --os linux --arch x64 --kernel apps/nibi-desktop-gpui/dist/stage-linux-x64/resources/rust-kernel/nibi-rs --out apps/nibi-desktop-gpui/dist --smoke

# 运行 W4-03 安装包 E2E（Linux CI 带 --dpkg-e2e；Windows CI 传 --os windows --dist ...）
node scripts/gpui-desktop/verify-installer-e2e.mjs --os linux --dist apps/nibi-desktop-gpui/dist --dpkg-e2e
node scripts/gpui-desktop/verify-installer-e2e.mjs --os windows --dist apps/nibi-desktop-gpui/dist
```

CI 接入：

- [`.github/workflows/gpui-desktop.yml`](../../.github/workflows/gpui-desktop.yml)：Linux 任务运行全部 4 组脚本单测（`package.test.mjs`、`compliance.test.mjs`、`verify-installer-e2e.test.mjs`、`package-source-server.test.mjs`）；
- [`.github/workflows/gpui-desktop-package.yml`](../../.github/workflows/gpui-desktop-package.yml)：支持 `push`、`pull_request`（路径过滤）与 `workflow_dispatch` 触发；Linux 与 Windows 任务均执行 `compliance.mjs --verify-dist`、`smoke-prepare-storage.mjs`、`cargo test --locked --test real_kernel_e2e`（`NIBI_REAL_KERNEL_BIN` 指向暂存 `nibi-rs[.exe]` 且 `NIBI_REQUIRE_REAL_KERNEL=1`）、`package-source-server.mjs --smoke`、`verify-installer-e2e.mjs`，并上传安装包、`nibi-rs-server-*`、`rust-source-server-release.json`、`gpui-desktop-sbom.cdx.json`、`latest*.yml` 与 `SHA256SUMS.txt`；
- 所有 GitHub Actions 保持钉死 40 位完整 commit SHA。

## 5. 验收场景

1. 双锁文件解析与 SBOM 确定性：同一仓库连续两次生成 CycloneDX 1.5 JSON 输出完全相等，跨锁同版本不同校验和直接报错。
2. 统一 `THIRD-PARTY-NOTICES.txt` 完整包含产品 Apache-2.0 声明、`deny.toml` 许可白名单、双锁 crate 清单、预装工具许可条目与完整 `kernel/vendor/THIRD-PARTY-NOTICES.txt`。
3. 零 Node 暂存与零 `curl` 依赖：默认打包不含 `nibi.cjs`/`node`/`node.exe`，向 `stageDir` 放入任意 `node`/`node.exe`/`*.cjs` 时 `verifyGpuiReleaseCompliance` fail-closed 拒绝（仅显式 `allowLegacyNodeBundle: true` 放行）；Linux `deb`/`rpm`/`pacman` 依赖清单零 `curl`。
4. 纯 Rust Source Server 归档与冒烟：`package-source-server.mjs --smoke` 生成 POSIX `0755` 权限 `nibi-rs-server-<os>-<arch>.tar.gz` 与 `rust-source-server-release.json`（`zeroNode: true`、`engine: "nibi-rs"`）并校验 `nibi-rs serve manifest` JSON 契约。
5. `W4-03` 安装/升级/卸载 E2E：Windows NSIS 静默安装、删桌面快捷方式后覆盖升级不重建快捷方式且保留 `user-preserve.txt`、同步 `_?=` 卸载清除清单文件/注册表/快捷方式且保留 `user-preserve.txt` 与 `~/.nibi/v2`；Linux `dpkg -i`/覆盖升级/`dpkg -r` 干净安装与卸载。
6. Windows 两段式钩子顺序与 fail-closed：模拟脚本确认顺序为「签 app → 验 app → 签 kernel → 验 kernel → makensis → 签安装包 → 验安装包」，Stage 1 验签失败时不会启动 `makensis`。
7. 篡改拦截：篡改 `SHA256SUMS.txt`、安装包字节、`latest.yml` `releaseNotes`、`SBOM` 版本/组件数、错把 SBOM 塞进 `files[]`、移除顶层 `THIRD-PARTY-NOTICES.txt` 或在 Windows 清单自引用时，门禁均以非零退出码拒绝。
