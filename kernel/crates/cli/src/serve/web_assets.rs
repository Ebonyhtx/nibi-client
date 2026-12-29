//! 内嵌纯 Rust 托管的 Folio Desk Web & 手机远控单页前端（零 Node / 零外部 Vite 产物）。
//!
//! 视觉规范严格对齐 `docs/design/folio-desk-themes.md` 与 `packages/ui/src/styles.css`：
//! - 四套纸墨主题 CSS token：`nibi-light`（宣纸浅）、`nibi-mist`（石膏灰）、`nibi-dark`（暖墨暗）、
//!   `nibi-obsidian`（冷曜石）及 `system` 自动跟随；
//! - `text-ui-*` 字号比例、`4px` 间距韵律、器物圆角与柔和投影，无夸张营销渐变；
//! - 桌面宽屏三栏（会话侧栏 / 对话流与 Composer / 检查器）+ 手机窄屏单栏抽屉；
//! - 五瓣羽阵四阶段工作指示器（`starting` / `thinking` / `tooling` / `generating`），支持
//!   `prefers-reduced-motion` 与 `html[data-document-hidden]` 动画暂停；
//! - 前端脚本严格禁止 `innerHTML` / `outerHTML` / `insertAdjacentHTML`，所有后端文本统一经 `textContent` 渲染防 XSS；
//! - 无内联 `<script>` 或 `<style>`，配合严格 CSP `script-src 'self'; style-src 'self'`。

/// 静态内嵌资源条目。
#[derive(Debug, Clone, Copy)]
pub(crate) struct EmbeddedAsset {
    pub content_type: &'static str,
    pub cache_control: &'static str,
    pub body: &'static str,
}

/// 按规范化请求路径查找内嵌静态资源。
pub(crate) fn lookup(path: &str) -> Option<EmbeddedAsset> {
    match path {
        "/" | "/index.html" => Some(EmbeddedAsset {
            content_type: "text/html; charset=utf-8",
            cache_control: "no-cache",
            body: INDEX_HTML,
        }),
        "/assets/app.css" => Some(EmbeddedAsset {
            content_type: "text/css; charset=utf-8",
            cache_control: "public, max-age=3600",
            body: APP_CSS,
        }),
        "/assets/app.js" => Some(EmbeddedAsset {
            content_type: "text/javascript; charset=utf-8",
            cache_control: "public, max-age=3600",
            body: APP_JS,
        }),
        "/assets/favicon.svg" => Some(EmbeddedAsset {
            content_type: "image/svg+xml",
            cache_control: "public, max-age=86400",
            body: FAVICON_SVG,
        }),
        _ => None,
    }
}

pub(crate) const INDEX_HTML: &str = r#"<!doctype html>
<html lang="zh-CN" class="theme-nibi-light">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
  <meta name="color-scheme" content="light dark">
  <title>NIBI · 宣纸书案远控</title>
  <link rel="icon" type="image/svg+xml" href="/assets/favicon.svg">
  <link rel="stylesheet" href="/assets/app.css">
</head>
<body>
  <div class="desk-shell" id="desk-shell">
    <header class="topbar">
      <div class="topbar-group">
        <button type="button" class="icon-btn mobile-only" id="btn-toggle-sidebar" aria-label="展开会话栏">☰</button>
        <span class="brand-mark" aria-hidden="true"></span>
        <span class="brand-title">NIBI Folio Desk</span>
        <span class="profile-pill" id="profile-pill">web-remote-replayable</span>
      </div>
      <div class="topbar-group">
        <div class="nibi-working-indicator" id="working-indicator" data-working-phase="starting" aria-live="polite">
          <span class="nibi-working-emblem" aria-hidden="true">
            <span class="nibi-working-glow"></span>
            <span class="nibi-petal p1"></span>
            <span class="nibi-petal p2"></span>
            <span class="nibi-petal p3"></span>
            <span class="nibi-petal p4"></span>
            <span class="nibi-petal p5"></span>
          </span>
          <span class="working-label" id="working-label">待连接</span>
        </div>
        <select id="theme-select" class="theme-select" aria-label="主题">
          <option value="system">跟随系统</option>
          <option value="nibi-light">宣纸浅</option>
          <option value="nibi-mist">石膏灰</option>
          <option value="nibi-dark">暖墨暗</option>
          <option value="nibi-obsidian">冷曜石</option>
        </select>
        <button type="button" class="icon-btn mobile-only" id="btn-toggle-inspector" aria-label="展开检查器">⌘</button>
      </div>
    </header>

    <div class="workspace-grid">
      <aside class="panel sidebar" id="sidebar-panel" aria-label="会话与连接">
        <section class="panel-section">
          <h2 class="section-title">访问凭证</h2>
          <form id="auth-form" class="auth-form" autocomplete="off">
            <input id="token-input" type="password" class="field-input" placeholder="输入 ingress token" autocomplete="off">
            <div class="btn-row">
              <button type="submit" class="btn btn-primary" id="btn-connect">连接</button>
              <button type="button" class="btn btn-secondary" id="btn-clear-token">清除</button>
            </div>
          </form>
          <p class="hint-text" id="auth-hint">仅保存在当前标签页会话存储中。</p>
        </section>

        <section class="panel-section">
          <h2 class="section-title">工作区</h2>
          <ul class="list-stack" id="workspace-list">
            <li class="empty-row">尚未获取工作区信息</li>
          </ul>
        </section>

        <section class="panel-section">
          <div class="section-head">
            <h2 class="section-title">会话</h2>
            <button type="button" class="btn btn-secondary btn-compact" id="btn-new-session">新建</button>
          </div>
          <ul class="list-stack" id="session-list">
            <li class="empty-row">连接后加载会话列表</li>
          </ul>
        </section>

        <section class="panel-section">
          <h2 class="section-title">发送队列</h2>
          <ul class="list-stack" id="queue-list">
            <li class="empty-row">队列为空</li>
          </ul>
        </section>
      </aside>

      <main class="conversation-col">
        <div class="paper-wash" aria-hidden="true"></div>
        <div class="stream" id="message-stream" role="log" aria-live="polite">
          <article class="card welcome-card">
            <h1 class="welcome-title">宣纸书案 · 远控终端</h1>
            <p class="welcome-body">直连纯 Rust 内核 <code>nibi-rs serve</code>，使用 <code>web-remote-replayable</code> 水位游标重放链路，不依赖 Node 运行时。</p>
          </article>
        </div>

        <section class="approval-slot" id="approval-slot" hidden aria-label="权限审批"></section>

        <form class="composer" id="composer-form">
          <textarea id="composer-input" class="composer-input" rows="2" placeholder="输入指令发送到远端会话…"></textarea>
          <div class="composer-bar">
            <span class="composer-meta" id="conn-badge">未连接</span>
            <div class="btn-row">
              <button type="button" class="btn btn-secondary" id="btn-resume">同步游标</button>
              <button type="submit" class="btn btn-primary" id="btn-send">发送</button>
            </div>
          </div>
        </form>
      </main>

      <aside class="panel inspector" id="inspector-panel" aria-label="链路与服务检查器">
        <section class="panel-section">
          <h2 class="section-title">服务状态</h2>
          <dl class="kv-grid">
            <dt>引擎</dt><dd id="meta-engine">-</dd>
            <dt>版本</dt><dd id="meta-version">-</dd>
            <dt>模式</dt><dd id="meta-mode">-</dd>
            <dt>链路</dt><dd id="meta-profile">web-remote-replayable</dd>
            <dt>鉴权</dt><dd id="meta-auth">-</dd>
          </dl>
        </section>

        <section class="panel-section">
          <h2 class="section-title">水位游标</h2>
          <dl class="kv-grid">
            <dt>logEpoch</dt><dd id="cursor-epoch" class="mono">-</dd>
            <dt>lastSeq</dt><dd id="cursor-seq" class="mono">0</dd>
            <dt>状态</dt><dd id="cursor-state">idle</dd>
            <dt>重连次数</dt><dd id="cursor-retries" class="mono">0</dd>
          </dl>
        </section>

        <section class="panel-section">
          <h2 class="section-title">能力契约</h2>
          <ul class="list-stack" id="cap-list">
            <li class="empty-row">等待服务端返回</li>
          </ul>
        </section>
      </aside>
    </div>
  </div>
  <script src="/assets/app.js" defer></script>
</body>
</html>
"#;

/// CSS token 直接提取自 `packages/ui/src/styles.css` 四套纸墨主题。
pub(crate) const APP_CSS: &str = r#":root {
  --ui-font-size: 14px;
  --text-ui-xl: calc(var(--ui-font-size) + 4px);
  --text-ui-lg: calc(var(--ui-font-size) + 2px);
  --text-ui-base: var(--ui-font-size);
  --text-ui-caption: calc(var(--ui-font-size) - 1px);
  --text-ui-sm: calc(var(--ui-font-size) - 2px);
  --text-ui-xs: calc(var(--ui-font-size) - 4px);
  --text-mobile-input-safe: 16px;
  --font-sans: "Inter Variable", "Inter", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei UI", "Microsoft YaHei", "Noto Sans CJK SC", -apple-system, BlinkMacSystemFont, sans-serif;
  --font-display: "Newsreader Variable", "Newsreader", "Iowan Old Style", Georgia, "Noto Serif SC Variable", "Noto Serif SC", "Songti SC", serif;
  --font-mono: "JetBrains Mono Variable", "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, "Microsoft YaHei UI", "PingFang SC", monospace;
}

.theme-nibi-light {
  color-scheme: light;
  --color-background: #fcf9f2;
  --color-panel: #efe6d5;
  --color-sidebar: #efe6d5;
  --color-header: #fcf9f2;
  --color-card: #fffefa;
  --color-card-selected: #f6efe2;
  --color-input: #fffefa;
  --color-foreground: #1c2b42;
  --color-foreground-subtle: color-mix(in oklab, #1c2b42 68%, transparent);
  --color-border: color-mix(in oklab, #1c2b42 8%, transparent);
  --color-border-hover: color-mix(in oklab, #1c2b42 15%, transparent);
  --color-hover: color-mix(in oklab, #1c2b42 5%, transparent);
  --color-selected: color-mix(in oklab, #a85014 11%, transparent);
  --color-brand: #d9843b;
  --color-primary: #a85014;
  --color-primary-foreground: #fffaf2;
  --color-secondary: #ebe2d2;
  --color-ring: #a85014;
  --color-success: #3f8f5f;
  --color-success-surface: rgba(63, 143, 95, 0.14);
  --color-success-surface-foreground: #2c6442;
  --color-warning-surface: color-mix(in oklab, #c98a2c 12%, transparent);
  --color-warning-surface-foreground: #805416;
  --color-destructive: #b04033;
  --color-destructive-surface: color-mix(in oklab, #b04033 12%, transparent);
  --color-destructive-surface-foreground: #983d33;
  --nibi-user-inset: color-mix(in oklab, #1c2b42 6%, #f8f1e2);
  --nibi-feather-1: #d9843b;
  --nibi-feather-2: #a85014;
  --nibi-feather-3: #6f8f5f;
  --nibi-feather-4: #8c6a4a;
  --nibi-working-indigo: #3a5066;
  --nibi-shadow-card: inset 0 1px 0 rgba(255, 255, 255, 0.88), 0 1px 2px color-mix(in oklab, #1c2b42 4.5%, transparent), 0 4px 12px -6px color-mix(in oklab, #1c2b42 8%, transparent);
  --nibi-shadow-composer: 0 2px 6px color-mix(in oklab, #1c2b42 4%, transparent), 0 14px 36px -14px color-mix(in oklab, #1c2b42 13%, transparent), inset 0 1px 0 rgba(255, 255, 255, 0.94);
  --nibi-shadow-composer-focus: inset 0 1px 0 rgba(255, 255, 255, 0.96), 0 0 0 3px color-mix(in oklab, #a85014 11%, transparent), 0 14px 36px -14px color-mix(in oklab, #1c2b42 14%, transparent);
  --nibi-paper-wash: radial-gradient(ellipse 85% 42% at 50% 0%, rgba(255, 253, 247, 0.58) 0%, rgba(255, 253, 247, 0.24) 42%, transparent 74%);
}

.theme-nibi-mist {
  color-scheme: light;
  --color-background: #fafbfc;
  --color-panel: #e8ebef;
  --color-sidebar: #e8ebef;
  --color-header: #fafbfc;
  --color-card: #ffffff;
  --color-card-selected: #eef1f5;
  --color-input: #ffffff;
  --color-foreground: #171c24;
  --color-foreground-subtle: color-mix(in oklab, #171c24 68%, transparent);
  --color-border: color-mix(in oklab, #171c24 7.5%, transparent);
  --color-border-hover: color-mix(in oklab, #171c24 15%, transparent);
  --color-hover: color-mix(in oklab, #171c24 4.8%, transparent);
  --color-selected: rgba(38, 97, 97, 0.11);
  --color-brand: #266161;
  --color-primary: #266161;
  --color-primary-foreground: #ffffff;
  --color-secondary: #e4e8ee;
  --color-ring: #266161;
  --color-success: #4d8c68;
  --color-success-surface: rgba(77, 140, 104, 0.14);
  --color-success-surface-foreground: #376d4f;
  --color-warning-surface: rgba(176, 122, 58, 0.12);
  --color-warning-surface-foreground: #7a5220;
  --color-destructive: #b25a68;
  --color-destructive-surface: color-mix(in oklab, #b25a68 12%, transparent);
  --color-destructive-surface-foreground: #913f4d;
  --nibi-user-inset: color-mix(in oklab, #171c24 5%, #f0f3f6);
  --nibi-feather-1: #266161;
  --nibi-feather-2: #4b8c8c;
  --nibi-feather-3: #4d8c68;
  --nibi-feather-4: #5e7788;
  --nibi-working-indigo: #526d7a;
  --nibi-shadow-card: inset 0 1px 0 rgba(255, 255, 255, 0.92), 0 1px 2px color-mix(in oklab, #171c24 4.5%, transparent), 0 4px 12px -6px color-mix(in oklab, #171c24 8%, transparent);
  --nibi-shadow-composer: 0 2px 6px color-mix(in oklab, #171c24 4%, transparent), 0 14px 36px -14px color-mix(in oklab, #171c24 11%, transparent), inset 0 1px 0 rgba(255, 255, 255, 0.98);
  --nibi-shadow-composer-focus: inset 0 1px 0 rgba(255, 255, 255, 1), 0 0 0 3px color-mix(in oklab, #266161 12%, transparent), 0 14px 36px -14px color-mix(in oklab, #171c24 12%, transparent);
  --nibi-paper-wash: radial-gradient(ellipse 85% 36% at 50% 0%, rgba(255, 255, 255, 0.46) 0%, rgba(255, 255, 255, 0.16) 44%, transparent 74%);
}

.theme-nibi-dark {
  color-scheme: dark;
  --color-background: #181714;
  --color-panel: #100f0d;
  --color-sidebar: #100f0d;
  --color-header: #181714;
  --color-card: #211f1b;
  --color-card-selected: #282520;
  --color-input: #211f1b;
  --color-foreground: #e6e0d6;
  --color-foreground-subtle: color-mix(in oklab, #e6e0d6 70%, transparent);
  --color-border: color-mix(in oklab, #f0e4d2 8%, transparent);
  --color-border-hover: color-mix(in oklab, #f0e4d2 16%, transparent);
  --color-hover: color-mix(in oklab, #f0e4d2 5.5%, transparent);
  --color-selected: rgba(230, 194, 142, 0.16);
  --color-brand: #e6c28e;
  --color-primary: #e6c28e;
  --color-primary-foreground: #1c1308;
  --color-secondary: #2a2621;
  --color-ring: #c9a276;
  --color-success: #74b98a;
  --color-success-surface: rgba(116, 185, 138, 0.16);
  --color-success-surface-foreground: #8fc79c;
  --color-warning-surface: color-mix(in oklab, #d9a24a 16%, transparent);
  --color-warning-surface-foreground: #e8b968;
  --color-destructive: #d97e6e;
  --color-destructive-surface: color-mix(in oklab, #d97e6e 16%, transparent);
  --color-destructive-surface-foreground: #eaa295;
  --nibi-user-inset: color-mix(in oklab, #f0e4d2 7.5%, #181714);
  --nibi-feather-1: #e6c28e;
  --nibi-feather-2: #c9a276;
  --nibi-feather-3: #8fc79c;
  --nibi-feather-4: #9da8b6;
  --nibi-working-indigo: #8ba1b7;
  --nibi-shadow-card: inset 0 1px 0 rgba(255, 244, 224, 0.055), 0 1px 3px rgba(0, 0, 0, 0.32), 0 4px 12px -6px rgba(0, 0, 0, 0.44);
  --nibi-shadow-composer: 0 4px 12px rgba(0, 0, 0, 0.34), 0 18px 42px -14px rgba(0, 0, 0, 0.62), inset 0 1px 0 rgba(255, 245, 228, 0.08);
  --nibi-shadow-composer-focus: inset 0 1px 0 rgba(255, 245, 228, 0.12), 0 0 0 3px color-mix(in oklab, #e6c28e 13%, transparent), 0 18px 42px -14px rgba(0, 0, 0, 0.64);
  --nibi-paper-wash: radial-gradient(ellipse 85% 38% at 50% 0%, rgba(230, 194, 142, 0.05), transparent 68%);
}

.theme-nibi-obsidian {
  color-scheme: dark;
  --color-background: #11161e;
  --color-panel: #0a0d12;
  --color-sidebar: #0a0d12;
  --color-header: #11161e;
  --color-card: #171d27;
  --color-card-selected: #1c2432;
  --color-input: #171d27;
  --color-foreground: #e4ebf3;
  --color-foreground-subtle: color-mix(in oklab, #e4ebf3 76%, transparent);
  --color-border: color-mix(in oklab, #d8e6f5 8%, transparent);
  --color-border-hover: color-mix(in oklab, #d8e6f5 16%, transparent);
  --color-hover: color-mix(in oklab, #d8e6f5 5.5%, transparent);
  --color-selected: rgba(94, 194, 182, 0.16);
  --color-brand: #5ec2b6;
  --color-primary: #5ec2b6;
  --color-primary-foreground: #061c19;
  --color-secondary: #1b2330;
  --color-ring: #5ec2b6;
  --color-success: #74b98a;
  --color-success-surface: rgba(116, 185, 138, 0.16);
  --color-success-surface-foreground: #8ed1a2;
  --color-warning-surface: color-mix(in oklab, #d9a85c 16%, transparent);
  --color-warning-surface-foreground: #ebc483;
  --color-destructive: #d98276;
  --color-destructive-surface: color-mix(in oklab, #d98276 16%, transparent);
  --color-destructive-surface-foreground: #eba89f;
  --nibi-user-inset: color-mix(in oklab, #d8e6f5 7.5%, #11161e);
  --nibi-feather-1: #5ec2b6;
  --nibi-feather-2: #7ab8df;
  --nibi-feather-3: #74b98a;
  --nibi-feather-4: #8ca4be;
  --nibi-working-indigo: #8ca4be;
  --nibi-shadow-card: inset 0 1px 0 rgba(216, 230, 245, 0.055), 0 1px 3px rgba(0, 0, 0, 0.36), 0 4px 12px -6px rgba(0, 0, 0, 0.48);
  --nibi-shadow-composer: 0 4px 12px rgba(0, 0, 0, 0.38), 0 18px 42px -14px rgba(0, 0, 0, 0.68), inset 0 1px 0 rgba(216, 230, 245, 0.08);
  --nibi-shadow-composer-focus: inset 0 1px 0 rgba(216, 230, 245, 0.12), 0 0 0 3px rgba(94, 194, 182, 0.14), 0 18px 42px -14px rgba(0, 0, 0, 0.72);
  --nibi-paper-wash: radial-gradient(ellipse 85% 36% at 50% 0%, rgba(94, 194, 182, 0.05), transparent 68%);
}

*, *::before, *::after { box-sizing: border-box; }

html, body {
  margin: 0;
  padding: 0;
  width: 100%;
  height: 100dvh;
  overflow: hidden;
  background: var(--color-background);
  color: var(--color-foreground);
  font-family: var(--font-sans);
  font-size: var(--text-ui-base);
  line-height: 1.5;
  -webkit-font-smoothing: antialiased;
}

.mono { font-family: var(--font-mono); font-size: var(--text-ui-sm); }

code {
  font-family: var(--font-mono);
  font-size: var(--text-ui-sm);
  padding: 2px 4px;
  border-radius: 4px;
  background: var(--nibi-user-inset);
}

.desk-shell {
  display: flex;
  flex-direction: column;
  height: 100dvh;
  width: 100%;
}

.topbar {
  height: 48px;
  flex: 0 0 48px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 0 12px;
  background: var(--color-header);
  border-bottom: 1px solid var(--color-border);
}

.topbar-group {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.brand-mark {
  width: 10px;
  height: 10px;
  border-radius: 9999px;
  background: var(--color-brand);
  flex: 0 0 10px;
}

.brand-title {
  font-family: var(--font-display);
  font-size: var(--text-ui-lg);
  font-weight: 600;
  white-space: nowrap;
}

.profile-pill {
  font-family: var(--font-mono);
  font-size: var(--text-ui-xs);
  color: var(--color-foreground-subtle);
  background: var(--color-selected);
  border: 1px solid var(--color-border);
  border-radius: 9999px;
  padding: 2px 8px;
  white-space: nowrap;
}

.theme-select, .field-input, .btn, .icon-btn {
  font-family: inherit;
  font-size: var(--text-ui-sm);
  border-radius: 8px;
  border: 1px solid var(--color-border);
  background: var(--color-input);
  color: var(--color-foreground);
}

.theme-select, .field-input {
  padding: 6px 8px;
}

.btn {
  padding: 6px 12px;
  cursor: pointer;
  font-weight: 500;
}

.btn-primary {
  background: var(--color-primary);
  color: var(--color-primary-foreground);
  border-color: transparent;
}

.btn-secondary {
  background: var(--color-secondary);
  color: var(--color-foreground);
}

.btn-danger {
  background: var(--color-destructive-surface);
  color: var(--color-destructive-surface-foreground);
  border-color: color-mix(in oklab, var(--color-destructive) 30%, transparent);
}

.icon-btn {
  width: 32px;
  height: 32px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}

.btn-row { display: flex; gap: 8px; align-items: center; }

.workspace-grid {
  flex: 1 1 auto;
  min-height: 0;
  display: grid;
  grid-template-columns: 260px minmax(0, 1fr) 300px;
}

.panel {
  background: var(--color-panel);
  padding: 12px;
  overflow-y: auto;
  min-height: 0;
}

.sidebar { border-right: 1px solid var(--color-border); }
.inspector { border-left: 1px solid var(--color-border); }

.panel-section {
  background: var(--color-card);
  border: 1px solid var(--color-border);
  border-radius: 12px;
  padding: 12px;
  margin-bottom: 12px;
  box-shadow: var(--nibi-shadow-card);
}

.section-title {
  margin: 0 0 8px 0;
  font-size: var(--text-ui-xs);
  font-weight: 600;
  color: var(--color-foreground-subtle);
  letter-spacing: 0.04em;
  text-transform: uppercase;
}

.section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 8px;
}

.section-head .section-title { margin: 0; }

.btn-compact {
  padding: 2px 8px;
  font-size: var(--text-ui-xs);
  border-radius: 6px;
}

.auth-form { display: flex; flex-direction: column; gap: 8px; }
.hint-text { margin: 8px 0 0 0; font-size: var(--text-ui-xs); color: var(--color-foreground-subtle); }

.list-stack {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.list-item {
  padding: 8px;
  border-radius: 8px;
  background: var(--nibi-user-inset);
  font-size: var(--text-ui-sm);
  word-break: break-word;
}

.session-item {
  width: 100%;
  text-align: left;
  padding: 8px;
  border-radius: 8px;
  border: 1px solid var(--color-border);
  background: var(--nibi-user-inset);
  color: var(--color-foreground);
  font-family: inherit;
  font-size: var(--text-ui-sm);
  cursor: pointer;
  word-break: break-word;
}

.session-item:hover {
  background: var(--color-hover);
  border-color: var(--color-border-hover);
}

.session-item.is-active {
  background: var(--color-selected);
  border-color: var(--color-primary);
  font-weight: 500;
}

.tool-badge {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 8px;
  margin-bottom: 6px;
  border-radius: 9999px;
  border: 1px solid var(--color-border);
  background: var(--nibi-user-inset);
  color: var(--color-foreground-subtle);
  font-family: var(--font-mono);
  font-size: var(--text-ui-xs);
}

.tool-badge.is-ok {
  background: var(--color-success-surface);
  color: var(--color-success-surface-foreground);
}

.tool-badge.is-err {
  background: var(--color-destructive-surface);
  color: var(--color-destructive-surface-foreground);
}

.tool-badge.is-running {
  background: var(--color-warning-surface);
  color: var(--color-warning-surface-foreground);
}

.empty-row { font-size: var(--text-ui-sm); color: var(--color-foreground-subtle); }

.kv-grid {
  display: grid;
  grid-template-columns: 88px minmax(0, 1fr);
  gap: 4px 8px;
  margin: 0;
  font-size: var(--text-ui-sm);
}
.kv-grid dt { color: var(--color-foreground-subtle); }
.kv-grid dd { margin: 0; word-break: break-all; }

.conversation-col {
  position: relative;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  padding: 16px;
  gap: 12px;
  background: var(--color-background);
}

.paper-wash {
  position: absolute;
  inset: 0;
  background: var(--nibi-paper-wash);
  pointer-events: none;
}

.stream {
  position: relative;
  z-index: 1;
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding-bottom: 4px;
}

.card {
  background: var(--color-card);
  border: 1px solid var(--color-border);
  border-radius: 12px;
  padding: 12px 16px;
  box-shadow: var(--nibi-shadow-card);
}

.card-user {
  align-self: flex-end;
  max-width: 82%;
  background: var(--nibi-user-inset);
}

.card-error {
  background: var(--color-destructive-surface);
  color: var(--color-destructive-surface-foreground);
  border-color: color-mix(in oklab, var(--color-destructive) 30%, transparent);
}

.card-meta {
  font-size: var(--text-ui-xs);
  color: var(--color-foreground-subtle);
  margin-bottom: 4px;
  font-family: var(--font-mono);
}

.card-text {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-word;
}

.welcome-title {
  margin: 0 0 8px 0;
  font-family: var(--font-display);
  font-size: var(--text-ui-xl);
  font-weight: 600;
}

.welcome-body {
  margin: 0;
  color: var(--color-foreground-subtle);
  font-size: var(--text-ui-caption);
}

.approval-slot {
  position: relative;
  z-index: 1;
  background: var(--color-warning-surface);
  color: var(--color-warning-surface-foreground);
  border: 1px solid var(--color-border-hover);
  border-radius: 12px;
  padding: 12px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.composer {
  position: relative;
  z-index: 1;
  background: var(--color-card);
  border: 1px solid var(--color-border);
  border-radius: 16px;
  padding: 12px;
  box-shadow: var(--nibi-shadow-composer);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.composer:focus-within {
  box-shadow: var(--nibi-shadow-composer-focus);
  border-color: var(--color-ring);
}

.composer-input {
  width: 100%;
  resize: none;
  border: 0;
  background: transparent;
  color: var(--color-foreground);
  font-family: var(--font-sans);
  font-size: var(--text-ui-base);
  outline: none;
}

.composer-bar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
}

.composer-meta {
  font-size: var(--text-ui-xs);
  color: var(--color-foreground-subtle);
  font-family: var(--font-mono);
}

/* 五瓣斜锋羽阵四阶段工作指示器 */
.nibi-working-indicator {
  --_nibi-tempo: 1;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-height: 22px;
}
.nibi-working-indicator[data-working-phase="starting"] { --_nibi-tempo: 0.92; }
.nibi-working-indicator[data-working-phase="thinking"] { --_nibi-tempo: 1.08; }
.nibi-working-indicator[data-working-phase="tooling"] { --_nibi-tempo: 0.84; }
.nibi-working-indicator[data-working-phase="generating"] { --_nibi-tempo: 1.0; }

.nibi-working-emblem {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 20px;
}

.nibi-working-glow {
  position: absolute;
  inset: -2px;
  border-radius: 9999px;
  background: radial-gradient(ellipse 72% 68% at 50% 54%, color-mix(in oklab, var(--color-brand) 24%, transparent) 0%, transparent 74%);
  animation: nibi-breathe calc(2.2s * var(--_nibi-tempo)) ease-in-out infinite;
}

.nibi-petal {
  position: relative;
  width: 3px;
  height: 11px;
  margin: 0 1px;
  border-radius: 9999px;
  transform: skewX(-12deg);
  animation: nibi-petal-wave calc(1.4s * var(--_nibi-tempo)) ease-in-out infinite;
}
.nibi-petal.p1 { background: var(--nibi-feather-1); animation-delay: 0ms; }
.nibi-petal.p2 { background: var(--nibi-feather-2); animation-delay: 110ms; }
.nibi-petal.p3 { background: var(--nibi-feather-3); animation-delay: 220ms; }
.nibi-petal.p4 { background: var(--nibi-feather-4); animation-delay: 330ms; }
.nibi-petal.p5 { background: var(--nibi-working-indigo); animation-delay: 440ms; }

.working-label {
  font-size: var(--text-ui-xs);
  color: var(--color-foreground-subtle);
  white-space: nowrap;
}

@keyframes nibi-breathe {
  0%, 100% { opacity: 0.45; transform: scale(0.92); }
  50% { opacity: 1; transform: scale(1.06); }
}

@keyframes nibi-petal-wave {
  0%, 100% { transform: skewX(-12deg) scaleY(0.65); opacity: 0.6; }
  50% { transform: skewX(-12deg) scaleY(1.15); opacity: 1; }
}

@media (prefers-reduced-motion: reduce) {
  .nibi-working-glow, .nibi-petal { animation: none !important; }
}

html[data-document-hidden] *,
html[data-document-hidden] *::before,
html[data-document-hidden] *::after {
  animation: none !important;
  transition: none !important;
}

.mobile-only { display: none; }

@media (max-width: 960px) {
  .mobile-only { display: inline-flex; }
  .profile-pill { display: none; }
  .workspace-grid {
    position: relative;
    grid-template-columns: minmax(0, 1fr);
  }
  .panel {
    position: absolute;
    top: 0;
    bottom: 0;
    width: min(300px, 86vw);
    z-index: 20;
    box-shadow: var(--nibi-shadow-composer);
    display: none;
  }
  .sidebar { left: 0; }
  .inspector { right: 0; }
  .desk-shell[data-sidebar-open="true"] .sidebar { display: block; }
  .desk-shell[data-inspector-open="true"] .inspector { display: block; }
  .field-input, .composer-input { font-size: var(--text-mobile-input-safe); }
}

:focus-visible {
  outline: 2px solid var(--color-ring);
  outline-offset: 2px;
}
"#;

/// 严格安全 JS（严禁 innerHTML / outerHTML / insertAdjacentHTML，全部经 textContent 与 createElement 渲染）。
pub(crate) const APP_JS: &str = r#"(function () {
  "use strict";

  var THEME_KEY = "nibi-folio-theme";
  var TOKEN_KEY = "nibi-serve-token";
  var CURSOR_EPOCH_KEY = "nibi-serve-epoch";
  var CURSOR_SEQ_KEY = "nibi-serve-seq";

  var PHASE_LABELS = {
    starting: "准备中",
    thinking: "思索中",
    tooling: "调用工具",
    generating: "书写中"
  };

  var shell = document.getElementById("desk-shell");
  var themeSelect = document.getElementById("theme-select");
  var workingIndicator = document.getElementById("working-indicator");
  var workingLabel = document.getElementById("working-label");
  var tokenInput = document.getElementById("token-input");
  var authForm = document.getElementById("auth-form");
  var clearTokenBtn = document.getElementById("btn-clear-token");
  var authHint = document.getElementById("auth-hint");
  var workspaceList = document.getElementById("workspace-list");
  var sessionList = document.getElementById("session-list");
  var newSessionBtn = document.getElementById("btn-new-session");
  var queueList = document.getElementById("queue-list");
  var stream = document.getElementById("message-stream");
  var approvalSlot = document.getElementById("approval-slot");
  var composerForm = document.getElementById("composer-form");
  var composerInput = document.getElementById("composer-input");
  var connBadge = document.getElementById("conn-badge");
  var resumeBtn = document.getElementById("btn-resume");
  var capList = document.getElementById("cap-list");
  var sidebarBtn = document.getElementById("btn-toggle-sidebar");
  var inspectorBtn = document.getElementById("btn-toggle-inspector");

  var metaEngine = document.getElementById("meta-engine");
  var metaVersion = document.getElementById("meta-version");
  var metaMode = document.getElementById("meta-mode");
  var metaProfile = document.getElementById("meta-profile");
  var metaAuth = document.getElementById("meta-auth");
  var cursorEpochEl = document.getElementById("cursor-epoch");
  var cursorSeqEl = document.getElementById("cursor-seq");
  var cursorStateEl = document.getElementById("cursor-state");
  var cursorRetriesEl = document.getElementById("cursor-retries");

  var state = {
    token: sessionStorage.getItem(TOKEN_KEY) || "",
    epoch: sessionStorage.getItem(CURSOR_EPOCH_KEY) || "",
    lastSeq: Number(sessionStorage.getItem(CURSOR_SEQ_KEY) || "0") || 0,
    retries: 0,
    ws: null,
    reconnectTimer: null,
    manualClose: false,
    queue: [],
    seenSeq: Object.create(null),
    connectionId: "web_" + String(Date.now()),
    rpcSeq: 1,
    workspacePath: "",
    sessions: [],
    activeSessionId: "",
    sessionRevision: 0,
    sessionLogEpoch: "",
    rowCards: Object.create(null),
    fragStaging: Object.create(null),
    baseCaps: Object.create(null)
  };

  function setText(el, value) {
    if (el) el.textContent = value;
  }

  function clearNode(el) {
    if (!el) return;
    while (el.firstChild) el.removeChild(el.firstChild);
  }

  function encodeUtf8Bytes(text) {
    var raw = text === undefined || text === null ? "" : String(text);
    if (typeof TextEncoder !== "undefined") {
      return new TextEncoder().encode(raw);
    }
    var out = [];
    for (var i = 0; i < raw.length; i += 1) {
      var code = raw.charCodeAt(i);
      if (code < 0x80) {
        out.push(code);
      } else if (code < 0x800) {
        out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
      } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < raw.length) {
        var next = raw.charCodeAt(i + 1);
        if (next >= 0xdc00 && next <= 0xdfff) {
          var cp = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
          out.push(
            0xf0 | (cp >> 18),
            0x80 | ((cp >> 12) & 0x3f),
            0x80 | ((cp >> 6) & 0x3f),
            0x80 | (cp & 0x3f)
          );
          i += 1;
        } else {
          out.push(0xef, 0xbf, 0xbd);
        }
      } else if (code >= 0xd800 && code <= 0xdfff) {
        out.push(0xef, 0xbf, 0xbd);
      } else {
        out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
      }
    }
    return out;
  }

  // IEEE 802.3 CRC32（UTF-8 字节级，与 Rust serde_json::to_vec(&payload) 对齐）。
  function crc32IeeeUtf8(text) {
    var bytes = encodeUtf8Bytes(text);
    var crc = 0xffffffff;
    for (var i = 0; i < bytes.length; i += 1) {
      crc ^= bytes[i];
      for (var j = 0; j < 8; j += 1) {
        crc = (crc & 1) ? ((crc >>> 1) ^ 0xedb88320) : (crc >>> 1);
      }
    }
    return (crc ^ 0xffffffff) >>> 0;
  }

  function crc32Ieee(text) {
    return crc32IeeeUtf8(text);
  }

  // 确定性扫描顶层 JSON 对象中的 "payload" 原始字面量切片，避免跨语言键序差异导致 CRC32 误判。
  function extractRawPayloadJson(rawText) {
    if (typeof rawText !== "string") return null;
    var len = rawText.length;

    function skipWs(idx) {
      while (idx < len) {
        var ch = rawText.charAt(idx);
        if (ch !== " " && ch !== "\t" && ch !== "\r" && ch !== "\n") break;
        idx += 1;
      }
      return idx;
    }

    function scanStringEnd(start) {
      var j = start + 1;
      while (j < len) {
        var ch = rawText.charAt(j);
        if (ch === "\\") {
          j += 2;
          continue;
        }
        if (ch === "\"") {
          return j + 1;
        }
        j += 1;
      }
      return -1;
    }

    function scanValueEnd(start) {
      if (start >= len) return -1;
      var ch = rawText.charAt(start);
      if (ch === "\"") {
        return scanStringEnd(start);
      }
      if (ch === "{" || ch === "[") {
        var stack = [ch === "{" ? "}" : "]"];
        var j = start + 1;
        while (j < len && stack.length > 0) {
          var cur = rawText.charAt(j);
          if (cur === "\"") {
            j = scanStringEnd(j);
            if (j < 0) return -1;
            continue;
          }
          if (cur === "{") {
            stack.push("}");
          } else if (cur === "[") {
            stack.push("]");
          } else if (cur === "}" || cur === "]") {
            if (stack.pop() !== cur) return -1;
          }
          j += 1;
        }
        return stack.length === 0 ? j : -1;
      }
      var k = start;
      while (k < len) {
        var p = rawText.charAt(k);
        if (p === "," || p === "}" || p === "]" || p === " " || p === "\t" || p === "\r" || p === "\n") {
          break;
        }
        k += 1;
      }
      return k > start ? k : -1;
    }

    var pos = skipWs(0);
    if (pos >= len || rawText.charAt(pos) !== "{") return null;
    pos = skipWs(pos + 1);
    if (pos < len && rawText.charAt(pos) === "}") return null;
    var matched = null;

    while (pos < len) {
      if (rawText.charAt(pos) !== "\"") return null;
      var keyEnd = scanStringEnd(pos);
      if (keyEnd < 0) return null;
      var key;
      try {
        key = JSON.parse(rawText.slice(pos, keyEnd));
      } catch (_err) {
        return null;
      }
      pos = skipWs(keyEnd);
      if (pos >= len || rawText.charAt(pos) !== ":") return null;
      var valStart = skipWs(pos + 1);
      var valEnd = scanValueEnd(valStart);
      if (valEnd < 0) return null;
      if (key === "payload") {
        matched = rawText.slice(valStart, valEnd);
      }
      pos = skipWs(valEnd);
      if (pos >= len) return null;
      var sep = rawText.charAt(pos);
      if (sep === ",") {
        pos = skipWs(pos + 1);
        continue;
      }
      if (sep === "}") {
        return matched;
      }
      return null;
    }
    return null;
  }

  function applyTheme(pref) {
    var root = document.documentElement;
    var resolved = pref;
    if (pref === "system") {
      resolved = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches
        ? "nibi-dark"
        : "nibi-light";
    }
    root.classList.remove("theme-nibi-light", "theme-nibi-mist", "theme-nibi-dark", "theme-nibi-obsidian", "dark");
    root.classList.add("theme-" + resolved);
    if (resolved === "nibi-dark" || resolved === "nibi-obsidian") {
      root.classList.add("dark");
    }
    try {
      localStorage.setItem(THEME_KEY, pref);
    } catch (_err) {}
    if (themeSelect) themeSelect.value = pref;
  }

  function setPhase(phase, customLabel) {
    var safePhase = Object.prototype.hasOwnProperty.call(PHASE_LABELS, phase) ? phase : "starting";
    workingIndicator.setAttribute("data-working-phase", safePhase);
    setText(workingLabel, customLabel || PHASE_LABELS[safePhase]);
  }

  function updateCursor(epoch, seq, statusText) {
    if (typeof epoch === "string" && epoch.length > 0) {
      state.epoch = epoch;
      sessionStorage.setItem(CURSOR_EPOCH_KEY, epoch);
    }
    if (typeof seq === "number" && seq >= 0) {
      state.lastSeq = seq;
      sessionStorage.setItem(CURSOR_SEQ_KEY, String(seq));
    }
    setText(cursorEpochEl, state.epoch || "-");
    setText(cursorSeqEl, String(state.lastSeq));
    if (statusText) setText(cursorStateEl, statusText);
    setText(cursorRetriesEl, String(state.retries));
  }

  function renderCaps(extra) {
    if (!capList) return;
    clearNode(capList);
    var merged = Object.create(null);
    Object.keys(state.baseCaps).forEach(function (k) { merged[k] = state.baseCaps[k]; });
    if (extra && typeof extra === "object") {
      Object.keys(extra).forEach(function (k) { merged[k] = extra[k]; });
    }
    var keys = Object.keys(merged);
    if (keys.length === 0) {
      var emptyCap = document.createElement("li");
      emptyCap.className = "empty-row";
      emptyCap.textContent = "等待服务端返回";
      capList.appendChild(emptyCap);
      return;
    }
    keys.forEach(function (key) {
      var li = document.createElement("li");
      li.className = "list-item mono";
      li.textContent = key + ": " + String(merged[key]);
      capList.appendChild(li);
    });
  }

  function createCardElement(role, meta, text, toolBadge) {
    var card = document.createElement("article");
    card.className = "card" + (role === "user" ? " card-user" : "") + (role === "error" ? " card-error" : "");
    var metaEl = document.createElement("div");
    metaEl.className = "card-meta";
    metaEl.textContent = meta;
    card.appendChild(metaEl);

    var badgeEl = null;
    if (toolBadge && toolBadge.label) {
      badgeEl = document.createElement("div");
      badgeEl.className = "tool-badge" + (toolBadge.statusClass ? " " + toolBadge.statusClass : "");
      badgeEl.textContent = toolBadge.label;
      card.appendChild(badgeEl);
    }

    var bodyEl = document.createElement("p");
    bodyEl.className = "card-text";
    bodyEl.textContent = text;
    card.appendChild(bodyEl);
    return { card: card, metaEl: metaEl, badgeEl: badgeEl, bodyEl: bodyEl };
  }

  function appendCard(role, meta, text, toolBadge) {
    var built = createCardElement(role, meta, text, toolBadge);
    stream.appendChild(built.card);
    stream.scrollTop = stream.scrollHeight;
    return built;
  }

  function clearStream() {
    clearNode(stream);
    state.rowCards = Object.create(null);
  }

  function upsertRowCard(row) {
    if (!row || typeof row !== "object") return;
    var rowId = row.rowId !== undefined ? String(row.rowId) : "";
    var kind = String(row.kind || row.type || "message");
    var stateName = String(row.state || "");
    var role = (kind === "user" || kind === "userMessage") ? "user" : (kind === "error" ? "error" : "assistant");
    var toolName = row.toolName || row.name || "";
    var toolBadge = null;
    var meta = kind + (rowId ? " #" + rowId : "") + (stateName ? " · " + stateName : "");
    var text = "";

    if (typeof row.text === "string") {
      text = row.text;
    } else if (typeof row.content === "string") {
      text = row.content;
    } else if (typeof row.outputText === "string") {
      text = row.outputText;
    } else if (typeof row.inputText === "string") {
      text = row.inputText;
    } else if (row.content !== undefined) {
      text = JSON.stringify(row.content);
    } else if (row.payload !== undefined) {
      text = JSON.stringify(row.payload);
    }

    if (kind === "toolCall" || kind === "tool" || toolName) {
      var statusClass = stateName === "error" || stateName === "failed"
        ? "is-err"
        : (stateName === "streaming" || stateName === "running" || stateName === "pending" ? "is-running" : "is-ok");
      toolBadge = {
        label: "tool · " + String(toolName || kind) + (stateName ? " [" + stateName + "]" : ""),
        statusClass: statusClass
      };
      if (stateName === "running" || stateName === "pending" || stateName === "streaming") {
        setPhase("tooling", "调用 " + String(toolName || "工具"));
      }
    } else if (kind === "reasoning") {
      if (stateName === "streaming") setPhase("thinking", "思索中");
    } else if (kind === "assistantText" || kind === "assistant") {
      if (stateName === "streaming") {
        setPhase("generating", "书写中");
      } else if (stateName === "complete" || stateName === "completed") {
        setPhase("generating", "就绪");
      }
    }

    if (rowId && state.rowCards[rowId]) {
      var existing = state.rowCards[rowId];
      existing.metaEl.textContent = meta;
      existing.bodyEl.textContent = text;
      if (toolBadge) {
        if (!existing.badgeEl) {
          existing.badgeEl = document.createElement("div");
          existing.card.insertBefore(existing.badgeEl, existing.bodyEl);
        }
        existing.badgeEl.className = "tool-badge" + (toolBadge.statusClass ? " " + toolBadge.statusClass : "");
        existing.badgeEl.textContent = toolBadge.label;
      }
      stream.scrollTop = stream.scrollHeight;
      return;
    }

    var built = appendCard(role, meta, text, toolBadge);
    if (rowId) {
      state.rowCards[rowId] = built;
    }
  }

  function renderQueue() {
    clearNode(queueList);
    if (state.queue.length === 0) {
      var empty = document.createElement("li");
      empty.className = "empty-row";
      empty.textContent = "队列为空";
      queueList.appendChild(empty);
      return;
    }
    for (var i = 0; i < state.queue.length; i += 1) {
      var item = state.queue[i];
      var li = document.createElement("li");
      li.className = "list-item";
      li.textContent = "[" + item.status + "] " + item.text;
      queueList.appendChild(li);
    }
  }

  function renderSessions() {
    if (!sessionList) return;
    clearNode(sessionList);
    if (state.sessions.length === 0) {
      var empty = document.createElement("li");
      empty.className = "empty-row";
      empty.textContent = "暂无会话，点击右上角「新建」";
      sessionList.appendChild(empty);
      return;
    }
    state.sessions.forEach(function (sess) {
      var sid = String(sess.sessionId || "");
      var li = document.createElement("li");
      var btn = document.createElement("button");
      btn.type = "button";
      btn.className = "session-item" + (sid === state.activeSessionId ? " is-active" : "");
      var label = sess.title && String(sess.title).trim() ? String(sess.title) : sid;
      btn.textContent = label + (sess.status ? " · " + String(sess.status) : "");
      btn.addEventListener("click", function () {
        selectSession(sid);
      });
      li.appendChild(btn);
      sessionList.appendChild(li);
    });
  }

  function showApprovalCard(interactionId, summary) {
    clearNode(approvalSlot);
    var title = document.createElement("div");
    title.className = "card-meta";
    title.textContent = "需要审批 · " + interactionId;
    var desc = document.createElement("p");
    desc.className = "card-text";
    desc.textContent = summary;
    var row = document.createElement("div");
    row.className = "btn-row";

    var allowBtn = document.createElement("button");
    allowBtn.type = "button";
    allowBtn.className = "btn btn-primary";
    allowBtn.textContent = "允许";
    allowBtn.addEventListener("click", function () {
      sendApproval(interactionId, "allow");
    });

    var denyBtn = document.createElement("button");
    denyBtn.type = "button";
    denyBtn.className = "btn btn-danger";
    denyBtn.textContent = "拒绝";
    denyBtn.addEventListener("click", function () {
      sendApproval(interactionId, "deny");
    });

    row.appendChild(allowBtn);
    row.appendChild(denyBtn);
    approvalSlot.appendChild(title);
    approvalSlot.appendChild(desc);
    approvalSlot.appendChild(row);
    approvalSlot.hidden = false;
  }

  function authHeaders(withJson) {
    var headers = {};
    if (withJson) {
      headers["Content-Type"] = "application/json";
    }
    if (state.token) {
      headers["Authorization"] = "Bearer " + state.token;
    }
    return headers;
  }

  function workspaceRef() {
    if (!state.workspacePath) return undefined;
    return {
      workspacePath: state.workspacePath,
      workspaceKey: state.workspacePath
    };
  }

  function callRpc(method, params) {
    var reqId = state.rpcSeq;
    state.rpcSeq += 1;
    return fetch("/api/v1/rpc", {
      method: "POST",
      headers: authHeaders(true),
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: reqId,
        method: method,
        params: params || {}
      })
    }).then(function (resp) {
      return resp.json().catch(function () { return {}; }).then(function (body) {
        if (!resp.ok || body.error) {
          var message = body && body.error && body.error.message ? body.error.message : ("HTTP " + resp.status);
          throw new Error(message);
        }
        return body.result;
      });
    });
  }

  function sendApproval(interactionId, decision) {
    approvalSlot.hidden = true;
    setPhase("tooling", "已提交审批");
    if (state.activeSessionId) {
      callRpc("v4/command", {
        type: "resolveInteraction",
        commandId: "appr_" + String(Date.now()),
        clientId: state.connectionId,
        sessionId: state.activeSessionId,
        payload: {
          interactionId: interactionId,
          answer: {
            action: decision === "allow" ? "accept" : "decline"
          }
        }
      }).catch(function (err) {
        appendCard("error", "approval-error", String(err.message || err));
      });
      return;
    }
    if (state.ws && state.ws.readyState === WebSocket.OPEN) {
      state.ws.send(JSON.stringify({
        type: "approval-response",
        interactionId: interactionId,
        decision: decision
      }));
    }
  }

  function renderLegacyMessages(messages) {
    clearStream();
    if (!Array.isArray(messages) || messages.length === 0) {
      appendCard("assistant", "session", "当前会话暂无消息，发送指令开始对话。");
      return;
    }
    messages.forEach(function (entry) {
      var info = entry && entry.info ? entry.info : {};
      var role = info.role === "user" ? "user" : "assistant";
      var msgId = info.messageId ? String(info.messageId) : "";
      var parts = Array.isArray(entry && entry.parts) ? entry.parts : [];
      var textChunks = [];
      parts.forEach(function (part) {
        if (!part || typeof part !== "object") return;
        if (typeof part.text === "string" && part.text.length > 0) {
          textChunks.push(part.text);
        } else if (part.type === "tool" || part.tool) {
          var toolName = String(part.tool || part.name || "tool");
          var toolState = part.state && part.state.status ? String(part.state.status) : "done";
          var statusClass = toolState === "error" ? "is-err" : (toolState === "running" || toolState === "pending" ? "is-running" : "is-ok");
          appendCard("assistant", role + (msgId ? " · " + msgId : ""), part.state && part.state.title ? String(part.state.title) : "", {
            label: "tool · " + toolName + " [" + toolState + "]",
            statusClass: statusClass
          });
        }
      });
      if (textChunks.length > 0) {
        appendCard(role, role + (msgId ? " · " + msgId : ""), textChunks.join("\n"));
      }
    });
  }

  function subscribeConversation(sessionId) {
    if (!sessionId) return Promise.resolve();
    var params = {
      topic: "conversation/" + sessionId,
      connectionId: state.connectionId,
      clientMode: "web-remote-replayable"
    };
    return callRpc("v4/conversation/subscribe", params).then(function (res) {
      if (res && res.ack && typeof res.ack.logEpoch === "string") {
        state.sessionLogEpoch = res.ack.logEpoch;
      }
      setPhase("generating", "已订阅会话");
    }).catch(function (err) {
      appendCard("error", "subscribe-error", String(err.message || err));
    });
  }

  function selectSession(sessionId) {
    if (!sessionId) return;
    state.activeSessionId = sessionId;
    renderSessions();
    setPhase("starting", "加载会话");
    callRpc("session/messages", {
      sessionId: sessionId,
      limit: 50
    }).then(function (res) {
      renderLegacyMessages(res && res.messages);
      return subscribeConversation(sessionId);
    }).catch(function (err) {
      appendCard("error", "messages-error", String(err.message || err));
      setPhase("starting", "加载失败");
    });
  }

  function loadSessions() {
    var params = { limit: 50 };
    var wsRef = workspaceRef();
    if (wsRef) params.workspace = wsRef;
    return callRpc("session/list", params).then(function (res) {
      state.sessions = Array.isArray(res && res.sessions) ? res.sessions : [];
      renderSessions();
      if (!state.activeSessionId && state.sessions.length > 0) {
        selectSession(String(state.sessions[0].sessionId || ""));
      }
    }).catch(function (err) {
      appendCard("error", "session-list-error", String(err.message || err));
    });
  }

  function createSession() {
    var params = { persistence: "immediate" };
    var wsRef = workspaceRef();
    if (wsRef) params.workspace = wsRef;
    setPhase("starting", "创建会话");
    return callRpc("session/create", params).then(function (res) {
      var sid = (res && res.session && res.session.sessionId)
        || (res && res.projection && res.projection.sessionId)
        || (res && res.sessionId)
        || "";
      if (!sid) {
        throw new Error("session/create did not return sessionId");
      }
      if (res && res.runtime && typeof res.runtime.stateRevision === "number") {
        state.sessionRevision = res.runtime.stateRevision;
      }
      state.activeSessionId = String(sid);
      clearStream();
      appendCard("assistant", "session · " + state.activeSessionId, "已创建新会话，可发送指令。");
      return loadSessions().then(function () {
        return subscribeConversation(state.activeSessionId);
      }).then(function () {
        return state.activeSessionId;
      });
    }).catch(function (err) {
      appendCard("error", "session-create-error", String(err.message || err));
      setPhase("starting", "创建失败");
      throw err;
    });
  }

  function loadRuntimeCapabilities() {
    return callRpc("runtime/capabilities", {}).then(function (caps) {
      renderCaps(caps);
    }).catch(function () {});
  }

  function handleConversationFrame(frame) {
    if (!frame || typeof frame !== "object") return;
    var payload = frame.payload;
    if (!payload || typeof payload !== "object") return;
    if (typeof payload.revision === "number") {
      state.sessionRevision = payload.revision;
    }
    if (typeof payload.logEpoch === "string" && payload.logEpoch.length > 0) {
      state.sessionLogEpoch = payload.logEpoch;
    }
    if (payload.rows && Array.isArray(payload.rows.window)) {
      clearStream();
      payload.rows.window.forEach(upsertRowCard);
      return;
    }
    if (Array.isArray(payload.deltas)) {
      payload.deltas.forEach(function (delta) {
        if (!delta || typeof delta !== "object") return;
        if (delta.row) {
          upsertRowCard(delta.row);
        } else if (delta.kind === "interaction.requested" || delta.type === "interactionRequested") {
          var info = delta.interaction || delta;
          showApprovalCard(String(info.interactionId || info.id || "unknown"), String(info.summary || info.reason || "请求操作确认"));
          setPhase("tooling", "等待审批");
        } else if (typeof delta.phase === "string") {
          setPhase(delta.phase);
        }
      });
    }
  }

  function handleWireFrameEvent(payload) {
    if (!payload || typeof payload !== "object") return;
    if (payload.kind === "complete" && payload.frame) {
      handleConversationFrame(payload.frame);
      return;
    }
    if (payload.kind === "fragment" && payload.logicalFrameId) {
      var id = String(payload.logicalFrameId);
      var entry = state.fragStaging[id];
      if (!entry) {
        entry = { total: Number(payload.fragmentCount || 1), parts: Object.create(null), count: 0 };
        state.fragStaging[id] = entry;
      }
      var idx = Number(payload.fragmentIndex || 0);
      if (!Object.prototype.hasOwnProperty.call(entry.parts, idx)) {
        entry.parts[idx] = String(payload.payload || payload.data || "");
        entry.count += 1;
      }
      if (entry.count >= entry.total) {
        var joined = "";
        for (var i = 0; i < entry.total; i += 1) {
          joined += entry.parts[i] || "";
        }
        delete state.fragStaging[id];
        try {
          handleConversationFrame(JSON.parse(joined));
        } catch (_err) {}
      }
    }
  }

  function fetchServerInfo() {
    setPhase("starting", "探测服务");
    return fetch("/api/server-info", { headers: authHeaders(false) }).then(function (resp) {
      if (resp.status === 401) {
        setPhase("starting", "需要凭证");
        setText(connBadge, "401 未授权");
        setText(authHint, "请填写有效的 ingress token 后点击连接。");
        throw new Error("unauthorized");
      }
      if (!resp.ok) {
        throw new Error("HTTP " + resp.status);
      }
      return resp.json();
    }).then(function (info) {
      setText(metaEngine, info.engine || "nibi-rs");
      setText(metaVersion, info.version || "-");
      setText(metaMode, info.mode || "rust-native");
      setText(metaProfile, info.linkProfile || "web-remote-replayable");
      setText(metaAuth, info.authRequired ? "Bearer Token" : "免鉴权");
      setText(authHint, info.authRequired ? "已通过 token 校验。" : "当前服务以回环免鉴权运行。");
      updateCursor(info.logEpoch, info.latestSeq, "info-loaded");

      clearNode(workspaceList);
      var wsArr = Array.isArray(info.workspaces) ? info.workspaces : [];
      if (wsArr.length === 0) {
        var emptyWs = document.createElement("li");
        emptyWs.className = "empty-row";
        emptyWs.textContent = "无工作区";
        workspaceList.appendChild(emptyWs);
      } else {
        state.workspacePath = String(wsArr[0].path || "");
        wsArr.forEach(function (wsItem) {
          var li = document.createElement("li");
          li.className = "list-item";
          li.textContent = (wsItem.label || "") + " — " + (wsItem.path || "");
          workspaceList.appendChild(li);
        });
      }

      state.baseCaps = info.capabilities && typeof info.capabilities === "object" ? info.capabilities : Object.create(null);
      renderCaps({});
      loadRuntimeCapabilities();
      loadSessions();
    });
  }

  function scheduleReconnect() {
    if (state.manualClose || state.reconnectTimer) return;
    state.retries += 1;
    var delay = Math.min(16000, 1000 * Math.pow(2, Math.min(state.retries - 1, 4)));
    updateCursor(state.epoch, state.lastSeq, "reconnecting");
    setText(connBadge, "将在 " + Math.round(delay / 1000) + "s 重连");
    state.reconnectTimer = window.setTimeout(function () {
      state.reconnectTimer = null;
      connectWs();
    }, delay);
  }

  function connectWs() {
    state.manualClose = false;
    if (state.ws) {
      try { state.ws.close(); } catch (_err) {}
      state.ws = null;
    }
    var proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    var params = new URLSearchParams();
    if (state.epoch) params.set("logEpoch", state.epoch);
    if (state.lastSeq > 0) params.set("lastSeq", String(state.lastSeq));
    if (state.token) params.set("token", state.token);
    var url = proto + "//" + window.location.host + "/api/v1/remote/ws2?" + params.toString();

    var socket = new WebSocket(url);
    state.ws = socket;

    socket.addEventListener("open", function () {
      state.retries = 0;
      setPhase("thinking", "已连接");
      setText(connBadge, "ws2 已连接");
      updateCursor(state.epoch, state.lastSeq, "connected");
    });

    socket.addEventListener("message", function (event) {
      var msg;
      try { msg = JSON.parse(event.data); } catch (_err) { return; }
      if (msg.type === "welcome" || msg.type === "resume-ack" || msg.type === "replay-reset") {
        if (msg.reset) {
          state.seenSeq = Object.create(null);
          state.lastSeq = 0;
          sessionStorage.setItem(CURSOR_SEQ_KEY, "0");
        }
        // 仅当服务端明确返回 replayedCount === 0 时才直接推进到 latestSeq；否则随后续 event.seq 单调递增。
        var nextSeq = msg.replayedCount === 0 && typeof msg.latestSeq === "number"
          ? (msg.reset ? msg.latestSeq : Math.max(state.lastSeq, msg.latestSeq))
          : state.lastSeq;
        updateCursor(msg.logEpoch, nextSeq, msg.reset ? "replayed-reset" : "synced");
        setPhase("generating", "就绪");
      } else if (msg.type === "event") {
        var key = String(msg.logEpoch || "") + ":" + String(msg.seq || 0);
        if (state.seenSeq[key]) return;
        // 校验顶层原始 payload UTF-8 字节的 IEEE 802.3 CRC32；损坏帧在写状态与 DOM 前丢弃并重连回放。
        if (typeof msg.crc32 === "number") {
          var rawPayload = extractRawPayloadJson(event.data);
          if (rawPayload !== null && (crc32IeeeUtf8(rawPayload) >>> 0) !== (msg.crc32 >>> 0)) {
            updateCursor(state.epoch, state.lastSeq, "crc-mismatch");
            try { socket.close(); } catch (_err) {}
            return;
          }
        }
        state.seenSeq[key] = true;
        var evSeq = typeof msg.seq === "number" ? Math.max(state.lastSeq, msg.seq) : state.lastSeq;
        updateCursor(msg.logEpoch, evSeq, "streaming");
        if (msg.kind === "v4/conversation/frame") {
          handleWireFrameEvent(msg.payload);
        } else if (msg.kind === "startup/storageState" && msg.payload) {
          var phase = msg.payload.phase === "ready" ? "generating" : "starting";
          setPhase(phase, msg.payload.phase === "ready" ? "存储就绪" : "检查存储");
        } else if (msg.kind === "interaction.requested" && msg.payload) {
          showApprovalCard(String(msg.payload.interactionId || "unknown"), String(msg.payload.summary || "请求操作确认"));
          setPhase("tooling", "等待审批");
        } else {
          appendCard("assistant", "event #" + msg.seq + " · " + String(msg.kind || ""), JSON.stringify(msg.payload));
        }
      } else if (msg.type === "rpc-result") {
        var qid = String(msg.id || "");
        for (var i = 0; i < state.queue.length; i += 1) {
          if (state.queue[i].id === qid) {
            state.queue[i].status = msg.ok ? "accepted" : "error";
          }
        }
        renderQueue();
        if (msg.ok) {
          setPhase("generating", "完成");
        } else {
          var errText = msg.error && msg.error.message ? msg.error.message : "RPC failed";
          appendCard("error", "rpc-error · " + qid, errText);
          setPhase("starting", "未就绪");
        }
      } else if (msg.type === "error") {
        appendCard("error", "ws-error", String(msg.message || "unknown error"));
      }
    });

    socket.addEventListener("close", function () {
      setText(connBadge, "连接已断开");
      scheduleReconnect();
    });

    socket.addEventListener("error", function () {
      setText(connBadge, "连接异常");
    });
  }

  function bootstrap() {
    fetchServerInfo().then(function () {
      connectWs();
    }).catch(function () {});
  }

  function updateQueueStatus(msgId, status) {
    for (var i = 0; i < state.queue.length; i += 1) {
      if (state.queue[i].id === msgId) {
        state.queue[i].status = status;
      }
    }
    renderQueue();
  }

  var ALLOWED_THEMES = {
    "system": true,
    "nibi-light": true,
    "nibi-mist": true,
    "nibi-dark": true,
    "nibi-obsidian": true
  };
  var savedTheme = "system";
  try {
    var candidateTheme = localStorage.getItem(THEME_KEY) || "system";
    savedTheme = Object.prototype.hasOwnProperty.call(ALLOWED_THEMES, candidateTheme) ? candidateTheme : "system";
  } catch (_err) {}
  applyTheme(savedTheme);
  if (tokenInput && state.token) tokenInput.value = state.token;

  if (themeSelect) {
    themeSelect.addEventListener("change", function () {
      applyTheme(themeSelect.value);
    });
  }

  if (window.matchMedia) {
    var mq = window.matchMedia("(prefers-color-scheme: dark)");
    if (mq.addEventListener) {
      mq.addEventListener("change", function () {
        if ((localStorage.getItem(THEME_KEY) || "system") === "system") {
          applyTheme("system");
        }
      });
    }
  }

  document.addEventListener("visibilitychange", function () {
    if (document.hidden) {
      document.documentElement.setAttribute("data-document-hidden", "true");
    } else {
      document.documentElement.removeAttribute("data-document-hidden");
    }
  });

  if (authForm) {
    authForm.addEventListener("submit", function (ev) {
      ev.preventDefault();
      state.token = tokenInput.value.trim();
      sessionStorage.setItem(TOKEN_KEY, state.token);
      bootstrap();
    });
  }

  if (clearTokenBtn) {
    clearTokenBtn.addEventListener("click", function () {
      state.manualClose = true;
      if (state.reconnectTimer) {
        window.clearTimeout(state.reconnectTimer);
        state.reconnectTimer = null;
      }
      state.token = "";
      tokenInput.value = "";
      sessionStorage.removeItem(TOKEN_KEY);
      if (state.ws) state.ws.close();
      setText(authHint, "已清除本地会话凭证。");
    });
  }

  if (newSessionBtn) {
    newSessionBtn.addEventListener("click", function () {
      createSession().catch(function () {});
    });
  }

  if (resumeBtn) {
    resumeBtn.addEventListener("click", function () {
      if (state.ws && state.ws.readyState === WebSocket.OPEN) {
        state.ws.send(JSON.stringify({
          type: "resume",
          logEpoch: state.epoch,
          lastSeq: state.lastSeq
        }));
        setPhase("tooling", "同步水位");
      } else {
        bootstrap();
      }
    });
  }

  if (composerForm) {
    composerForm.addEventListener("submit", function (ev) {
      ev.preventDefault();
      var text = composerInput.value.trim();
      if (!text) return;
      var msgId = "msg_" + String(Date.now());
      composerInput.value = "";
      state.queue.push({ id: msgId, status: "pending", text: text });
      if (state.queue.length > 20) state.queue.shift();
      renderQueue();
      appendCard("user", "client · " + msgId, text);
      setPhase("thinking", "提交中");

      var ensureSession = state.activeSessionId
        ? Promise.resolve(state.activeSessionId)
        : createSession();

      ensureSession.then(function (sid) {
        return callRpc("session/send", {
          sessionId: sid,
          content: text,
          inputId: msgId
        });
      }).then(function (res) {
        if (res && typeof res.stateRevision === "number") {
          state.sessionRevision = res.stateRevision;
        }
        updateQueueStatus(msgId, "accepted");
        setPhase("thinking", "思索中");
      }).catch(function (err) {
        updateQueueStatus(msgId, "error");
        appendCard("error", "send-error · " + msgId, String(err.message || err));
        setPhase("starting", "发送失败");
      });
    });
  }

  if (sidebarBtn) {
    sidebarBtn.addEventListener("click", function () {
      var open = shell.getAttribute("data-sidebar-open") === "true";
      shell.setAttribute("data-sidebar-open", open ? "false" : "true");
      shell.setAttribute("data-inspector-open", "false");
    });
  }

  if (inspectorBtn) {
    inspectorBtn.addEventListener("click", function () {
      var open = shell.getAttribute("data-inspector-open") === "true";
      shell.setAttribute("data-inspector-open", open ? "false" : "true");
      shell.setAttribute("data-sidebar-open", "false");
    });
  }

  bootstrap();
})();
"#;

pub(crate) const FAVICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="8" fill="#fcf9f2"/><circle cx="16" cy="16" r="7" fill="#a85014"/></svg>"##;
