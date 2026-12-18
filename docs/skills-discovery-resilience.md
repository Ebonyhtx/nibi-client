# 技能发现鲁棒性与长描述截断

- 日期：2026-12-19
- 范围：`apps/nibi-cli/packages/adapters/src/skills/`、`packages/services/src/skills/skillsService.ts`
- 来源：4.2.0 吸收（上游 2026-11-23 缺陷修复）

## 背景

用户技能根下如果出现单个不可读取的直接子条目，旧实现会让整个根的扫描失败，同根其他技能全部不可发现、不可调用；第三方或社区技能若 frontmatter 的 `description` 超过 1024 个 UTF-16 码元，旧实现会把该技能判为错误并整个丢弃。两者都会把局部问题放大成“技能不可用”，且用户界面只能看到笼统的失败诊断。

## 行为契约

### 1. 直接子条目读取失败隔离（adapters）

- `scanSkillFilesUnderRoot` 新增可选选项 `onEntryError?: (path: string, error: unknown) => void`。
- 仅在探测根目录下一层直接子条目的 `SKILL.md` 时拦截异常：
  - 未传 `onEntryError` 时，错误原样向上抛，保持既有错误契约（调用方依赖抛出区分“读不了”与“不存在”）。
  - 传入 `onEntryError` 时，该条目被跳过，回调收到子条目目录路径与原始错误；同根其他条目照常扫描。
- 根目录自身的 `stat` / `readdir` 失败，以及根自身 `SKILL.md` 的探测失败，仍然向上抛；`onEntryError` 不吞掉整根错误。
- `NodeSkillAdapter` 只对非 `plugin` 来源的技能根传入回调：
  - 错误码为 `ENOTDIR`（例如指向普通文件的链接）按常态缺失静默跳过，不发诊断；Windows 上同样的链接报 `ENOENT`，同样不报诊断。
  - 其他错误逐条写入 `skill_scan_failed`、`severity: "warning"`，`path` 为读不出来的直接子条目目录，`message` 保留原始错误信息。
- `plugin` 来源的技能根不传回调：仍保持整根失败（结果为空、只发一条根级 `skill_scan_failed` 诊断）。插件内容不可信且调用方依赖抛出语义，本次不放开。

### 2. `description` 超长截断

- `NodeSkillAdapter` 与 `packages/services` 的 `skillsService` 对超过 `1024` 码元的 `description` 都改为截断后继续加载，不再返回 `null` / `continue` 丢弃技能。
- 截断按 UTF-16 码元数执行，若第 1024 个码元是高代理项（`0xD800`–`0xDBFF`），退回一位，避免切出孤立代理项。
- 仍产出 `skill_description_too_long` 诊断，但 `severity` 降级为 `"warning"`，`message` 说明已截断；技能可被发现、展示与调用。
- 长度恰好为 1024 的 `description` 不变，且不产诊断。

### 3. 不改变的部分

- `packages/services/src/skills/skillDiscoveryWalk.ts` 的逐目录 `onError` 隔离与有界遍历不变。
- 同步扫描变体 `scanSkillFilesUnderRootSync` 与插件组件扫描不传 `onEntryError`，行为不变。
- 诊断码集合、UI 文案与语言表不变。
- 不新增技能监视器；技能目录仍在每次查询时扫描。

## 验证

- adapters：`pnpm --filter @nibi/adapters test`
  - 非插件根单个条目 `EACCES` 隔离并逐条报诊断，同根其他技能可用；
  - `ENOTDIR` 静默跳过；插件根保持整根失败；
  - 长描述截断且代理对不被切开，技能仍可加载。
- services：`pnpm --dir . exec vitest run packages/services/test/skillsService.test.ts`
  - 长描述截断、warning 诊断与代理对边界。
- 仓库门禁：`pnpm run lint`、`pnpm run typecheck`、`pnpm run check:format:changed`、`pnpm run architecture:check -- --changed --base origin/dev`。
