# GPUI 原生壳文件、Git 与预览深化（W1-10）

实现位置：`apps/nibi-desktop-gpui/src/files.rs`（目录浏览、文件操作安全边界、工作区搜索、文本/图片/文档/媒体预览与文件链接解析）、`src/documents.rs`（PDF/DOCX/XLSX 文本抽取与媒体类型识别）、`src/attachments.rs` / `src/artifact_preview.rs`（Document/Media 预览变体）、`src/git.rs`（丢弃/推送/拉取/提交图/分支比较）、`src/git_checkpoint.rs`（workspace 级检查点）、`src/platform.rs`（在文件夹中显示）、`src/app/actions/files.rs`、`src/app/actions/git.rs`、`src/app/actions/resources.rs`、`src/app/state.rs` 与 `src/app/render.rs`（面板与交互、会话文件链接点击）。

## 1. 文件面板与安全边界

- 目录浏览：保留目录优先/按名称不区分大小写排序、进入子目录、上级、刷新、新建文件（原生保存对话框）与路径 jail；选中文件进入预览卡片。当前仍是逐级目录列表，不是带懒加载的虚拟文件树，也没有文件 watcher、Git 装饰、sticky 目录、拖拽或右键菜单。
- 重命名：行内 `Textarea` 输入新名称（Enter 或「确定」提交，「取消」退出）。`validate_new_name` 拒绝空名、`.`/`..`、路径分隔符与控制字符；`rename_path` 要求父目录 canonicalize 后仍在工作区内，拒绝重命名工作区根、符号链接自身与已存在目标；成功后会同步更新当前选中路径与行定位，若选中的是被重命名目录的子项则清空选中。
- 删除：首次点击进入待确认状态（行内显示「确认删除 / 取消」，并提示再次点击确认），再次确认才调用 `delete_path`。`delete_path` 不跟随符号链接，拒绝删除工作区根本身及越界路径；普通文件 `remove_file`，目录 `remove_dir_all`，Windows 目录符号链接只删除链接；删除当前选中文件或其所在目录会清空预览与编辑态。
- 另存为：文本预览（或编辑中的内容）通过 `cx.prompt_for_new_path` 选择目标；`save_text_file_as` 允许目标不存在，要求父目录位于工作区内，拒绝覆盖符号链接与目录；成功后刷新目录并选中新文件。截断的文本不允许编辑/另存，当前编辑仅支持 UTF-8 文本。
- 预览标题栏操作：编辑（未截断文本）、另存为、复制路径、在文件夹显示（`platform::reveal_in_file_manager`：Windows `explorer.exe /select,<path>`，macOS `open -R`，Linux `xdg-open` 父目录）、系统打开（`cx.open_with_system` 交给本地默认应用）、保存/取消。

## 2. 工作区搜索

- 查询框非空时面板切换为工作区搜索结果，空查询恢复当前目录列表；输入变化递增请求号并在后台线程扫描，返回时校验请求号与工作区，避免过期结果覆盖。
- 忽略规则：`build_ignore_matcher` 优先读取工作区根的 `.nibiignore`（每行 `GitignoreBuilder::add_line`）；不存在 `.nibiignore` 时读取 `.gitignore`，并在没有 `.nibiignore`（或两者都没有）时附加内置默认排除清单（`.git/`、`.hg/`、`.svn/`、`node_modules/`、`bower_components/`、`__pycache__/`、`venv/`、`coverage/`、`cmake-build-*`、`bazel-*`、`Pods/`、`DerivedData/`、`storybook-static/`、`playwright-report/`、`*.egg-info/` 等）。不自动创建工作区文件；规则只来自根目录单文件，不递归读取子目录 `.gitignore`/`.nibiignore`。
- 扫描：`scan_workspace_files` 跳过符号链接，目录深度上限 32，结果上限 `WORKSPACE_SEARCH_LIMIT = 1000`（UI 最多展示前 100 条并提示）；相对路径统一 `/` 分隔。
- 排序：对齐 Node 规则，前缀命中优先、子串命中次之、子序列模糊匹配再次，并叠加 relative-path 与关键词加分；空查询返回空。选中结果后目录或文件直接打开，文件沿用预览卡片。

## 3. 预览能力

- 文本：读取上限 512 KiB（`MAX_TEXT_PREVIEW_BYTES`），按扩展名给出 MIME（markdown/json/html/css/js/ts/xml/yaml/toml/rs/py/sh/txt/log/csv 等，未识别归 `text/plain`）；疑似二进制（NUL 或控制字符超阈值）返回明确的 Unsupported 提示。超过上限只展示前 512 KiB 且 `editable=false`。
- 图片：常用位图扩展名经 `gpui_kit::ImageFormat` 内嵌，上限 16 MiB；SVG/ICO 等不支持格式给出提示。
- 文档（`documents.rs`）：上限 25 MiB、抽出的正文上限 256k 字符；只做文本抽取，不渲染原始版式、图片、图表或批注，不执行宏，也不做 OCR。
  - PDF：`pdf-extract 0.12` 按页抽取文本（`catch_unwind` 防第三方解析 panic），每页前加 `--- 第 N 页 ---` 并保留页数；无文本（扫描件/纯图片）或损坏文件返回 Unsupported 提示。
  - DOCX：解压 `word/document.xml`，用 `roxmltree` 收集 `w:p` 段落、`w:t` 文本、`w:tab`/`w:br`/`w:cr` 与 `w:tc` 单元格分隔；空文档与超长截断有提示。
  - XLSX：解析 `xl/sharedStrings.xml`、`xl/workbook.xml`、`xl/_rels/workbook.xml.rels` 与工作表 XML；支持共享字符串、内联字符串、布尔和普通值，按工作表输出 `=== 标题 ===` 与 TSV 文本；上限 20 个工作表、每个 400 行、64 列，超限标 `truncated`。
- 媒体：按旧桌面 `media-preview.ts` 的 11 种扩展名识别（mp4/mov/webm/m4v/mp3/wav/m4a/ogg/opus/flac/weba），文件面板与附件/产物预览展示类型、MIME 与大小信息卡；不下载/不内嵌播放，提示可用「系统打开」交给本地应用。
- 复用：附件面板与工作流产物面板的 `render_attachment_preview_body` 同样支持 Document/Media 变体；`artifact_preview.rs` 的 MIME 猜测补充 pdf/docx/xlsx 与媒体扩展名，文档分支沿用相同 25 MiB 上限与 256k 字符上限（文本分支仍沿用各自原有的附件/产物文本上限）。

## 4. 文件链接与行号

- 词法解析（`parse_file_link_target`）：支持 `path:12`、`path:12:3`、`path:12-15,20`、`path#L12-L15`（大小写 L）、`file:///...`（Windows 去掉前导 `/` 与盘符规范化）、`%20` 百分号解码、`<...>` 包裹与引号裁剪；返回路径、行区间（多区间、`end.max(start)`）与列号。
- 解析打开（`resolve_file_link`）：拒绝空路径、`~/`、相对路径中的 `..` 与 Windows `Prefix` 组件；绝对或相对路径 canonicalize 后要求位于当前工作区根内且不是目录，返回 `FileLinkTarget { path, relative, line_ranges, column }`。
- 会话 Markdown：`set_markdown`/`refresh_markdown` 显示前经 `linkify_file_references` 把裸本地文件路径转为 `[显示文本](<目标>)`，跳过围栏代码块、行内代码、已有 Markdown 链接 `](` 与 URL/`://`，保留中英文标点边界与配对的括号；要求带行号/列号或含路径分隔符，或属于文档扩展名，避免把普通单词误链。转换幂等（第二次不会重复包裹）。
- 点击处理：会话 `TextView::on_link_click` 调用 `open_message_link`；`http(s)://` 走系统浏览器，其余走文件链接解析——打开文件面板、切换父目录、刷新目录并选中文件，传入行区间。解析失败写入 `status_notice`。
- 行定位渲染：文本与文档预览卡片显示「行定位：第 x–y 行」条，正文用 `uniform_list("file-preview-lines")` 逐行渲染行号列与单行省略文本，高亮目标行区间，并通过 `UniformListScrollHandle::scroll_to_item_strict(start-1, ScrollStrategy::Top)` 滚动到起始行；列号已解析但 UI 暂未按列高亮。超出文件行数的区间会按实际行数 clamp；图片/媒体/Unsupported 无行号。
- 附件面板与产物面板的行号/链接定位按后续切片处理，本切片只在文件面板内落地。

## 5. Git 面板深化

- 底层 Git adapter（`git.rs`）：所有命令经 `run_git_with_env` 执行，清理 `GIT_DIR`/`GIT_WORK_TREE`/`GIT_INDEX_FILE`/`GIT_COMMON_DIR`/`GIT_OBJECT_DIRECTORY`/`GIT_ALTERNATE_OBJECT_DIRECTORIES`/`GIT_CONFIG_PARAMETERS` 等本地注入环境变量，设置 `GIT_TERMINAL_PROMPT=0`、`GIT_PAGER=cat`、`PAGER=cat`、`TERM=dumb`、`LC_ALL=C`、`LANG=C`、`GIT_LFS_SKIP_SMUDGE=1`、`GIT_OPTIONAL_LOCKS=0`，使用 `-c core.quotepath=false`（中文路径不转义），Windows 隐藏控制台；错误统一带退出码/stderr 摘要。
- 丢弃（`discard`）：未跟踪项经 `files::delete_path` 安全删除；已跟踪项 `git restore --worktree` 或 `git restore --staged --worktree`（暂存丢弃同时还原 index 与工作区）。UI 每个变更项提供「丢弃改动」「丢弃暂存」，均为两步确认（行内出现「确认丢弃 / 取消」）；成功/失败写 `git_notice`/`git_error` 并刷新状态。
- 推送（`push`）：无 upstream 时优先选 `origin`（否则第一个 remote）执行 `git push --set-upstream <remote> <branch>`，已有 upstream 时直接 `git push`；返回「已推送到 …」提示，失败带中文前缀。
- 拉取（`pull`）：仅 `git pull --ff-only --no-edit`，无 upstream 或分叉/冲突直接报错并提示不会创建合并提交；UI「拉取」在无 upstream/无当前分支时禁用。
- 提交图/日志：`load_commit_graph` 调用 `git log HEAD --branches --tags --remotes --date-order --topo-order --skip/--max-count --format=%H%x00%P%x00%an%x00%at%x00%s%x00%D%x1e` 解析提交、作者、提交时间、装饰引用（HEAD/branch/remote/tag，过滤 `HEAD ->` 指针）。面板展示最近 30 条：短 hash、refs 徽标、subject、作者 · 相对时间（刚刚/N 分钟前/N 小时前/N 天前）；目前没有「加载更多」分页。
- 分支比较：有 upstream 时 `load_comparison` 用 `git diff --numstat -z --find-renames <upstream>...HEAD --` 生成比较（`GitComparison { base_ref, head_ref, label, files }`），显示「分支比较 · 上游 · N 个文件」列表（路径、新增/修改/删除/重命名、+增 −删）；点击「差异」经 `load_branch_diff`（`git diff --color=never --no-ext-diff <upstream>...HEAD -- <path>`）载入分支比较 diff，按 `GitDiffMode::Branch` 显示；最多展示前 50 个文件，无 upstream 时显示「当前分支与上游没有差异」。仓库子目录工作区会在路径展示/比较时使用 `resolve_repository` 与 repo-relative/workspace-relative 映射。
- 既有能力保留：状态分类、逐文件/整体暂存与取消暂存、暂存/工作区 diff（64 KB / 400 行上限）、提交、分支切换与新建、生成提交信息（`workspace/generateText` + 取消）。

## 6. Git Checkpoint

- 存储与命名（`git_checkpoint.rs`）：
  - hidden ref：`refs/nibi/checkpoints/<workspace sha256 前 12 位>/<checkpointId>`；checkpointId 由时间戳 + 随机后缀构成，`is_safe_checkpoint_id` 只允许字母数字/`-`/`_` 且 ≤128 字符。
  - manifest：`<config_dir>/checkpoints/<workspace hash>/<id>.json`（原子写临时文件再重命名），字段对齐 Node：`checkpointId/workspacePath/repoRoot/workspaceInRepoPath/createdAt/refName/commitOid/scope="workspace"`；读取时校验必需字段与 `scope`，损坏或非法 ID 被忽略；列表按 `createdAt` 倒序，删除同时删除 ref 与 manifest。
  - 临时 index：`<data_base>/.nibi/git-checkpoint-index/index-<id>`，优先复制用户 index 后 `git add -A -- <pathspec>`；复制失败回退 `read-tree HEAD`，仍失败用空 index，确保不触碰用户 index 与工作区分支 HEAD。
- 创建：`create_checkpoint` 以固定身份 `NIBI Checkpoint <checkpoint@nibi.local>` 在临时 index 上 `write-tree` → `commit-tree`（父提交为当前 HEAD，若存在），再 `update-ref` hidden ref 并写 manifest；scope 仅当前工作区（仓库子目录时 pathspec 限定在该子目录）。`create_snapshot` 用于恢复前捕获当前 live 状态但不写 manifest。
- 差异：`compute_diff`/`diff_checkpoints` 基于 `git diff --name-status -z` 与 `--numstat -z` 产出逐文件 kind/新增/删除行与 workspace/repo 两套相对路径；`display_path()` 对重命名显示 `old → new`。
- 三态恢复：`restore_between_checkpoints(workspace, from, to, force)` 先计算 from→to 的受影响路径，检查工作区现状是否仍等于 from（`git ls-tree` 内容 + `lstat` + `hash-object --no-filters`），冲突原因包括 `content-mismatch`、`missing-in-worktree`、`unexpected-file-in-worktree`、`type-mismatch`；无冲突或 `force=true` 时恢复非删除路径、删除 deleted/重命名旧路径，并复核工作区已等于 to。默认有冲突不改任何文件，返回冲突列表；UI 展示冲突摘要并出现「强制恢复 / 取消」。
- 面板操作：顶部「检查点 · N」区提供「创建检查点」；每条显示短 id 与相对时间，操作包括「恢复到此」（两步确认「确认恢复 / 取消」）、冲突时的「强制恢复」、以及「删除」（两步确认「确认删除 / 取消」）。恢复调用 `restore_to_checkpoint`：先对当前 live 状态拍临时 snapshot，按 `from=liveSnapshot → to=目标检查点` 执行恢复，结束后清掉临时 snapshot hidden ref，不写 manifest。删除调用 `delete_checkpoint` 清理 hidden ref 与 manifest；写操作受 `git_checkpoint_busy` 串行保护，成功后刷新状态、日志、比较与列表。
- 逐轮回退边界（会话文件回退/`applyFileRewind` 与 checkpoint 的自动绑定）尚未接线；当前为文件面板/ Git 面板内的手动检查点能力。

## 7. 状态、重置与工作区切换

- `NibiDesktopApp` 新增文件面板状态：`file_line_focus`、`file_preview_scroll`、`file_search_results/loading/request`、`file_rename_path/input`、`file_delete_confirm_path`；Git 面板状态：`git_comparison`、`git_log`、`git_checkpoints`、`git_checkpoint_busy`、`git_checkpoint_restore_confirm`、`git_checkpoint_force_target`、`git_checkpoint_delete_confirm`、`git_discard_confirm`，`git_selected` 扩为 `(path, GitDiffMode)`（Staged/Unstaged/Branch）。
- 关闭文件/Git 面板、切换工作区、打开/关闭会话面板时清理对应的确认态、行定位、搜索结果与 diff 选择；后台刷新返回时校验工作区或请求号，防止串台。

## 8. 验证

- `cargo fmt`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：**207 passed / 3 ignored**；fake-kernel 契约 **6 passed**。
- `cargo deny check`：advisories/bans/licenses/sources 全部 ok；`cargo audit`：0 漏洞，5 条既有已允许 unmaintained 警告。
- 新增/扩展测试：
  - `files::tests` +4 项（共 8 项）：重命名/删除/另存为的工作区内安全边界与越界拒绝；`.nibiignore`/内置排除与模糊排序；`path:line[:col]`、多区间、`#Lx-Ly`、`file:///` 解析与工作区 jail；裸文件路径链接化（代码块/行内代码/已有链接/URL 不受影响、中文标点边界、幂等）；预览覆盖文本/图片/媒体/损坏 PDF/512 KiB 截断。
  - `documents::tests` 4 项：DOCX 段落/表格、XLSX sharedStrings/inlineStr、手工最小 PDF 页文本抽取、文档与媒体格式识别。
  - `attachments::tests` +1 项：DOCX 附件经分块读取转为 Document 预览、Media 预览不下载字节；`artifact_preview::tests` +1 项：PDF/DOCX 产物 Document 抽取与媒体 MIME/路径识别不下载字节。
  - `git::tests` +3 项（共 7 项）：未暂存/暂存/未跟踪丢弃与安全清理；bare remote + 两个 clone 下的首次 push 设置 upstream、pull、ahead 分支比较与 diff、提交图分页 `has_more`；提交图装饰解析。
  - `git_checkpoint::tests` 2 项：workspace scope 检查点创建/列表/差异/恢复且不改用户 staged 状态；冲突拒绝、强制恢复、冲突报告、`restore_to_checkpoint` 清理临时 ref、列表按时间倒序与删除。
- 尚未自动化/边界：
  - 无头 GPUI 测试未覆盖真实窗口中的行内重命名输入框、搜索异步刷新、按钮二次确认、行号滚动/highlight 几何与文件链接点击；需无头 GPUI 或真机验收。
  - 文档预览为纯文本抽取（无版式/分页渲染、无 PDF 内嵌分页/页引用 UI、无 OCR）；媒体只做信息卡不内嵌播放。
  - 文件树仍非虚拟懒加载树，无 watcher/自动刷新、无 Git 状态装饰、无 sticky/拖拽/右键菜单；搜索 UI 最多显示前 100 条；忽略规则只读取工作区根目录单文件，不递归读取子目录 `.gitignore`/`.nibiignore`。
  - Git 日志固定最近 30 条且无分页加载；分支比较最多展示 50 个文件，且仅当分支有 upstream；pull 仅 fast-forward；无逐轮检查点/文件回退联动。
