# 预装工具制品制作管线（NIBI 版）

把上游（zcode v4.0.0）`scripts/preinstalled-tools/` 的制作管线做 NIBI 化移植：上游仓库里
这个目录只有 `README.md` 与 `catalog.test.ts`（转换器本体是内部件，未随仓发布），本目录
按其 README 职责文档做 NIBI 子集实现，产出**真实下载、真实打包**的 win32-x64 制品
（darwin 留 TODO 不做）。

## 目录

```text
build.mjs                  编排入口（--only / --resume / --prefetch / --no-verify）
common/
  inputs.mjs               固定 URL、大小、SHA-256 的下载缓存（fetch 三连重试 + curl 回退；
                           缓存命中零网络；原子改名发布；不做跳过验签模式）
  tar.mjs                  确定性 tar.gz（流式：LibreOffice 1.6GB 树不进内存；固定顺序/
                           权限/时间，ustar + PAX 超长路径；写出时算 sha256）
  schema.mjs               catalog 条目 zod schema（download 字段与 shared
                           preinstalledToolArchiveSchema 对齐，见 schema.test）
  assembly.mjs             装配公共层：requiredFiles 门禁、安装体积实测、包内
                           nibi-tool-resource.json / SOURCES.json、归档产出与拒绝覆盖
  verify.mjs               安装验收：解包到临时目录 → 按 rewrite 声明模拟占位改写 →
                           按 entries/runtimeChecks 真跑（输出含 expectedOutput 才算过）
  exec.mjs / toolkit.mjs   外部命令执行、recipe 输入获取（首次下载把实测摘要写回 recipe）
  zstdcat.mjs              Node zstd → bsdtar 接力（取 PBS full 构建的 python/licenses/）
  pipeline.test.mjs        vitest 单测（schema 对齐互证 / 缓存命中 / 确定性归档 / 幂等）
tools/
  qpdf.mjs pandoc.mjs poppler.mjs libreoffice.mjs python.mjs math-venv.mjs math-tex.mjs
recipes/                   每平台一份固定来源清单（URL/size/sha256；官方签名清单核对或
                           首次下载建立摘要后写回）
```

## 运行

```sh
node scripts/preinstalled-tools/build.mjs                       # 全部 7 件
node scripts/preinstalled-tools/build.mjs --only qpdf,pandoc    # 单件可独立重跑
node scripts/preinstalled-tools/build.mjs --resume              # 归档+摘要一致就跳过
node scripts/preinstalled-tools/build.mjs --prefetch            # 只预热下载缓存
pnpm vitest run scripts/preinstalled-tools/common/pipeline.test.mjs
```

`nibi-math-venv` 的依赖锁（数模插件 `tools/requirements-3.12.lock`）不属于本仓，
运行时用 `NIBI_MATH_LOCK` 指向它；未设置时该件 fail-closed（不会静默跳过哈希核对）。

产物与下载缓存默认放仓库外（`%TEMP%/nibi-preinstall-artifacts`、`%TEMP%/nibi-preinstall-cache`），
**制品大文件不留仓**；catalog JSON 由 build.mjs 汇总写进
`packages/desktop/src/preinstalled-tools/catalog.json`（进仓，供后续内置进包与 CDN 上传波次消费）。

## 产物流（NIBI 口径）

```text
<output-dir>/preinstalled-tools/<toolId>/<resourceId>.tar.gz     制品归档
<output-dir>/preinstalled-tools/<toolId>/entry.json              资源条目（含 download 元数据 + provenance）
<output-dir>/preinstalled-tools/<toolId>/build-state.json        制作记录（输入摘要/删减清单/验证证据）
packages/desktop/src/preinstalled-tools/catalog.json             汇总 catalog（进仓）
```

catalog 条目结构沿上游 catalog.json 的资源形状（toolId/displayName/resources[resourceId/
version/platforms/binaryArch/installedSizeBytes/requiredFiles/rewrite/entries/runtimeChecks]），
差异一处：上游归档块叫 `archive`，NIBI 按共享契约命名为 `download`
（`preinstalledToolArchiveSchema`：format/sizeBytes/sha256/path），path 是 CDN 分区相对路径
`preinstalled-tools/<toolId>/<resourceId>.tar.gz`；CDN base 不写死（上传与 Dialog 接入归后续波次）。

## 与上游的差异（如实记录）

| 项 | 上游 | NIBI 本批 |
| --- | --- | --- |
| 转换器本体 | 内部件（未随仓发布） | 按 README 职责做 NIBI 子集（无 Mach-O/ELF/PE 结构门禁、无 conda 闭包、无 GPL 源码随包——PE 都是官方发行物原样使用） |
| python | python-build-standalone + 锁定 wheel + RECORD/EXTERNALLY-MANAGED/unchecked-hash pyc/tests 删减 + overlay 附加区 | 同法逐条落实；wheel 版本不锁死（当次解析最新稳定版），wheel 与实际安装结果 sha256 记 SOURCES.json / build-state；入口 zcode-python → **nibi-python**；占位符 `/__zcode_python_install__` → `/__nibi_python_install__`；zcode/ → **nibi/**（constraints） |
| qpdf | conda-forge 闭包求解 | 官方 GitHub Release msvc64.zip（官方 PGP 签名清单核对 sha256），bin/ 只留运行必需 |
| pandoc | 官方归档 + Hackage 源码归档随 provenance | 官方 Release zip（3.13），源码归档 URL 记 SOURCES.json（发布阶段再存档，同上游口径） |
| poppler | conda-forge 26.10.0 | poppler-windows 社区 Release 26.09.0（manifest 指向的官方 Windows 构建社区分发）；POPPLER_DATADIR 注入 |
| libreoffice | msiextract + 分离验签 | msiexec /a 管理解包（无需管理员）；26.8.3（上游 26.8.1 已移出 TUNA stable）；Noto CJK 字体为显式补充输入（noto-cjk 固定提交；26.8.x MSI 实测不再捆绑）；System64 VC 运行库入 program/ |
| python（数模 venv，新增） | — | python.org 3.12.10（对齐数模锁生成解释器）；本机残留同版本空注册 → 同版本 /quiet 撞 1603，改用官方安装器 Burn Package Cache 的官方 MSI 副本 msiexec /a 拼装 + ensurepip 装 pip；依赖按数模 tools/requirements-3.12.lock --require-hashes 装（TUNA）；入口 **nibi-math-python**；占位符 /__nibi_math_venv_install__ |
| TeX（数模，新增） | — | 清华 tlnet install-tl + profile（scheme-basic，自管树全进包）+ tlmgr 装 36 探针对应的包（longtable/tabularx 由 tools 提供、xdvipdfmx 并入 xetex，TL2026 无这三个独立包）+ 补装 xetex（scheme-basic 无 XeTeX，数模链路是 XeLaTeX）+ update --self --all 整树同步；resourceId 用 install-tl 声明的 TeX Live 年份（nibi-math-tex-2026-win32-x64-r1） |
| 双平台 | darwin/win32/arm64 | **win32-x64 先行**；darwin 留 TODO |
| 字节码/路径门禁 | 全套公共门禁（pyc 重编译比对等） | 同口径删减+unchecked-hash pyc；上游的构建路径门禁/许可证完整审阅流程未移植（SOURCES.json 如实记录来源与许可路径） |

## 制作纪律

- 输入缓存命中即零网络；下载先写临时文件，sha256/大小核对后才原子改名发布。
- recipe 首次无摘要的输入下载后把实测 sha256/size 写回（上游：先建立摘要才写入 recipe）。
- 归档拒绝覆盖已有产出（上游同款）；每次制作使用全新工作目录。
- 每件制品打包后必须过「解包 + 占位改写 + 运行检查」验收（`--no-verify` 不推荐）。
