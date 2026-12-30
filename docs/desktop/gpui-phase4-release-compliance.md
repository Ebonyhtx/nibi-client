# GPUI Phase 4 发布合规与产物门禁（W4-01 / W4-02 / W4-03 / W4-04 / W4-05）

> 状态：全部工具链、零 FUSE 纯 Rust `.AppImage`、零 `curl` / 零 Node 暂存门禁、纯 Rust 多架构 Source Server 打包器与云端 CI 安装包 E2E 已 100% 迁移至零依赖纯 Rust CLI [`tools/nibi-xtask`](../../tools/nibi-xtask/Cargo.toml)（2026-12-30）；作为独立开源项目，**商业 Windows Authenticode 证书采购计划（原 `W4-04` 证书侧）与 macOS CI/公证已正式取消**，所有公开安装包通过 GitHub Releases + `SHA256SUMS.txt` + CycloneDX SBOM 透明分发。
> 分支：`feat/gpui-desktop`
> 关联文档：
>
> - [`gpui-desktop-migration-plan.md`](./gpui-desktop-migration-plan.md)（§5 Phase 4 与 G4 退出门禁）
> - [`gpui-auto-update-and-packaging.md`](./gpui-auto-update-and-packaging.md)（自动更新器、安装交接与打包配置）
> - [`gpui-phase4-default-switchover.md`](./gpui-phase4-default-switchover.md)（`W4-06` 线上灰度回滚与 `W4-07` 100% 纯 Rust 仓库切流记录）
> - [`gpui-local-handoff.md`](./gpui-local-handoff.md)（本地实机构建、打包与人工点验交接）

## 1. 范围与职责边界

本文档定义 `apps/nibi-desktop-gpui` 在 Phase 4 发布前必须通过的工程门禁（`W4-01`–`W4-05`），全部由零外部依赖纯 Rust `std` 工具 `tools/nibi-xtask`（Rust `1.100.0`）执行，不依赖任何 Node.js / npm 运行时，所有发布产物、更新清单、SBOM 与许可声明同源且 fail-closed 验证。

| 任务 | 范围 | 唯一权威 / 纯 Rust 工具入口 | 边界与未决项 |
| --- | --- | --- | --- |
| `W4-01` | Windows NSIS（unsigned beta）、Linux 零 FUSE 纯 Rust `.AppImage` + 零 `curl` `.deb`/`.rpm`/`.pkg.tar.zst`、自包含 GPUI 图标（`assets/icon.{ico,png}`）与多架构纯 Rust `nibi-rs serve` Source Server 归档（`linux-x64` / `linux-arm64`） | `tools/nibi-xtask`（`package-desktop`、`package-server`、`assemble-server-descriptor`）、[`.github/workflows/gpui-desktop-package.yml`](../../.github/workflows/gpui-desktop-package.yml)、[`.github/workflows/desktop-linux-release.yml`](../../.github/workflows/desktop-linux-release.yml)、[`.github/workflows/source-server-release.yml`](../../.github/workflows/source-server-release.yml) | macOS 安装包与 Squirrel.Mac 按既定策略延期 |
| `W4-02` | 更新清单 `latest.yml`（Linux 同步 `latest-linux.yml`）、纯 Rust `reqwest`/`rustls` 流式下载、SHA-512/SHA-256 校验、强更 LKG 与安装交接 | `apps/nibi-desktop-gpui/src/{updater,force_update,update_install}.rs` | 真实生产更新 CDN 在线联调待执行 |
| `W4-03` | 云端 CI 自动化安装包 E2E（Windows NSIS 静默安装/尊重已删桌面快捷方式的覆盖升级/同步 `_?=` 卸载保留用户文件与 `~/.nibi/v2`；Linux `.AppImage --appimage-version`/`--appimage-extract` 验证 + `.deb`/`.rpm`/`.pkg.tar.zst` 零 `curl` 与零 Node 静态检查 + `dpkg -i`/升级/`dpkg -r`） | `tools/nibi-xtask`（`verify-installer-e2e`） | 真机交互式安装向导与生产更新源重启安装联调待实机完成 |
| `W4-04` | Windows 两段式 Authenticode 签名与可选验签钩子（预签主程序与内核，后签 NSIS 安装包） | `tools/nibi-xtask/src/package_desktop.rs`（`NIBI_WINDOWS_SIGN_SCRIPT` / `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT`） | **已取消商业证书采购计划**；开源公开版以 `SHA256SUMS.txt` 校验为主，仅保留脚本钩子供自托管方按需接入 |
| `W4-05` | CycloneDX 1.5 SBOM、统一顶层与随包内核 `LICENSE` / `THIRD-PARTY-NOTICES.txt`、零 Node 暂存门禁（fail-closed 拒绝 `node`/`node.exe`/`*.cjs`）、`--smoke-kernel` 存储握手冒烟、三层 `VERSION`↔`CHANGELOG.md`↔`latest*.yml` 与哈希一致性门禁 | `tools/nibi-xtask`（`verify-compliance`、`generate-notices`、`check-policy`） | 全部零 Node 化与旧壳退役（`W4-07`）已完成 |

## 2. 纯 Rust 流水线架构与事件顺序

```mermaid
flowchart TD
    VersionFile["VERSION (single product version source)"]
    Changelog["CHANGELOG.md (user-facing notes)"]
    Locks["Cargo.lock (gpui + kernel)"]
    Deny["apps/nibi-desktop-gpui/deny.toml"]
    Tools["preinstalled_tools_licenses.json"]
    Vendor["kernel/vendor/THIRD-PARTY-NOTICES.txt"]

    Stage["nibi-xtask package-desktop: stage bundle (LICENSE + unified THIRD-PARTY-NOTICES.txt + resources/rust-kernel/*)"]
    WinManifest["Windows .nibi-install-manifest (CRLF, no self-entry)"]
    Sign1["Stage 1 sign+verify (nibi-desktop-gpui.exe + nibi-rs.exe)"]
    Pack["Packager (NSIS / zero-FUSE Rust .AppImage / deb / rpm / pacman)"]
    Sign2["Stage 2 sign+verify (*-setup.exe)"]
    Sbom["CycloneDX 1.5 SBOM (gpui-desktop-sbom.cdx.json)"]
    Sums["SHA256SUMS.txt (installers + SBOM)"]
    Yaml["latest.yml / latest-linux.yml (installers only, no SBOM)"]
    Gate["nibi-xtask verify-compliance --smoke-kernel (fail-closed gate)"]

    VersionFile --> Stage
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
    VersionFile --> Sbom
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
    VersionFile --> Gate
    Changelog --> Gate
```

## 3. 核心设计

### 3.1 零 FUSE 纯 Rust `.AppImage`（`W4-01`）

- 实现模块：`tools/nibi-xtask/src/appimage_stub.rs` 与 `src/package_desktop.rs`。
- 构建流程：将内嵌纯 `std` Rust 启动器源码写出并由 `rustc --edition=2024 -C opt-level=s -C strip=symbols` 编译为原生启动器；以 `tar -czf`（`--owner=0 --group=0`）归档 `AppDir`；拼接 `<stub_bin>` + `<appdir.tar.gz>` + 56 字节尾校验结构（`offset: u64 LE` + `len: u64 LE` + `sha256: [u8; 32]` + `*b"NIBIAIM1"`）并赋予 `0755` 权限。
- 运行模式（零 `libfuse2` / 零 `appimagetool`）：读取 `/proc/self/exe` 尾结构并校验整包 SHA-256，支持 `--appimage-version`、`--appimage-help`、`--appimage-extract`（解压到 `./squashfs-root`）、`--appimage-extract-and-run`（临时目录解压运行并清理），以及默认原子缓存解压至 `$XDG_CACHE_HOME/nibi-appimage/<16-hex-hash>`（或 `/tmp/nibi-appimage/<16-hex-hash>`）并设置 `APPIMAGE`/`APPDIR`/`OWD` 启动 `AppRun`。

### 3.2 确定性 CycloneDX 1.5 SBOM（`W4-05`）

- 实现模块：`tools/nibi-xtask/src/sbom_notices.rs` 与纯 Rust FIPS 180-4 `SHA-256`/`SHA-512` + Base64（`src/crypto.rs`）。
- 输入来源：同时解析 `apps/nibi-desktop-gpui/Cargo.lock` 与 `kernel/Cargo.lock` 的全部 `[[package]]` 条目。
- 输出格式：`dist/gpui-desktop-sbom.cdx.json`（`bomFormat: "CycloneDX"`、`specVersion: "1.5"`、无时间戳/无随机 `serialNumber`、字节级确定性、跨锁文件校验和冲突 fail-closed）。
- 清单隔离：`gpui-desktop-sbom.cdx.json` 写入 `SHA256SUMS.txt` 并上传 artifact，但**禁止**出现在 `latest.yml` / `latest-linux.yml` 的 `files[]` 中。

### 3.3 统一许可与声明暂存（`W4-05`）

- `nibi-xtask generate-notices --write <path>` 与 `package-desktop` 共用统一四段生成器：
  1. NIBI Apache-2.0 声明、`VERSION` 与 `apps/nibi-desktop-gpui/deny.toml` 许可白名单；
  2. `apps/nibi-desktop-gpui/Cargo.lock` 与 `kernel/Cargo.lock` 有序 crate 清单；
  3. `apps/nibi-desktop-gpui/assets/preinstalled_tools_licenses.json` 摘要；
  4. 完整嵌入的 `kernel/vendor/THIRD-PARTY-NOTICES.txt` 原文。
- Windows 暂存阶段在生成 `.nibi-install-manifest` 前写入 `LICENSE` 与 `THIRD-PARTY-NOTICES.txt`（及 `resources/rust-kernel/` 下对应文件），确保清单包含两者且不自引用。

### 3.4 Windows 两段式 Authenticode 签验钩子（`W4-04`）

`package-desktop --os windows` 按严格顺序调用可选外部脚本（非零退出码立即 fail-closed）：
1. Stage 1（`makensis` 前）：`NIBI_WINDOWS_SIGN_SCRIPT` → `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT` 依次签验 `nibi-desktop-gpui.exe` 与 `resources/rust-kernel/nibi-rs.exe`；
2. `makensis` 构建 `*-setup.exe`；
3. Stage 2（`makensis` 后）：依次签验 `*-setup.exe`。

### 3.5 三层发布说明、零 Node 暂存与 `--smoke-kernel` 门禁（`W4-02` / `W4-05`）

`nibi-xtask verify-compliance --os <linux|windows> --arch <x64|arm64> --dist <dir> --stage <dir> [--smoke-kernel]` 强制校验：

1. **三层版本与发布说明同源**：根目录 `VERSION` ↔ `CHANGELOG.md` 顶部段 ↔ `latest*.yml` `version` 与 `releaseNotes` 一致；
2. **暂存许可与零 Node 门禁**：禁止 `stageDir` 中出现 `node`、`node.exe` 或任意 `*.cjs`（除非显式 `--allow-legacy-node-bundle`）；Windows `.nibi-install-manifest` 不自引用且覆盖自有文件；
3. **SBOM 与哈希一致性**：SBOM `components >= 100`、`SHA256SUMS.txt` 扁平路径与实测 SHA-256 一致、`latest*.yml` SHA-512 与磁盘字节 `size` 匹配且排除 SBOM；
4. **随包内核存储握手冒烟（`--smoke-kernel`）**：在隔离临时目录启动 `<stageDir>/resources/rust-kernel/nibi-rs[.exe] app-server --stdio --prepare-storage`，应答 `startup/storagePath` → `{"method":"startup/storagePathReady","reuse":false}`，在 30 秒内验证收到 `startup/storagePrepared` 且未出现 `failed` 后回收子进程。

### 3.6 纯 Rust Source Server 发行包与 `W4-03` 安装 E2E

- `nibi-xtask package-server --target <linux-x64|linux-arm64|windows-x64> --kernel <path> --out <dir> [--smoke]` 输出标准 POSIX USTAR `.tar.gz`（`bin/nibi-rs` 与 `bin/nibi` 包装脚本显式 `0755`，`LICENSE` 与 `THIRD-PARTY-NOTICES.txt` `0644`）与 `source-server-release.json`（`schemaVersion: 1`、`engine: "nibi-rs"`、`zeroNode: true`），`--smoke` 运行 `nibi-rs serve manifest` 断言合法 JSON；`assemble-server-descriptor --dir <dir>` 汇总多架构归档为统一排序 descriptor。
- `nibi-xtask verify-installer-e2e --os <linux|windows> --dist <dir> [--dpkg-e2e]` 在云端 CI 验证 Windows NSIS 静默安装/快捷方式尊重升级/同步 `_?=` 卸载保用户文件，以及 Linux `.AppImage` `--appimage-version` / `--appimage-extract`、`.deb`/`.rpm`/`.pkg.tar.zst` 零 `curl`/零 Node 与 `sudo dpkg -i`/升级/`dpkg -r`。

## 4. 命令与 CI 接入

```bash
# 运行全部纯 Rust 工具链自测与公开仓策略/洁净度门禁（Rust 1.100.0）
cd tools/nibi-xtask
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- check-policy

# 构建 release 版 nibi-xtask 并执行打包、合规冒烟、Source Server 与安装 E2E
cargo build --locked --release
./target/release/nibi-xtask package-desktop --os linux --arch x64
./target/release/nibi-xtask verify-compliance --os linux --arch x64 --dist ../../apps/nibi-desktop-gpui/dist --stage ../../apps/nibi-desktop-gpui/dist/stage-linux-x64 --smoke-kernel
./target/release/nibi-xtask package-server --target linux-x64 --kernel ../../apps/nibi-desktop-gpui/dist/stage-linux-x64/resources/rust-kernel/nibi-rs --out ../../apps/nibi-desktop-gpui/dist --smoke
./target/release/nibi-xtask verify-installer-e2e --os linux --dist ../../apps/nibi-desktop-gpui/dist --dpkg-e2e
```

CI 接入（零 Node.js、全部 Actions 钉死 40 位 SHA、无 `secrets.*`）：

- [`.github/workflows/client-gates.yml`](../../.github/workflows/client-gates.yml)：PR 与 `main`/`dev` 纯 Rust 三组门禁（`public-repo-policy`、`linux`、`windows`）；
- [`.github/workflows/gpui-desktop.yml`](../../.github/workflows/gpui-desktop.yml)：`policy-and-xtask` + `supply-chain` + 双平台（`windows-latest` / `ubuntu-latest`）`fmt/clippy/test/build --locked` 与 Windows 视觉截图套件；
- [`.github/workflows/gpui-desktop-package.yml`](../../.github/workflows/gpui-desktop-package.yml)：Linux（含零 FUSE `.AppImage` + `deb`/`rpm`/`pacman` + `--dpkg-e2e`）与 Windows（NSIS + W4-03），执行 `package-desktop`、`verify-compliance --smoke-kernel`、`real_kernel_e2e`（8 QA 域含 `qa8` 纯 Rust MCP 桥、`NIBI_REQUIRE_REAL_KERNEL=1`）、`package-server --smoke` 与 `verify-installer-e2e`；
- [`.github/workflows/desktop-linux-release.yml`](../../.github/workflows/desktop-linux-release.yml)：按需产出并验证 Linux 零 FUSE `.AppImage`；
- [`.github/workflows/source-server-release.yml`](../../.github/workflows/source-server-release.yml)：原生构建 `linux-x64` + `linux-arm64` 纯 Rust `nibi-server-*.tar.gz` 并组装校验 `source-server-release.json`。
