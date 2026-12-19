# 发版流程（分支、标签、产物）

## 分支职责

| 分支   | 职责                                                                                                                                                                                      | 谁动它   |
| ------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------- |
| `dev`  | **集成分支**。所有改动先落这里；CI（rust-gates / desktop-package-gates / desktop-e2e-container）在这里跑。日常提交、修复、功能都在 `dev`。                                                | 每次提交 |
| `main` | **发布分支**。只接受从 `dev` 的快进（`git branch -f main dev` 或 `git push origin dev:main`），只在准备发布时前进。GitHub 的默认分支、对外展示、完整门禁（`client-gates` 四组）跑在这里。 | 发版时   |

规则：**`dev` 可以随便绿着前进，`main` 必须是"已发布/可发布"的状态。** 两者允许暂时不一致；发版时把 `main` 快进到 `dev` 的某个 commit，在那上面打标签。

> 4.3.0 已发布并 verified（2026-12-19），标签 `v4.3.0` = `5271e375`，台账提交 `chore(release): record 4.3.0 verification`（`c809fbd5`，`main`/`dev` 同点），`release:verify` 7/7 ready（`release:status` 6/6 ready）。发布动作一律从 `main` 的标签出发；下一版要等下方「发版节奏」门槛满足后再 bump（发版后 main/dev 继续前进，不一致时以台账为准）。

## 发版节奏（2026-12-19 起）

4.3.0 的改动量偏小，运营者明确要求后续放慢节奏、攒够足够多的新功能和问题修复再发版。`pnpm check:release-notes` 对 **4.3.0 之后**的新版本强制执行：

- 「新功能」至少 **8** 条用户可感知条目；
- 「问题修复」至少 **8** 条用户可感知条目；
- 与上一版本日期至少间隔 **14 天**。

任意一项不足都会直接报错，不允许 bump `package.json` 或打标签；继续在 `dev` 积累并验证，等门禁通过再走发布流程。条目按真实用户收益计数，不凑数：不把内部重构、工程改动或纯依赖升级写进这两段。4.3.0 及以前的历史条目豁免。

待办与方向不局限于仓库内部：上游更新日志（https://zcode.z.ai/cn/changelog）、上游客户端与插件市场仓库（https://github.com/zai-org/ZCode、https://github.com/zai-org/zcode-plugins）、其他成熟开源项目的更新日志与实现，以及 `docs/upstream-parity-report.md` 的开放项、Dependabot/CodeQL 告警都可以进入候选池，从中挑选能完整交付的功能与修复攒够门槛。技术栈跨越（例如 GPUI + gpui-kit 的 Rust 原生前端，或把 Node 侧迁移到 Bun）同样只能采用“功能与体验只进不退”的分阶段迁移，不得以换栈为由丢失功能或体验。

## 发布台账与发布闸门

发布不是“记得发哪个就发哪个”。仓内有两份机器可读文件：

- `release-manifest.json`：**改动面 → 产物**。每个产物声明自己的路径 glob、远端检查方式
  （npm 注册表、Source Server descriptor、桌面更新库存、Web `release.json`、插件市场目录）。
- `release/ledger.json`：**每个版本 × 每个产物**的 `built` / `published` / `verified` 记录。
  只记真实发生过的阶段，不靠聊天记录和记忆。

对应三条命令：

```bash
pnpm release:status                 # 只读：当前版本 / 上一标签 / 改动面 / 每个产物的线上状态
pnpm release:verify                 # 发布闸门：需要发布的产物必须在远端完整可见
pnpm release:verify --record        # 全部通过后把 published/verified 写进台账
pnpm release:record --artifact <id> --stage built --note "CI run ..."
```

`release:status` 的三种状态：

| 状态      | 含义                                                                           |
| --------- | ------------------------------------------------------------------------------ |
| `pending` | 自上一发布标签有改动（或台账已记 `built`），当前版本还没发布                   |
| `ready`   | 当前版本已完整可见；或这个产物自上一标签无改动，不需要更新                     |
| `missing` | 已声明发布（当前版本标签存在 / 台账已记发布 / 远端只出现了一部分），但线上缺件 |

`release:verify` 只对**需要发布的产物**和 `verifyAlways` 的插件市场目录判失败；它不会自动发布
任何东西。产物没变、不需要更新时保持 `ready`，不会因为产品版本号前进就逼你重发所有产物。
“有更新但暂时不发”就让它停在 `pending`。`.github/workflows/release-status.yml` 每周一
09:00（Asia/Shanghai）在 `dev` 上跑一次 `release:status`：有 `pending`/`missing` 时创建或
重新打开 `release-status` issue，全部 `ready` 时自动关闭；它只读，不会发布任何东西。

### 产物 id 与检查口径

| id              | 产物                                                | verify 检查                                                                   |
| --------------- | --------------------------------------------------- | ----------------------------------------------------------------------------- |
| `npm`           | 4.1.0 实发 linux×2 / darwin-arm64 / android-arm64 + META；从 4.1.1 起发 linux×2 / darwin-arm64 / **win32-x64-msvc**，Android 不再发布（NIBI-GO 自建内核） | 注册表里同版本存在、tarball 有 sha512、META 精确锁定当版平台包 |
| `source-server` | `nibi-server-<target>.tar.gz` × 2 + descriptor      | descriptor 版本/两 Linux target/档案存在/大小；`--deep` 再校验 sha256         |
| `desktop`       | Windows/Linux 安装包与更新库存（macOS 暂缓）        | 每个已发布平台的更新 manifest 与 downloads 库存都返回当前版本                 |
| `web-remote`    | 手机远控 SPA `/remote/v4`                           | 页面 `nibi-release-version`/`nibi-release-surface` meta（release.json 兜底）  |
| `web-share`     | 会话分享 SPA `/cn/share`                            | 页面 `nibi-release-version`/`nibi-release-surface` meta（release.json 兜底）  |
| `plugin-market` | 官方插件市场目录                                    | 目录 revision、插件版本、zip 的 sha256 存在；付费 zip 的 401/403 视为门禁正常 |

两个 Web SPA 在 `vite build` 时给 `index.html` 注入 `nibi-release-*` meta，并写出
`release.json`：Web 远控用 `packages/web/vite/remoteFrontendVersion.mjs` 的
`releaseJsonPlugin`；Share 为保持独立构建上下文，在自身 `vite.config.ts` 保留同形状实现。
校验优先读页面 meta（`index.html` 是 no-cache），避免 `release.json` 被静态缓存一天导致误判；
页面存在但没有 meta 时如实报“部署未接入标记”，不会拿缓存的 `release.json` 冒充页面版本。
插件市场不跟产品版本走，台账只记录最近一次 verified/published 的 `revision` 与插件版本；revision
前进后需要重新 `release:record --artifact plugin-market --stage verified --revision <n>` 登记。

### 未签名阶段的 Windows 分发（2026-11 起）

- **macOS 桌面包与 Source Server darwin 归档暂缓**：当前没有 Mac 用户，`desktop` 的 verify
  平台只有 `windows-x86_64` / `linux-x86_64`，`source-server` 只发 `linux-x64` / `linux-arm64`。
  以后恢复 macOS 时，把 `darwin-aarch64` 与两个 darwin target 一起加回 manifest、workflow
  和 staging 入口。Source Server 归档本身不需要 Apple Developer ID（它是 Node 运行时 tar 包，
  不是签名的 `.app`），暂缓只是因为当前没有 Mac 用户。
- **Windows 公开只发 NSIS 安装包**。`zip` 只作为内部/测试备用件，不作为公开主下载，也不承诺
  自动更新或卸载能力；NSIS 是 `oneClick: false` 的 per-user 安装，普通用户不需要管理员权限。
- **Windows 4.1 NSIS 开启更新检查与通知**：发布构建显式设 `NIBI_AUTO_UPDATE=1`；这是
  “检查到新版本 → 左上角绿色更新按钮 / 查看 release notes → 用户点击下载安装”，不是静默
  覆盖。`autoDownloadAndInstallUpdates` 仍是用户设置，默认 `false`；只有用户自己打开才会
  自动下载。发布库存必须带 `files[].sha512` 与更新 manifest，客户端按 electron-updater 的
  sha512 校验更新包。未签名首装仍可能触发 SmartScreen，但安装一次后后续更新走清单校验，
  不需要重新访问官网；ZIP 版没有更新器，不要把它当更新载体。发布库存的 `releaseNotes` 必须写
  本版更新说明，绿色更新入口和弹窗才能显示更新日志。

## 发布说明与更新日志（强制门禁）

官网更新日志、GitHub Release 页、桌面更新弹窗里的本版说明是**同一份用户口径文案**。

- 唯一来源：根目录 `CHANGELOG.md`。每个版本一段：一句话概述 + `### 新功能` / `### 问题修复` /
  `### 变更`（顺序固定，缺段可省略）。
- 只写用户能感知的行为与收益。**不写**实现细节、内部组件名、依赖升级、源码路径/命令标识、
  提交/分支信息；**不写**漏洞、攻击面、鉴权、加密等安全细节。安全修复只写“提升稳定性”这类
  用户可感知的结果。
- 发版前先写好新版本的 CHANGELOG 段，再改 `package.json` 版本；`release-it` 的 `after:bump`
  会跑 `pnpm check:release-notes`，不通过就中止发布。`pnpm release` 不再从 commit 自动生成
  CHANGELOG（旧行为会把工程术语写进公开页面）。
- Release 页不要手写：标签推送后运行 `pnpm release:notes:publish`，它用 CHANGELOG 的同一段
  生成/覆盖 GitHub Release 正文。`pnpm release:notes:check-github` 只读核对两者是否同源。
- 官网更新日志在 `NIBI-Site/src/data/changelog.js`，文字必须与这里逐字一致；站点有自己的
  `tools/check-changelog.mjs`（pre-commit + `site-gates`）。
- 门禁本身有自测：`node scripts/test/release-tooling.test.mjs` 覆盖发布说明的解析与拒绝规则。

## 发布一个版本

1. 先看状态：`pnpm release:status`。只有 `pending`/`missing` 的产物需要处理；`ready` 的不重发。
2. 先在 `CHANGELOG.md` 写好新版本条目（概述 + 三段），再改根 `package.json` 的版本（比如 `4.1.0`），
   提交到 `dev`，等 `dev` 的门禁绿。仓库不再维护 `package-lock.json`（npm 锁已删除，依赖只认
   `pnpm-lock.yaml`），不需要再同步第二份锁文件。
3. 快进 `main`：`git branch -f main dev && git push origin main`。
4. 在 `main` 的该 commit 上打标签并推送：
   ```bash
   git tag v4.1.0 <main 的 commit>
   git push origin v4.1.0
   ```
5. 标签推送会触发 `rust-npm-packages`：先发布四个平台包（`@nibi-studio/cli-*`），全部成功后
   `meta` job 再打包并发布入口包 `@nibi-studio/cli`。两层包都自动带 provenance，并共用根
   `package.json` 的版本；标签必须等于该版本，否则 job 直接失败（防止 `v4.1.0` 的标签发出
   `4.0.2` 的包）。META 的 `optionalDependencies` 精确锁定同版本平台包，平台包缺一个就不会发
   META。
6. 桌面安装包、Source Server、两个 Web SPA、插件市场沿用各自流程，同样以这次 `main` 的 commit
   为准。Windows 4.1 桌面构建必须显式带 `NIBI_AUTO_UPDATE=1`（否则客户端不会检查更新；开启的是
   通知/点击更新，默认不会静默下载安装）；公开只上传 NSIS，不上传 ZIP。候选包出来但还没上传时，可以先用 `release:record --artifact <id> --stage built` 记一笔。
   生产桌面构建还必须注入 `CDN_DOMAIN=dl.nibistudio.cn` 与 `OSS_PATH_PREFIX=releases/electron`（远端 Source Server 的下载源）；缺省时 `tsup.config.ts` 的 `assertProductionRemoteCdnConfigured` 会直接失败（4.1.0 曾因此全量远端连不上，4.1.1 修复）。
   **上传 NSIS 时必须同时上传同名 `.blockmap`**（`NIBI-<版本>-win-x64.exe.blockmap`）：electron-updater
   的差分更新靠它计算新旧包的差异块；`release:verify` 会探测当前版本安装包的 blockmap，缺了直接失败。
   首次从官网安装的用户没有旧安装包缓存，第一次更新仍会整包下载；之后经更新器下载过的版本会留下缓存，
   下一次才能只拉差异块。
   两个 Web SPA 用 `pnpm build:web-remote` / `pnpm build:web-share` 构建；**不要把
   `--base=/remote/v4/` 交给 Git Bash**（会被改写成 `C:/Program Files/Git/remote/v4/`，页面能开但
   资源全 404，4.1.1 踩过）。`build:web-remote` 通过环境变量设置 base、关闭 sourcemap，并在构建后
   自检资源前缀与文件存在性；`release:verify` 还会拉线上页面校验入口脚本真的返回 200。
7. 发布 GitHub Release 说明：`pnpm release:notes:publish`（创建或覆盖 `v<版本>` 的 Release 页）。
   正文必须与 `CHANGELOG.md` 同源；`release:verify` 会把它当作必须项，缺失或不一致会直接判失败。
8. 全部上传后运行 `pnpm release:verify`；有缺件就补，直到通过。通过后执行
   `pnpm release:verify --record` 把 `published`/`verified` 写进 `release/ledger.json` 并提交。
9. 如果发布后又有代码改动，先 bump 版本再发下一版；`release:status` 会提示“标签已存在但之后又有改动”。

## npm 包

### 包结构与入口优先级

npm 上只有两层包，版本始终等于根 `package.json` 的产品版本：

- **平台包**：`@nibi-studio/cli-<platform>`，平台见 `scripts/rust-cli/npm/package.mjs` 的
  `TARGETS`（`linux-x64-gnu`、`linux-arm64-gnu`、`darwin-arm64`、`win32-x64-msvc`；
  Intel Mac 不发布）。内容：`bin/nibi-rs` + `build.json` + `package.json`；
  Windows 平台包的二进制名为 `bin/nibi.exe`，只供本机命令行使用，不进入 SSH 远端部署表。
  内核按 `@nibi-studio/cli-<Platform::package_id()>@<自身版本>` 取包，404 退 `latest`，再用
  `exec-wire::handshake::PROTOCOL` 核对协议。
  `win32-x64-msvc` 从 4.1.1 起发布（4.1.0 及以前没有 Windows npm 平台包）；
  `release-manifest.json` 的 npm `packages` 已包含它。
  **Android 自 2026-11-17 起不发布**：NIBI-GO 已把内核 fork 进 `NIBI-GO/kernel` 自建
  `libnibi.so`/`nibi-rs`，不再消费 `@nibi-studio/cli-android-arm64`；`package.mjs` 仍保留
  Android 打包代码供历史/手动验证，但 workflow matrix 与 META 都不再包含它。
- **META 入口包**：`@nibi-studio/cli`，只含 `bin/nibi` 启动器、README/LICENSE 与精确锁版本的
  `optionalDependencies`。它是**唯一**暴露全局 `nibi` bin 的 npm 包（用户安装
  `npm install -g @nibi-studio/cli`）：启动器按 `process.platform`/`process.arch` 解析同版本
  平台包里的 `bin/nibi-rs`（Windows 为 `bin/nibi.exe`），原样转发 argv/stdio/信号，并把 `NIBI_MANAGED_*`、
  `NIBI_MANAGED_PACKAGE=@nibi-studio/cli`、`NIBI_MANAGED_PLATFORM_PACKAGE=<平台包>` 写进
  子进程环境，供 Rust 的 `nibi update` 使用。不支持的平台 fail-closed（退出码 1，错误里
  列出支持的平台），不回退到别的架构或 Node CLI。打包入口是
  `scripts/rust-cli/npm/meta-package.mjs`，启动器模板在同目录 `bin/`。

Node `@nibi/cli` 已退役为内部私有 workspace 包：没有 `bin`、不发布、不再构建 Node CLI/TUI，
只保留 `nibi.cjs`（`--desktop-agent` 构建）供 DWF、插件宿主与远端 Source Server 使用。
不要给任何 Node 包重新加回 `nibi` bin，否则会和 META 包争抢全局入口。

### 版本与发布顺序

- **版本同源**：根 `package.json`、内核 `nibi-rs --version`、平台包 `version`、
  `build.json.version`、META 包 `version` 与它锁定的平台包版本必须逐字相同。CI 的
  `rust-npm-packages` pack job 把同一份版本写进 `NIBI_RELEASE_VERSION`（编译期）与打包参数，
  并在非 Android target 上跑 `nibi-rs --version` 断言；META pack 也读同一个版本。
- **发布顺序**：平台包 → META。`meta` job 的 `needs: publish` 保证所有平台包先发完；发布前还会
  `npm view` 逐个核对四个平台包在该版本存在，缺一个就失败。手动补发时也保持这个顺序。
- 本地 `cargo build --release`（不设 `NIBI_RELEASE_VERSION`）报告的仍是 `0.1.<build-number>`，
  专供本地开发、让执行器缓存与产品版本互不覆盖；**打进安装包的内核必须是产品版本**——
  `prepare-rust-kernel` 在 `NIBI_ENV=production` 下发现不一致会直接 fail 打包。

### 发布方式与操作

- 发布方式：**npm trusted publishing（OIDC）**，不需要任何 token/secret；发布身份由 npm 上每个包的
  Trusted Publisher 设置绑定。
- **一次性登记**：运营者在 npmjs.com 给每个包配置 Trusted Publisher——组织/用户 `Ebonyhtx`、
  仓库 `nibi-client`、workflow `rust-npm-packages.yml`、权限只勾 `npm publish`。平台包与 META 包
  `@nibi-studio/cli` 各要一份；新包首次发布前必须先登记（若 npm 要求包已存在才能配置，由运营者
  在交互终端用 OTP 手工首发一次，**不要**把 token 写进 CI 或仓库）。
- 手动补发：Actions → `rust-npm-packages` → Run workflow → 勾 `publish`（`version` 可覆盖版本）。这是正式兜底发布路径（4.1.0 即用 dispatch 发布、标签后对齐）；同一个版本已存在时 job 会跳过而不是失败；META 仍会在平台包核对通过后才跑。
- 已发布版本不可覆盖：要修就发新版本，旧版本只能 `npm deprecate`。
- **`4.0.1` 不可用**：`linux-x64-gnu` / `linux-arm64-gnu` / `darwin-arm64` 是 2026-11 手工验证
  时发的，包内二进制仍报告 `0.1.x`（当时还没有 `NIBI_RELEASE_VERSION` 注入），与包版本不一致；
  `android-arm64` 在 4.0.2 之前从未发布。第一个版本同源的发布从 `4.0.2` 起；META 包在新版本
  首次发布前从未上线，不要拿 4.0.1 做 META 的首次发布。

## Source Server 远端产物

当前远端工作区只发 `linux-x64` / `linux-arm64` 两个 `nibi-server-<target>.tar.gz` 与
`source-server-release.json`；`darwin-x64` / `darwin-arm64` 随 macOS 一起暂缓。产物由同一条
staging 链产出，**不是 Rust 构建**：

1. 触发 `source-server-release` workflow（`workflow_dispatch`，ubuntu-latest）。它跑
   `NIBI_ENV=production pnpm prepare:remote-assets:linux`，把两个 Linux 包与 descriptor 放进
   `packages/desktop/mock-cdn/releases/<版本>/`，校验版本、sha256、size 与执行位后上传 artifact。
   - 不要在 Windows 本机跑：staging 里 `spawn("pnpm")` 在 Windows 会 ENOENT，Windows 的 tar
     也保不住 POSIX 执行位（远端解压后直接跑 `bin/nibi`）。
   - 以后恢复 macOS 时，workflow 改回 `pnpm prepare:remote-assets`，并把 descriptor 校验和
     manifest 的 target 列表一起加回两个 darwin target。
2. 下载 artifact，由运营者按私有发布流程把 3 个文件上传到内容 CDN 的版本目录；公开仓不记录
   服务器路径、发布脚本或对象存储账号细节。
3. 发布后的公网地址是 `https://dl.nibistudio.cn/releases/electron/<版本>/…`。

descriptor 的 `version` 必须等于产品版本（根 `package.json`）：客户端
`sourceServerReleaseResolver` 不匹配会直接拒绝，发布侧的 URL 前缀也按同一版本校验。

## npm 铁律（踩过的坑，别再踩）

1. **版本号永久占用**：同一个版本不能覆盖。要改就发新版本；已发布的只能 `npm deprecate`，不能删。
2. **发布只从 `main` 的 `v<版本>` 标签走**，标签必须等于根 `package.json` 的版本（workflow 里有守卫）。
3. **provenance 要求 `package.json.repository.url`** 与 OIDC 令牌里的仓库一致（`git+https://github.com/Ebonyhtx/nibi-client.git`），
   缺了会 `422 Error verifying sigstore provenance bundle`。平台包与 META 包都已固定在
   `scripts/rust-cli/npm/package.mjs` / `meta-package.mjs`（共享 `REPOSITORY_URL`）。
4. **公开仓 workflow 不许出现 `secrets.*`**（`scripts/check-public-repo.mjs` 强制），所以发布只用 OIDC；
   不要为了"图省事"往里加 `NPM_TOKEN`，那会让 `public-repo-policy` 直接红。
5. **Trusted Publisher 一旦创建不可修改**：仓库/工作流文件名写错只能删掉重建；权限只勾 `npm publish`，
   不要勾 `npm dist-tag`（最小权限）。
6. **手动发布要 OTP**：npm 账号开了 2FA 后，`npm publish` 会要一次性密码，只能在交互终端里跑；
   不要试图在脚本/CI 里绕（npm 正在限制能绕过 2FA 的 token）。
7. **`0.0.0-stage` 占位版本**：npm 在带 2FA 的发布流程里会写这条内部记录，删它要 OTP，不影响安装与 `latest`，别当故障。
8. **改了包名/平台清单要同步四处**：`package.rs` 的 `PACKAGE_PREFIX`、`package.mjs` 的
   `TARGETS`/`name`、META 启动器的 `PLATFORM_PACKAGES`、平台包与 META 的测试夹具；本文档
   另记发布口径。Android 已不属于发布清单。
9. **Intel Mac / Android 不发**：`scripts/rust-cli/npm/package.mjs` 的 `TARGETS` 是可打包平台清单；
   发布矩阵只取 linux×2 / darwin-arm64 / win32-x64。`Platform::published()` 只管 SSH 远端
   （linux/darwin）；Windows ARM64 暂不发布；Android 由 NIBI-GO 自建内核。
10. **META 始终最后发**：平台包先于 `@nibi-studio/cli`；不要为了"先让用户能装"把 META job 提前，
    也不要在平台包缺失时用 `--ignore-optional` 绕过。
11. **全局 `nibi` 只属于 META 包**：Node `@nibi/cli` 不再有 `bin`；SEA、`build:nibi`、
    release-it 的 Node CLI 发布链均已删除，不要恢复。

## 为什么不是"从 dev 发"

npm 版本号永久占用、且 provenance 会把产物绑定到具体 commit。若从 `dev` 发，`main`（默认分支、对外展示）
会落后于实际发布的代码，出问题时无法用标签追到一个官方分支上的 commit。所以：**集成分支随便动，发布一定从
`main` 的标签走。**
