//! GPUI 原生桌面壳自动化端到端验收套件（覆盖 `docs/desktop/gpui-local-handoff.md` 非安装包 7 个 QA 域）。
//!
//! - QA1：Folio Desk 5 套主题选择、WCAG AA/AAA 高对比度、缩放/DPI 夹紧与 10 语种全量键/占位符一致性；
//! - QA2：隔离 `~/.nibi` 路径、`setting.json` 未知字段原子保留、`gpui-task-index.json` → `tasks-index.sqlite`
//!   迁移与未读/置顶/归档持久化，以及真实 `nibi-rs app-server --stdio --surface desktop` 生命周期闭环；
//! - QA3：`WorkspaceTabRegistry` 多工作区（本地 + 远程 `workspaceIdentity`）隔离、`global_unread_badge`
//!   最大值去重、`QuitBarrier` 拦截与隐藏态降频合并；
//! - QA4：`browser_preview` HMAC 签名本地 HTML 预览（含防目录穿越/隐藏文件拒绝与 Windows wry 映射形态）
//!   及 `browser_design` 样式/文本/CSS 变量写回、防陈旧覆写与撤销重做；
//! - QA5：`qr_code` 编码与 `/api/v1/remote/ws2` 回环 WebSocket 服务端验证 `RelayWsPump` 握手、分片/CRC32/ACK
//!   与 `relay_kernel_slot` 工作区动态重绑定（不回放旧内核世代事件）；
//! - QA6：真实 `nibi-rs serve start` 回环 Source Server 端到端：`probe_source_server`、`connect_source_server`、
//!   远程建会话与 `workspaceIdentity` 隔离校验、优雅停服与 `Drop` 进程清理守护；
//! - QA7：回环 HTTP Webhook 服务端联调 `BotReverseBridge` / `ReverseRouter`（`bot/channel/reply`）与
//!   `AutomationScheduler::notify_terminal_outcome` 卡片投递、飞书签名验签与 `logging` 敏感凭据脱敏；
//! - QA8：纯 Rust 内置 Host MCP 桥（`nibi-rs __internal-host-mcp`）在 `PATH=""`（零 Node.js）环境下
//!   经回环 `NativeCuaBrokerServer` 完成 `initialize` / `tools/list` / `cua_get_permission_status` /
//!   `cua_screenshot`（PNG 魔数校验）与 `cua_mouse_move`（dry-run）全链路往返。

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockWriteGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use nibi_desktop_gpui::appearance::{AppearanceSettings, load_appearance_from, save_appearance_to};
use nibi_desktop_gpui::automation::{AutomationCreateParams, AutomationService};
use nibi_desktop_gpui::automation_scheduler::AutomationScheduler;
use nibi_desktop_gpui::bots::{
    BotChannelConfig, BotChannelKind, BotCredentialResolver, BotDeliveryTarget, BotReverseBridge,
    FeishuRegion, TopicResourceStore, build_bot_signing_secret_ref, mask_secret, save_bot_channels,
    verify_feishu_bot_timestamp_signature,
};
use nibi_desktop_gpui::browser_design::{
    DesignElementEdit, DesignSourcePath, DesignSourceStep, DesignWriteEntry,
    DesignWriteFailureReason, DesignWriteHistory, browser_local_preview_source_url,
    plan_element_commit, plan_variable_commit, read_design_source_file, write_design_source_file,
};
use nibi_desktop_gpui::browser_preview::LocalPreviewKey;
use nibi_desktop_gpui::cua::native_broker::{
    NativeCuaBrokerConfig, NativeCuaBrokerServer, granted_permission_status,
};
use nibi_desktop_gpui::host::Host;
use nibi_desktop_gpui::http::ReqwestTransport;
use nibi_desktop_gpui::i18n::{self, EN_US, Locale, ZH_CN};
use nibi_desktop_gpui::kernel::KernelClient;
use nibi_desktop_gpui::logging::{Logger, REDACTED, redact_log_text};
use nibi_desktop_gpui::paths::ShellPaths;
use nibi_desktop_gpui::qr_code::{self, EccLevel, QrError};
use nibi_desktop_gpui::relay_v2::{
    MAX_MESSAGE_BYTES, MAX_WS_FRAME_BYTES, RELAY_WS2_PATH, RedactedToken, RelayLinkSemantics,
    RelayPumpConfig, RelayPumpEvent, RelayRpcHandler, RelayWsPump, Ws2InboundFrame, Ws2Reassembler,
    build_pairing_qr_url, encode_ws2_fragments_with_limits, parse_pairing_qr_url,
    parse_ws2_fragment_json, parse_ws2_inbound_json,
};
use nibi_desktop_gpui::remote_workspace::{
    DESKTOP_LINK_PROFILE, RemoteConnectionStatus, RemoteProfile, RemoteTransportKind,
    build_remote_workspace_identity, probe_source_server,
};
use nibi_desktop_gpui::reverse::{METHOD_CHANNEL_REPLY, ReverseResponse, ReverseRouter};
use nibi_desktop_gpui::settings::{self, WindowSizeSettings};
use nibi_desktop_gpui::task_index;
use nibi_desktop_gpui::theme::{ThemeKind, ThemePreference};
use nibi_desktop_gpui::window_state::{
    ZOOM_FACTOR_STEP, ZOOM_MAX_LEVEL, ZOOM_MIN_LEVEL, clamp_zoom_level, next_zoom_level,
    resolve_window_size, zoom_factor, zoom_percent_label,
};
use nibi_desktop_gpui::workspace_tabs::{
    QuitBarrier, RenderCadence, WorkspaceTabRegistry, resolve_workspace_key,
};
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use url::Url;

static ENV_RW_LOCK: RwLock<()> = RwLock::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 唯一临时目录守护：`Drop` 时自动清理，避免跨用例污染。
struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "nibi-gpui-e2e-{label}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create isolated e2e temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 进程级环境变量串行修改守护：持有全局写锁并在 `Drop` 时无条件恢复原值。
struct EnvGuard {
    saved: Vec<(&'static str, Option<OsString>)>,
    _lock: RwLockWriteGuard<'static, ()>,
}

impl EnvGuard {
    fn acquire(updates: &[(&'static str, Option<OsString>)]) -> Self {
        let lock = ENV_RW_LOCK.write().unwrap_or_else(PoisonError::into_inner);
        let mut saved = Vec::with_capacity(updates.len());
        for (key, value) in updates {
            saved.push((*key, std::env::var_os(key)));
            // SAFETY: ENV_RW_LOCK 写锁已串行化本测试进程内所有环境变量读写操作。
            unsafe {
                match value {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
        Self { saved, _lock: lock }
    }

    fn set_extra(&mut self, key: &'static str, value: Option<OsString>) {
        if !self.saved.iter().any(|(existing, _)| *existing == key) {
            self.saved.push((key, std::env::var_os(key)));
        }
        // SAFETY: self._lock 仍持有 ENV_RW_LOCK 写锁，保证无并发 getenv/setenv 竞争。
        unsafe {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, original) in self.saved.iter().rev() {
            // SAFETY: Drop::drop 在字段 _lock 释放之前执行，ENV_RW_LOCK 写锁仍由当前线程持有。
            unsafe {
                match original {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

/// 子进程清理守护：若测试提前 panic，强制终止并回收 `nibi-rs` 进程。
struct ChildKillGuard {
    child: Option<Child>,
}

impl ChildKillGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn child_mut(&mut self) -> Option<&mut Child> {
        self.child.as_mut()
    }

    fn wait_until_exit(&mut self, timeout: Duration) -> Option<std::process::ExitStatus> {
        let child = self.child.as_mut()?;
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.child = None;
                    return Some(status);
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => return None,
            }
        }
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn kernel_binary_name() -> &'static str {
    if cfg!(windows) {
        "nibi-rs.exe"
    } else {
        "nibi-rs"
    }
}

fn locate_real_kernel_bin() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("NIBI_REAL_KERNEL_BIN") {
        let raw = configured.to_string_lossy();
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fallback = manifest_dir
        .join("..")
        .join("..")
        .join("kernel")
        .join("target")
        .join("release")
        .join(kernel_binary_name());
    fallback.is_file().then_some(fallback)
}

fn require_real_kernel_or_skip() -> Option<PathBuf> {
    let required = std::env::var("NIBI_REQUIRE_REAL_KERNEL")
        .map(|value| value.trim() == "1")
        .unwrap_or(false);
    if let Some(bin) = locate_real_kernel_bin() {
        return Some(bin);
    }
    assert!(
        !required,
        "NIBI_REQUIRE_REAL_KERNEL=1 but real nibi-rs binary was not found (checked NIBI_REAL_KERNEL_BIN and ../../kernel/target/release/{})",
        kernel_binary_name()
    );
    None
}

fn relative_luminance(color: u32) -> f64 {
    fn channel(byte: u32) -> f64 {
        let s = f64::from(byte & 0xff) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(color >> 16) + 0.7152 * channel(color >> 8) + 0.0722 * channel(color)
}

fn contrast_ratio(a: u32, b: u32) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn extract_placeholders(text: &str) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() {
            result.insert(name.to_owned());
        }
        rest = &after[end + 1..];
    }
    result
}

// ── QA1：Folio Desk 主题、高对比度、DPI/缩放与 10 语种 ───────────────────────

#[test]
fn qa1_folio_desk_themes_contrast_dpi_and_10_locales() {
    let _env_read = ENV_RW_LOCK.read().unwrap_or_else(PoisonError::into_inner);
    let temp = TempDirGuard::new("qa1");

    // 1. 全部 5 项 Folio Desk 主题偏好（System + 4 固定主题）往返与解析
    let all_preferences = [
        ThemePreference::System,
        ThemePreference::Light,
        ThemePreference::Mist,
        ThemePreference::Dark,
        ThemePreference::Obsidian,
    ];
    let mut cursor = ThemePreference::System;
    for expected in all_preferences {
        assert_eq!(cursor, expected);
        assert_eq!(ThemePreference::from_key(expected.key()), Some(expected));
        assert!(
            !i18n::t(Locale::ZhCn, expected.i18n_key()).is_empty(),
            "missing zh-CN theme label for {expected:?}"
        );
        cursor = cursor.next();
    }
    assert_eq!(cursor, ThemePreference::System);
    assert!(ThemePreference::System.is_system());
    assert_eq!(ThemePreference::System.resolve(false), ThemeKind::Light);
    assert_eq!(ThemePreference::System.resolve(true), ThemeKind::Dark);
    assert!(ThemePreference::System.swatch_meta().split_dark.is_some());

    for (pref, kind) in [
        (ThemePreference::Light, ThemeKind::Light),
        (ThemePreference::Mist, ThemeKind::Mist),
        (ThemePreference::Dark, ThemeKind::Dark),
        (ThemePreference::Obsidian, ThemeKind::Obsidian),
    ] {
        assert!(!pref.is_system());
        assert_eq!(pref.resolve(false), kind);
        assert_eq!(pref.resolve(true), kind);
        assert!(pref.swatch_meta().split_dark.is_none());
        assert_eq!(ThemeKind::from_key(kind.key()), Some(kind));
    }

    // 2. 四套固定主题常规/高对比度调色板 WCAG AA / AAA 不变量
    for kind in [
        ThemeKind::Light,
        ThemeKind::Mist,
        ThemeKind::Dark,
        ThemeKind::Obsidian,
    ] {
        let regular = kind.palette_with_contrast(false);
        let high = kind.palette_with_contrast(true);
        assert_eq!(regular.paper, kind.palette().paper);
        assert_ne!(high.ink, regular.ink);
        assert!(
            contrast_ratio(regular.ink, regular.paper) >= 4.5,
            "{kind:?} regular ink/paper must satisfy WCAG AA"
        );
        assert!(
            contrast_ratio(regular.ink_subtle, regular.paper) >= 4.5,
            "{kind:?} regular subtle ink/paper must satisfy WCAG AA"
        );
        assert!(
            contrast_ratio(regular.primary_foreground, regular.primary) >= 4.5,
            "{kind:?} regular primary contrast must satisfy WCAG AA"
        );
        assert!(
            contrast_ratio(high.ink, high.paper) >= 7.0,
            "{kind:?} high-contrast ink/paper must satisfy WCAG AAA"
        );
        assert!(
            contrast_ratio(high.primary_foreground, high.primary) >= 7.0,
            "{kind:?} high-contrast primary must satisfy WCAG AAA"
        );
        assert!(
            contrast_ratio(high.border_strong, high.paper)
                > contrast_ratio(regular.border, regular.paper) + 3.0,
            "{kind:?} high-contrast strong border must exceed regular border contrast"
        );
    }

    // 外观配置文件原子读写并保留未知字段与无障碍开关
    let appearance_path = temp.path().join("gpui-desktop.json");
    fs::write(
        &appearance_path,
        r#"{"theme":"mist","preserveCustom":true,"codePreview":{"showLineNumbers":true}}"#,
    )
    .expect("seed appearance json");
    let target_appearance = AppearanceSettings {
        theme: ThemePreference::Obsidian,
        ui_font_size_px: 16,
        code_font_size_px: 14,
        high_contrast: true,
        reduced_motion: true,
    };
    save_appearance_to(&appearance_path, &target_appearance).expect("save appearance");
    let loaded_appearance = load_appearance_from(&appearance_path);
    assert_eq!(loaded_appearance, target_appearance);
    assert!((loaded_appearance.ui_scale() - (16.0 / 14.0)).abs() < 1e-5);
    let raw_appearance: Value =
        serde_json::from_str(&fs::read_to_string(&appearance_path).expect("read appearance"))
            .expect("parse appearance");
    assert_eq!(raw_appearance["preserveCustom"], json!(true));
    assert_eq!(
        raw_appearance["codePreview"]["showLineNumbers"],
        json!(true)
    );

    // 3. 缩放步进与跨 DPI 逻辑工作区窗口尺寸夹紧
    assert_eq!(clamp_zoom_level(-99), ZOOM_MIN_LEVEL);
    assert_eq!(clamp_zoom_level(99), ZOOM_MAX_LEVEL);
    assert_eq!(next_zoom_level(ZOOM_MAX_LEVEL, 1), ZOOM_MAX_LEVEL);
    assert_eq!(next_zoom_level(ZOOM_MIN_LEVEL, -1), ZOOM_MIN_LEVEL);
    assert_eq!(zoom_percent_label(0), "100%");
    assert!((zoom_factor(0) - 1.0).abs() < 1e-6);
    let mut prev_factor = 0.0_f32;
    for step in ZOOM_MIN_LEVEL..=ZOOM_MAX_LEVEL {
        let factor = zoom_factor(step);
        let expected = ZOOM_FACTOR_STEP.powi(step);
        assert!(
            (factor - expected).abs() < 1e-5,
            "zoom_factor({step}) mismatch: got {factor}, expected {expected}"
        );
        assert!(
            factor > prev_factor,
            "zoom_factor must strictly increase at step {step}"
        );
        prev_factor = factor;
    }
    let dpi_100 = resolve_window_size(
        Some(&WindowSizeSettings {
            width: 1440,
            height: 900,
            maximized: false,
        }),
        1920.0,
        1080.0,
    );
    assert!((dpi_100.width - 1440.0).abs() < f32::EPSILON);
    assert!((dpi_100.height - 900.0).abs() < f32::EPSILON);
    let dpi_200 = resolve_window_size(
        Some(&WindowSizeSettings {
            width: 1440,
            height: 900,
            maximized: false,
        }),
        960.0,
        720.0,
    );
    assert!((dpi_200.width - 960.0).abs() < f32::EPSILON);
    assert!((dpi_200.height - 720.0).abs() < f32::EPSILON);

    // 4. 10 语种全量键一致性与占位符替换校验
    assert_eq!(Locale::ALL.len(), 10);
    let mut zh_map = BTreeMap::new();
    for &(key, value) in ZH_CN {
        assert!(
            zh_map.insert(key, value).is_none(),
            "duplicate zh-CN key: {key}"
        );
    }
    let mut en_map = BTreeMap::new();
    for &(key, value) in EN_US {
        assert!(
            en_map.insert(key, value).is_none(),
            "duplicate en-US key: {key}"
        );
    }
    assert_eq!(
        zh_map.keys().collect::<BTreeSet<_>>(),
        en_map.keys().collect::<BTreeSet<_>>(),
        "zh-CN and en-US must have identical key sets"
    );
    for locale in Locale::ALL {
        assert_eq!(Locale::from_key(locale.key()), Some(locale));
        assert!(!locale.native_name().trim().is_empty());
        for (&key, &en_text) in &en_map {
            let localized = i18n::t(locale, key);
            assert!(
                !localized.trim().is_empty(),
                "empty translation for {locale:?} key={key}"
            );
            assert_eq!(
                extract_placeholders(localized),
                extract_placeholders(en_text),
                "placeholder mismatch for {locale:?} key={key}"
            );
        }
        let formatted_font = i18n::format(locale, "settings.code_font_size", &[("size", "16")]);
        assert!(
            formatted_font.contains("16") && !formatted_font.contains("{size}"),
            "placeholder formatting failed for {locale:?}: {formatted_font}"
        );
        let formatted_skip = i18n::format(
            locale,
            "onboarding.skip_tooltip",
            &[("workspace", "folio-demo")],
        );
        assert!(
            formatted_skip.contains("folio-demo") && !formatted_skip.contains("{workspace}"),
            "workspace placeholder formatting failed for {locale:?}: {formatted_skip}"
        );
        for pref in all_preferences {
            let theme_text = i18n::t(locale, pref.i18n_key());
            assert!(
                !theme_text.is_empty() && theme_text != pref.i18n_key(),
                "missing theme translation for {locale:?} / {pref:?}"
            );
        }
    }
}

// ── QA2：隔离 ~/.nibi、迁移持久化与真实 nibi-rs 内核生命周期 ────────────────

#[test]
fn qa2_isolated_nibi_home_migration_and_real_kernel_lifecycle() {
    let temp = TempDirGuard::new("qa2");
    let data_base = temp.path().join("data-base");
    let storage_dir = temp.path().join("storage");
    let settings_dir = temp.path().join("settings");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&data_base).expect("create data-base");
    fs::create_dir_all(&storage_dir).expect("create storage");
    fs::create_dir_all(&settings_dir).expect("create settings");
    fs::create_dir_all(&workspace).expect("create workspace");

    let mut env_guard = EnvGuard::acquire(&[
        ("NIBI_DATA_BASE_DIR", Some(data_base.as_os_str().to_owned())),
        ("NIBI_STORAGE_DIR", Some(storage_dir.as_os_str().to_owned())),
        (
            "NIBI_SETTINGS_DIR",
            Some(settings_dir.as_os_str().to_owned()),
        ),
    ]);

    let paths = ShellPaths::resolve().expect("resolve isolated ShellPaths");
    assert_eq!(paths.data_base(), data_base.as_path());
    assert_eq!(paths.storage_root(), storage_dir.as_path());
    assert_eq!(paths.settings_dir(), settings_dir.as_path());

    // 1. setting.json 原子读改写保留未知字段
    let settings_file = paths.settings_file();
    fs::write(
        &settings_file,
        serde_json::to_string_pretty(&json!({
            "memoryEnabled": false,
            "uiLocale": "ja-JP",
            "uiLocalePreference": "ja-JP",
            "legacyUnknownFlag": true,
            "legacyNested": { "keepMe": "intact", "version": 7 }
        }))
        .expect("serialize seed settings"),
    )
    .expect("write seed setting.json");

    let initial_settings = settings::load_settings();
    assert!(!initial_settings.memory_enabled);
    assert_eq!(initial_settings.locale, Locale::JaJp);

    settings::update_field("memoryEnabled", Some(json!(true))).expect("update memoryEnabled");
    let changed = settings::update_fields(&[
        ("desktopZoomLevel", Some(json!(2))),
        ("replyLanguage", Some(json!("Japanese"))),
    ])
    .expect("update multiple fields");
    assert!(changed);

    let updated_settings = settings::load_settings();
    assert!(updated_settings.memory_enabled);
    assert_eq!(updated_settings.desktop_zoom_level, Some(2));
    assert_eq!(updated_settings.reply_language, "Japanese");

    let raw_settings: Value =
        serde_json::from_str(&fs::read_to_string(&settings_file).expect("read setting.json"))
            .expect("parse setting.json");
    assert_eq!(raw_settings["legacyUnknownFlag"], json!(true));
    assert_eq!(raw_settings["legacyNested"]["keepMe"], json!("intact"));
    assert_eq!(raw_settings["legacyNested"]["version"], json!(7));

    // 2. legacy gpui-task-index.json -> tasks-index.sqlite 迁移与未读/置顶/归档持久化
    {
        // 先初始化 tasks-index.sqlite 表结构与迁移账本
        let bootstrap = task_index::load_task_index(&workspace);
        assert!(paths.tasks_index_sqlite().is_file());
        drop(bootstrap);
    }
    let abs_workspace = std::path::absolute(&workspace)
        .unwrap_or_else(|_| workspace.clone())
        .to_string_lossy()
        .into_owned();
    {
        let conn = Connection::open(paths.tasks_index_sqlite()).expect("open tasks-index.sqlite");
        for (task_id, title) in [
            ("task-legacy-arch", "Archived legacy task"),
            ("task-legacy-pin", "Pinned legacy task"),
            ("task-live", "Live active task"),
        ] {
            conn.execute(
                "INSERT INTO tasks (workspace_key, workspace_path, task_id, title, created_at, updated_at, pinned, archived, deleted, meta_json)
                 VALUES (?1, ?2, ?3, ?4, 1700000000000, 1700000000000, 0, 0, 0, '{}')",
                params![abs_workspace, abs_workspace, task_id, title],
            )
            .expect("seed task row");
        }
    }
    let legacy_json_path = paths.task_index_file();
    fs::write(
        &legacy_json_path,
        json!({
            "archived": ["task-legacy-arch"],
            "pinned": ["task-legacy-pin"]
        })
        .to_string(),
    )
    .expect("write legacy gpui-task-index.json");

    let mut index = task_index::load_task_index(&workspace);
    assert!(
        !legacy_json_path.exists(),
        "legacy gpui-task-index.json should be renamed after migration"
    );
    assert!(
        legacy_json_path.with_extension("json.migrated").is_file(),
        "migrated marker file gpui-task-index.json.migrated must exist"
    );
    assert!(index.is_archived("task-legacy-arch"));
    assert!(index.is_pinned("task-legacy-pin"));
    assert!(!index.is_archived("task-live"));

    index.set_pinned("task-live", true).expect("pin task-live");
    let unread_marker = index
        .set_unread("task-live", true)
        .expect("mark unread")
        .expect("unread timestamp");
    assert_eq!(index.unread_count(), 1);
    index
        .set_archived("task-legacy-pin", true)
        .expect("archive task-legacy-pin");
    drop(index);

    let mut reloaded = task_index::load_task_index(&workspace);
    assert!(reloaded.is_pinned("task-live"));
    assert_eq!(reloaded.unread_at("task-live"), Some(unread_marker));
    assert_eq!(reloaded.unread_count(), 1);
    assert!(reloaded.is_archived("task-legacy-arch"));
    assert!(reloaded.is_archived("task-legacy-pin"));
    assert!(
        reloaded
            .clear_unread_if_matches("task-live", unread_marker)
            .expect("clear unread")
    );
    assert_eq!(reloaded.unread_count(), 0);
    drop(reloaded);

    // 3. 真实 nibi-rs app-server --stdio --surface desktop 生命周期闭环
    let Some(kernel_bin) = require_real_kernel_or_skip() else {
        return;
    };
    env_guard.set_extra("NIBI_KERNEL_BIN", Some(kernel_bin.as_os_str().to_owned()));

    let mut host = Host::with_paths(Some(paths), workspace.clone());
    let client = host
        .spawn_kernel(1)
        .expect("spawn real nibi-rs kernel via Host");

    let caps = client
        .runtime_capabilities()
        .expect("runtime/capabilities on real nibi-rs");
    assert_eq!(caps["worktreeCwd"], json!(true));
    assert_eq!(caps["historyFirst"], json!(true));

    let empty_session_id = client
        .create_empty_session(&workspace, &[])
        .expect("create_empty_session on real nibi-rs");
    assert!(!empty_session_id.is_empty());

    // 同步建一条 immediate 持久化会话以验证 list_sessions 往返真实读取
    let created_persisted = client
        .request(
            "session/create",
            json!({
                "workspace": { "workspacePath": workspace.to_string_lossy() },
                "persistence": "immediate"
            }),
        )
        .expect("session/create immediate on real nibi-rs");
    let persisted_id = created_persisted["session"]["sessionId"]
        .as_str()
        .expect("persisted sessionId")
        .to_owned();
    let sessions = client
        .list_sessions(&workspace)
        .expect("list_sessions on real nibi-rs");
    assert!(
        sessions.iter().any(|s| s.id == persisted_id),
        "persisted session {persisted_id} missing from list_sessions: {sessions:?}"
    );

    let sub_ack = client
        .subscribe_conversation(&workspace, &empty_session_id, None)
        .expect("subscribe_conversation on real nibi-rs");
    assert!(!sub_ack.subscription_id.is_empty());
    assert!(!sub_ack.log_epoch.is_empty());
    assert_eq!(sub_ack.mode, "snapshot");

    let lifecycle = client
        .session_lifecycle_state(&empty_session_id)
        .expect("session_lifecycle_state on real nibi-rs");
    assert_eq!(lifecycle.session_id, empty_session_id);
    assert!(!lifecycle.state.is_empty());

    host.shutdown_kernel_gracefully(Duration::from_secs(5));
    assert!(host.kernel().is_none());
}

// ── QA3：多工作区标签、未读最大值去重与 QuitBarrier ─────────────────────────

#[test]
fn qa3_multi_workspace_tabs_unread_max_dedup_and_quit_barrier() {
    let mut registry = WorkspaceTabRegistry::new();
    let shared_path = "/srv/shared-project";
    let remote_identity = build_remote_workspace_identity(
        RemoteTransportKind::SourceServer,
        "prod-server",
        shared_path,
    )
    .expect("build remote workspaceIdentity");

    let local_a = registry
        .upsert_tab(None, shared_path, Some("win-1"))
        .expect("upsert local A");
    let remote_a = registry
        .upsert_tab(Some(&remote_identity), shared_path, Some("win-1"))
        .expect("upsert remote A");
    let local_b = registry
        .upsert_tab(None, "/srv/other-project", Some("win-2"))
        .expect("upsert local B");

    assert_eq!(local_a, shared_path);
    assert_eq!(remote_a, remote_identity);
    assert_ne!(
        local_a, remote_a,
        "local and remote workspaces sharing path must isolate by workspaceIdentity"
    );
    assert_eq!(registry.tab_count(), 3);
    assert!(registry.can_close_tab(&remote_a));
    assert!(registry.adjacent_tab_key(&remote_a).is_some());

    registry
        .set_active_tab("win-1", &remote_a)
        .expect("activate remote tab");
    assert_eq!(registry.active_tab_key("win-1"), Some(remote_a.as_str()));

    // 未读角标严格幂等覆盖 + 多标签/多窗口取 max（严禁累加）
    registry
        .set_session_unread(&local_a, "sess-1", 3)
        .expect("set unread local A");
    registry
        .set_session_unread(&local_a, "sess-1", 3)
        .expect("idempotent overwrite local A");
    registry
        .set_session_unread(&remote_a, "sess-2", 2)
        .expect("set unread remote A");
    assert_eq!(
        registry.global_unread_badge(),
        3,
        "same window tabs must take max (3), never sum (3 + 2)"
    );

    registry
        .set_session_unread(&local_b, "sess-3", 4)
        .expect("set unread local B");
    assert_eq!(
        registry.global_unread_badge(),
        4,
        "across windows must take max (4), never sum (3 + 2 + 4)"
    );

    registry.mark_session_read(&local_b, "sess-3");
    assert_eq!(registry.global_unread_badge(), 3);

    registry
        .set_workspace_unread(&remote_a, 5)
        .expect("direct unread on remote A");
    assert_eq!(registry.global_unread_badge(), 5);

    // QuitBarrier 拦截活跃 worktree 创建与远端清理
    assert_eq!(registry.quit_barrier(), QuitBarrier::Clear);
    assert!(!registry.quit_barrier().is_blocked());

    registry
        .begin_worktree_creation(&local_a, "wt-op-1")
        .expect("begin worktree creation");
    match registry.quit_barrier() {
        QuitBarrier::Blocked {
            worktree_creating_count,
            remote_cleanup_pending,
            blocking_workspaces,
        } => {
            assert_eq!(worktree_creating_count, 1);
            assert_eq!(remote_cleanup_pending, 0);
            assert_eq!(blocking_workspaces, vec![local_a.clone()]);
        }
        QuitBarrier::Clear => panic!("expected QuitBarrier::Blocked during worktree creation"),
    }

    registry
        .set_remote_cleanup_pending(&remote_a, 2)
        .expect("set remote cleanup pending");
    match registry.quit_barrier() {
        QuitBarrier::Blocked {
            worktree_creating_count,
            remote_cleanup_pending,
            blocking_workspaces,
        } => {
            assert_eq!(worktree_creating_count, 1);
            assert_eq!(remote_cleanup_pending, 2);
            assert_eq!(blocking_workspaces.len(), 2);
        }
        QuitBarrier::Clear => panic!("expected QuitBarrier::Blocked with both blockers"),
    }

    assert!(registry.finish_worktree_creation(&local_a, "wt-op-1"));
    assert!(registry.quit_barrier().is_blocked());
    registry
        .set_remote_cleanup_pending(&remote_a, 0)
        .expect("clear remote cleanup");
    assert_eq!(registry.quit_barrier(), QuitBarrier::Clear);

    // 隐藏态降频与水位合并刷新
    let (cadence, needs_flush) = registry.set_window_hidden("win-1", true);
    assert_eq!(cadence, RenderCadence::Paused);
    assert!(!needs_flush);
    registry
        .record_stream_watermark(&remote_a, 2, 19)
        .expect("record watermark while hidden");
    let (resumed_cadence, resumed_flush) = registry.set_window_hidden("win-1", false);
    assert_eq!(resumed_cadence, RenderCadence::Active);
    assert!(resumed_flush);
    let pending_flushes = registry.take_pending_flush("win-1");
    assert_eq!(pending_flushes, vec![(remote_a, 2, 19)]);
}

// ── QA4：签名 HTML 预览安全隔离与设计模式源码写回/撤销重做 ──────────────────

#[test]
fn qa4_signed_html_preview_airspace_and_design_mode_writeback() {
    let _env_read = ENV_RW_LOCK.read().unwrap_or_else(PoisonError::into_inner);
    let temp = TempDirGuard::new("qa4");
    let workspace = temp.path().join("ws");
    let preview_dir = workspace.join("preview");
    fs::create_dir_all(&preview_dir).expect("create preview dir");

    let initial_html = concat!(
        "<!doctype html>\n",
        "<html lang=\"en\">\n",
        "<head><style>:root { --accent: #112233; }</style></head>\n",
        "<body>\n",
        "  <h1 id=\"hero\" style=\"color: #222222\">Hello NIBI</h1>\n",
        "</body>\n",
        "</html>\n"
    );
    let html_path = preview_dir.join("index.html");
    let hidden_path = preview_dir.join(".secret.html");
    let outside_path = workspace.join("outside.txt");
    fs::write(&html_path, initial_html).expect("write index.html");
    fs::write(&hidden_path, "<html><body>hidden</body></html>").expect("write .secret.html");
    fs::write(&outside_path, "not html").expect("write outside.txt");

    // 1. HMAC 签名本地 HTML 预览服务与 fail-closed 防穿越/隐藏文件/方法拦截
    let key = LocalPreviewKey::generate().expect("generate preview key");
    let file_url = Url::from_file_path(&html_path)
        .expect("file url")
        .to_string();
    let signed_url = key
        .resolve_navigation(&file_url)
        .expect("resolve signed preview url");
    assert!(signed_url.starts_with("nibi-html://"));
    let restored_source =
        browser_local_preview_source_url(&signed_url).expect("restore source file url");
    assert!(restored_source.ends_with("index.html"));

    let ok_resp = key.respond(&signed_url, "GET");
    assert_eq!(ok_resp.status, 200);
    assert!(ok_resp.content_type.starts_with("text/html"));
    assert_eq!(
        String::from_utf8_lossy(&ok_resp.body),
        initial_html,
        "served HTML body must match source"
    );
    assert!(
        ok_resp
            .headers()
            .iter()
            .any(|(name, value)| name == "X-Content-Type-Options" && value == "nosniff")
    );

    // Windows wry 映射 URL（http://nibi-html.<sig>/...）同样验签放行
    let wry_mapped = format!(
        "http://nibi-html.{}",
        signed_url
            .strip_prefix("nibi-html://")
            .expect("strip preview scheme")
    );
    let wry_resp = key.respond(&wry_mapped, "GET");
    assert_eq!(wry_resp.status, 200);

    // 非 GET/HEAD 拒绝 405
    assert_eq!(key.respond(&signed_url, "POST").status, 405);

    // 隐藏文件 / 目录穿越 / 伪造签名全部 403 fail-closed
    let base_prefix = signed_url
        .rsplit_once('/')
        .expect("split signed url filename")
        .0;
    assert_eq!(
        key.respond(&format!("{base_prefix}/.secret.html"), "GET")
            .status,
        403
    );
    assert_eq!(
        key.respond(&format!("{base_prefix}/%2e%2e/outside.txt"), "GET")
            .status,
        403
    );
    assert_eq!(
        key.respond(&format!("{base_prefix}/../outside.txt"), "GET")
            .status,
        403
    );
    let forged_url = format!(
        "nibi-html://{}/{}",
        "0".repeat(64),
        signed_url
            .strip_prefix("nibi-html://")
            .and_then(|rest| rest.split_once('/'))
            .expect("extract signed path")
            .1
    );
    assert_eq!(key.respond(&forged_url, "GET").status, 403);

    // 非 HTML 文件禁止解析预览
    let outside_url = Url::from_file_path(&outside_path)
        .expect("outside file url")
        .to_string();
    assert!(key.resolve_navigation(&outside_url).is_err());

    // 2. browser_design 源码定位、样式+文本写回、陈旧内容防护、CSS 变量写回与撤销/重做
    let before = read_design_source_file(&workspace, &html_path).expect("read design source");
    assert_eq!(before, initial_html);

    let target_source_path = DesignSourcePath {
        steps: vec![
            DesignSourceStep {
                tag: "body".to_owned(),
                index: 1,
                siblings: 2,
            },
            DesignSourceStep {
                tag: "h1".to_owned(),
                index: 0,
                siblings: 1,
            },
        ],
        id: Some("hero".to_owned()),
        class_name: None,
    };
    let mut style_changes = BTreeMap::new();
    style_changes.insert("color".to_owned(), Some("#a85014".to_owned()));
    let planned = plan_element_commit(
        &before,
        &[DesignElementEdit {
            selector: "h1#hero".to_owned(),
            source: target_source_path,
            styles: style_changes,
            text: Some("Updated Folio".to_owned()),
            fallback_style: None,
            fallback_text: None,
        }],
    )
    .expect("plan element commit");
    assert!(planned.after.contains("color: #a85014"));
    assert!(planned.after.contains(">Updated Folio</h1>"));

    let written = write_design_source_file(&workspace, &html_path, &before, &planned.after)
        .expect("write updated html");
    assert!(written);

    // 陈旧期望内容防护：expected != 当前磁盘内容时必须返回 Ok(false) 且不覆盖文件
    let stale_attempt = write_design_source_file(&workspace, &html_path, &before, "corrupted")
        .expect("stale write check");
    assert!(!stale_attempt);
    assert_eq!(
        read_design_source_file(&workspace, &html_path).expect("read after stale guard"),
        planned.after
    );

    // 撤销与重做栈闭环
    let mut history = DesignWriteHistory::default();
    history.record_commit(DesignWriteEntry {
        path: html_path.clone(),
        before: before.clone(),
        after: planned.after.clone(),
        elements: planned.changes,
        variables: Vec::new(),
    });
    assert!(history.is_own_write(&html_path, &planned.after));

    let undo_plan = history
        .prepare_step(&html_path, &planned.after, false)
        .expect("prepare undo")
        .expect("undo plan");
    assert_eq!(undo_plan.target, before);
    assert!(
        write_design_source_file(&workspace, &html_path, &planned.after, &undo_plan.target)
            .expect("apply undo write")
    );
    history.apply_step(undo_plan);
    assert_eq!(
        read_design_source_file(&workspace, &html_path).expect("read after undo"),
        before
    );

    let redo_plan = history
        .prepare_step(&html_path, &before, true)
        .expect("prepare redo")
        .expect("redo plan");
    assert_eq!(redo_plan.target, planned.after);
    assert!(
        write_design_source_file(&workspace, &html_path, &before, &redo_plan.target)
            .expect("apply redo write")
    );
    history.apply_step(redo_plan);
    assert_eq!(
        read_design_source_file(&workspace, &html_path).expect("read after redo"),
        planned.after
    );

    // :root CSS 变量写回并验证外部改动触发 DesignWriteFailureReason::Changed
    let (with_var, var_change) =
        plan_variable_commit(&planned.after, "--accent", "#266161").expect("plan css var");
    assert_eq!(var_change.before, "#112233");
    assert_eq!(var_change.after, "#266161");
    assert!(
        write_design_source_file(&workspace, &html_path, &planned.after, &with_var)
            .expect("write css var")
    );
    let conflict = history.prepare_step(&html_path, &with_var, false);
    assert_eq!(conflict, Err(DesignWriteFailureReason::Changed));
}

// ── QA5：QR Code、回环 /api/v1/remote/ws2 RelayWsPump 与工作区动态重绑定 ─────

fn accept_ws_handshake(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let head = loop {
        if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
            break String::from_utf8_lossy(&buf[..pos]).into_owned();
        }
        let n = stream.read(&mut tmp).expect("read ws handshake");
        assert!(n > 0, "unexpected EOF during ws handshake");
        buf.extend_from_slice(&tmp[..n]);
    };
    let key = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("sec-websocket-key")
                .then(|| value.trim().to_owned())
        })
        .expect("missing Sec-WebSocket-Key");
    let combined = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let accept = BASE64_STANDARD.encode(digest(&SHA1_FOR_LEGACY_USE_ONLY, combined.as_bytes()));
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
Upgrade: websocket\r\n\
Connection: Upgrade\r\n\
Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream
        .write_all(response.as_bytes())
        .expect("write 101 handshake");
    stream.flush().expect("flush 101 handshake");
    head
}

fn read_ws_frame(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut head = [0u8; 2];
    if stream.read_exact(&mut head).is_err() {
        return None;
    }
    let opcode = head[0] & 0x0f;
    let masked = (head[1] & 0x80) != 0;
    let len_code = head[1] & 0x7f;
    let len = match len_code {
        0..=125 => len_code as usize,
        126 => {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).ok()?;
            u16::from_be_bytes(ext) as usize
        }
        127 => {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext).ok()?;
            u64::from_be_bytes(ext) as usize
        }
        _ => unreachable!(),
    };
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).ok()?;
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload).ok()?;
    }
    if masked {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
    }
    Some((opcode, payload))
}

fn read_ws_json(stream: &mut TcpStream) -> Value {
    loop {
        let (opcode, payload) = read_ws_frame(stream).expect("read client ws frame");
        if opcode == 0x1 {
            return serde_json::from_slice(&payload).expect("parse client ws json");
        }
        assert_ne!(opcode, 0x8, "unexpected close frame before expected json");
    }
}

fn write_ws_text(stream: &mut TcpStream, text: &str) {
    let payload = text.as_bytes();
    let mut frame = Vec::with_capacity(10 + payload.len());
    frame.push(0x81);
    let len = payload.len();
    if len <= 125 {
        frame.push(len as u8);
    } else if len <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame).expect("write server text frame");
    stream.flush().expect("flush server text frame");
}

fn recv_pump_event_timeout(
    rx: &smol::channel::Receiver<RelayPumpEvent>,
    timeout: Duration,
) -> RelayPumpEvent {
    smol::block_on(async {
        match smol::future::or(
            async { Some(rx.recv().await.expect("pump event")) },
            async {
                smol::Timer::after(timeout).await;
                None
            },
        )
        .await
        {
            Some(event) => event,
            None => panic!("timed out waiting for RelayPumpEvent after {timeout:?}"),
        }
    })
}

#[test]
fn qa5_relay_v2_qr_loopback_ws2_pump_and_workspace_rebind() {
    let _env_read = ENV_RW_LOCK.read().unwrap_or_else(PoisonError::into_inner);

    // 1. V2 配对二维码 URL（零凭据）与纯 Rust QR 矩阵编码
    let qr_url = build_pairing_qr_url(
        "https://relay.example.com",
        "0.1.0",
        "dev_e2e_qr",
        "mid_e2e_qr",
        "folio-desk-host",
    )
    .expect("build pairing qr url");
    let parsed_qr = parse_pairing_qr_url(&qr_url).expect("parse pairing qr url");
    assert_eq!(parsed_qr.sid.as_deref(), Some("dev_e2e_qr"));
    assert_eq!(parsed_qr.mid.as_deref(), Some("mid_e2e_qr"));

    let matrix = qr_code::encode_default(&qr_url).expect("encode pairing QR");
    assert!(matrix.version().is_some());
    assert!(matrix.size >= 21);
    assert_eq!(matrix.modules.len(), matrix.size * matrix.size);
    let quiet = matrix.with_quiet_zone(4);
    assert_eq!(quiet.size, matrix.size + 8);
    assert!(!matrix.to_ascii().is_empty());

    let oversized = vec![b'x'; qr_code::max_byte_capacity(EccLevel::M) + 1];
    assert!(matches!(
        qr_code::encode(&oversized, EccLevel::M),
        Err(QrError::DataTooLong { .. })
    ));

    // 2. 回环 TCP /api/v1/remote/ws2 服务端验证握手、分片/CRC32/ACK 与工作区动态重绑定
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ws2 loopback");
    let port = listener.local_addr().expect("ws2 local addr").port();

    #[derive(Clone)]
    struct MockKernelBinding {
        workspace_name: String,
        generation: u64,
    }

    let relay_kernel_slot: Arc<Mutex<Option<Arc<MockKernelBinding>>>> =
        Arc::new(Mutex::new(Some(Arc::new(MockKernelBinding {
            workspace_name: "workspace-a".to_owned(),
            generation: 1,
        }))));
    let current_generation = Arc::new(AtomicU64::new(1));

    let (ktx, krx) = smol::channel::unbounded::<Value>();
    let slot_for_rebind = Arc::clone(&relay_kernel_slot);
    let gen_for_rebind = Arc::clone(&current_generation);

    let forward_event = move |ev_gen: u64, event: Value| {
        // 模拟 Host/Relay 世代门禁：仅转发当前活动内核世代事件，丢弃旧工作区迟到帧。
        if ev_gen == gen_for_rebind.load(Ordering::Acquire) {
            let _ = ktx.send_blocking(event);
        }
    };

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept ws2 client");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("set ws2 read timeout");
        let head = accept_ws_handshake(&mut stream);
        assert!(
            head.contains(RELAY_WS2_PATH),
            "upgrade request must target {RELAY_WS2_PATH}: {head}"
        );
        assert!(
            head.lines()
                .all(|line| !line.to_ascii_lowercase().starts_with("x-device-id:")),
            "ws2 upgrade must not send X-Device-ID header"
        );

        let auth_init = read_ws_json(&mut stream);
        assert_eq!(auth_init["type"], "auth_init");
        assert_eq!(auth_init["device_sid"], "dev_e2e_ws2");
        write_ws_text(
            &mut stream,
            &json!({
                "type": "auth_ack",
                "device_sid": "dev_e2e_ws2",
                "terminal_sid": "term_e2e_1",
                "pair_status": "matched",
                "server_ts": 1_760_000_001u64
            })
            .to_string(),
        );

        // 阶段 A：分片 RPC 查询当前绑定工作区 -> 应返回 workspace-a 且带 rpc-frame-ack
        let req_a = json!({
            "id": 101,
            "method": "workspace/whoami",
            "params": { "pad": "a".repeat(900) }
        });
        let req_a_bytes = serde_json::to_vec(&req_a).expect("serialize req A");
        let req_a_frags =
            encode_ws2_fragments_with_limits(11, &req_a_bytes, 600, MAX_MESSAGE_BYTES, 64)
                .expect("fragment req A");
        assert!(req_a_frags.len() >= 2);
        for frag in &req_a_frags {
            write_ws_text(&mut stream, &frag.to_string());
        }

        let mut saw_ack_11 = false;
        let mut reassembler = Ws2Reassembler::default();
        let resp_a_bytes = loop {
            let msg = read_ws_json(&mut stream);
            match msg.get("type").and_then(Value::as_str) {
                Some("rpc-frame-ack") => {
                    assert_eq!(msg["ackMessageSeq"], 11);
                    saw_ack_11 = true;
                }
                Some("data") => {
                    let raw = serde_json::to_vec(&msg).expect("serialize wire");
                    assert!(raw.len() <= MAX_WS_FRAME_BYTES);
                    let frag = parse_ws2_fragment_json(&raw).expect("parse resp A fragment");
                    if let Some(done) = reassembler.push(frag, 1_000).expect("reassemble resp A") {
                        break done;
                    }
                }
                Some("pair_status_query") => {}
                other => panic!("unexpected ws2 frame in phase A: {other:?}"),
            }
        };
        assert!(saw_ack_11, "missing rpc-frame-ack for messageSeq=11");
        let resp_a: Value = serde_json::from_slice(&resp_a_bytes).expect("decode resp A");
        assert_eq!(resp_a["id"], 101);
        assert_eq!(resp_a["result"]["workspace"], "workspace-a");
        assert_eq!(resp_a["result"]["generation"], 1);

        // 动态工作区重绑定：切换 relay_kernel_slot -> workspace-b（generation=2），
        // 先注入一条过期 generation=1 帧（必须被丢弃），再注入 generation=2 帧。
        {
            let mut slot = slot_for_rebind
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *slot = Some(Arc::new(MockKernelBinding {
                workspace_name: "workspace-b".to_owned(),
                generation: 2,
            }));
        }
        current_generation.store(2, Ordering::Release);
        forward_event(
            1,
            json!({
                "kind": "session.delta",
                "payload": { "workspace": "workspace-a", "stale": true }
            }),
        );
        forward_event(
            2,
            json!({
                "kind": "session.delta",
                "payload": { "workspace": "workspace-b", "stale": false }
            }),
        );

        // 阶段 B：同一活跃连接再次发起 RPC -> 必须命中重绑定后的 workspace-b
        let req_b = json!({
            "id": 102,
            "method": "workspace/whoami",
            "params": {}
        });
        let req_b_bytes = serde_json::to_vec(&req_b).expect("serialize req B");
        let req_b_frags =
            encode_ws2_fragments_with_limits(12, &req_b_bytes, 4096, MAX_MESSAGE_BYTES, 64)
                .expect("fragment req B");
        for frag in &req_b_frags {
            write_ws_text(&mut stream, &frag.to_string());
        }

        let mut saw_resp_b = false;
        let mut saw_ws_b_event = false;
        let mut ev_reassembler = Ws2Reassembler::default();
        while !saw_resp_b || !saw_ws_b_event {
            let msg = read_ws_json(&mut stream);
            match msg.get("type").and_then(Value::as_str) {
                Some("rpc-frame-ack" | "pair_status_query") => {}
                Some("data") => {
                    let raw = serde_json::to_vec(&msg).expect("serialize wire B");
                    let frag = parse_ws2_fragment_json(&raw).expect("parse frag B");
                    if let Some(done) = ev_reassembler.push(frag, 2_000).expect("reassemble B") {
                        if let Ok(Ws2InboundFrame::Event {
                            profile,
                            log_epoch,
                            seq,
                            kind,
                            payload,
                            ..
                        }) = parse_ws2_inbound_json(&done)
                        {
                            assert_eq!(profile, RelayLinkSemantics::WebRemoteReplayable);
                            assert_eq!(log_epoch, "ep_e2e_rebind");
                            assert_eq!(kind, "session.delta");
                            assert!(seq >= 1);
                            assert_eq!(
                                payload["stale"],
                                json!(false),
                                "stale workspace-a event leaked across rebind: {payload}"
                            );
                            assert_eq!(payload["workspace"], "workspace-b");
                            saw_ws_b_event = true;
                        } else {
                            let resp: Value = serde_json::from_slice(&done).expect("decode resp B");
                            if resp["id"] == 102 {
                                assert_eq!(resp["result"]["workspace"], "workspace-b");
                                assert_eq!(resp["result"]["generation"], 2);
                                saw_resp_b = true;
                            }
                        }
                    }
                }
                other => panic!("unexpected ws2 frame in phase B: {other:?}"),
            }
        }
    });

    let slot_for_rpc = Arc::clone(&relay_kernel_slot);
    let rpc_handler: RelayRpcHandler = Arc::new(move |method, _params| {
        assert_eq!(method, "workspace/whoami");
        let bound = slot_for_rpc
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| "no kernel bound".to_owned())?;
        Ok(json!({
            "workspace": bound.workspace_name,
            "generation": bound.generation,
        }))
    });

    let mut config = RelayPumpConfig::new(
        format!("http://127.0.0.1:{port}"),
        "dev_e2e_ws2",
        "mid_e2e_ws2",
    );
    config.initial_token = Some(RedactedToken::new("tok_e2e_ws2_secret_123456"));
    config.log_epoch = "ep_e2e_rebind".to_owned();
    let (handle, event_rx) = RelayWsPump::start(config, rpc_handler, krx);

    assert_eq!(
        recv_pump_event_timeout(&event_rx, Duration::from_secs(5)),
        RelayPumpEvent::Connected
    );
    assert_eq!(
        recv_pump_event_timeout(&event_rx, Duration::from_secs(5)),
        RelayPumpEvent::Paired {
            device_sid: "dev_e2e_ws2".to_owned(),
            terminal_sid: Some("term_e2e_1".to_owned()),
        }
    );

    server.join().expect("join ws2 loopback server");
    handle.stop();
    assert!(!handle.is_running());
}

// ── QA6：真实 nibi-rs serve Source Server 远程工作区端到端 ───────────────────

#[test]
fn qa6_real_nibi_rs_serve_source_server_remote_workspace_e2e() {
    let _env_read = ENV_RW_LOCK.read().unwrap_or_else(PoisonError::into_inner);
    let Some(kernel_bin) = require_real_kernel_or_skip() else {
        return;
    };

    let temp = TempDirGuard::new("qa6");
    let served_ws = temp.path().join("served-workspace");
    let state_dir = temp.path().join("serve-state");
    let data_base = temp.path().join("data-base");
    let storage_dir = temp.path().join("storage");
    let settings_dir = temp.path().join("settings");
    for dir in [
        &served_ws,
        &state_dir,
        &data_base,
        &storage_dir,
        &settings_dir,
    ] {
        fs::create_dir_all(dir).expect("create isolated qa6 dir");
    }

    let token = "tok_e2e_source_server_0123456789abcdef";
    let stderr_log = temp.path().join("serve-stderr.log");
    let stderr_file = fs::File::create(&stderr_log).expect("create serve-stderr.log");
    let mut cmd = Command::new(&kernel_bin);
    cmd.args([
        "serve",
        "start",
        "--host",
        "127.0.0.1",
        "--port",
        "0",
        "--workspace",
    ])
    .arg(&served_ws)
    .arg("--state-dir")
    .arg(&state_dir)
    .args(["--token", token])
    .env("NIBI_DATA_BASE_DIR", &data_base)
    .env("NIBI_STORAGE_DIR", &storage_dir)
    .env("NIBI_SETTINGS_DIR", &settings_dir)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::from(stderr_file));

    let child = cmd.spawn().expect("spawn real nibi-rs serve start");
    let mut guard = ChildKillGuard::new(child);

    // 轮询 state.json 直到 nibi-rs serve 报告 ready 并获取 OS 分配端口
    let state_file = state_dir.join("state.json");
    let deadline = Instant::now() + Duration::from_secs(20);
    let port = loop {
        if let Some(child) = guard.child_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            let stderr_text = fs::read_to_string(&stderr_log).unwrap_or_default();
            panic!("nibi-rs serve start exited prematurely with {status}\nstderr:\n{stderr_text}");
        }
        if let Ok(text) = fs::read_to_string(&state_file)
            && let Ok(parsed) = serde_json::from_str::<Value>(&text)
            && parsed["state"].as_str() == Some("ready")
            && let Some(bound_port) = parsed["port"].as_u64()
            && bound_port > 0
            && bound_port <= u64::from(u16::MAX)
        {
            break bound_port as u16;
        }
        if Instant::now() >= deadline {
            let stderr_text = fs::read_to_string(&stderr_log).unwrap_or_default();
            panic!(
                "timed out waiting for nibi-rs serve state.json ready at {}\nstderr:\n{stderr_text}",
                state_file.display()
            );
        }
        thread::sleep(Duration::from_millis(50));
    };

    let profile = RemoteProfile {
        id: "e2e-ss-local".to_owned(),
        label: "E2E Source Server".to_owned(),
        kind: RemoteTransportKind::SourceServer,
        host: format!("http://127.0.0.1:{port}"),
        port: Some(port),
        user: None,
        remote_path: "/remote/e2e-ws".to_owned(),
        auth_ref_key: None,
        tls_enabled: false,
        last_connected_at_ms: None,
        status: RemoteConnectionStatus::Disconnected,
        last_error: None,
        last_server_version: None,
        last_min_compatible_version: None,
        lifecycle_control_supported: false,
        host_fingerprint: None,
        link_profile: DESKTOP_LINK_PROFILE.to_owned(),
        remote_session_id: None,
    };

    // 探测 /healthz、/api/server-info 与 /api/v1/source-server/manifest
    let probe_deadline = Instant::now() + Duration::from_secs(10);
    let probe = loop {
        match probe_source_server(&ReqwestTransport, &profile, Some(token)) {
            Ok(summary) => break summary,
            Err(_) if Instant::now() < probe_deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(err) => panic!("probe_source_server failed: {err}"),
        }
    };
    let expected_identity = build_remote_workspace_identity(
        RemoteTransportKind::SourceServer,
        "e2e-ss-local",
        "/remote/e2e-ws",
    )
    .expect("expected source server identity");
    assert_eq!(probe.engine, "nibi-rs");
    assert!(!probe.node_required);
    assert_eq!(probe.workspace_identity, expected_identity);

    // 连接 Source Server（POST /api/v1/rpc + WS /api/v1/remote/ws2）
    let client = KernelClient::connect_source_server(
        &profile,
        Some(token.to_owned()),
        Arc::new(ReqwestTransport),
        Arc::new(ReverseRouter::new()),
    )
    .expect("connect_source_server");
    assert_eq!(
        client.workspace_identity(),
        Some(expected_identity.as_str())
    );

    let caps = client
        .runtime_capabilities()
        .expect("runtime_capabilities over source server");
    assert_eq!(caps["worktreeCwd"], json!(true));

    // 创建远程会话并验证生命周期查询
    let remote_session_id = client
        .create_empty_session(&served_ws, &[])
        .expect("create_empty_session over source server");
    assert!(!remote_session_id.is_empty());
    let remote_lifecycle = client
        .session_lifecycle_state(&remote_session_id)
        .expect("session_lifecycle_state over source server");
    assert_eq!(remote_lifecycle.session_id, remote_session_id);

    // 在同一 served_ws 下创建一个无 workspaceIdentity 的本地持久化会话，
    // 确认远端 workspaceIdentity 作用域列表绝不与本地同路径会话混淆。
    let served_ws_str = served_ws.to_string_lossy().into_owned();
    let local_created = client
        .request(
            "session/create",
            json!({
                "workspace": { "workspacePath": served_ws_str },
                "persistence": "immediate"
            }),
        )
        .expect("create local-scoped session on serve");
    let local_session_id = local_created["session"]["sessionId"]
        .as_str()
        .expect("local sessionId")
        .to_owned();

    let remote_sessions = client
        .list_sessions(&served_ws)
        .expect("list_sessions with remote workspaceIdentity");
    assert!(
        !remote_sessions.iter().any(|s| s.id == local_session_id),
        "local session {local_session_id} must not leak into remote workspaceIdentity listing"
    );

    let local_listed = client
        .request(
            "session/list",
            json!({
                "workspace": {
                    "workspacePath": served_ws_str,
                    "workspaceKey": served_ws_str
                },
                "limit": 50
            }),
        )
        .expect("local-scoped session/list");
    let local_ids: Vec<&str> = local_listed["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["sessionId"].as_str())
        .collect();
    assert!(
        local_ids.contains(&local_session_id.as_str()),
        "local session {local_session_id} should appear in local-scoped list: {local_ids:?}"
    );
    assert_ne!(
        resolve_workspace_key(client.workspace_identity(), &served_ws_str),
        resolve_workspace_key(None, &served_ws_str)
    );

    client.shutdown_gracefully(Duration::from_secs(3));

    // 原因：在 POSIX 上 `serve start` 是当前测试的直接子进程；若主线程阻塞在 `serve stop --wait`
    // 而不先回收 `serve start`，后者优雅退出后会停留在僵尸态，`kill(pid, 0)` 仍返回存活导致
    // `serve stop --wait` 超时。先异步拉起 `serve stop --wait`，立即回收服务端再读取停服结果。
    let mut stop_child = Command::new(&kernel_bin)
        .args(["serve", "stop", "--state-dir"])
        .arg(&state_dir)
        .arg("--wait")
        .env("NIBI_DATA_BASE_DIR", &data_base)
        .env("NIBI_STORAGE_DIR", &storage_dir)
        .env("NIBI_SETTINGS_DIR", &settings_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nibi-rs serve stop");

    let exited = guard.wait_until_exit(Duration::from_secs(10));
    let Some(server_status) = exited else {
        let _ = stop_child.kill();
        let _ = stop_child.wait();
        let stderr_text = fs::read_to_string(&stderr_log).unwrap_or_default();
        panic!("nibi-rs serve start did not exit cleanly after serve stop\nstderr:\n{stderr_text}");
    };
    if !server_status.success() {
        let _ = stop_child.kill();
        let _ = stop_child.wait();
        let stderr_text = fs::read_to_string(&stderr_log).unwrap_or_default();
        panic!(
            "nibi-rs serve start exited with non-zero status after serve stop: {server_status}\nstderr:\n{stderr_text}"
        );
    }

    let stop_output = stop_child
        .wait_with_output()
        .expect("wait for nibi-rs serve stop");
    let stop_stdout = String::from_utf8_lossy(&stop_output.stdout);
    let stop_stderr = String::from_utf8_lossy(&stop_output.stderr);
    if !stop_output.status.success() {
        let serve_stderr = fs::read_to_string(&stderr_log).unwrap_or_default();
        panic!(
            "nibi-rs serve stop failed: {}\nstop stdout:\n{stop_stdout}\nstop stderr:\n{stop_stderr}\nserve stderr:\n{serve_stderr}",
            stop_output.status
        );
    }
    let stop_json: Value = serde_json::from_str(&stop_stdout).unwrap_or_else(|err| {
        panic!("nibi-rs serve stop stdout is not valid JSON ({err}): {stop_stdout}")
    });
    assert_eq!(
        stop_json["state"].as_str(),
        Some("stopped"),
        "unexpected serve stop state JSON: {stop_json}"
    );
}

// ── QA7：Bot 渠道反向回复、自动化终态投递与日志凭据脱敏 ───────────────────

struct CapturedHttpPost {
    request_line: String,
    body: Value,
}

fn read_http_post_request(stream: &mut TcpStream) -> CapturedHttpPost {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut tmp).expect("read http headers");
        assert!(n > 0, "unexpected EOF reading http headers");
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end - 4]).into_owned();
    let request_line = head.lines().next().unwrap_or_default().to_owned();
    let content_length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_length {
        let n = stream.read(&mut tmp).expect("read http body");
        assert!(n > 0, "unexpected EOF reading http body");
        buf.extend_from_slice(&tmp[..n]);
    }
    let body_slice = &buf[header_end..header_end + content_length];
    let body: Value = serde_json::from_slice(body_slice).expect("parse webhook json body");
    CapturedHttpPost { request_line, body }
}

#[test]
fn qa7_bot_channels_automation_delivery_and_log_redaction() {
    let _env_read = ENV_RW_LOCK.read().unwrap_or_else(PoisonError::into_inner);
    let temp = TempDirGuard::new("qa7");
    let config_dir = temp.path().join("config");
    let workspace = temp.path().join("ws");
    fs::create_dir_all(&config_dir).expect("create config dir");
    fs::create_dir_all(&workspace).expect("create ws dir");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock webhook listener");
    let port = listener.local_addr().expect("mock webhook addr").port();

    let captured = Arc::new(Mutex::new(Vec::<CapturedHttpPost>::new()));
    let captured_server = Arc::clone(&captured);
    let server = thread::spawn(move || {
        for idx in 1..=2 {
            let (mut stream, _) = listener.accept().expect("accept webhook post");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("set webhook timeout");
            let post = read_http_post_request(&mut stream);
            captured_server
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(post);
            let resp_body =
                json!({ "code": 0, "data": { "message_id": format!("om_e2e_{idx}") } }).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\n\
Content-Type: application/json\r\n\
Content-Length: {}\r\n\
Connection: close\r\n\r\n\
{resp_body}",
                resp_body.len()
            );
            stream
                .write_all(response.as_bytes())
                .expect("write webhook 200");
            stream.flush().expect("flush webhook 200");
        }
    });

    let signing_secret = "whsec_e2e_super_secret_9876";
    let signing_ref = build_bot_signing_secret_ref("feishu-e2e");
    let channel = BotChannelConfig {
        id: "feishu-e2e".to_owned(),
        name: "QA7 Feishu Webhook".to_owned(),
        kind: BotChannelKind::FeishuLark,
        enabled: true,
        region: FeishuRegion::Feishu,
        app_id: None,
        default_chat_id: Some("oc_qa7_group".to_owned()),
        webhook_url: Some(format!("http://127.0.0.1:{port}/feishu-hook")),
        auth_header_name: None,
        credential_ref: None,
        signing_secret_ref: Some(signing_ref.clone()),
        secret_hint: Some(mask_secret(signing_secret)),
        allow_group_threads: true,
        allow_loopback_http: true,
        updated_at_ms: 1_760_000_000_000,
    };
    save_bot_channels(&config_dir, &[channel]).expect("save bot channels");

    let expected_ref = signing_ref;
    let resolver: BotCredentialResolver =
        Arc::new(move |key: &str| (key == expected_ref).then(|| signing_secret.to_owned()));

    // 1. BotReverseBridge + ReverseRouter 派发 bot/channel/reply
    let bridge = Arc::new(BotReverseBridge::new(
        config_dir.clone(),
        Arc::new(ReqwestTransport),
        Arc::clone(&resolver),
        Arc::new(TopicResourceStore::default()),
    ));
    bridge
        .register_reply_target(
            "task-qa7-1",
            Some("input-qa7-1"),
            BotDeliveryTarget {
                provider: "feishu".to_owned(),
                bot_id: "feishu-e2e".to_owned(),
                provider_user_id: "oc_qa7_group".to_owned(),
                chat_type: "group".to_owned(),
                thread_id: Some("omt_qa7_thread".to_owned()),
                root_message_id: None,
            },
        )
        .expect("register reply target");

    let router = ReverseRouter::new().with_bot_bridge(Arc::clone(&bridge));
    let reply_slot: Arc<Mutex<Option<ReverseResponse>>> = Arc::new(Mutex::new(None));
    let reply_capture = Arc::clone(&reply_slot);
    router.dispatch(
        json!(701),
        METHOD_CHANNEL_REPLY,
        &json!({
            "taskId": "task-qa7-1",
            "inputId": "input-qa7-1",
            "toolCallId": "tc-qa7-1",
            "parts": [
                { "type": "text", "text": "QA7 reverse reply delivered cleanly" }
            ]
        }),
        Arc::new(move |response| {
            *reply_capture.lock().unwrap_or_else(PoisonError::into_inner) = Some(response);
        }),
    );
    let reverse_resp = reply_slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .expect("reverse router response");
    let reverse_result = reverse_resp.result.expect("bot/channel/reply succeeded");
    assert_eq!(reverse_result["delivered"], json!(true));
    assert_eq!(reverse_result["channelId"], json!("feishu-e2e"));
    assert_eq!(reverse_result["providerMessageId"], json!("om_e2e_1"));

    // 2. AutomationScheduler 终态回调触发 botDeliveryTarget 卡片投递
    let db_path = config_dir.join("tasks-index.sqlite");
    let automation_service =
        Arc::new(AutomationService::open(&db_path).expect("open automation service"));
    let record = automation_service
        .create(AutomationCreateParams {
            title: "Nightly QA7 Check".to_owned(),
            cron_expr: "0 9 * * *".to_owned(),
            prompt: "Verify nightly build health".to_owned(),
            workspace_path: workspace.to_string_lossy().into_owned(),
            bot_delivery_target: Some(json!({
                "provider": "feishu",
                "botId": "feishu-e2e",
                "providerUserId": "oc_qa7_group",
                "chatType": "group"
            })),
            ..Default::default()
        })
        .expect("create automation with botDeliveryTarget");

    let scheduler = AutomationScheduler::start_with_bot_delivery_and_bridge(
        Arc::clone(&automation_service),
        Arc::new(ReqwestTransport),
        config_dir.clone(),
        resolver,
        Some(bridge),
    );
    scheduler.notify_terminal_outcome(
        &record.automation_id,
        &record.workspace_key,
        "Nightly QA7 Check",
        "All acceptance gates passed",
        true,
        "run-qa7-1",
    );
    scheduler.dispose();

    server.join().expect("join mock webhook server");

    let posts = captured.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(posts.len(), 2, "expected 2 delivered webhook payloads");
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    for post in posts.iter() {
        assert!(post.request_line.starts_with("POST /feishu-hook "));
        let ts = post.body["timestamp"].as_str().expect("feishu timestamp");
        let sig = post.body["sign"].as_str().expect("feishu sign");
        verify_feishu_bot_timestamp_signature(signing_secret, ts, sig, now_secs)
            .expect("verify delivered feishu HMAC signature");
    }
    assert!(
        posts[0]
            .body
            .to_string()
            .contains("QA7 reverse reply delivered cleanly"),
        "reverse reply payload mismatch: {}",
        posts[0].body
    );
    let second_body = posts[1].body.to_string();
    assert!(
        second_body.contains("Nightly QA7 Check")
            && second_body.contains("All acceptance gates passed"),
        "automation terminal delivery payload mismatch: {second_body}"
    );
    drop(posts);

    // 3. logging 敏感凭据（Bearer / API Key / Webhook Secret / URL 凭据）内存与落盘脱敏
    let bearer_secret = "tok_live_bearer_secret_xyz987";
    let api_key_secret = "sk-ant-api03-verysecretapikey123456";
    let webhook_secret = "whsec_e2e_super_secret_9876";
    let url_pass_secret = "db_pass_secret_456";
    let sensitive_line = format!(
        "Authorization: Bearer {bearer_secret} api_key={api_key_secret} webhook_secret=\"{webhook_secret}\" https://bot:{url_pass_secret}@hooks.example.com/hook?token={bearer_secret}"
    );

    let redacted = redact_log_text(&sensitive_line);
    for secret in [
        bearer_secret,
        api_key_secret,
        webhook_secret,
        url_pass_secret,
    ] {
        assert!(
            !redacted.contains(secret),
            "secret leaked in redact_log_text output: {redacted}"
        );
    }
    assert!(redacted.contains(REDACTED));

    let logger = Logger::new(&config_dir);
    logger.warn("qa7-e2e", &sensitive_line);
    let log_files: Vec<PathBuf> = fs::read_dir(logger.log_dir())
        .expect("read log dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("log"))
        .collect();
    assert!(!log_files.is_empty(), "logger must write a dated .log file");
    let combined_logs: String = log_files
        .iter()
        .map(|path| fs::read_to_string(path).expect("read log file"))
        .collect();
    for secret in [
        bearer_secret,
        api_key_secret,
        webhook_secret,
        url_pass_secret,
    ] {
        assert!(
            !combined_logs.contains(secret),
            "secret leaked into on-disk log file: {combined_logs}"
        );
    }
    assert!(combined_logs.contains(REDACTED));
}

// ── QA8：纯 Rust 内置 Host MCP 桥（nibi-rs __internal-host-mcp）零 Node CUA 往返 ──

#[test]
fn qa8_pure_rust_host_mcp_bridge_cua_roundtrip_without_node() {
    let _env_read = ENV_RW_LOCK.read().unwrap_or_else(PoisonError::into_inner);

    let authority = "0123456789abcdef0123456789abcdef";
    let broker_config = NativeCuaBrokerConfig::new(authority)
        .with_permission_status(granted_permission_status())
        .with_allow_live_os_input(false);
    let mut broker =
        NativeCuaBrokerServer::start_loopback(broker_config).expect("start loopback CUA broker");
    let broker_socket = broker.addr().to_string();

    let Some(kernel_bin) = require_real_kernel_or_skip() else {
        broker.shutdown();
        return;
    };

    let mut child = Command::new(&kernel_bin)
        .arg("__internal-host-mcp")
        .env("NIBI_CUA_NATIVE_RUST_BROKER", "1")
        .env("NIBI_CUA_PERMISSION_BROKER_SOCKET", &broker_socket)
        .env("NIBI_CUA_PLUGIN_AUTHORITY", authority)
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nibi-rs __internal-host-mcp");

    let mut child_stdin = child.stdin.take().expect("mcp child stdin");
    let child_stdout = child.stdout.take().expect("mcp child stdout");
    let child_stderr = child.stderr.take().expect("mcp child stderr");
    let mut guard = ChildKillGuard::new(child);

    let (line_tx, line_rx) = mpsc::channel::<Result<String, String>>();
    let stdout_thread = thread::spawn(move || {
        let mut reader = BufReader::new(child_stdout);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && line_tx.send(Ok(trimmed.to_owned())).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = line_tx.send(Err(err.to_string()));
                    break;
                }
            }
        }
    });

    let stderr_thread = thread::spawn(move || {
        let mut err_buf = String::new();
        let mut reader = BufReader::new(child_stderr);
        let _ = reader.read_to_string(&mut err_buf);
        err_buf
    });

    let send_msg = |stdin: &mut std::process::ChildStdin, msg: &Value| {
        let mut raw = serde_json::to_string(msg).expect("serialize mcp message");
        raw.push('\n');
        stdin
            .write_all(raw.as_bytes())
            .expect("write mcp stdin line");
        stdin.flush().expect("flush mcp stdin");
    };

    let recv_json = |expected_id: u64| -> Value {
        let line = line_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|err| {
                panic!("timed out waiting for MCP response id={expected_id}: {err}")
            })
            .unwrap_or_else(|err| panic!("failed reading MCP stdout for id={expected_id}: {err}"));
        let parsed: Value = serde_json::from_str(&line)
            .unwrap_or_else(|err| panic!("invalid JSON from MCP bridge ({err}): {line}"));
        assert_eq!(
            parsed["id"],
            json!(expected_id),
            "unexpected MCP response id: {parsed}"
        );
        assert!(
            parsed.get("error").is_none_or(Value::is_null),
            "MCP JSON-RPC error for id={expected_id}: {parsed}"
        );
        parsed
    };

    // 1. initialize
    send_msg(
        &mut child_stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "gpui-e2e", "version": "4.3.0" }
            }
        }),
    );
    let init_resp = recv_json(1);
    assert!(
        init_resp["result"]["capabilities"]["tools"].is_object(),
        "initialize response missing capabilities.tools object: {init_resp}"
    );

    // 2. notifications/initialized（通知无响应）
    send_msg(
        &mut child_stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    );

    // 3. tools/list
    send_msg(
        &mut child_stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
    );
    let list_resp = recv_json(2);
    let tool_names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .expect("tools/list result.tools array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected_tool in [
        "cua_get_permission_status",
        "cua_screenshot",
        "cua_mouse_move",
    ] {
        assert!(
            tool_names.contains(&expected_tool),
            "tools/list missing {expected_tool}: {tool_names:?}"
        );
    }

    // 4. tools/call cua_get_permission_status
    send_msg(
        &mut child_stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "cua_get_permission_status",
                "arguments": {}
            }
        }),
    );
    let perm_resp = recv_json(3);
    assert_ne!(
        perm_resp["result"]["isError"].as_bool(),
        Some(true),
        "cua_get_permission_status returned error: {perm_resp}"
    );
    let perm_text = perm_resp["result"]["content"]
        .as_array()
        .expect("permission content array")
        .iter()
        .find_map(|item| {
            if item["type"].as_str() == Some("text") {
                item["text"].as_str()
            } else {
                None
            }
        })
        .expect("permission text content");
    assert!(
        perm_text.to_ascii_lowercase().contains("granted"),
        "expected granted permission status in MCP text: {perm_text}"
    );

    // 5. tools/call cua_screenshot -> PNG base64 魔数校验
    send_msg(
        &mut child_stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "cua_screenshot",
                "arguments": {}
            }
        }),
    );
    let shot_resp = recv_json(4);
    assert_ne!(
        shot_resp["result"]["isError"].as_bool(),
        Some(true),
        "cua_screenshot returned error: {shot_resp}"
    );
    let image_item = shot_resp["result"]["content"]
        .as_array()
        .expect("screenshot content array")
        .iter()
        .find(|item| item["type"].as_str() == Some("image"))
        .unwrap_or_else(|| panic!("cua_screenshot missing image content block: {shot_resp}"));
    assert_eq!(image_item["mimeType"].as_str(), Some("image/png"));
    let encoded_png = image_item["data"]
        .as_str()
        .expect("cua_screenshot image base64 data");
    let png_bytes = BASE64_STANDARD
        .decode(encoded_png)
        .expect("decode cua_screenshot base64 PNG");
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    assert!(
        png_bytes.starts_with(PNG_MAGIC),
        "decoded cua_screenshot bytes do not start with PNG magic header (len={})",
        png_bytes.len()
    );

    // 6. tools/call cua_mouse_move -> dry-run 成功回执
    send_msg(
        &mut child_stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "cua_mouse_move",
                "arguments": { "x": 120, "y": 80 }
            }
        }),
    );
    let move_resp = recv_json(5);
    assert_ne!(
        move_resp["result"]["isError"].as_bool(),
        Some(true),
        "cua_mouse_move returned error: {move_resp}"
    );
    let move_text = move_resp["result"]["content"]
        .as_array()
        .expect("mouse_move content array")
        .iter()
        .find_map(|item| {
            if item["type"].as_str() == Some("text") {
                item["text"].as_str()
            } else {
                None
            }
        })
        .expect("mouse_move text content");
    assert!(
        move_text.contains("dryRun") || move_text.contains("mouseMove"),
        "unexpected cua_mouse_move dry-run receipt: {move_text}"
    );

    // 7. 关闭 stdin，等待进程干净退出并停机回环 broker
    drop(child_stdin);
    let exit_status = guard.wait_until_exit(Duration::from_secs(5));
    let _ = stdout_thread.join();
    let captured_stderr = stderr_thread.join().unwrap_or_default();
    let Some(status) = exit_status else {
        panic!(
            "nibi-rs __internal-host-mcp did not exit within 5s after EOF\nstderr:\n{captured_stderr}"
        );
    };
    assert!(
        status.success(),
        "nibi-rs __internal-host-mcp exited with non-zero status: {status}\nstderr:\n{captured_stderr}"
    );
    broker.shutdown();
}
