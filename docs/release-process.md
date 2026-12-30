# 发版流程（分支、标签、产物）

## 分支职责

| 分支   | 职责                                                                                                                                                                                                        | 谁动它   |
| ------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------- |
| `dev`  | **集成分支**。所有改动先落这里；PR 与推送触发纯 Rust 门禁（`client-gates`、`gpui-desktop`、`gpui-desktop-package`、`rust-gates`、`source-server-release`）。日常提交、修复、功能都在 `dev`。              | 每次提交 |
| `main` | **发布分支**。只接受从 `dev` 的快进（`git branch -f main dev` 或 `git push origin dev:main`），只在准备发布时前进。GitHub 默认分支、对外展示与正式发版标签均以此分支为准。                              | 发版时   |

规则：**`dev` 可以随时绿着前进，`main` 必须是“已发布/可发布”的状态。** 两者允许暂时不一致；发版时把 `main` 快进到 `dev` 的某个 commit，并在该 commit 上打标签。

> 4.3.0 已发布并 verified（2026-12-19），标签 `v4.3.0` = `5271e375`。仓库采用 Route B 架构（白名单化编译期纯前端 `packages/*` 经 Vite 内嵌至纯 Rust `tao` + `wry` 桌面宿主 `apps/nibi-desktop-gpui/`，零 Electron / 零 Node.js 运行时），当前唯一产品版本号来源为仓库根目录 `VERSION`（`4.3.0`），工程门禁与打包链统一由零依赖纯 Rust CLI `tools/nibi-xtask` 执行。发布动作一律从 `main` 的标签出发；下一版需先满足下方「发版节奏」门禁后再更新 `VERSION` 与打标签。

## 发版节奏（2026-12-19 起）

`tools/nibi-xtask check-policy` 对 **4.3.0 之后**的新版本强制执行：

- 根目录 `CHANGELOG.md` 顶部版本段 `## <ver>` 必须与根目录 `VERSION` 逐字一致；
- 「`### 新功能`」至少 **8** 条用户可感知条目；
- 「`### 问题修复`」至少 **8** 条用户可感知条目；
- 与上一版本日期至少间隔 **14 天**。

任意一项不足都会直接报错，不允许 bump `VERSION` 或打标签；继续在 `dev` 积累并验证，等门禁通过再走发布流程。条目按真实用户收益计数，不凑数：不把内部重构、工程改动或纯依赖升级写进这两段。4.3.0 及以前的历史条目豁免。

## 发布台账与状态门禁

仓内有两份机器可读文件：

- `release-manifest.json`：**改动面 → 产物**（`versionSource: "VERSION"`），声明 `npm`、`source-server`、`desktop`、`plugin-market` 的纯 Rust 路径 glob 与检查口径。
- `release/ledger.json`：**每个版本 × 每个产物**的 `built` / `published` / `verified` 记录。

使用纯 Rust `tools/nibi-xtask` 查看状态：

```bash
cd tools/nibi-xtask
cargo run --locked -- release-status --markdown
cargo run --locked -- release-status --json
```

`.github/workflows/release-status.yml` 每周一 09:00（Asia/Shanghai）在 `dev` 上运行 `nibi-xtask release-status`（零 Node.js），按 JSON `.ok` 状态自动维护 `release-status` issue；它只读，不会自动发布任何产物。

### 产物 id 与纯 Rust 流水线

| id              | 产物                                                                                                   | 构建与验证流水线                                                                                                                     |
| --------------- | ------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------ |
| `npm`           | `@nibi-studio/cli-<platform>`（`linux-x64-gnu` / `linux-arm64-gnu` / `win32-x64-msvc`）+ META `@nibi-studio/cli` | `.github/workflows/rust-npm-packages.yml`（从根目录 `VERSION` 读版本，npm OIDC trusted publishing，无 secrets）                     |
| `source-server` | `nibi-server-linux-x64.tar.gz`、`nibi-server-linux-arm64.tar.gz` + `source-server-release.json`（`engine: "nibi-rs"`、`zeroNode: true`） | `.github/workflows/source-server-release.yml`（`ubuntu-24.04` + `ubuntu-24.04-arm` 构建 `nibi-rs` + `nibi-xtask package-server --smoke` + `assemble-server-descriptor`） |
| `desktop`       | Windows NSIS 安装包（开源未签名，附 `SHA256SUMS.txt`）+ Linux 零 FUSE `.AppImage` / `.deb` / `.rpm` / `.pkg.tar.zst` + `gpui-desktop-sbom.cdx.json` + `latest*.yml` + `SHA256SUMS.txt` | `.github/workflows/gpui-desktop-package.yml`（构建期编译静态前端后打包纯 Rust 宿主，零 Node 运行时 / 零 Electron；`nibi-xtask package-desktop` + `verify-compliance --smoke-kernel` + `real_kernel_e2e` + `verify-installer-e2e`）与 `.github/workflows/desktop-linux-release.yml` |
| `plugin-market` | 免费内置技能与用户自定义插件源（无默认远端目录）                                                        | 免费内置能力随桌面应用离线可用；用户可配置任意自定义 GitHub / HTTPS / 本地插件源并走 SHA-256 完整性校验                              |

### 未签名阶段的 Windows 与 Linux 分发

- **聚焦 Windows 与 Linux，已移除 macOS CI 矩阵**：当前 `desktop` 发行矩阵为 `windows-x64` / `linux-x64`，`source-server` 发行 `linux-x64` / `linux-arm64`，`npm` 发行 `linux-x64` / `linux-arm64` / `win32-x64`。CI 矩阵聚焦 `windows-latest` 与 `ubuntu-latest`，不再运行 `macos-latest` 构建。
- **Windows 公开只发 NSIS 安装包（取消 `W4-04` 商业签名证书采购）**：per-user 安装，带 `.nibi-install-manifest` 所有权清单与卸载保护（绝不删用户文件及 `~/.nibi`）。作为独立开源项目，已取消购买商业 Windows 代码签名证书计划，公开安装包通过 GitHub Releases 发布的 `SHA256SUMS.txt` 与 CycloneDX SBOM 校验完整性（如自托管构建者自有证书，仍保留可选 `NIBI_WINDOWS_SIGN_SCRIPT` / `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT` 钩子，见 [docs/desktop/gpui-phase4-release-compliance.md](desktop/gpui-phase4-release-compliance.md)）。
- **Linux 零 FUSE 纯 Rust `.AppImage` 与原生包**：`nibi-xtask package-desktop` 在 Linux 直接编译内嵌纯 `std` Rust 启动器并封装 `AppDir` + 56 字节 SHA-256 校验尾，产出无需 `libfuse2` 即可执行的 `.AppImage`（支持 `--appimage-version` / `--appimage-extract` / `--appimage-extract-and-run`），同时产出零 `curl`、零 Node 的 `.deb` / `.rpm` / `.pkg.tar.zst`。
- **更新清单与强更门禁**：发布目录必须随包产出 `latest.yml`（Linux 同步 `latest-linux.yml`）、`SHA256SUMS.txt` 与 `gpui-desktop-sbom.cdx.json`，并由 `nibi-xtask verify-compliance --smoke-kernel` 验证三层版本/发布说明同源、SHA-512/SHA-256 一致性及零 Node 暂存门禁。

## 发布说明与更新日志（强制门禁）

官网更新日志、GitHub Release 页、桌面更新弹窗里的本版说明是**同一份用户口径文案**：

- 唯一来源：根目录 `CHANGELOG.md`。每个版本一段：一句话概述 + `### 新功能` / `### 问题修复` / `### 变更`（顺序固定，缺段可省略）。
- 只写用户能感知的行为与收益。**不写**实现细节、内部组件名、依赖升级、源码路径/命令标识、提交/分支信息；**不写**漏洞、攻击面、鉴权、加密等安全细节。
- 发版前先写好新版本的 `CHANGELOG.md` 段，再更新根目录 `VERSION`；`nibi-xtask check-policy` 与 `nibi-xtask verify-compliance` 会校验顶部版本、节奏门槛与 `latest*.yml` `releaseNotes` 同源。

## 发布一个版本

1. 检查状态：`cd tools/nibi-xtask && cargo run --locked -- release-status --markdown`。
2. 在 `CHANGELOG.md` 写好新版本用户口径条目，更新根目录 `VERSION` 与第三方声明（`cargo run --locked -- generate-notices --write ../../THIRD-PARTY-NOTICES.md`），提交到 `dev`，等 `client-gates`、`gpui-desktop`、`gpui-desktop-package`、`rust-gates`、`source-server-release` 全绿。
3. 快进 `main`：`git branch -f main dev && git push origin main`。
4. 在 `main` 的该 commit 上打标签并推送：
   ```bash
   git tag v<版本> <main 的 commit>
   git push origin v<版本>
   ```
5. 标签推送触发 `rust-npm-packages.yml`：先通过 npm OIDC 发布 3 个平台包（`@nibi-studio/cli-*`：`linux-x64-gnu`、`linux-arm64-gnu`、`win32-x64-msvc`），全部确认可见后再发布 META 入口包 `@nibi-studio/cli`（版本统一读取根目录 `VERSION`，与标签严格匹配）。
6. 通过 `gpui-desktop-package.yml` / `desktop-linux-release.yml` 与 `source-server-release.yml` 下载并核对桌面安装包、纯 Rust Source Server 归档（`nibi-server-{linux-x64,linux-arm64}.tar.gz` + `source-server-release.json`）、SBOM、`latest*.yml` 与 `SHA256SUMS.txt`，直接随 GitHub Release 公开分发。
7. 使用 `CHANGELOG.md` 同源文案发布 GitHub Release 页，并更新 `release/ledger.json` 记录。

## npm 包（`@nibi-studio/cli`）

### 包结构与入口优先级

npm 上只有两层包，版本始终等于根目录 `VERSION`：

- **平台包**：`@nibi-studio/cli-<platform>`（`linux-x64-gnu`、`linux-arm64-gnu`、`win32-x64-msvc`；macOS 与 Android 不发布），内含纯 Rust `bin/nibi-rs`（Windows 为 `bin/nibi.exe`）、`build.json` 与 `package.json`。
- **META 入口包**：`@nibi-studio/cli`，只含零依赖启动器 `scripts/rust-cli/npm/bin/{nibi.js,launcher.mjs}`、README/LICENSE 与精确锁版本的 `optionalDependencies`，是**唯一**暴露全局 `nibi` bin 的 npm 包。不支持的平台 fail-closed，不回退到其他架构。

### npm 铁律

1. **版本号永久占用**：已发布版本不可覆盖，只能发新版本或 `npm deprecate`。
2. **发布只从 `main` 的 `v<版本>` 标签走**，标签必须等于根目录 `VERSION`。
3. **provenance 要求 `package.json.repository.url`** 与 OIDC 令牌仓库一致（`git+https://github.com/Ebonyhtx/nibi-client.git`），固定在 `scripts/rust-cli/npm/{package,meta-package}.mjs`。
4. **公开仓 workflow 严禁出现 `secrets.*`**（`nibi-xtask check-policy` 强制），npm 发布只走 OIDC Trusted Publisher（最小权限仅 `npm publish`）。
5. **META 始终最后发**：3 个平台包全部发布并经 `npm view` 核对后才发 `@nibi-studio/cli`。

## 纯 Rust Source Server 远端产物

远端工作区服务端由纯 Rust `nibi-rs serve` 驱动（零 Node.js 运行时），产出 `nibi-server-linux-x64.tar.gz`、`nibi-server-linux-arm64.tar.gz` 与统一 `source-server-release.json`（`schemaVersion: 1`、`engine: "nibi-rs"`、`zeroNode: true`）：

1. `.github/workflows/source-server-release.yml` 在 `ubuntu-24.04`（`linux-x64`）与 `ubuntu-24.04-arm`（`linux-arm64`）原生编译 `kernel` `nibi-rs --release`，调用 `nibi-xtask package-server --target <target> --kernel kernel/target/release/nibi-rs --out dist-server --smoke` 打包标准 POSIX USTAR 归档（`bin/nibi-rs` 与 `bin/nibi` 显式 `0755` 权限、`LICENSE` 与 `THIRD-PARTY-NOTICES.txt` `0644` 权限），并执行 `nibi-rs serve manifest` JSON 契约冒烟。
2. `assemble` 任务下载两个归档，调用 `nibi-xtask assemble-server-descriptor --dir dist-server` 生成统一排序的 `source-server-release.json`，经 `jq` 与 `sha256sum` 校验版本（等于 `VERSION`）、`zeroNode == true`、目标清单、字节大小与 POSIX 执行位后上传 `source-server-release` artifact。
3. 运营者下载 artifact 后按私有发布流程上传至分发 CDN（公开仓不记录私有服务器路径或对象存储凭据）。

## 为什么不是“从 dev 发”

npm 与发布清单的版本号永久占用、且 provenance 会把产物绑定到具体 commit。若从 `dev` 发，`main` 会落后于实际发布代码，无法用标签追到官方默认分支 commit。因此：**集成分支随时前进，发布一律从 `main` 的标签出发。**
