//! 云端公开配置与场景推荐模块（W3-05）。
//!
//! 对齐 `packages/services/src/client-config/clientConfigService.ts`、
//! `packages/shared/src/clientConfig.ts`、`packages/services/src/client-scenes/clientScenes.ts`
//! 与 `packages/ui/src/v4/draftSuggestedPromptItems.ts`：
//! - `/api/v1/client/configs`：公开只读配置，**严禁携带** Authorization / Cookie 等任何用户凭据；
//!   默认超时 15s（与强更门禁 `force_update::FORCE_UPDATE_CONFIG_TIMEOUT_SECS = 2s` 解耦），
//!   按 canonical `endpointOrigin` + `appVersion` + `platform` 隔离 1 小时 TTL 内存缓存，
//!   刷新失败保留上次有效快照并标记 `stale`。
//! - `/api/v1/client/scenes`：SWR（Stale-While-Revalidate）缓存与原子持久化至
//!   `<config_dir>/client-scenes-cache.json`（Unix `0600`），按 10 分钟 TTL 与内容 SHA-256 哈希
//!   变化更新；严格遵循真实 `ClientScenesResponse` 结构，不虚构 `config_version` 字段；
//!   对 URL、Lucide 图标名与文案长度做安全净化，拒绝 `javascript:`/`data:`/`file:` 等危险链接。

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::{Host, Url};

use crate::bots::{read_bounded_regular_file, truncate_utf8_chars, write_atomic_private};
use crate::http::{HttpRequest, HttpTransport};
use crate::i18n::{Locale, to_zh_or_en_locale};
use crate::share::sha256_hex;

pub const CLIENT_CONFIG_API_PATH: &str = "/api/v1/client/configs";
pub const CLIENT_SCENES_API_PATH: &str = "/api/v1/client/scenes";
pub const CLIENT_SCENES_CACHE_FILE: &str = "client-scenes-cache.json";
pub const CLIENT_SCENES_CACHE_VERSION: u32 = 1;

/// 对齐 `packages/services/src/client-config/clientConfigService.ts`（1h TTL，15s 超时，与强更 2s 解耦）。
pub const CLIENT_CONFIG_CACHE_TTL_MS: i64 = 60 * 60 * 1000;
pub const CLIENT_CONFIG_REQUEST_TIMEOUT_SECS: u64 = 15;
pub const CLIENT_CONFIG_MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// 对齐 `packages/ui/src/hooks/useClientScenesResource.ts`（10 分钟 SWR 去重窗口）。
pub const CLIENT_SCENES_SWR_TTL_MS: i64 = 10 * 60 * 1000;
pub const CLIENT_SCENES_REQUEST_TIMEOUT_SECS: u64 = 15;
pub const CLIENT_SCENES_MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

pub const MAX_SCENES: usize = 64;
pub const MAX_ITEMS_PER_OPTION: usize = 100;
pub const MAX_SCENE_URL_LEN: usize = 2048;
pub const MAX_SCENE_ID_CHARS: usize = 128;
pub const MAX_SCENE_LABEL_CHARS: usize = 80;
pub const MAX_SCENE_DESC_CHARS: usize = 240;
pub const MAX_SCENE_PROMPT_CHARS: usize = 2000;

pub const DRAFT_SUGGESTION_SCENE: &str = "draft-suggestion";
pub const ACTION_NAVIGATE_AUTOMATIONS: &str = "NAVIGATE:AUTOMATIONS";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudConfigError {
    pub message: String,
}

impl CloudConfigError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CloudConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for CloudConfigError {}

/// 规范化公开云端源地址：开源版默认关闭中心化轮询（空值直接拒绝）；
/// 仅在显式提供自建 `https://` 地址时启用（测试显式开启时允许 `http://127.0.0.1`）。
pub fn normalize_cloud_origin(
    raw: &str,
    allow_loopback_http: bool,
) -> Result<String, CloudConfigError> {
    let candidate = raw.trim().trim_end_matches('/');
    if candidate.is_empty() {
        return Err(CloudConfigError::new(
            "未配置云端配置端点，已关闭中心化轮询",
        ));
    }
    if candidate.chars().any(char::is_control) {
        return Err(CloudConfigError::new("云端端点地址不能包含控制字符"));
    }
    let parsed =
        Url::parse(candidate).map_err(|_| CloudConfigError::new("云端端点地址格式无效"))?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(CloudConfigError::new(
            "云端端点地址禁止包含认证信息、查询参数或片段",
        ));
    }
    let scheme = parsed.scheme();
    let is_loopback_http = scheme == "http"
        && allow_loopback_http
        && matches!(parsed.host(), Some(Host::Ipv4(ip)) if ip == Ipv4Addr::LOCALHOST);
    if scheme != "https" && !is_loopback_http {
        return Err(CloudConfigError::new("云端端点仅允许 https:// 地址"));
    }
    let Some(host) = parsed.host_str() else {
        return Err(CloudConfigError::new("云端端点缺少主机名"));
    };
    Ok(match parsed.port() {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

/// 构造无用户凭据的公开 GET 请求，断言不包含 Authorization / Cookie 等敏感头。
fn build_public_get_request(url: String, timeout_secs: u64) -> HttpRequest {
    HttpRequest::get(url).timeout(timeout_secs.max(1))
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStoreModeOrder {
    #[serde(default)]
    pub category_order: Vec<String>,
    #[serde(default)]
    pub plugin_order: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStoreOrder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<PluginStoreModeOrder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<PluginStoreModeOrder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPluginRecommendation {
    pub plugin_id: String,
    pub surface_id: String,
}

/// 对齐 `packages/shared/src/clientConfig.ts`：仅允许显式白名单公开字段进入快照。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientConfigSnapshot {
    pub plugin_store_order: Option<PluginStoreOrder>,
    pub ui_plugin_recommendations: Vec<UiPluginRecommendation>,
}

fn dedupe_non_empty_list(value: Option<&Value>) -> Vec<String> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        if let Some(raw) = item.as_str() {
            let trimmed = sanitize_single_line(raw, MAX_SCENE_ID_CHARS);
            if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
                out.push(trimmed);
            }
        }
    }
    out
}

fn parse_mode_order(value: Option<&Value>) -> Option<PluginStoreModeOrder> {
    let obj = value?.as_object()?;
    let category_order = dedupe_non_empty_list(obj.get("categoryOrder"));
    let mut plugin_order = BTreeMap::new();
    if let Some(map) = obj.get("pluginOrder").and_then(Value::as_object) {
        for (key, list) in map {
            let clean_key = sanitize_single_line(key, MAX_SCENE_ID_CHARS);
            if clean_key.is_empty() {
                continue;
            }
            let deduped = dedupe_non_empty_list(Some(list));
            if !deduped.is_empty() {
                plugin_order.insert(clean_key, deduped);
            }
        }
    }
    if category_order.is_empty() && plugin_order.is_empty() {
        return None;
    }
    Some(PluginStoreModeOrder {
        category_order,
        plugin_order,
    })
}

/// 严格校验 `/api/v1/client/configs` 信封（必须 `code == 0`）。
pub fn parse_client_config_snapshot(
    payload: &Value,
) -> Result<ClientConfigSnapshot, CloudConfigError> {
    let obj = payload
        .as_object()
        .ok_or_else(|| CloudConfigError::new("公开客户端配置响应不是 JSON 对象"))?;
    if obj.get("code").and_then(Value::as_i64) != Some(0) {
        return Err(CloudConfigError::new("公开客户端配置响应缺少 code == 0"));
    }
    let configs = obj
        .get("data")
        .and_then(|d| d.get("configs"))
        .and_then(Value::as_object);
    let Some(configs) = configs else {
        return Ok(ClientConfigSnapshot::default());
    };
    let plugin_store_order = configs
        .get("pluginStoreOrder")
        .and_then(Value::as_object)
        .map(|order| PluginStoreOrder {
            code: parse_mode_order(order.get("code")),
            work: parse_mode_order(order.get("work")),
        })
        .filter(|order| order.code.is_some() || order.work.is_some());
    let mut recommendations = Vec::new();
    if let Some(items) = configs
        .get("uiPluginRecommendations")
        .and_then(Value::as_array)
    {
        for item in items.iter().take(MAX_ITEMS_PER_OPTION) {
            let Some(rec) = item.as_object() else {
                continue;
            };
            let plugin_id = rec
                .get("pluginId")
                .and_then(Value::as_str)
                .map(|s| sanitize_single_line(s, MAX_SCENE_ID_CHARS))
                .unwrap_or_default();
            let surface_id = rec
                .get("surfaceId")
                .and_then(Value::as_str)
                .map(|s| sanitize_single_line(s, MAX_SCENE_ID_CHARS))
                .unwrap_or_default();
            if !plugin_id.is_empty() && !surface_id.is_empty() {
                recommendations.push(UiPluginRecommendation {
                    plugin_id,
                    surface_id,
                });
            }
        }
    }
    Ok(ClientConfigSnapshot {
        plugin_store_order,
        ui_plugin_recommendations: recommendations,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfigFetchResult {
    pub snapshot: ClientConfigSnapshot,
    pub fetched_at_ms: i64,
    pub stale: bool,
    pub from_cache: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct ConfigCacheEntry {
    snapshot: ClientConfigSnapshot,
    fetched_at_ms: i64,
    expires_at_ms: i64,
}

/// 公开 `/api/v1/client/configs` 拉取与 TTL 内存缓存（按 origin/version/platform 隔离）。
#[derive(Debug, Clone)]
pub struct ClientConfigClient {
    ttl_ms: i64,
    timeout_secs: u64,
    allow_loopback_http: bool,
    entries: BTreeMap<String, ConfigCacheEntry>,
}

impl Default for ClientConfigClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientConfigClient {
    pub fn new() -> Self {
        Self {
            ttl_ms: CLIENT_CONFIG_CACHE_TTL_MS,
            timeout_secs: CLIENT_CONFIG_REQUEST_TIMEOUT_SECS,
            allow_loopback_http: false,
            entries: BTreeMap::new(),
        }
    }

    pub fn with_ttl_ms(mut self, ttl_ms: i64) -> Self {
        self.ttl_ms = ttl_ms.max(0);
        self
    }

    pub fn with_timeout_secs(mut self, timeout_secs: u64) -> Self {
        self.timeout_secs = timeout_secs.clamp(1, 60);
        self
    }

    #[cfg(test)]
    #[expect(dead_code, reason = "供后续 loopback 集成测试启用本地 HTTP 源")]
    pub(crate) fn with_loopback_http_for_test(mut self) -> Self {
        self.allow_loopback_http = true;
        self
    }

    pub fn build_url(
        &self,
        endpoint_origin: &str,
        app_version: &str,
        platform: &str,
    ) -> Result<String, CloudConfigError> {
        let origin = normalize_cloud_origin(endpoint_origin, self.allow_loopback_http)?;
        let mut url = Url::parse(&format!("{origin}{CLIENT_CONFIG_API_PATH}"))
            .map_err(|_| CloudConfigError::new("构造公开配置 URL 失败"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("app_version", app_version.trim());
            pairs.append_pair("platform", platform.trim());
        }
        Ok(url.to_string())
    }

    pub fn get_snapshot(
        &mut self,
        transport: &dyn HttpTransport,
        endpoint_origin: &str,
        app_version: &str,
        platform: &str,
        now_ms: i64,
        force_refresh: bool,
    ) -> Result<ClientConfigFetchResult, CloudConfigError> {
        let key = self.build_url(endpoint_origin, app_version, platform)?;
        if !force_refresh
            && let Some(entry) = self.entries.get(&key)
            && entry.fetched_at_ms <= now_ms
            && now_ms < entry.expires_at_ms
        {
            return Ok(ClientConfigFetchResult {
                snapshot: entry.snapshot.clone(),
                fetched_at_ms: entry.fetched_at_ms,
                stale: false,
                from_cache: true,
                error: None,
            });
        }
        let request = build_public_get_request(key.clone(), self.timeout_secs);
        let remote_result = (|| -> Result<ClientConfigSnapshot, CloudConfigError> {
            let response = transport
                .execute(&request)
                .map_err(|err| CloudConfigError::new(format!("拉取公开配置失败：{err}")))?;
            if !(200..300).contains(&response.status) {
                return Err(CloudConfigError::new(format!(
                    "公开配置请求返回 HTTP {}",
                    response.status
                )));
            }
            if response.body.len() > CLIENT_CONFIG_MAX_RESPONSE_BYTES {
                return Err(CloudConfigError::new("公开配置响应超出 1 MiB 上限"));
            }
            let payload: Value = serde_json::from_slice(&response.body)
                .map_err(|_| CloudConfigError::new("公开配置响应不是合法 JSON"))?;
            parse_client_config_snapshot(&payload)
        })();
        match remote_result {
            Ok(snapshot) => {
                self.entries.insert(
                    key,
                    ConfigCacheEntry {
                        snapshot: snapshot.clone(),
                        fetched_at_ms: now_ms,
                        expires_at_ms: now_ms.saturating_add(self.ttl_ms),
                    },
                );
                Ok(ClientConfigFetchResult {
                    snapshot,
                    fetched_at_ms: now_ms,
                    stale: false,
                    from_cache: false,
                    error: None,
                })
            }
            Err(error) => {
                if let Some(cached) = self.entries.get(&key) {
                    return Ok(ClientConfigFetchResult {
                        snapshot: cached.snapshot.clone(),
                        fetched_at_ms: cached.fetched_at_ms,
                        stale: true,
                        from_cache: true,
                        error: Some(error.message),
                    });
                }
                Err(error)
            }
        }
    }

    pub fn ttl_remaining_secs(&self, key: &str, now_ms: i64) -> Option<u64> {
        let entry = self.entries.get(key)?;
        if now_ms < entry.fetched_at_ms || now_ms >= entry.expires_at_ms {
            return Some(0);
        }
        Some(((entry.expires_at_ms - now_ms) / 1000) as u64)
    }
}

/// 真实 `ClientScenesResponse` 类型映射（见 `packages/services/src/client-scenes/clientScenes.ts`）。
/// 注意：服务端响应不含 `config_version` 字段，这里也不虚构该字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSceneConfig {
    pub namespace: String,
    pub scene: String,
    #[serde(default)]
    pub options: BTreeMap<String, ClientSceneOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSceneOption {
    pub id: String,
    #[serde(rename = "type")]
    pub option_type: String,
    #[serde(default)]
    pub contents: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompts: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<ClientSceneItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cascades: Option<BTreeMap<String, Vec<ClientSceneItem>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub templates: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSceneItemImgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub en: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSceneItem {
    pub id: String,
    #[serde(rename = "type")]
    pub item_type: String,
    #[serde(default)]
    pub contents: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descs: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_finish: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub img: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imgs: Option<ClientSceneItemImgs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_urls: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<BTreeMap<String, Vec<String>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientScenesEnvelope {
    pub code: i64,
    #[serde(default)]
    pub msg: String,
    #[serde(default)]
    pub data: Vec<ClientSceneConfig>,
}

fn sanitize_single_line(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw.trim().chars().filter(|c| !c.is_control()).collect();
    truncate_utf8_chars(&cleaned, max_chars)
}

fn sanitize_multiline(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    truncate_utf8_chars(&cleaned, max_chars)
}

/// 仅接受无认证信息、无控制字符的 `https://` 链接；拒绝 `javascript:`、`data:`、`file:`、`http://`。
pub fn sanitize_scene_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_SCENE_URL_LEN
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return None;
    }
    Some(parsed.to_string())
}

/// Lucide canonical kebab-case 图标名白名单校验。
pub fn sanitize_scene_icon_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    let mut bytes = trimmed.bytes();
    let first = bytes.next()?;
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return None;
    }
    if bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn sanitize_localized_map(
    map: BTreeMap<String, String>,
    max_chars: usize,
    multiline: bool,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in map {
        let key = sanitize_single_line(&k, 32);
        if key.is_empty() {
            continue;
        }
        let val = if multiline {
            sanitize_multiline(&v, max_chars)
        } else {
            sanitize_single_line(&v, max_chars)
        };
        if !val.is_empty() {
            out.insert(key, val);
        }
    }
    out
}

fn sanitize_scene_item(item: ClientSceneItem) -> Option<ClientSceneItem> {
    let id = sanitize_single_line(&item.id, MAX_SCENE_ID_CHARS);
    if id.is_empty() {
        return None;
    }
    let item_type = sanitize_single_line(&item.item_type, 64);
    let contents = sanitize_localized_map(item.contents, MAX_SCENE_PROMPT_CHARS, true);
    let labels = sanitize_localized_map(item.labels, MAX_SCENE_LABEL_CHARS, false);
    let descs = item
        .descs
        .map(|m| sanitize_localized_map(m, MAX_SCENE_DESC_CHARS, false))
        .filter(|m| !m.is_empty());
    let on_finish = item
        .on_finish
        .map(|s| sanitize_single_line(&s, MAX_SCENE_ID_CHARS))
        .filter(|s| !s.is_empty());
    let img = item.img.as_deref().and_then(sanitize_scene_icon_name);
    let imgs = item
        .imgs
        .map(|pair| ClientSceneItemImgs {
            cn: pair.cn.as_deref().and_then(sanitize_scene_url),
            en: pair.en.as_deref().and_then(sanitize_scene_url),
        })
        .filter(|pair| pair.cn.is_some() || pair.en.is_some());
    let share_urls = item
        .share_urls
        .map(|urls| {
            let mut safe = BTreeMap::new();
            for (k, v) in urls {
                let key = sanitize_single_line(&k, 32);
                if !key.is_empty()
                    && let Some(safe_url) = sanitize_scene_url(&v)
                {
                    safe.insert(key, safe_url);
                }
            }
            safe
        })
        .filter(|m| !m.is_empty());
    let defaults = item
        .defaults
        .map(|defs| {
            let mut out = BTreeMap::new();
            for (k, ids) in defs {
                let key = sanitize_single_line(&k, 64);
                let clean_ids: Vec<String> = ids
                    .into_iter()
                    .map(|id| sanitize_single_line(&id, MAX_SCENE_ID_CHARS))
                    .filter(|s| !s.is_empty())
                    .take(32)
                    .collect();
                if !key.is_empty() && !clean_ids.is_empty() {
                    out.insert(key, clean_ids);
                }
            }
            out
        })
        .filter(|m| !m.is_empty());
    Some(ClientSceneItem {
        id,
        item_type,
        contents,
        descs,
        labels,
        on_finish,
        img,
        imgs,
        share_urls,
        defaults,
    })
}

fn sanitize_scene_config(scene: ClientSceneConfig) -> Option<ClientSceneConfig> {
    let namespace = sanitize_single_line(&scene.namespace, MAX_SCENE_ID_CHARS);
    let scene_key = sanitize_single_line(&scene.scene, MAX_SCENE_ID_CHARS);
    if scene_key.is_empty() {
        return None;
    }
    let mut options = BTreeMap::new();
    for (k, opt) in scene.options {
        let key = sanitize_single_line(&k, 64);
        if key.is_empty() {
            continue;
        }
        let items = opt.items.map(|list| {
            list.into_iter()
                .filter_map(sanitize_scene_item)
                .take(MAX_ITEMS_PER_OPTION)
                .collect()
        });
        let cascades = opt.cascades.map(|map| {
            let mut out = BTreeMap::new();
            for (ck, list) in map {
                let ckey = sanitize_single_line(&ck, MAX_SCENE_ID_CHARS);
                if ckey.is_empty() {
                    continue;
                }
                let cleaned: Vec<ClientSceneItem> = list
                    .into_iter()
                    .filter_map(sanitize_scene_item)
                    .take(MAX_ITEMS_PER_OPTION)
                    .collect();
                if !cleaned.is_empty() {
                    out.insert(ckey, cleaned);
                }
            }
            out
        });
        options.insert(
            key,
            ClientSceneOption {
                id: sanitize_single_line(&opt.id, MAX_SCENE_ID_CHARS),
                option_type: sanitize_single_line(&opt.option_type, 64),
                contents: sanitize_localized_map(opt.contents, MAX_SCENE_LABEL_CHARS, false),
                prompts: opt
                    .prompts
                    .map(|m| sanitize_localized_map(m, MAX_SCENE_PROMPT_CHARS, true))
                    .filter(|m| !m.is_empty()),
                items,
                refer: opt
                    .refer
                    .map(|s| sanitize_single_line(&s, 64))
                    .filter(|s| !s.is_empty()),
                cascades,
                templates: opt
                    .templates
                    .map(|m| sanitize_localized_map(m, MAX_SCENE_PROMPT_CHARS, true))
                    .filter(|m| !m.is_empty()),
            },
        );
    }
    Some(ClientSceneConfig {
        namespace,
        scene: scene_key,
        options,
        created_at: scene.created_at,
        updated_at: scene.updated_at,
    })
}

pub fn parse_client_scenes_response(
    bytes: &[u8],
) -> Result<Vec<ClientSceneConfig>, CloudConfigError> {
    if bytes.len() > CLIENT_SCENES_MAX_RESPONSE_BYTES {
        return Err(CloudConfigError::new("云场景响应超出 2 MiB 上限"));
    }
    let env: ClientScenesEnvelope = serde_json::from_slice(bytes)
        .map_err(|_| CloudConfigError::new("云场景响应不是合法 JSON"))?;
    if env.code != 0 {
        return Err(CloudConfigError::new(format!(
            "云场景接口返回业务错误码 {}",
            env.code
        )));
    }
    Ok(env
        .data
        .into_iter()
        .filter_map(sanitize_scene_config)
        .take(MAX_SCENES)
        .collect())
}

fn compute_scenes_hash(scenes: &[ClientSceneConfig]) -> String {
    let serialized = serde_json::to_vec(scenes).unwrap_or_default();
    sha256_hex(&serialized)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredScenesCache {
    version: u32,
    endpoint_origin: String,
    fetched_at_ms: i64,
    content_hash: String,
    scenes: Vec<ClientSceneConfig>,
}

pub fn scenes_cache_path(config_dir: &Path) -> PathBuf {
    config_dir.join(CLIENT_SCENES_CACHE_FILE)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenesSwrSnapshot {
    pub scenes: Vec<ClientSceneConfig>,
    pub stale: bool,
    pub needs_revalidate: bool,
    pub fetched_at_ms: Option<i64>,
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenesRefreshOutcome {
    pub scenes: Vec<ClientSceneConfig>,
    pub changed: bool,
    pub fetched_at_ms: i64,
    pub content_hash: String,
}

/// 宣纸书案草稿欢迎台使用的推荐场景卡片数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecommendedScene {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub prompt: String,
    pub icon_name: Option<String>,
    pub action_navigate_automations: bool,
    /// 候选插件 stableId（渲染前仍需对照已安装插件目录过滤）。
    pub suggested_plugin_id: Option<String>,
    pub suggested_plugin_label: Option<String>,
}

fn pick_localized_text(map: &BTreeMap<String, String>, locale: Locale) -> String {
    let key = locale.key();
    if let Some(val) = map.get(key).filter(|s| !s.trim().is_empty()) {
        return val.trim().to_owned();
    }
    let lower = key.to_ascii_lowercase();
    if let Some(val) = map.get(&lower).filter(|s| !s.trim().is_empty()) {
        return val.trim().to_owned();
    }
    let (primary, fallback) = if to_zh_or_en_locale(locale) == Locale::ZhCn {
        ("cn", "en")
    } else {
        ("en", "cn")
    };
    map.get(primary)
        .or_else(|| map.get(if primary == "cn" { "zh" } else { "en" }))
        .or_else(|| map.get(fallback))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

fn find_default_option_item<'a>(
    scene: &'a ClientSceneConfig,
    prompt_item: &ClientSceneItem,
) -> Option<&'a ClientSceneItem> {
    let defaults = prompt_item.defaults.as_ref()?;
    for (option_key, item_ids) in defaults {
        let Some(items) = scene
            .options
            .get(option_key)
            .and_then(|opt| opt.items.as_deref())
        else {
            continue;
        };
        for item_id in item_ids {
            if let Some(found) = items.iter().find(|candidate| candidate.id == *item_id) {
                return Some(found);
            }
        }
    }
    None
}

/// 纯函数：从 `ClientSceneConfig` 列表中提取 `draft-suggestion` 推荐场景。
pub fn extract_recommended_scenes(
    scenes: &[ClientSceneConfig],
    locale: Locale,
) -> Vec<RecommendedScene> {
    let Some(scene) = scenes.iter().find(|s| s.scene == DRAFT_SUGGESTION_SCENE) else {
        return Vec::new();
    };
    let Some(items) = scene
        .options
        .get("prompts")
        .and_then(|opt| opt.items.as_deref())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let title = pick_localized_text(&item.labels, locale);
        let prompt = pick_localized_text(&item.contents, locale);
        if title.is_empty() && prompt.is_empty() {
            continue;
        }
        let description = item
            .descs
            .as_ref()
            .map(|d| pick_localized_text(d, locale))
            .filter(|s| !s.is_empty());
        let action_navigate_automations = item.on_finish.as_deref().is_some_and(|raw| {
            raw.split(',')
                .any(|tok| tok.trim() == ACTION_NAVIGATE_AUTOMATIONS)
        });
        let default_item = find_default_option_item(scene, item);
        let suggested_plugin_id = default_item.and_then(|d| {
            d.contents
                .get("en")
                .or_else(|| d.contents.get("cn"))
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });
        let suggested_plugin_label = default_item
            .map(|d| pick_localized_text(&d.labels, locale))
            .filter(|s| !s.is_empty());
        out.push(RecommendedScene {
            id: item.id.clone(),
            title,
            description,
            prompt,
            icon_name: item.img.clone(),
            action_navigate_automations,
            suggested_plugin_id,
            suggested_plugin_label,
        });
    }
    out
}

/// `/api/v1/client/scenes` SWR 缓存管理器（内存 + `<config_dir>/client-scenes-cache.json`）。
pub struct ClientScenesStore {
    endpoint_origin: String,
    cache_dir: Option<PathBuf>,
    ttl_ms: i64,
    timeout_secs: u64,
    allow_loopback_http: bool,
    cached: Option<StoredScenesCache>,
}

fn max_updated_at(scenes: &[ClientSceneConfig]) -> Option<i64> {
    scenes.iter().filter_map(|s| s.updated_at).max()
}

impl ClientScenesStore {
    pub fn new(
        endpoint_origin: &str,
        cache_dir: Option<PathBuf>,
    ) -> Result<Self, CloudConfigError> {
        Self::new_with_options(endpoint_origin, cache_dir, false)
    }

    pub(crate) fn new_with_options(
        endpoint_origin: &str,
        cache_dir: Option<PathBuf>,
        allow_loopback_http: bool,
    ) -> Result<Self, CloudConfigError> {
        let origin = normalize_cloud_origin(endpoint_origin, allow_loopback_http)?;
        let cached = cache_dir
            .as_deref()
            .and_then(|dir| read_scenes_cache_entry(dir, &origin));
        Ok(Self {
            endpoint_origin: origin,
            cache_dir,
            ttl_ms: CLIENT_SCENES_SWR_TTL_MS,
            timeout_secs: CLIENT_SCENES_REQUEST_TIMEOUT_SECS,
            allow_loopback_http,
            cached,
        })
    }

    pub fn with_ttl_ms(mut self, ttl_ms: i64) -> Self {
        self.ttl_ms = ttl_ms.max(0);
        self
    }

    pub fn with_timeout_secs(mut self, timeout_secs: u64) -> Self {
        self.timeout_secs = timeout_secs.clamp(1, 60);
        self
    }

    pub fn endpoint_origin(&self) -> &str {
        &self.endpoint_origin
    }

    /// 切换源地址时立即隔离旧源缓存并按新源加载磁盘缓存。
    pub fn set_endpoint_origin(&mut self, endpoint_origin: &str) -> Result<(), CloudConfigError> {
        let origin = normalize_cloud_origin(endpoint_origin, self.allow_loopback_http)?;
        if origin != self.endpoint_origin {
            self.endpoint_origin = origin;
            self.cached = self
                .cache_dir
                .as_deref()
                .and_then(|dir| read_scenes_cache_entry(dir, &self.endpoint_origin));
        }
        Ok(())
    }

    /// SWR 读取：立即返回可用缓存，并告知调用方是否需要后台刷新。
    pub fn read_swr(&self, now_ms: i64) -> ScenesSwrSnapshot {
        let Some(cached) = &self.cached else {
            return ScenesSwrSnapshot {
                scenes: Vec::new(),
                stale: false,
                needs_revalidate: true,
                fetched_at_ms: None,
                content_hash: None,
            };
        };
        if cached.endpoint_origin != self.endpoint_origin {
            return ScenesSwrSnapshot {
                scenes: Vec::new(),
                stale: false,
                needs_revalidate: true,
                fetched_at_ms: None,
                content_hash: None,
            };
        }
        let age = now_ms.saturating_sub(cached.fetched_at_ms);
        let fresh = age >= 0 && age < self.ttl_ms;
        ScenesSwrSnapshot {
            scenes: cached.scenes.clone(),
            stale: !fresh,
            needs_revalidate: !fresh,
            fetched_at_ms: Some(cached.fetched_at_ms),
            content_hash: Some(cached.content_hash.clone()),
        }
    }

    /// 主动发起公开 GET（不携带任何用户凭据）；成功后原子更新内存与磁盘缓存（`fetched_at_ms`
    /// 与内容 `content_hash`），失败时保留既有有效缓存不覆盖。
    pub fn refresh(
        &mut self,
        transport: &dyn HttpTransport,
        now_ms: i64,
    ) -> Result<ScenesRefreshOutcome, CloudConfigError> {
        let url = format!("{}{CLIENT_SCENES_API_PATH}", self.endpoint_origin);
        let request = build_public_get_request(url, self.timeout_secs);
        let response = transport
            .execute(&request)
            .map_err(|err| CloudConfigError::new(format!("刷新云场景失败：{err}")))?;
        if !(200..300).contains(&response.status) {
            return Err(CloudConfigError::new(format!(
                "云场景请求返回 HTTP {}",
                response.status
            )));
        }
        let scenes = parse_client_scenes_response(&response.body)?;
        let content_hash = compute_scenes_hash(&scenes);
        let new_updated_at = max_updated_at(&scenes);
        let previous = self
            .cached
            .as_ref()
            .filter(|c| c.endpoint_origin == self.endpoint_origin);
        let changed = previous.is_none_or(|prev| {
            prev.content_hash != content_hash || max_updated_at(&prev.scenes) != new_updated_at
        });
        let entry = StoredScenesCache {
            version: CLIENT_SCENES_CACHE_VERSION,
            endpoint_origin: self.endpoint_origin.clone(),
            fetched_at_ms: now_ms,
            content_hash: content_hash.clone(),
            scenes: scenes.clone(),
        };
        if let Some(dir) = &self.cache_dir {
            let body = format!(
                "{}\n",
                serde_json::to_string_pretty(&entry)
                    .map_err(|_| CloudConfigError::new("序列化云场景缓存失败"))?
            );
            if let Err(error) =
                write_atomic_private(&scenes_cache_path(dir), body.as_bytes(), "cloud-scenes")
            {
                crate::logging::warn(
                    "cloud-config",
                    &format!("写入云场景缓存失败：{}", error.message),
                );
            }
        }
        self.cached = Some(entry);
        Ok(ScenesRefreshOutcome {
            scenes,
            changed,
            fetched_at_ms: now_ms,
            content_hash,
        })
    }

    pub fn recommended_scenes(&self, locale: Locale) -> Vec<RecommendedScene> {
        match &self.cached {
            Some(entry) if entry.endpoint_origin == self.endpoint_origin => {
                extract_recommended_scenes(&entry.scenes, locale)
            }
            _ => Vec::new(),
        }
    }
}

/// 损坏、超限、版本不符或源地址不匹配的缓存一律 fail-safe 返回 `None`。
pub fn read_scenes_cache_fail_safe(
    config_dir: &Path,
    expected_origin: &str,
) -> Option<Vec<ClientSceneConfig>> {
    read_scenes_cache_entry(config_dir, expected_origin).map(|entry| entry.scenes)
}

fn read_scenes_cache_entry(config_dir: &Path, expected_origin: &str) -> Option<StoredScenesCache> {
    let path = scenes_cache_path(config_dir);
    let bytes =
        read_bounded_regular_file(&path, CLIENT_SCENES_MAX_RESPONSE_BYTES as u64, "云场景缓存")
            .ok()??;
    let mut parsed: StoredScenesCache = serde_json::from_slice(&bytes).ok()?;
    if parsed.version != CLIENT_SCENES_CACHE_VERSION
        || parsed.endpoint_origin != expected_origin
        || parsed.fetched_at_ms <= 0
    {
        return None;
    }
    parsed.scenes = parsed
        .scenes
        .into_iter()
        .filter_map(sanitize_scene_config)
        .take(MAX_SCENES)
        .collect();
    parsed.content_hash = compute_scenes_hash(&parsed.scenes);
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;
    use crate::http::HttpResponse;

    struct RecordingTransport {
        requests: Arc<Mutex<Vec<HttpRequest>>>,
        responses: Arc<Mutex<Vec<Result<HttpResponse, String>>>>,
    }

    impl RecordingTransport {
        fn with_responses(list: Vec<Result<HttpResponse, String>>) -> Self {
            Self {
                requests: Arc::new(Mutex::new(Vec::new())),
                responses: Arc::new(Mutex::new(list)),
            }
        }
    }

    impl HttpTransport for RecordingTransport {
        fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push(request.clone());
            self.responses.lock().unwrap().remove(0)
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "nibi-gpui-cloud-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn ok_json(value: &Value) -> Result<HttpResponse, String> {
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: serde_json::to_vec(value).unwrap(),
        })
    }

    #[test]
    fn client_config_omits_credentials_respects_ttl_and_falls_back_on_error() {
        let transport = RecordingTransport::with_responses(vec![
            ok_json(&json!({
                "code": 0,
                "data": {
                    "configs": {
                        "pluginStoreOrder": {
                            "code": {
                                "categoryOrder": ["dev", "dev", "ops"],
                                "pluginOrder": { "dev": ["a", "b", "a"] }
                            }
                        },
                        "uiPluginRecommendations": [
                            { "pluginId": "p1", "surfaceId": "s1" },
                            { "pluginId": "  ", "surfaceId": "s2" }
                        ]
                    }
                }
            })),
            Err("network down".to_owned()),
        ]);

        let mut client = ClientConfigClient::new().with_ttl_ms(10_000);
        // 开源版未配置端点时默认关闭，不发请求
        assert!(normalize_cloud_origin("", false).is_err());
        assert!(ClientScenesStore::new("", None).is_err());

        let first = client
            .get_snapshot(
                &transport,
                "https://cloud.example.com",
                "4.2.0",
                "linux-x64",
                1_000,
                false,
            )
            .expect("first fetch");
        assert!(!first.from_cache);
        assert!(!first.stale);
        assert_eq!(first.snapshot.ui_plugin_recommendations.len(), 1);
        assert_eq!(
            first
                .snapshot
                .plugin_store_order
                .as_ref()
                .unwrap()
                .code
                .as_ref()
                .unwrap()
                .category_order,
            vec!["dev", "ops"]
        );

        // 断言零用户凭据、超时 15s（与强更 2s 解耦）
        let req = transport.requests.lock().unwrap()[0].clone();
        assert!(req.headers.is_empty());
        assert_eq!(req.timeout_secs, CLIENT_CONFIG_REQUEST_TIMEOUT_SECS);
        assert_ne!(
            req.timeout_secs,
            crate::force_update::FORCE_UPDATE_CONFIG_TIMEOUT_SECS
        );

        // TTL 命中不再发起请求
        let hit = client
            .get_snapshot(
                &transport,
                "https://cloud.example.com",
                "4.2.0",
                "linux-x64",
                5_000,
                false,
            )
            .expect("cache hit");
        assert!(hit.from_cache);
        assert!(!hit.stale);
        assert_eq!(transport.requests.lock().unwrap().len(), 1);

        // 过期后失败：降级保留旧快照并标 stale
        let degraded = client
            .get_snapshot(
                &transport,
                "https://cloud.example.com",
                "4.2.0",
                "linux-x64",
                12_000,
                false,
            )
            .expect("degraded");
        assert!(degraded.from_cache);
        assert!(degraded.stale);
        assert!(degraded.error.is_some());
        assert_eq!(degraded.snapshot.ui_plugin_recommendations.len(), 1);

        // 另一源地址不能复用旧源缓存，也不得返回非零 code
        assert!(parse_client_config_snapshot(&json!({"code": 500, "data": {}})).is_err());
        assert!(normalize_cloud_origin("http://cloud.example.com", false).is_err());
        assert!(normalize_cloud_origin("javascript:alert(1)", false).is_err());
        assert!(normalize_cloud_origin("https://user:pass@cloud.example.com", false).is_err());
        assert!(normalize_cloud_origin("https://cloud.example.com?token=1", false).is_err());

        let cross_origin = RecordingTransport::with_responses(vec![Err("offline".to_owned())]);
        assert!(
            client
                .get_snapshot(
                    &cross_origin,
                    "https://other.example.com",
                    "4.2.0",
                    "linux-x64",
                    5_000,
                    false
                )
                .is_err()
        );
    }

    #[test]
    fn client_scenes_swr_sanitizes_urls_and_handles_corrupt_cache() {
        let dir = temp_dir("scenes");
        let payload = json!({
            "code": 0,
            "msg": "ok",
            "data": [{
                "namespace": "desktop",
                "scene": "draft-suggestion",
                "updated_at": 1760000000,
                "options": {
                    "prompts": {
                        "id": "prompts",
                        "type": "prompt",
                        "contents": {},
                        "items": [{
                            "id": "daily-summary",
                            "type": "prompt",
                            "labels": { "cn": "写日报", "en": "Daily Report" },
                            "descs": { "cn": "汇总今日提交\u{0007}", "en": "Summarize commits" },
                            "contents": { "cn": "请总结今天的提交", "en": "Summarize today's commits" },
                            "on_finish": "NAVIGATE:AUTOMATIONS",
                            "img": "calendar-clock",
                            "imgs": {
                                "cn": "javascript:alert(1)",
                                "en": "https://cdn.example.com/icon.png"
                            },
                            "share_urls": {
                                "evil": "data:text/html,<script>",
                                "insecure": "http://example.com/a",
                                "safe": "https://share.example.com/scenes/1"
                            },
                            "defaults": {
                                "plugins": ["pl-git"]
                            }
                        }, {
                            "id": "bad-icon",
                            "type": "prompt",
                            "labels": { "en": "Bad Icon" },
                            "contents": { "en": "Hello" },
                            "img": "../evil.svg"
                        }]
                    },
                    "plugins": {
                        "id": "plugins",
                        "type": "plugin",
                        "contents": {},
                        "items": [{
                            "id": "pl-git",
                            "type": "plugin",
                            "labels": { "cn": "Git 助手", "en": "Git Helper" },
                            "contents": { "en": "nibi.git" }
                        }]
                    }
                }
            }]
        });

        let transport =
            RecordingTransport::with_responses(vec![ok_json(&payload), ok_json(&payload)]);
        let mut store = ClientScenesStore::new("https://cloud.example.com", Some(dir.clone()))
            .expect("store")
            .with_ttl_ms(10_000);
        assert!(store.read_swr(1_000).needs_revalidate);

        let refreshed = store.refresh(&transport, 1_000).expect("refresh");
        assert!(refreshed.changed);
        // 断言无用户凭据
        assert!(transport.requests.lock().unwrap()[0].headers.is_empty());

        // 断言缓存文件不含虚构的 config_version 字段，且 Unix 权限为 0600
        let raw_cache = fs::read_to_string(scenes_cache_path(&dir)).expect("read cache");
        assert!(!raw_cache.contains("config_version"));
        assert!(!raw_cache.contains("configVersion"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(scenes_cache_path(&dir))
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // 危险 URL 与非法图标名已过滤
        let item = &refreshed.scenes[0].options["prompts"]
            .items
            .as_ref()
            .unwrap()[0];
        assert_eq!(item.imgs.as_ref().unwrap().cn, None);
        assert_eq!(
            item.imgs.as_ref().unwrap().en.as_deref(),
            Some("https://cdn.example.com/icon.png")
        );
        let share_urls = item.share_urls.as_ref().unwrap();
        assert!(!share_urls.contains_key("evil"));
        assert!(!share_urls.contains_key("insecure"));
        assert!(share_urls.contains_key("safe"));
        let bad_icon_item = &refreshed.scenes[0].options["prompts"]
            .items
            .as_ref()
            .unwrap()[1];
        assert_eq!(bad_icon_item.img, None);

        // 推荐场景映射
        let rec_zh = store.recommended_scenes(Locale::ZhCn);
        assert_eq!(rec_zh[0].title, "写日报");
        assert_eq!(rec_zh[0].description.as_deref(), Some("汇总今日提交"));
        assert!(rec_zh[0].action_navigate_automations);
        assert_eq!(rec_zh[0].suggested_plugin_id.as_deref(), Some("nibi.git"));
        let rec_en = store.recommended_scenes(Locale::EnUs);
        assert_eq!(rec_en[0].title, "Daily Report");

        // TTL 内 fresh；过期后返回陈旧值 + needs_revalidate = true
        let fresh = store.read_swr(5_000);
        assert!(!fresh.stale);
        assert!(!fresh.needs_revalidate);
        let stale = store.read_swr(12_000);
        assert!(stale.stale);
        assert!(stale.needs_revalidate);
        assert_eq!(stale.scenes.len(), 1);

        // 内容不变刷新时 changed == false
        let again = store.refresh(&transport, 12_000).expect("refresh again");
        assert!(!again.changed);

        // 跨进程重新加载磁盘缓存
        let reloaded = ClientScenesStore::new("https://cloud.example.com", Some(dir.clone()))
            .expect("reloaded");
        assert_eq!(reloaded.read_swr(15_000).scenes.len(), 1);

        // 不同源地址隔离缓存
        let other_origin =
            ClientScenesStore::new("https://other.example.com", Some(dir.clone())).expect("other");
        assert!(other_origin.read_swr(15_000).scenes.is_empty());

        // 缓存损坏 fail-safe
        fs::write(scenes_cache_path(&dir), b"not-json").expect("corrupt");
        let after_corrupt = ClientScenesStore::new("https://cloud.example.com", Some(dir.clone()))
            .expect("after corrupt");
        assert!(after_corrupt.read_swr(15_000).scenes.is_empty());

        // 超大缓存 fail-safe
        let oversized = fs::File::create(scenes_cache_path(&dir)).expect("create oversized");
        oversized
            .set_len(CLIENT_SCENES_MAX_RESPONSE_BYTES as u64 + 1)
            .expect("set_len");
        assert!(read_scenes_cache_fail_safe(&dir, "https://cloud.example.com").is_none());

        // 符号链接（含悬空 symlink）fail-safe 拒绝
        #[cfg(unix)]
        {
            let target = dir.join("real-target.json");
            fs::write(&target, b"{}").expect("write target");
            let cache_path = scenes_cache_path(&dir);
            let _ = fs::remove_file(&cache_path);
            std::os::unix::fs::symlink(&target, &cache_path).expect("symlink");
            assert!(read_scenes_cache_fail_safe(&dir, "https://cloud.example.com").is_none());
            let _ = fs::remove_file(&target);
            assert!(read_scenes_cache_fail_safe(&dir, "https://cloud.example.com").is_none());
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
