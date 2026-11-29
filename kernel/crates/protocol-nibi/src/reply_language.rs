//! `session/readReplyLanguage`（docs/i18n/agent-reply-language.md 的 NIBI 对应）：
//! 内核收集当步 attachment 时向 Host 读 Agent 回复语言设置。
//!
//! Host 从内存同步应答，不做 IO；没有设置或不支持该设置的 Host（远端、Web）回答 null。
//! 独立方法与短超时让这次读取的耗时可控，不受其他反向请求排队影响；
//! 这里只做传输与校验：失败原样抛出，由 context 统一跳过本次公告（绝不当 null）。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use nibi_kernel_api::ids::SessionId;
use nibi_kernel_api::reply_language::ReplyLanguageSource;
use serde_json::json;

use crate::context::Context;

pub const METHOD: &str = "session/readReplyLanguage";
/// 共享包 `NIBI_REPLY_LANGUAGE_REQUEST_TIMEOUT_MS`：独立方法 + 短超时，不与其他反向请求排队。
const LIMIT: Duration = Duration::from_millis(2_000);
/// 共享包 `REPLY_LANGUAGE_MAX_LENGTH`：Host 的内存值由 Main 按 schema 校验，这里只防破窗。
const MAX_LENGTH: usize = 256;

/// Host 端的回复语言读取端口：`Context::peer.request` 反向请求，应答 `{ language }`。
pub struct HostReplyLanguage {
    context: Arc<Context>,
}

impl HostReplyLanguage {
    pub fn new(context: Arc<Context>) -> Self {
        Self { context }
    }
}

#[async_trait]
impl ReplyLanguageSource for HostReplyLanguage {
    async fn read(&self, session: &SessionId) -> Result<Option<String>, String> {
        let params = json!({ "sessionId": session.as_str() });
        let answer = tokio::time::timeout(LIMIT, self.context.peer.request(METHOD, &params))
            .await
            .map_err(|_| "reply language request timed out".to_owned())?
            .map_err(|error| error.message)?;
        let language = answer.get("language");
        let Some(language) = language else {
            return Err("reply language response is missing `language`".to_owned());
        };
        if language.is_null() {
            return Ok(None);
        }
        let Some(language) = language.as_str() else {
            return Err("reply language response is not a string".to_owned());
        };
        // Host 应答内存原值；schema 语义（trim 后非空、≤256）在这里复核，失败按读取失败跳过。
        let trimmed = language.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_LENGTH {
            return Err("reply language response failed validation".to_owned());
        }
        Ok(Some(trimmed.to_owned()))
    }
}

#[cfg(test)]
#[path = "reply_language_tests.rs"]
mod tests;
