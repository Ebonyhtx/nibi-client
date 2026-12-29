//! 内置浏览器 WebView2 宿主（W2-08）。
//!
//! Windows 使用 wry + WebView2 子 HWND；macOS/Linux 暂不启用原生子 WebView（返回明确
//! `unsupported`，由 UI 给出提示，不静默伪装可用）。宿主只负责页面生命周期、桥接与导出，
//! 标签/权限/设计模式等产品状态由 GPUI App 持有，页面状态权威在页面自身。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use crate::browser::{
    BROWSER_ELEMENT_CAPTURE_MAX_BYTES, BROWSER_PAGE_EXPORT_MAX_BYTES, canonical_browser_location,
    decode_cdp_base64_payload, normalize_element_capture_clip, origin_from_url,
};
use crate::browser::{SitePermissionStore, is_silent_allow_permission, normalize_browser_url};
use crate::browser_data::BrowserDataClearMode;
#[cfg(windows)]
use crate::browser_data::{
    ChromeCookieDetails, ChromeCookieTarget, discover_chrome_local_storage_origins,
    import_chrome_cookies, resolve_cookie_database_path,
};
use crate::browser_data::{
    ChromeCookieImportOutcome, ChromeLocalStorageStats, ChromePlatform, finish_chrome_import,
};
use crate::browser_design::DesignRuntimeEvent;
#[cfg(windows)]
use crate::browser_design::{
    BROWSER_LOCAL_PREVIEW_SCHEME, BrowserBridgeMessage, design_runtime_init_script,
    parse_browser_bridge_message,
};
use crate::browser_preview::LocalPreviewKey;
#[cfg(windows)]
use wry::WebViewExtWindows;

/// 宿主矩形：物理像素，相对父窗口客户区左上角（与 wry Windows `set_bounds` 一致）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BrowserHostRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl BrowserHostRect {
    pub fn from_logical(x: f32, y: f32, width: f32, height: f32, scale_factor: f64) -> Self {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        Self {
            x: (x.max(0.0) as f64) * scale,
            y: (y.max(0.0) as f64) * scale,
            width: (width.max(0.0) as f64) * scale,
            height: (height.max(0.0) as f64) * scale,
        }
    }
}

#[derive(Debug, Clone)]
pub enum BrowserHostEvent {
    NavigationStarted {
        tab_id: String,
        url: String,
    },
    NavigationCompleted {
        tab_id: String,
        url: String,
        success: bool,
        error_code: Option<i64>,
        cert_error: bool,
        error_message: Option<String>,
    },
    TitleChanged {
        tab_id: String,
        title: String,
    },
    DesignEvents {
        tab_id: String,
        events: Vec<DesignRuntimeEvent>,
    },
    DesignUndoShortcut {
        tab_id: String,
        redo: bool,
    },
    PermissionRequested {
        tab_id: String,
        origin: String,
        permission: String,
        media_types: Vec<String>,
    },
    GuestFailed {
        tab_id: String,
        reason: String,
    },
    NewWindowRequested {
        tab_id: String,
        url: String,
    },
    DownloadStarted {
        tab_id: String,
        url: String,
        path: PathBuf,
    },
    DownloadCompleted {
        tab_id: String,
        url: String,
        path: Option<PathBuf>,
        success: bool,
    },
    DownloadBlocked {
        tab_id: String,
        url: String,
        path: PathBuf,
    },
    ScriptResult {
        request_id: String,
        tab_id: String,
        result: String,
    },
    ExportFinished {
        request_id: String,
        tab_id: String,
        ok: bool,
        error: Option<String>,
        path: Option<PathBuf>,
        byte_len: usize,
    },
    DataCleared {
        mode: BrowserDataClearMode,
        ok: bool,
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Default)]
struct HostControl {
    events: Vec<BrowserHostEvent>,
    site_permissions: BTreeMap<String, BTreeMap<String, bool>>,
    session_allow: BTreeSet<String>,
    current_urls: BTreeMap<String, String>,
    pending_prompts: BTreeSet<String>,
}

/// 跨线程共享的宿主事件队列与权限决策快照。wry 权限处理器要求 Send + Sync，
/// 因此这里用 Arc<Mutex<..>>；GPUI 主线程定时 drain 事件并更新 App 状态。
#[derive(Clone)]
pub struct BrowserHostShared {
    inner: Arc<Mutex<HostControl>>,
}

impl Default for BrowserHostShared {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserHostShared {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HostControl::default())),
        }
    }

    pub fn sync_permissions(&self, store: &SitePermissionStore) {
        let mut control = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        control.site_permissions.clear();
        for (origin, permissions) in &store.record {
            let entry = control.site_permissions.entry(origin.clone()).or_default();
            for (permission, value) in permissions {
                entry.insert(permission.clone(), value.as_str() == "allow");
            }
        }
        control.session_allow.clear();
        for (origin, permissions) in &store.session_allow {
            for permission in permissions {
                control
                    .session_allow
                    .insert(format!("{origin}|{permission}"));
            }
        }
    }

    pub fn push(&self, event: BrowserHostEvent) {
        let mut control = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        control.events.push(event);
    }

    pub fn drain_events(&self) -> Vec<BrowserHostEvent> {
        let mut control = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut control.events)
    }

    #[cfg(windows)]
    fn set_current_url(&self, tab_id: &str, url: String) {
        let mut control = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        control.current_urls.insert(tab_id.to_owned(), url);
    }

    pub fn current_url(&self, tab_id: &str) -> Option<String> {
        let control = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        control.current_urls.get(tab_id).cloned()
    }

    fn forget_tab(&self, tab_id: &str) {
        let mut control = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        control.current_urls.remove(tab_id);
    }

    fn clear_pending_prompt(&self, origin: &str, permission: &str) {
        let mut control = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        control
            .pending_prompts
            .remove(&format!("{origin}|{permission}"));
    }

    /// 依据当前权限快照处理一次 WebView2 权限请求；返回 true = 立即允许，false = 拒绝/待询问。
    pub fn decide_permission(
        &self,
        tab_id: &str,
        origin: &str,
        permission: &str,
        media_types: &[String],
    ) -> bool {
        if is_silent_allow_permission(permission) {
            return true;
        }
        let mut control = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(value) = control
            .site_permissions
            .get(origin)
            .and_then(|permissions| permissions.get(permission))
        {
            return *value;
        }
        if control
            .session_allow
            .contains(&format!("{origin}|{permission}"))
        {
            return true;
        }
        if crate::browser::is_prompt_permission(permission) {
            let key = format!("{origin}|{permission}");
            if control.pending_prompts.insert(key) {
                control.events.push(BrowserHostEvent::PermissionRequested {
                    tab_id: tab_id.to_owned(),
                    origin: origin.to_owned(),
                    permission: permission.to_owned(),
                    media_types: media_types.to_vec(),
                });
            }
        }
        false
    }

    pub fn mark_prompt_resolved(&self, origin: &str, permission: &str) {
        self.clear_pending_prompt(origin, permission);
    }
}

#[cfg(windows)]
fn permission_kind_key(kind: wry::PermissionKind) -> Option<(&'static str, Vec<String>)> {
    use wry::PermissionKind;
    match kind {
        PermissionKind::Microphone => Some(("media", vec!["audio".to_owned()])),
        PermissionKind::Camera => Some(("media", vec!["video".to_owned()])),
        PermissionKind::DisplayCapture => Some(("media", vec!["video".to_owned()])),
        PermissionKind::Geolocation => Some(("geolocation", Vec::new())),
        PermissionKind::Notifications => Some(("notifications", Vec::new())),
        PermissionKind::ClipboardRead => Some(("clipboard-read", Vec::new())),
        PermissionKind::Midi => Some(("midi", Vec::new())),
        PermissionKind::WindowManagement => Some(("window-management", Vec::new())),
        PermissionKind::FileSystemAccess => Some(("fileSystem", Vec::new())),
        PermissionKind::PointerLock => Some(("pointerLock", Vec::new())),
        PermissionKind::MediaKeySystemAccess => Some(("mediaKeySystem", Vec::new())),
        // 旧策略未列入的权限一律 fail-closed（Sensors/LocalFonts/AutomaticDownloads/Autoplay/Other）。
        _ => None,
    }
}

/// wry 在 Windows 上把自定义协议映射为 `http://nibi-html.<host>/...` 拦截；build 时的初始 URL
/// 由 wry 自动转换，后续导航必须由宿主转换（NavigationStarted/Completed 再经
/// `canonical_browser_location` 还原）。
#[cfg(windows)]
fn host_navigation_target(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url) else {
        return url.to_owned();
    };
    if parsed.scheme() != crate::browser_design::BROWSER_LOCAL_PREVIEW_SCHEME {
        return url.to_owned();
    }
    let Some(host) = parsed.host_str() else {
        return url.to_owned();
    };
    let mut mapped = format!(
        "http://{}.{host}{}",
        crate::browser_design::BROWSER_LOCAL_PREVIEW_SCHEME,
        parsed.path()
    );
    if let Some(query) = parsed.query() {
        mapped.push('?');
        mapped.push_str(query);
    }
    if let Some(fragment) = parsed.fragment() {
        mapped.push('#');
        mapped.push_str(fragment);
    }
    mapped
}

/// 宿主允许的页面导航：http/https、about:blank，以及签名本地预览（含 wry 映射形态）。
#[cfg(any(windows, test))]
fn is_host_navigable_url(raw_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return false;
    };
    match parsed.scheme() {
        "http" | "https" => true,
        "about" => raw_url == "about:blank",
        "nibi-html" => {
            if parsed.port().is_some()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return false;
            }
            let host_ok = parsed
                .host_str()
                .is_some_and(crate::browser_design::is_signed_preview_host);
            let parts: Vec<&str> = parsed.path().trim_start_matches('/').split('/').collect();
            host_ok && parts.len() >= 2 && !parts[0].is_empty()
        }
        _ => false,
    }
}

/// 解析用户/外部输入的导航地址：归一化、拦截不受支持协议、把本地 HTML 换成签名预览 URL。
pub fn resolve_browser_navigation_url(
    input: &str,
    preview_key: &LocalPreviewKey,
) -> Result<String, String> {
    let normalized = normalize_browser_url(input)
        .ok_or_else(|| "仅支持 http/https/about:blank 与本机 HTML 地址".to_owned())?;
    let parsed = url::Url::parse(&normalized).map_err(|_| "无效的 URL".to_owned())?;
    match parsed.scheme() {
        "http" | "https" => Ok(normalized),
        "about" => {
            if normalized == "about:blank" {
                Ok(normalized)
            } else {
                Err("仅支持 about:blank".to_owned())
            }
        }
        "file" => preview_key.resolve_navigation(&normalized),
        "nibi-html" => {
            if crate::browser_design::browser_local_preview_source_url(&normalized).is_some() {
                Ok(normalized)
            } else {
                Err("无效的本地预览地址".to_owned())
            }
        }
        _ => Err("该协议不允许在内置浏览器中打开".to_owned()),
    }
}

#[cfg(windows)]
fn write_export_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建导出目录失败：{error}"))?;
    }
    std::fs::write(path, bytes).map_err(|error| format!("写入导出文件失败：{error}"))
}

#[derive(Debug, Clone)]
pub struct BrowserTabNavigation {
    pub url: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

pub struct BrowserHost {
    #[cfg_attr(not(windows), allow(dead_code))]
    profile_dir: PathBuf,
    preview_key: LocalPreviewKey,
    shared: BrowserHostShared,
    allow_insecure_certificates: bool,
    #[cfg(windows)]
    tabs: BTreeMap<String, WindowsTab>,
    #[cfg(windows)]
    parent_hwnd: Option<isize>,
}

#[cfg(windows)]
struct WindowsTab {
    webview: wry::WebView,
    bounds: BrowserHostRect,
    visible: bool,
}

impl BrowserHost {
    pub fn new(
        profile_dir: PathBuf,
        preview_key: LocalPreviewKey,
        shared: BrowserHostShared,
        allow_insecure_certificates: bool,
    ) -> Self {
        Self {
            profile_dir,
            preview_key,
            shared,
            allow_insecure_certificates,
            #[cfg(windows)]
            tabs: BTreeMap::new(),
            #[cfg(windows)]
            parent_hwnd: None,
        }
    }

    pub fn shared(&self) -> BrowserHostShared {
        self.shared.clone()
    }

    pub fn preview_key(&self) -> LocalPreviewKey {
        self.preview_key.clone()
    }

    pub fn is_supported(&self) -> bool {
        cfg!(windows)
    }

    pub fn prepare_navigation(&self, input: &str) -> Result<String, String> {
        resolve_browser_navigation_url(input, &self.preview_key)
    }

    pub fn set_allow_insecure_certificates(&mut self, allow: bool) {
        self.allow_insecure_certificates = allow;
        #[cfg(windows)]
        {
            for tab in self.tabs.values() {
                let _ = call_cdp(
                    &tab.webview,
                    "Security.setIgnoreCertificateErrors",
                    if allow {
                        r#"{"ignore":true}"#
                    } else {
                        r#"{"ignore":false}"#
                    },
                    |_| {},
                );
            }
        }
    }

    /// 创建标签对应的 WebView 并导航到 `input`。标签可先存在于 UI，首次导航时才创建 WebView。
    #[cfg(windows)]
    pub fn create_tab(
        &mut self,
        parent_hwnd: isize,
        tab_id: &str,
        input: &str,
        bounds: BrowserHostRect,
        visible: bool,
    ) -> Result<String, String> {
        if self.tabs.contains_key(tab_id) {
            return self.navigate(tab_id, input);
        }
        let prepared = self.prepare_navigation(input)?;
        self.parent_hwnd = Some(parent_hwnd);
        let profile_dir = self.profile_dir.clone();
        let _ = std::fs::create_dir_all(&profile_dir);
        let parent = ParentWindow { hwnd: parent_hwnd };
        let mut context = wry::WebContext::new(Some(profile_dir));

        let shared_ipc = self.shared.clone();
        let tab_ipc = tab_id.to_owned();
        let shared_nav = self.shared.clone();
        let tab_nav = tab_id.to_owned();
        let shared_title = self.shared.clone();
        let tab_title = tab_id.to_owned();
        let shared_new_window = self.shared.clone();
        let tab_new_window = tab_id.to_owned();
        let shared_perm = self.shared.clone();
        let tab_perm = tab_id.to_owned();
        let shared_download_start = self.shared.clone();
        let tab_download_start = tab_id.to_owned();
        let shared_download_done = self.shared.clone();
        let tab_download_done = tab_id.to_owned();
        let preview_key = self.preview_key.clone();
        let initial_script = design_runtime_init_script();

        let builder = wry::WebViewBuilder::new_with_web_context(&mut context)
            .with_bounds(host_rect(bounds))
            .with_url("about:blank")
            .with_initialization_script(initial_script)
            .with_devtools(true)
            .with_clipboard(true)
            .with_ipc_handler(move |request: wry::http::Request<String>| {
                let source_url = request.uri().to_string();
                let body = request.body();
                for message in parse_browser_bridge_message(&source_url, body) {
                    match message {
                        BrowserBridgeMessage::DesignEvents(events) => {
                            shared_ipc.push(BrowserHostEvent::DesignEvents {
                                tab_id: tab_ipc.clone(),
                                events,
                            });
                        }
                        BrowserBridgeMessage::DesignUndoShortcut { redo } => {
                            shared_ipc.push(BrowserHostEvent::DesignUndoShortcut {
                                tab_id: tab_ipc.clone(),
                                redo,
                            });
                        }
                    }
                }
            })
            .with_navigation_handler(move |url| {
                if !is_host_navigable_url(&url) {
                    return false;
                }
                let canonical = canonical_browser_location(&url);
                shared_nav.set_current_url(&tab_nav, canonical.clone());
                shared_nav.push(BrowserHostEvent::NavigationStarted {
                    tab_id: tab_nav.clone(),
                    url: canonical,
                });
                true
            })
            .with_new_window_req_handler(move |url, _features| {
                let Ok(parsed) = url::Url::parse(&url) else {
                    return wry::NewWindowResponse::Deny;
                };
                if matches!(parsed.scheme(), "http" | "https") {
                    shared_new_window.push(BrowserHostEvent::NewWindowRequested {
                        tab_id: tab_new_window.clone(),
                        url,
                    });
                }
                wry::NewWindowResponse::Deny
            })
            .with_document_title_changed_handler(move |title| {
                shared_title.push(BrowserHostEvent::TitleChanged {
                    tab_id: tab_title.clone(),
                    title,
                });
            })
            .with_permission_handler(move |kind: wry::PermissionKind| {
                let Some((permission, media_types)) = permission_kind_key(kind) else {
                    return wry::PermissionResponse::Deny;
                };
                let current_url = shared_perm.current_url(&tab_perm).unwrap_or_default();
                let origin = origin_from_url(&current_url);
                let allow =
                    shared_perm.decide_permission(&tab_perm, &origin, permission, &media_types);
                if allow {
                    wry::PermissionResponse::Allow
                } else {
                    wry::PermissionResponse::Deny
                }
            })
            .with_custom_protocol(
                BROWSER_LOCAL_PREVIEW_SCHEME.to_owned(),
                move |_id, request| {
                    let response = preview_key.respond(
                        request.uri().to_string().as_str(),
                        request.method().as_str(),
                    );
                    let mut builder = wry::http::Response::builder().status(response.status);
                    for (name, value) in response.headers() {
                        builder = builder.header(name, value);
                    }
                    builder
                        .body(std::borrow::Cow::Owned(response.body))
                        .unwrap_or_else(|_| {
                            wry::http::Response::builder()
                                .status(500)
                                .body(std::borrow::Cow::Borrowed(&b""[..]))
                                .expect("static response")
                        })
                },
            )
            .with_download_started_handler(move |url, path| {
                if crate::browser::is_executable_file_name(path) {
                    shared_download_start.push(BrowserHostEvent::DownloadBlocked {
                        tab_id: tab_download_start.clone(),
                        url,
                        path: path.clone(),
                    });
                    return false;
                }
                shared_download_start.push(BrowserHostEvent::DownloadStarted {
                    tab_id: tab_download_start.clone(),
                    url,
                    path: path.clone(),
                });
                true
            })
            .with_download_completed_handler(move |url, path, success| {
                shared_download_done.push(BrowserHostEvent::DownloadCompleted {
                    tab_id: tab_download_done.clone(),
                    url,
                    path,
                    success,
                });
            });

        let webview = builder
            .build_as_child(&parent)
            .map_err(|error| format!("创建 WebView2 失败：{error}"))?;
        attach_webview_events(&webview, tab_id, &self.shared)?;
        let _ = webview.set_visible(visible);
        let tab = WindowsTab {
            webview,
            bounds,
            visible,
        };
        self.tabs.insert(tab_id.to_owned(), tab);
        let allow_certs = self.allow_insecure_certificates;
        let target_url = prepared.clone();
        let target_webview = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "浏览器标签尚未初始化".to_owned())?
            .webview
            .webview();
        let target_url_for_cb = target_url.clone();
        let apply = call_cdp(
            &self.tabs.get(tab_id).expect("tab inserted").webview,
            "Security.setIgnoreCertificateErrors",
            if allow_certs {
                r#"{"ignore":true}"#
            } else {
                r#"{"ignore":false}"#
            },
            move |_result| {
                // 证书忽略设置在导航前生效；CDP 完成后再导航目标地址。
                use windows::core::HSTRING;
                let target = host_navigation_target(&target_url_for_cb);
                let _ = unsafe { target_webview.Navigate(&HSTRING::from(target)) };
            },
        );
        if apply.is_err()
            && let Some(tab) = self.tabs.get(tab_id)
        {
            tab.webview
                .load_url(&host_navigation_target(&target_url))
                .map_err(|error| format!("导航失败：{error}"))?;
        }
        Ok(prepared)
    }

    #[cfg(not(windows))]
    pub fn create_tab(
        &mut self,
        _parent_hwnd: isize,
        _tab_id: &str,
        _input: &str,
        _bounds: BrowserHostRect,
        _visible: bool,
    ) -> Result<String, String> {
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    pub fn set_parent_hwnd(&mut self, hwnd: isize) {
        #[cfg(windows)]
        {
            self.parent_hwnd = Some(hwnd);
        }
        #[cfg(not(windows))]
        {
            let _ = hwnd;
        }
    }

    #[cfg(windows)]
    pub fn navigate(&mut self, tab_id: &str, input: &str) -> Result<String, String> {
        let prepared = self.prepare_navigation(input)?;
        let tab = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "浏览器标签尚未初始化".to_owned())?;
        tab.webview
            .load_url(&host_navigation_target(&prepared))
            .map_err(|error| format!("导航失败：{error}"))?;
        Ok(prepared)
    }

    #[cfg(windows)]
    pub fn load_prepared_url(&mut self, tab_id: &str, prepared: &str) -> Result<(), String> {
        let tab = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "浏览器标签尚未初始化".to_owned())?;
        tab.webview
            .load_url(&host_navigation_target(prepared))
            .map_err(|error| format!("导航失败：{error}"))
    }

    #[cfg(not(windows))]
    pub fn navigate(&mut self, _tab_id: &str, input: &str) -> Result<String, String> {
        let _ = self.prepare_navigation(input)?;
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    #[cfg(windows)]
    pub fn go_back(&self, tab_id: &str) -> Result<(), String> {
        let tab = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "标签不存在".to_owned())?;
        tab.webview
            .go_back()
            .map_err(|error| format!("后退失败：{error}"))
    }

    #[cfg(not(windows))]
    pub fn go_back(&self, _tab_id: &str) -> Result<(), String> {
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    #[cfg(windows)]
    pub fn go_forward(&self, tab_id: &str) -> Result<(), String> {
        let tab = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "标签不存在".to_owned())?;
        tab.webview
            .go_forward()
            .map_err(|error| format!("前进失败：{error}"))
    }

    #[cfg(not(windows))]
    pub fn go_forward(&self, _tab_id: &str) -> Result<(), String> {
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    #[cfg(windows)]
    pub fn reload(&self, tab_id: &str) -> Result<(), String> {
        let tab = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "标签不存在".to_owned())?;
        tab.webview
            .reload()
            .map_err(|error| format!("刷新失败：{error}"))
    }

    #[cfg(not(windows))]
    pub fn reload(&self, _tab_id: &str) -> Result<(), String> {
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    #[cfg(windows)]
    pub fn stop(&self, tab_id: &str) -> Result<(), String> {
        let tab = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "标签不存在".to_owned())?;
        tab.webview
            .evaluate_script("window.stop()")
            .map_err(|error| format!("停止加载失败：{error}"))
    }

    #[cfg(not(windows))]
    pub fn stop(&self, _tab_id: &str) -> Result<(), String> {
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    #[cfg(windows)]
    pub fn set_tab_bounds(&mut self, tab_id: &str, bounds: BrowserHostRect) {
        if let Some(tab) = self.tabs.get_mut(tab_id) {
            tab.bounds = bounds;
            if tab.bounds.width > 0.0 && tab.bounds.height > 0.0 {
                let _ = tab.webview.set_bounds(host_rect(bounds));
            }
        }
    }

    #[cfg(not(windows))]
    pub fn set_tab_bounds(&mut self, _tab_id: &str, _bounds: BrowserHostRect) {}

    #[cfg(windows)]
    pub fn set_tab_visible(&mut self, tab_id: &str, visible: bool) {
        if let Some(tab) = self.tabs.get_mut(tab_id) {
            tab.visible = visible;
            let _ = tab.webview.set_visible(visible);
        }
    }

    #[cfg(not(windows))]
    pub fn set_tab_visible(&mut self, _tab_id: &str, _visible: bool) {}

    #[cfg(windows)]
    pub fn focus_tab(&self, tab_id: &str) {
        if let Some(tab) = self.tabs.get(tab_id) {
            let _ = tab.webview.focus();
        }
    }

    #[cfg(not(windows))]
    pub fn focus_tab(&self, _tab_id: &str) {}

    #[cfg(windows)]
    pub fn zoom_tab(&self, tab_id: &str, scale: f64) {
        if let Some(tab) = self.tabs.get(tab_id) {
            let _ = tab.webview.zoom(scale);
        }
    }

    #[cfg(not(windows))]
    pub fn zoom_tab(&self, _tab_id: &str, _scale: f64) {}

    #[cfg(windows)]
    pub fn close_tab(&mut self, tab_id: &str) {
        if let Some(tab) = self.tabs.remove(tab_id) {
            let _ = tab.webview.set_visible(false);
            drop(tab);
        }
        self.shared.forget_tab(tab_id);
    }

    #[cfg(not(windows))]
    pub fn close_tab(&mut self, tab_id: &str) {
        self.shared.forget_tab(tab_id);
    }

    pub fn close_all(&mut self) {
        #[cfg(windows)]
        {
            for (_, tab) in std::mem::take(&mut self.tabs) {
                let _ = tab.webview.set_visible(false);
                drop(tab);
            }
        }
        self.shared
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .current_urls
            .clear();
    }

    #[cfg(windows)]
    pub fn tab_navigation(&self, tab_id: &str) -> Option<BrowserTabNavigation> {
        let tab = self.tabs.get(tab_id)?;
        let url = tab
            .webview
            .url()
            .ok()
            .map(|url| canonical_browser_location(&url))
            .or_else(|| self.shared.current_url(tab_id))
            .unwrap_or_default();
        let can_go_back = tab.webview.can_go_back().unwrap_or(false);
        let can_go_forward = tab.webview.can_go_forward().unwrap_or(false);
        Some(BrowserTabNavigation {
            url,
            can_go_back,
            can_go_forward,
        })
    }

    #[cfg(not(windows))]
    pub fn tab_navigation(&self, tab_id: &str) -> Option<BrowserTabNavigation> {
        self.shared
            .current_url(tab_id)
            .map(|url| BrowserTabNavigation {
                url,
                can_go_back: false,
                can_go_forward: false,
            })
    }

    pub fn has_tab(&self, tab_id: &str) -> bool {
        #[cfg(windows)]
        {
            self.tabs.contains_key(tab_id)
        }
        #[cfg(not(windows))]
        {
            let _ = tab_id;
            false
        }
    }

    #[cfg(windows)]
    pub fn evaluate_script(&self, tab_id: &str, js: &str) -> Result<(), String> {
        let tab = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "标签不存在".to_owned())?;
        tab.webview
            .evaluate_script(js)
            .map_err(|error| format!("脚本执行失败：{error}"))
    }

    #[cfg(not(windows))]
    pub fn evaluate_script(&self, _tab_id: &str, _js: &str) -> Result<(), String> {
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    #[cfg(windows)]
    pub fn evaluate_script_with_request(&self, tab_id: &str, request_id: &str, js: &str) {
        let Some(tab) = self.tabs.get(tab_id) else {
            self.shared.push(BrowserHostEvent::ScriptResult {
                request_id: request_id.to_owned(),
                tab_id: tab_id.to_owned(),
                result: String::new(),
            });
            return;
        };
        let shared = self.shared.clone();
        let callback_request_id = request_id.to_owned();
        let callback_tab_id = tab_id.to_owned();
        if tab
            .webview
            .evaluate_script_with_callback(js, move |result| {
                shared.push(BrowserHostEvent::ScriptResult {
                    request_id: callback_request_id.clone(),
                    tab_id: callback_tab_id.clone(),
                    result,
                });
            })
            .is_err()
        {
            self.shared.push(BrowserHostEvent::ScriptResult {
                request_id: request_id.to_owned(),
                tab_id: tab_id.to_owned(),
                result: String::new(),
            });
        }
    }

    #[cfg(not(windows))]
    pub fn evaluate_script_with_request(&self, _tab_id: &str, request_id: &str, js: &str) {
        let _ = js;
        self.shared.push(BrowserHostEvent::ScriptResult {
            request_id: request_id.to_owned(),
            tab_id: String::new(),
            result: String::new(),
        });
    }

    #[cfg(windows)]
    pub fn open_devtools(&self, tab_id: &str) {
        if let Some(tab) = self.tabs.get(tab_id) {
            // 缺陷修复：`wry 0.58.2` 的 `WebView::open_devtools` 被门控在
            // `#[cfg(any(debug_assertions, feature = "devtools"))]` 下，导致 release 构建报 E0599；
            // 直接经 `WebViewExtWindows::webview()` 调用 WebView2 COM 接口，在 debug/release 下均可用。
            // SAFETY: `tab.webview` 由当前 UI 线程的 `BrowserHost` 持有且存活，
            // `webview()` 返回有效的 `ICoreWebView2` COM 接口指针，调用 `OpenDevToolsWindow` 无额外前置条件。
            let _ = unsafe { tab.webview.webview().OpenDevToolsWindow() };
        }
    }

    #[cfg(not(windows))]
    pub fn open_devtools(&self, _tab_id: &str) {}

    #[cfg(windows)]
    pub fn print(&self, tab_id: &str) -> Result<(), String> {
        let tab = self
            .tabs
            .get(tab_id)
            .ok_or_else(|| "标签不存在".to_owned())?;
        tab.webview
            .print()
            .map_err(|error| format!("打印失败：{error}"))
    }

    #[cfg(not(windows))]
    pub fn print(&self, _tab_id: &str) -> Result<(), String> {
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    fn push_export_error(&self, request_id: &str, tab_id: &str, error: &str) {
        self.shared.push(BrowserHostEvent::ExportFinished {
            request_id: request_id.to_owned(),
            tab_id: tab_id.to_owned(),
            ok: false,
            error: Some(error.to_owned()),
            path: None,
            byte_len: 0,
        });
    }

    #[cfg(windows)]
    pub fn export_page_png(&self, tab_id: &str, request_id: &str, path: PathBuf) {
        let Some(tab) = self.tabs.get(tab_id) else {
            self.push_export_error(request_id, tab_id, "标签不存在");
            return;
        };
        let shared = self.shared.clone();
        let request_id_owned = request_id.to_owned();
        let tab_id_owned = tab_id.to_owned();
        let path_for_cb = path.clone();
        let result = call_cdp(
            &tab.webview,
            "Page.captureScreenshot",
            r#"{"format":"png","captureBeyondViewport":false}"#,
            move |result| {
                let outcome = result
                    .and_then(|json| {
                        decode_cdp_base64_payload(&json, BROWSER_PAGE_EXPORT_MAX_BYTES)
                            .map_err(str::to_owned)
                    })
                    .and_then(|bytes| {
                        let len = bytes.len();
                        write_export_file(&path_for_cb, &bytes)?;
                        Ok(len)
                    });
                match outcome {
                    Ok(byte_len) => shared.push(BrowserHostEvent::ExportFinished {
                        request_id: request_id_owned,
                        tab_id: tab_id_owned,
                        ok: true,
                        error: None,
                        path: Some(path_for_cb),
                        byte_len,
                    }),
                    Err(error) => shared.push(BrowserHostEvent::ExportFinished {
                        request_id: request_id_owned,
                        tab_id: tab_id_owned,
                        ok: false,
                        error: Some(error),
                        path: None,
                        byte_len: 0,
                    }),
                }
            },
        );
        if let Err(error) = result {
            self.push_export_error(request_id, tab_id, &error);
        }
    }

    #[cfg(windows)]
    pub fn export_pdf(
        &self,
        tab_id: &str,
        request_id: &str,
        path: PathBuf,
        print_background: bool,
        prefer_css_page_size: bool,
    ) {
        let Some(tab) = self.tabs.get(tab_id) else {
            self.push_export_error(request_id, tab_id, "标签不存在");
            return;
        };
        let params = serde_json::json!({
            "printBackground": print_background,
            "preferCSSPageSize": prefer_css_page_size,
        })
        .to_string();
        let shared = self.shared.clone();
        let request_id_owned = request_id.to_owned();
        let tab_id_owned = tab_id.to_owned();
        let path_for_cb = path.clone();
        let result = call_cdp(&tab.webview, "Page.printToPDF", &params, move |result| {
            let outcome = result
                .and_then(|json| {
                    decode_cdp_base64_payload(&json, BROWSER_PAGE_EXPORT_MAX_BYTES)
                        .map_err(str::to_owned)
                })
                .and_then(|bytes| {
                    let len = bytes.len();
                    write_export_file(&path_for_cb, &bytes)?;
                    Ok(len)
                });
            match outcome {
                Ok(byte_len) => shared.push(BrowserHostEvent::ExportFinished {
                    request_id: request_id_owned,
                    tab_id: tab_id_owned,
                    ok: true,
                    error: None,
                    path: Some(path_for_cb),
                    byte_len,
                }),
                Err(error) => shared.push(BrowserHostEvent::ExportFinished {
                    request_id: request_id_owned,
                    tab_id: tab_id_owned,
                    ok: false,
                    error: Some(error),
                    path: None,
                    byte_len: 0,
                }),
            }
        });
        if let Err(error) = result {
            self.push_export_error(request_id, tab_id, &error);
        }
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub fn capture_element(
        &self,
        tab_id: &str,
        request_id: &str,
        path: PathBuf,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) {
        let Some(tab) = self.tabs.get(tab_id) else {
            self.push_export_error(request_id, tab_id, "标签不存在");
            return;
        };
        let webview = tab.webview.webview();
        let webview_for_capture = webview.clone();
        let shared = self.shared.clone();
        let request_id_for_cb = request_id.to_owned();
        let tab_id_for_cb = tab_id.to_owned();
        let path_for_cb = path.clone();
        let result = call_cdp_webview(
            &webview,
            "Runtime.evaluate",
            r#"{"expression":"JSON.stringify({scrollX:window.scrollX,scrollY:window.scrollY,width:window.innerWidth,height:window.innerHeight})","returnByValue":true}"#,
            move |viewport_result| {
                let viewport = viewport_result.and_then(|json| parse_runtime_viewport(&json));
                let viewport = match viewport {
                    Ok(viewport) => viewport,
                    Err(error) => {
                        shared.push(BrowserHostEvent::ExportFinished {
                            request_id: request_id_for_cb,
                            tab_id: tab_id_for_cb,
                            ok: false,
                            error: Some(error),
                            path: None,
                            byte_len: 0,
                        });
                        return;
                    }
                };
                let clip = normalize_element_capture_clip(
                    x,
                    y,
                    width,
                    height,
                    viewport.width,
                    viewport.height,
                );
                let (left, top, clip_width, clip_height) = match clip {
                    Ok(clip) => clip,
                    Err(error) => {
                        shared.push(BrowserHostEvent::ExportFinished {
                            request_id: request_id_for_cb,
                            tab_id: tab_id_for_cb,
                            ok: false,
                            error: Some(error.to_owned()),
                            path: None,
                            byte_len: 0,
                        });
                        return;
                    }
                };
                let params = serde_json::json!({
                    "format": "png",
                    "captureBeyondViewport": true,
                    "clip": {
                        "x": left + viewport.scroll_x,
                        "y": top + viewport.scroll_y,
                        "width": clip_width,
                        "height": clip_height,
                        "scale": 1
                    }
                })
                .to_string();
                let shared2 = shared.clone();
                let request_id2 = request_id_for_cb.clone();
                let tab_id2 = tab_id_for_cb.clone();
                let path2 = path_for_cb.clone();
                let capture_result = call_cdp_webview(
                    &webview_for_capture,
                    "Page.captureScreenshot",
                    &params,
                    move |result| {
                        let outcome = result
                            .and_then(|json| {
                                decode_cdp_base64_payload(&json, BROWSER_ELEMENT_CAPTURE_MAX_BYTES)
                                    .map_err(str::to_owned)
                            })
                            .and_then(|bytes| {
                                let len = bytes.len();
                                write_export_file(&path2, &bytes)?;
                                Ok(len)
                            });
                        match outcome {
                            Ok(byte_len) => shared2.push(BrowserHostEvent::ExportFinished {
                                request_id: request_id2,
                                tab_id: tab_id2,
                                ok: true,
                                error: None,
                                path: Some(path2),
                                byte_len,
                            }),
                            Err(error) => shared2.push(BrowserHostEvent::ExportFinished {
                                request_id: request_id2,
                                tab_id: tab_id2,
                                ok: false,
                                error: Some(error),
                                path: None,
                                byte_len: 0,
                            }),
                        }
                    },
                );
                if let Err(error) = capture_result {
                    shared.push(BrowserHostEvent::ExportFinished {
                        request_id: request_id_for_cb,
                        tab_id: tab_id_for_cb,
                        ok: false,
                        error: Some(error),
                        path: None,
                        byte_len: 0,
                    });
                }
            },
        );
        if let Err(error) = result {
            self.push_export_error(request_id, tab_id, &error);
        }
    }

    #[cfg(not(windows))]
    pub fn export_page_png(&self, tab_id: &str, request_id: &str, _path: PathBuf) {
        self.push_export_error(
            request_id,
            tab_id,
            "内置浏览器 WebView 宿主当前仅在 Windows 可用",
        );
    }

    #[cfg(not(windows))]
    pub fn export_pdf(
        &self,
        tab_id: &str,
        request_id: &str,
        _path: PathBuf,
        _print_background: bool,
        _prefer_css_page_size: bool,
    ) {
        self.push_export_error(
            request_id,
            tab_id,
            "内置浏览器 WebView 宿主当前仅在 Windows 可用",
        );
    }

    #[cfg(not(windows))]
    #[allow(clippy::too_many_arguments)]
    pub fn capture_element(
        &self,
        tab_id: &str,
        request_id: &str,
        _path: PathBuf,
        _x: f64,
        _y: f64,
        _width: f64,
        _height: f64,
    ) {
        self.push_export_error(
            request_id,
            tab_id,
            "内置浏览器 WebView 宿主当前仅在 Windows 可用",
        );
    }

    /// 清理浏览数据（cache 或 all）。完成时推 DataCleared 事件。
    #[cfg(windows)]
    pub fn clear_browsing_data(&self, mode: BrowserDataClearMode) {
        use webview2_com::ClearBrowsingDataCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use windows::core::Interface as _;
        let Some(tab) = self.tabs.values().next() else {
            self.shared.push(BrowserHostEvent::DataCleared {
                mode,
                ok: true,
                error: None,
            });
            return;
        };
        let shared = self.shared.clone();
        let result = (|| -> windows::core::Result<()> {
            let webview = tab.webview.webview();
            let profile2: ICoreWebView2Profile2 =
                unsafe { webview.cast::<ICoreWebView2_13>()?.Profile()?.cast()? };
            let kinds = match mode {
                BrowserDataClearMode::Cache => COREWEBVIEW2_BROWSING_DATA_KINDS(
                    COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0
                        | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE.0
                        | COREWEBVIEW2_BROWSING_DATA_KINDS_SERVICE_WORKERS.0,
                ),
                BrowserDataClearMode::All => COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE,
            };
            let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
                match result {
                    Ok(()) => shared.push(BrowserHostEvent::DataCleared {
                        mode,
                        ok: true,
                        error: None,
                    }),
                    Err(error) => shared.push(BrowserHostEvent::DataCleared {
                        mode,
                        ok: false,
                        error: Some(format!("embedded_browser_clear_failed: {error:?}")),
                    }),
                }
                Ok(())
            }));
            unsafe { profile2.ClearBrowsingData(kinds, &handler) }
        })();
        if let Err(error) = result {
            self.shared.push(BrowserHostEvent::DataCleared {
                mode,
                ok: false,
                error: Some(format!("embedded_browser_clear_failed: {error:?}")),
            });
        }
    }

    #[cfg(not(windows))]
    pub fn clear_browsing_data(&self, mode: BrowserDataClearMode) {
        self.shared.push(BrowserHostEvent::DataCleared {
            mode,
            ok: false,
            error: Some("embedded_browser_clear_failed".to_owned()),
        });
    }

    /// 导入 Chrome Cookie；返回 Cookie 导入统计（LocalStorage 由调用方合并结果）。
    /// Windows 上用临时隐藏 WebView 写入目标 Profile 的 CookieManager。
    #[cfg(windows)]
    pub fn import_chrome_cookies(
        &mut self,
        parent_hwnd: isize,
        platform: ChromePlatform,
        chrome_profile_path: &Path,
        allow_elevated_decryption: bool,
    ) -> Result<Option<ChromeCookieImportOutcome>, String> {
        if resolve_cookie_database_path(chrome_profile_path).is_none() {
            return Ok(Some(ChromeCookieImportOutcome {
                database_found: false,
                ..Default::default()
            }));
        }
        let worker = self.create_hidden_worker(parent_hwnd)?;
        let outcome = {
            let mut target = WebViewCookieTarget {
                webview: &worker.webview,
                failed: 0,
            };
            import_chrome_cookies(
                platform,
                chrome_profile_path,
                allow_elevated_decryption,
                &mut target,
            )
        };
        drop(worker);
        outcome.map(Some)
    }

    #[cfg(not(windows))]
    pub fn import_chrome_cookies(
        &mut self,
        _parent_hwnd: isize,
        _platform: ChromePlatform,
        _chrome_profile_path: &Path,
        _allow_elevated_decryption: bool,
    ) -> Result<Option<ChromeCookieImportOutcome>, String> {
        Err("内置浏览器 WebView 宿主当前仅在 Windows 可用".to_owned())
    }

    /// 用临时 Chrome Profile 副本 + 隐藏 WebView2 的 Fetch 拦截隔离页读取 LocalStorage，
    /// 再写入目标 Profile 的隐藏 WebView2。失败时保留计数并给出稳定错误码，不静默成功。
    #[cfg(windows)]
    pub fn import_chrome_local_storage(
        &mut self,
        parent_hwnd: isize,
        chrome_profile_path: &Path,
    ) -> ChromeLocalStorageStats {
        let origins = discover_chrome_local_storage_origins(chrome_profile_path);
        if origins.is_empty() {
            return ChromeLocalStorageStats::default();
        }
        let source_storage = chrome_profile_path.join("Local Storage");
        if !source_storage.is_dir() {
            return ChromeLocalStorageStats {
                origins_skipped: origins.len(),
                ..Default::default()
            };
        }
        let temp_root = std::env::temp_dir().join(format!(
            "nibi-chrome-local-storage-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let temp_profile = temp_root.join("data").join("EBWebView").join("Default");
        let temp_storage = temp_profile.join("Local Storage");
        if let Err(error) = copy_chrome_local_storage_dir(&source_storage, &temp_storage) {
            let _ = std::fs::remove_dir_all(&temp_root);
            return ChromeLocalStorageStats {
                origins_failed: origins.len(),
                error: Some(chrome_local_storage_io_error_code(&error)),
                ..Default::default()
            };
        }
        let source_worker =
            match self.create_hidden_worker_with_profile(parent_hwnd, temp_root.join("data")) {
                Ok(worker) => worker,
                Err(_) => {
                    let _ = std::fs::remove_dir_all(&temp_root);
                    return ChromeLocalStorageStats {
                        origins_failed: origins.len(),
                        error: Some("chrome_local_storage_import_failed"),
                        ..Default::default()
                    };
                }
            };
        let dest_worker =
            match self.create_hidden_worker_with_profile(parent_hwnd, self.profile_dir.clone()) {
                Ok(worker) => worker,
                Err(_) => {
                    drop(source_worker);
                    let _ = std::fs::remove_dir_all(&temp_root);
                    return ChromeLocalStorageStats {
                        origins_failed: origins.len(),
                        error: Some("chrome_local_storage_import_failed"),
                        ..Default::default()
                    };
                }
            };

        let source_interceptor =
            match install_local_storage_fetch_interceptor(&source_worker.webview) {
                Ok(interceptor) => interceptor,
                Err(_) => {
                    drop(dest_worker);
                    drop(source_worker);
                    let _ = std::fs::remove_dir_all(&temp_root);
                    return ChromeLocalStorageStats {
                        origins_failed: origins.len(),
                        error: Some("chrome_local_storage_import_failed"),
                        ..Default::default()
                    };
                }
            };
        let dest_interceptor = match install_local_storage_fetch_interceptor(&dest_worker.webview) {
            Ok(interceptor) => interceptor,
            Err(_) => {
                drop(source_interceptor);
                drop(dest_worker);
                drop(source_worker);
                let _ = std::fs::remove_dir_all(&temp_root);
                return ChromeLocalStorageStats {
                    origins_failed: origins.len(),
                    error: Some("chrome_local_storage_import_failed"),
                    ..Default::default()
                };
            }
        };
        let mut stats = ChromeLocalStorageStats::default();
        let mut total_bytes: usize = 0;
        let mut wrote_origin: Option<String> = None;
        for origin in &origins {
            let entries = match read_origin_local_storage(&source_worker.webview, origin) {
                Ok(entries) => entries,
                Err(_) => {
                    stats.origins_failed += 1;
                    continue;
                }
            };
            if entries.is_empty() {
                stats.origins_skipped += 1;
                continue;
            }
            let origin_bytes: usize = entries
                .iter()
                .map(|(key, value)| key.len().saturating_add(value.len()))
                .sum();
            if origin_bytes > MAX_LOCAL_STORAGE_IMPORT_BYTES.saturating_sub(total_bytes) {
                stats.origins_skipped += 1;
                continue;
            }
            let write_result = if wrote_origin.as_deref() == Some(origin.as_str()) {
                write_local_storage_entries(&dest_worker.webview, &entries)
            } else {
                match navigate_local_storage_origin(&dest_worker.webview, origin) {
                    Ok(()) => {
                        wrote_origin = Some(origin.clone());
                        write_local_storage_entries(&dest_worker.webview, &entries)
                    }
                    Err(error) => Err(error),
                }
            };
            if write_result.is_err() {
                stats.origins_failed += 1;
            } else {
                stats.origins_imported += 1;
                stats.entries_imported += entries.len();
                total_bytes = total_bytes.saturating_add(origin_bytes);
            }
        }
        drop(dest_interceptor);
        drop(source_interceptor);
        if stats.origins_imported == 0 && stats.origins_failed > 0 {
            stats.error = Some("chrome_local_storage_import_failed");
        }
        drop(dest_worker);
        drop(source_worker);
        for _ in 0..5 {
            if std::fs::remove_dir_all(&temp_root).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        stats
    }

    #[cfg(not(windows))]
    pub fn import_chrome_local_storage(
        &mut self,
        _parent_hwnd: isize,
        _chrome_profile_path: &Path,
    ) -> ChromeLocalStorageStats {
        ChromeLocalStorageStats {
            error: Some("chrome_local_storage_import_failed"),
            ..Default::default()
        }
    }

    #[cfg(windows)]
    fn create_hidden_worker(&self, parent_hwnd: isize) -> Result<HiddenWorker, String> {
        self.create_hidden_worker_with_profile(parent_hwnd, self.profile_dir.clone())
    }

    #[cfg(windows)]
    fn create_hidden_worker_with_profile(
        &self,
        parent_hwnd: isize,
        profile_dir: PathBuf,
    ) -> Result<HiddenWorker, String> {
        let parent = ParentWindow { hwnd: parent_hwnd };
        let mut context = wry::WebContext::new(Some(profile_dir));
        let preview_key = self.preview_key.clone();
        let builder = wry::WebViewBuilder::new_with_web_context(&mut context)
            .with_bounds(host_rect(BrowserHostRect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }))
            .with_url("about:blank")
            .with_custom_protocol(
                BROWSER_LOCAL_PREVIEW_SCHEME.to_owned(),
                move |_id, request| {
                    let response = preview_key.respond(
                        request.uri().to_string().as_str(),
                        request.method().as_str(),
                    );
                    let mut builder = wry::http::Response::builder().status(response.status);
                    for (name, value) in response.headers() {
                        builder = builder.header(name, value);
                    }
                    builder
                        .body(std::borrow::Cow::Owned(response.body))
                        .unwrap_or_else(|_| {
                            wry::http::Response::builder()
                                .status(500)
                                .body(std::borrow::Cow::Borrowed(&b""[..]))
                                .expect("static response")
                        })
                },
            );
        let webview = builder
            .build_as_child(&parent)
            .map_err(|error| format!("创建 WebView2 失败：{error}"))?;
        let _ = webview.set_visible(false);
        Ok(HiddenWorker { webview })
    }
}

#[cfg(windows)]
struct HiddenWorker {
    webview: wry::WebView,
}

#[cfg(windows)]
struct WebViewCookieTarget<'a> {
    webview: &'a wry::WebView,
    failed: usize,
}

#[cfg(windows)]
impl ChromeCookieTarget for WebViewCookieTarget<'_> {
    fn set_cookie(&mut self, cookie: &ChromeCookieDetails) -> Result<(), String> {
        let host = url::Url::parse(&cookie.url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        let domain = cookie.domain.clone().unwrap_or_else(|| host.clone());
        let mut builder = wry::cookie::Cookie::build((cookie.name.as_str(), cookie.value.as_str()))
            .domain(domain)
            .path(cookie.path.clone())
            .secure(cookie.secure)
            .http_only(cookie.http_only);
        match cookie.same_site {
            crate::browser_data::ChromeSameSite::NoRestriction => {
                builder = builder.same_site(wry::cookie::SameSite::None);
            }
            crate::browser_data::ChromeSameSite::Lax => {
                builder = builder.same_site(wry::cookie::SameSite::Lax);
            }
            crate::browser_data::ChromeSameSite::Strict => {
                builder = builder.same_site(wry::cookie::SameSite::Strict);
            }
            crate::browser_data::ChromeSameSite::Unspecified => {}
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let remaining = cookie.expiration_date - now;
        if remaining > 0 {
            builder = builder.max_age(wry::cookie::time::Duration::seconds(remaining));
        }
        let built = builder.build();
        self.webview.set_cookie(&built).map_err(|error| {
            self.failed += 1;
            format!("写入 Cookie 失败：{error}")
        })
    }
}

/// 把 Cookie 导入结果与 LocalStorage 导入结果合并（若调用方未提供 LocalStorage 统计但发现来源，
/// 会如实带上 chrome_local_storage_import_failed，不静默报成功）。
pub fn merge_chrome_import_result(
    cookie_outcome: Option<&ChromeCookieImportOutcome>,
    local_storage: ChromeLocalStorageStats,
    local_storage_origins_present: usize,
) -> crate::browser_data::ChromeBrowserDataImportResult {
    finish_chrome_import(cookie_outcome, local_storage, local_storage_origins_present)
}

// ── Windows 内部实现 ─────────────────────────────────────────────────────────

#[cfg(windows)]
struct ParentWindow {
    hwnd: isize,
}

#[cfg(windows)]
impl raw_window_handle::HasWindowHandle for ParentWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let hwnd = std::num::NonZeroIsize::new(self.hwnd)
            .ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = raw_window_handle::Win32WindowHandle::new(hwnd);
        Ok(unsafe {
            raw_window_handle::WindowHandle::borrow_raw(raw_window_handle::RawWindowHandle::Win32(
                handle,
            ))
        })
    }
}

#[cfg(windows)]
fn host_rect(rect: BrowserHostRect) -> wry::Rect {
    use wry::dpi::{PhysicalPosition, PhysicalSize};
    wry::Rect {
        position: PhysicalPosition::new(rect.x.max(0.0), rect.y.max(0.0)).into(),
        size: PhysicalSize::new(rect.width.max(0.0), rect.height.max(0.0)).into(),
    }
}

#[cfg(windows)]
fn map_web_error_status(
    status: webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_ERROR_STATUS,
) -> (Option<i64>, bool, Option<&'static str>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    if status == COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN {
        return (None, false, None);
    }
    if status == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
        return (Some(-3), false, None);
    }
    if status == COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
        || status == COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
        || status == COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID
        || status == COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
        || status == COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS
    {
        return (Some(-200), true, Some("证书无效、已过期或不受信任"));
    }
    if status == COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED {
        return (Some(-105), false, Some("找不到服务器地址"));
    }
    if status == COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
        || status == COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED
        || status == COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
    {
        return (Some(-106), false, Some("无法连接到服务器"));
    }
    if status == COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT {
        return (Some(-7), false, Some("连接超时"));
    }
    if status == COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET
        || status == COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
    {
        return (Some(-101), false, Some("连接被重置或中断"));
    }
    (Some(-2), false, Some("页面加载失败"))
}

#[cfg(windows)]
fn attach_webview_events(
    webview: &wry::WebView,
    tab_id: &str,
    shared: &BrowserHostShared,
) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{NavigationCompletedEventHandler, ProcessFailedEventHandler, take_pwstr};
    use windows::core::BOOL;
    use windows::core::PWSTR;

    let core = webview.webview();
    let mut token = 0i64;
    let shared_completed = shared.clone();
    let tab_completed = tab_id.to_owned();
    unsafe {
        core.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut success = BOOL::default();
                let _ = args.IsSuccess(&mut success);
                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                let _ = args.WebErrorStatus(&mut status);
                let mut url = String::new();
                if let Some(sender) = sender {
                    let mut uri = PWSTR::null();
                    if sender.Source(&mut uri).is_ok() {
                        url = take_pwstr(uri);
                    }
                }
                let url = canonical_browser_location(&url);
                let (error_code, cert_error, error_message) = map_web_error_status(status);
                let ok = success.as_bool();
                shared_completed.push(BrowserHostEvent::NavigationCompleted {
                    tab_id: tab_completed.clone(),
                    url,
                    success: ok,
                    error_code: if ok { None } else { error_code },
                    cert_error: !ok && cert_error,
                    error_message: if ok {
                        None
                    } else {
                        error_message.map(str::to_owned)
                    },
                });
                Ok(())
            })),
            &mut token,
        )
        .map_err(|error| format!("挂载导航事件失败：{error}"))?;
    }
    let shared_failed = shared.clone();
    let tab_failed = tab_id.to_owned();
    let mut failed_token = 0i64;
    unsafe {
        core.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                let _ = args.ProcessFailedKind(&mut kind);
                let reason = if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
                {
                    "unresponsive"
                } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED
                {
                    "crashed"
                } else {
                    "abnormal-exit"
                };
                shared_failed.push(BrowserHostEvent::GuestFailed {
                    tab_id: tab_failed.clone(),
                    reason: reason.to_owned(),
                });
                Ok(())
            })),
            &mut failed_token,
        )
        .ok();
    }
    Ok(())
}

#[cfg(windows)]
fn call_cdp_webview(
    webview: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
    method: &str,
    params: &str,
    callback: impl FnOnce(Result<String, String>) + 'static,
) -> Result<(), String> {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows::core::HSTRING;
    let method = HSTRING::from(method);
    let params = HSTRING::from(params);
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |error, result| {
            let outcome = match error {
                Ok(()) => Ok(result),
                Err(error) => Err(format!("cdp_failed: {error:?}")),
            };
            callback(outcome);
            Ok(())
        }));
    unsafe { webview.CallDevToolsProtocolMethod(&method, &params, &handler) }
        .map_err(|error| format!("cdp_call_failed: {error:?}"))
}

#[cfg(windows)]
fn call_cdp(
    webview: &wry::WebView,
    method: &str,
    params: &str,
    callback: impl FnOnce(Result<String, String>) + 'static,
) -> Result<(), String> {
    call_cdp_webview(&webview.webview(), method, params, callback)
}

#[cfg(windows)]
const MAX_LOCAL_STORAGE_IMPORT_BYTES: usize = 128 * 1024 * 1024;

/// 同步运行一次 WebView2 CDP 方法：WebView2 回调经 UI 线程消息泵投递，必须边泵边等。
/// 仅用于 Chrome 数据导入的隐藏 WebView（无用户交互、无 GPUI 状态依赖）；15 秒看门狗用
/// WM_APP 唤醒消息泵并投递超时错误，避免 WebView2 崩溃时阻塞 UI 线程。
#[cfg(windows)]
fn call_cdp_blocking(webview: &wry::WebView, method: &str, params: &str) -> Result<String, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP};
    let (sender, receiver) = std::sync::mpsc::channel();
    let watchdog_sender = sender.clone();
    call_cdp(webview, method, params, move |outcome| {
        let _ = sender.send(outcome);
    })?;
    let done = Arc::new(AtomicBool::new(false));
    let timeout_done = Arc::clone(&done);
    let target_thread = unsafe { GetCurrentThreadId() };
    let watchdog = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(15));
        if !timeout_done.load(Ordering::SeqCst) {
            let _ = watchdog_sender.send(Err("cdp_timeout".to_owned()));
            unsafe {
                let _ = PostThreadMessageW(
                    target_thread,
                    WM_APP,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
    });
    let outcome = match webview2_com::wait_with_pump(receiver) {
        Ok(outcome) => outcome,
        Err(_) => Err("cdp_pump_failed".to_owned()),
    };
    done.store(true, Ordering::SeqCst);
    drop(watchdog);
    outcome
}

#[cfg(windows)]
struct LocalStorageFetchInterceptor {
    #[allow(dead_code)]
    receiver:
        webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2DevToolsProtocolEventReceiver,
}

/// 在隐藏 WebView 里开启 Fetch 拦截，把导航 Document 请求替换为空 HTML，其余请求中止；
/// 这样导航到任意 origin 时只获得空文档（不执行页面脚本、不访问网络），再用 Runtime.evaluate
/// 读写同源 localStorage。对应旧壳 chromeLocalStorageManager 的隔离读取方式。
#[cfg(windows)]
fn install_local_storage_fetch_interceptor(
    webview: &wry::WebView,
) -> Result<LocalStorageFetchInterceptor, String> {
    use base64::Engine as _;
    use webview2_com::DevToolsProtocolEventReceivedEventHandler;
    use webview2_com::take_pwstr;
    use windows::core::{HSTRING, PWSTR};
    let core = webview.webview();
    let receiver =
        unsafe { core.GetDevToolsProtocolEventReceiver(&HSTRING::from("Fetch.requestPaused")) }
            .map_err(|_| "fetch_receiver_failed".to_owned())?;
    let blank_body =
        base64::engine::general_purpose::STANDARD.encode("<!doctype html><meta charset=utf-8>");
    let handler_core = core.clone();
    let mut token = 0i64;
    unsafe {
        receiver
            .add_DevToolsProtocolEventReceived(
                &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut raw = PWSTR::null();
                    if args.ParameterObjectAsJson(&mut raw).is_err() {
                        return Ok(());
                    }
                    let json = take_pwstr(raw);
                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&json) else {
                        return Ok(());
                    };
                    let Some(request_id) =
                        value.get("requestId").and_then(serde_json::Value::as_str)
                    else {
                        return Ok(());
                    };
                    let resource_type = value
                        .get("resourceType")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default();
                    let (method, params) = if resource_type == "Document" {
                        (
                            "Fetch.fulfillRequest",
                            serde_json::json!({
                                "requestId": request_id,
                                "responseCode": 200,
                                "responseHeaders": [
                                    { "name": "Content-Type", "value": "text/html; charset=utf-8" },
                                    { "name": "Cache-Control", "value": "no-store" },
                                ],
                                "body": blank_body,
                            }),
                        )
                    } else {
                        (
                            "Fetch.failRequest",
                            serde_json::json!({
                                "requestId": request_id,
                                "errorReason": "Aborted",
                            }),
                        )
                    };
                    let _ = call_cdp_webview(&handler_core, method, &params.to_string(), |_| {});
                    Ok(())
                })),
                &mut token,
            )
            .map_err(|_| "fetch_handler_failed".to_owned())?;
    }
    for (method, params) in [
        ("Page.enable", "{}"),
        ("Runtime.enable", "{}"),
        (
            "Fetch.enable",
            r#"{"patterns":[{"urlPattern":"http*","requestStage":"Request"}]}"#,
        ),
    ] {
        call_cdp_blocking(webview, method, params)?;
    }
    Ok(LocalStorageFetchInterceptor { receiver })
}

#[cfg(windows)]
fn evaluate_cdp_value(
    webview: &wry::WebView,
    expression: &str,
) -> Result<serde_json::Value, String> {
    let params = serde_json::json!({
        "expression": expression,
        "returnByValue": true,
        "awaitPromise": false,
    })
    .to_string();
    let raw = call_cdp_blocking(webview, "Runtime.evaluate", &params)?;
    let value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|_| "invalid_evaluate_response".to_owned())?;
    if value.get("exceptionDetails").is_some() {
        return Err("evaluate_exception".to_owned());
    }
    Ok(value
        .get("result")
        .and_then(|result| result.get("value"))
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}

#[cfg(windows)]
fn navigate_local_storage_origin(webview: &wry::WebView, origin: &str) -> Result<(), String> {
    let params = serde_json::json!({ "url": format!("{origin}/") }).to_string();
    call_cdp_blocking(webview, "Page.navigate", &params)?;
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if let Ok(value) = evaluate_cdp_value(webview, "location.origin")
            && value.as_str() == Some(origin)
        {
            return Ok(());
        }
    }
    Err("local_storage_origin_mismatch".to_owned())
}

#[cfg(windows)]
fn read_origin_local_storage(
    webview: &wry::WebView,
    origin: &str,
) -> Result<Vec<(String, String)>, String> {
    navigate_local_storage_origin(webview, origin)?;
    let expression = "JSON.stringify(Array.from({length: localStorage.length}, function (_, index) { var key = localStorage.key(index); return [key, localStorage.getItem(key)]; }))";
    let mut last_error = "local_storage_read_failed".to_owned();
    for _ in 0..10 {
        match evaluate_cdp_value(webview, expression) {
            Ok(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| "invalid_local_storage_value".to_owned())?;
                let parsed: Vec<(String, String)> = serde_json::from_str(raw)
                    .map_err(|_| "invalid_local_storage_value".to_owned())?;
                let mut total = 0usize;
                for (key, value) in &parsed {
                    total = total.saturating_add(key.len()).saturating_add(value.len());
                    if total > MAX_LOCAL_STORAGE_IMPORT_BYTES {
                        return Err("local_storage_origin_too_large".to_owned());
                    }
                }
                return Ok(parsed);
            }
            Err(error) => last_error = error,
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err(last_error)
}

#[cfg(windows)]
fn write_local_storage_entries(
    webview: &wry::WebView,
    entries: &[(String, String)],
) -> Result<(), String> {
    let serialized =
        serde_json::to_string(entries).map_err(|_| "invalid_local_storage_value".to_owned())?;
    let expression = format!(
        "(() => {{ const entries = {serialized}; for (var i = 0; i < entries.length; i += 1) localStorage.setItem(entries[i][0], entries[i][1]); return entries.length; }})()"
    );
    let value = evaluate_cdp_value(webview, &expression)?;
    if value.as_u64() != Some(entries.len() as u64) {
        return Err("local_storage_write_failed".to_owned());
    }
    Ok(())
}

#[cfg(windows)]
fn copy_chrome_local_storage_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_chrome_local_storage_dir(&entry.path(), &target)?;
        } else if file_type.is_file() {
            let mut attempts = 0usize;
            loop {
                match std::fs::copy(entry.path(), &target) {
                    Ok(_) => break,
                    Err(error)
                        if attempts < 2 && matches!(error.raw_os_error(), Some(5 | 32 | 33)) =>
                    {
                        attempts += 1;
                        std::thread::sleep(std::time::Duration::from_millis(60));
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn chrome_local_storage_io_error_code(error: &std::io::Error) -> &'static str {
    if matches!(error.raw_os_error(), Some(1 | 5 | 13 | 32 | 33)) {
        "chrome_profile_locked"
    } else {
        "chrome_local_storage_import_failed"
    }
}

#[cfg(windows)]
struct RuntimeViewport {
    scroll_x: f64,
    scroll_y: f64,
    width: f64,
    height: f64,
}

#[cfg(windows)]
fn parse_runtime_viewport(response_json: &str) -> Result<RuntimeViewport, String> {
    let value: serde_json::Value =
        serde_json::from_str(response_json).map_err(|_| "invalid_response".to_owned())?;
    let raw = value
        .get("result")
        .and_then(|result| result.get("value"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "invalid_response".to_owned())?;
    let parsed: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| "invalid_response".to_owned())?;
    let number = |name: &str| -> Result<f64, String> {
        parsed
            .get(name)
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite())
            .ok_or_else(|| "invalid_response".to_owned())
    };
    Ok(RuntimeViewport {
        scroll_x: number("scrollX")?,
        scroll_y: number("scrollY")?,
        width: number("width")?,
        height: number("height")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_navigation_urls_and_host_policy() {
        let key = LocalPreviewKey::generate().expect("key");
        assert_eq!(
            resolve_browser_navigation_url("example.com", &key).as_deref(),
            Ok("https://example.com/")
        );
        assert_eq!(
            resolve_browser_navigation_url("about:blank", &key).as_deref(),
            Ok("about:blank")
        );
        assert!(resolve_browser_navigation_url("about:version", &key).is_err());
        assert!(resolve_browser_navigation_url("javascript:alert(1)", &key).is_err());
        assert!(resolve_browser_navigation_url("data:text/html,hi", &key).is_err());
        assert!(is_host_navigable_url("https://example.com/"));
        assert!(is_host_navigable_url("http://localhost:3000/"));
        assert!(is_host_navigable_url("about:blank"));
        assert!(!is_host_navigable_url("about:srcdoc"));
        assert!(!is_host_navigable_url("file:///C:/secret.html"));
        assert!(!is_host_navigable_url("javascript:alert(1)"));
        assert!(!is_host_navigable_url("edge://settings"));
        let sig = "b".repeat(64);
        assert!(is_host_navigable_url(&format!(
            "nibi-html://{sig}/root/index.html"
        )));
        assert!(!is_host_navigable_url("nibi-html://short/index.html"));
        assert!(is_host_navigable_url(&format!(
            "http://nibi-html.{sig}/root/index.html"
        )));
    }

    #[test]
    fn shared_permission_decisions_use_site_and_session_snapshots() {
        use crate::browser::{SitePermissionStore, SitePermissionValue};
        let shared = BrowserHostShared::new();
        let mut store = SitePermissionStore::with_record(Default::default());
        store
            .write("https://a.test", "geolocation", SitePermissionValue::Allow)
            .expect("allow");
        shared.sync_permissions(&store);
        assert!(shared.decide_permission("t1", "https://a.test", "geolocation", &[]));
        assert!(!shared.decide_permission("t1", "https://a.test", "notifications", &[]));
        // 询问事件应按 origin|permission 去重，并在 resolve 后可再次询问。
        let events = shared.drain_events();
        assert_eq!(events.len(), 1);
        assert!(
            matches!(&events[0], BrowserHostEvent::PermissionRequested { permission, .. } if permission == "notifications")
        );
        assert!(!shared.decide_permission("t1", "https://a.test", "notifications", &[]));
        assert!(shared.drain_events().is_empty());
        shared.mark_prompt_resolved("https://a.test", "notifications");
        assert!(!shared.decide_permission("t1", "https://a.test", "notifications", &[]));
        assert_eq!(shared.drain_events().len(), 1);
        // 未列入策略的权限 fail-closed 且不弹窗。
        assert!(!shared.decide_permission("t1", "https://a.test", "usb", &[]));
        assert!(shared.drain_events().is_empty());
        // silent allow 直接允许。
        assert!(shared.decide_permission("t1", "https://a.test", "fullscreen", &[]));
        // 会话允许。
        store
            .apply_prompt(
                "https://b.test",
                "media",
                crate::browser::PermissionPromptAction::AllowSession,
            )
            .expect("session");
        shared.sync_permissions(&store);
        assert!(shared.decide_permission("t1", "https://b.test", "media", &[]));
        // 站点 deny 优先。
        store
            .write("https://b.test", "notifications", SitePermissionValue::Deny)
            .expect("deny");
        shared.sync_permissions(&store);
        assert!(!shared.decide_permission("t1", "https://b.test", "notifications", &[]));
    }

    #[test]
    fn builds_physical_bounds_and_export_errors() {
        let rect = BrowserHostRect::from_logical(10.0, 20.0, 100.0, 50.0, 2.0);
        assert_eq!(rect.x, 20.0);
        assert_eq!(rect.y, 40.0);
        assert_eq!(rect.width, 200.0);
        assert_eq!(rect.height, 100.0);
        let key = LocalPreviewKey::generate().expect("key");
        let host = BrowserHost::new(PathBuf::new(), key, BrowserHostShared::new(), false);
        host.push_export_error("req-1", "tab-1", "boom");
        let events = host.shared().drain_events();
        assert!(
            matches!(&events[0], BrowserHostEvent::ExportFinished { request_id, ok: false, .. } if request_id == "req-1")
        );
    }
}
