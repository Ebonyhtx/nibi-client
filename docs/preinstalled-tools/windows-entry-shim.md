# Windows 入口 shim（NIBI 版）

Status: accepted（机制移植自上游 `docs/preinstalled-tools/windows-entry-shim.md`，决策差异见「与上游的差异」）

## 为什么改

Windows 入口原来是一份无扩展名 sh 脚本（Git Bash 按 PATH 解析）。该形态只覆盖 Git Bash
调用方：Python `subprocess.run(["pdftoppm", ...])`、pdf2image（会拼成 `pdftoppm.exe`）、
Node `execFile` 等不经 shell 的调用方找不到无扩展名入口。改用原生 `.exe` shim 后，任意
调用方都能按 PATH 找到入口。

## 方案

每个入口是一个 shim 可执行文件 `<name>.exe`，加一个同名配置 `<name>.shim`。shim 只做
一件事：读取配置，按配置设置环境、启动目标，等目标结束，返回目标的退出码。

```text
调用方（任意方式：Git Bash、cmd、PowerShell、Python 列表参数、Node execFile）
  │  按 PATH 找到 <bin>\qpdf.exe（普通可执行文件，所有调用方都认得）
  ▼
shim 进程 qpdf.exe
  │  读 <bin>\qpdf.shim（UTF-8 JSON）→ 设置环境 → 拼命令行
  │  CreateProcessW(目标)，创建时直接加入 shim 创建的作业对象
  ▼
目标进程（真实程序，仍在原安装位置）── 退出码 ──► shim 以同一退出码退出
```

- 所有工具共用同一个 shim 程序，入口之间只有配置不同。
- shim 的行为契约（作业对象 kill-on-close、Ctrl+C 透传、参数原样追加、退出码透传、
  配置缺失/目标不存在 → stderr 一行原因 + 固定退出码 127）与上游规格逐字一致，源码
  `packages/desktop/native/windows-preinstalled-entry-shim/shim.c` 逐字移植（唯一改动：
  错误前缀品牌名 + MinGW 头文件兼容宏，见下）。

## 配置文件 `<name>.shim`

UTF-8 编码的 JSON，schemaVersion 固定为 1，字段 `target` / `args` / `env`（env 为
`{name, action(set|default|unset), value}` 数组，与 shared 契约的入口 env 三态同源）。
由登记链（`nibi_kit/preinstalled.py`）按登记的入口定义生成，占位符在写入时展开。

## 与上游的差异

| 项 | 上游 | NIBI |
| --- | --- | --- |
| 编译链 | 强制 MSVC（vswhere + VS 生成器），`/Brepro` 确定性 | **双编译器**：MSVC 在场走上游逐字语义；不在场走 MinGW gcc（`-static` 静态链运行库、`-fcf-protection` 对应 CFG、`-frandom-seed` + `SOURCE_DATE_EPOCH=0` + 去 build-id + 剥离符号近似确定性）。确定性实测见下。 |
| shim 缺席时的入口形态 | 写入口失败（`entryOutOfSync`），不退回 `.cmd` | **回退无扩展名 sh 脚本**（既有已验证形态）；清单 `form` 字段如实记录实际形态，Main 按形态判断在位与撤下范围 |
| shim 路径传递 | Main 经 initialize 消息传给预装进程 | Main → Host 进程 env（`NIBI_PREINSTALLED_ENTRY_SHIM`）→ Agent spawn env → 登记链读取 |
| 清单语义 | 构建期静态 catalog.json + 下载安装事务 | 本地登记清单（catalog.json + sha256 sidecar），`form` 字段为本批新增 |
| 架构 | x64 / arm64 | **x64**（arm64 留 TODO，代码按 arch 预留） |

## shim 的来源、构建与打包

| 项目 | 规定 |
| --- | --- |
| 源码 | `packages/desktop/native/windows-preinstalled-entry-shim/`（shim.c + CMakeLists.txt）。只依赖 Windows API，静态链 C 运行库（MSVC `MultiThreaded`；gcc `-static`）。MinGW 头文件缺 `PROC_THREAD_ATTRIBUTE_JOB_LIST` 声明，shim.c 顶部有 SDK 取值的兼容宏（`0x00020068`，SDK 在场时以 SDK 为准） |
| 构建 | `pnpm --filter @nibi/desktop prepare:preinstalled-entry-shim`（即 `scripts/build-windows-preinstalled-entry-shim.mjs --ensure`）。编译器探测：env `CMAKE` → vswhere（VC 工具集 + VC CMake 组件）→ PATH cmake（MinGW 生成器）。源指纹缓存（CMakeLists + shim.c + 脚本三件套的 sha256）命中即复用，`--check` 只校验不回退编译 |
| 开发产物 | `packages/desktop/bundled-tools/win32-<arch>/preinstalled-entry-shim/nibi-preinstalled-entry-shim.exe`（已 gitignore）+ `build.json`（version/arch/compiler/determinism/source/binary） |
| 打包位置 | `resources/preinstalled-entry-shim/nibi-preinstalled-entry-shim.exe`（electron-builder extraResources，产物在场才进包）。TODO(打包链收尾)：打包流水线先跑 prepare；上游对 shim 显式签名并校验签名者与主程序一致，NIBI 接证书后补同款 afterSign 断言 |
| 替换判断 | 以 shim 文件的 SHA-256 判断 bin 中的 `.exe` 是否需要替换，不另设版本号 |

### 确定性实测（2026-11-30，本机 Windows 10 x64）

- MSVC（VS 2022 BuildTools，vswhere 命中）：同源码清缓存连编两次 sha256 均为
  `d5c5b2577c7758d2f2b0ed1061fba097296bcba7760dac111f9f2ea5a8748a50`，`/Brepro` 生效，
  build.json 记录 `determinism: "msvc-brepro"`。
- MinGW gcc 16.1.0（WinLibs UCRT）：`-frandom-seed` + 剥离 + 去 build-id 之后仍差两个
  字节 —— PE 头 `TimeDateStamp` 与连带 `CheckSum`；按 `SOURCE_DATE_EPOCH=0` 固定后清
  缓存连编两次 sha256 均为
  `c1549f889c66c7aefef9b5a40dac8d41ab10a8cfd6c025ff63e0f90263116399`，build.json 记录
  `determinism: "verified"`。gcc 路径默认连编两次实测，不一致时保守降级记录
  `determinism: "unverified"`（入口替换判断仍按 build.json 的 binary 摘要，行为不变）。

## bin 目录与入口维护

```text
<数据根>\preinstalled-tools\<release>\bin\
├─ qpdf.exe            shim 程序副本（所有入口内容相同）
├─ qpdf.shim           该入口的配置
├─ soffice             sh 脚本入口（shim 缺席时回退登记的形态）
└─ …
```

- 写入口（shim 形态）：先原子写 `<name>.shim`，再放入 `<name>.exe`——`.exe` 出现时入口
  才可见，可见时配置一定已就绪（上游规格逐字）。
- 替换 shim 副本：以 SHA-256 比对 bin 里现存的 `.exe` 与 shim 源——字节相同就跳过
  （不碰正在运行的 `.exe`，只照常替换不被锁定的 `.shim` 配置）；不同则先 retire 旧
  `.exe` 再放入新字节（上游 writeWindowsEntries 同款）。
- 实测（Windows 10 x64，本批复核）：运行中的 `.exe` `unlink` 报 EPERM、`rename` 可行；
  改名后原名立即可放新文件；`.shim` 配置不被锁定；`.retired` 中的运行中副本删不掉、
  进程结束后可删。与上游 13 号票结论逐字一致。
- 同一入口名换形态登记：先撤旧形态文件再写新形态（旧形态含 `.exe` 时走 retire）。
- 撤入口（管理面「移除入口」与登记链换形态维护一致）：Windows 上 `.exe` 先改名到
  `.retired\<name>-<随机>.exe`（新调用立即找不到入口，正在运行的调用照常跑完），随后
  尽力删除；`.shim` 配置与 sh 脚本直接删除；每次入口维护尽力清理 `.retired`（失败不
  影响结果，仍在运行的副本留给下次）。清单原子写并同步维护 sha256 sidecar。

## 清单完整性与签名

- 本地清单每次写盘后同步写 `catalog.json.sha256`（文件字节 sha256）；读取方发现
  sidecar 在场就校验，不匹配（整体重读一次确认，吸收「先写清单再写 sidecar」两文件
  无法原子同换的竞态窗口）按清单不可用处理（fail-safe：工具归属未知，不回收任何入口）。
- 保护文件（sidecar/sig）读取按 errno 分流：ENOENT = 该保护层缺席，降级接受；其他读
  错误（EPERM 等）fail-closed 按清单不可用。
- sidecar 缺席 = 「无签名清单」降级接受（上游 catalog.ts/rewrite.ts 无清单签名语义，
  查证后按此实现）。
- 非对称签名：sidecar 名 `catalog.json.sig`；`catalog.json.sig` 在场且公钥已配置时
  ed25519 验签（拒绝 → 清单不可用）；公钥未配置（内置占位常量为空，骨架期常态）如实
  记录后按无签名清单降级，不假称通过。公钥内置位
  `NIBI_PREINSTALLED_TOOLS_CATALOG_PUBLIC_KEY_PEM`，验签函数
  `verifyPreinstalledToolsCatalogSignature` 支持调用方注入公钥（测试/构建期注入）。
  密钥生成 / CI 签发流程是运营面（接线步骤见下「占位接入说明」）。

## CDN 下载事务

`packages/desktop/src/main/desktopPreinstalledToolsDownload.ts`（Main 进程，照上游
`download.ts` 语义）：多候选基址按序尝试、流式 sha256 + 超长守卫、失败分类
（network/interrupted/checksum/disk-space）、最深错误排名、临时文件 + 原子 rename 发布、
失败不回收任何入口。CDN 基址 = `NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL`（逗号分隔多候选，
**无默认值——真桶 URL 占位**）；未配置时管理面不出现「下载/更新」按钮。

## 占位接入说明（运营者给到配置后各需几步）

- **真桶 URL**：把桶基址填进部署环境的 `NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL`（逗号
  分隔多候选，按书写顺序尝试），或在 `desktopPreinstalledToolsDownload.ts` 顶部补默认
  常量（上游形态）。无需改代码的其他部分：清单里给工具写 `download` 元数据
  （Python `register_tool(..., download={...})` 或未来的远程清单同步），管理面按钮即
  出现并走真实下载事务。
- **签名密钥**：生成 ed25519 密钥对；公钥 PEM 填入
  `NIBI_PREINSTALLED_TOOLS_CATALOG_PUBLIC_KEY_PEM`（shared node.ts）；CI 用私钥对
  catalog.json 字节做 detached sign，base64 写 `catalog.json.sig`（与 sidecar 同目录）。
  验签端无需改动。
- **打包签名（shim 本体）**：接代码签名证书后，在 electron-builder afterSign 显式签名
  `resources/preinstalled-entry-shim/nibi-preinstalled-entry-shim.exe` 并校验签名者与
  主程序一致（上游同款断言）。

## 验收（本批已执行）

- Windows x64 本机（MSVC + MinGW 双编译链）：构建、缓存复用、PE 校验、确定性两次连编
  一致（数值见上表）。
- Python 登记链端到端（合成引擎）：注入真 shim → 登记 `.exe`+`.shim` → 清单 `form=shim`
  + sidecar → Python 列表参数（含空格、中文、`%`）逐字透传 → 非零退出码透传（rc=7）→
  Git Bash 裸名调用 → 无 shim 变量回退 sh 脚本（`form=script`，Git Bash 执行真 exe）。
- shim 行为与构建脚本的单测见 `packages/desktop/test/preinstalledEntryShim*.test.ts`。
- 尚未执行：Windows 真机 Ctrl+C 场景、arm64 编译、electron-builder 签名链路（打包链
  收尾批）。
