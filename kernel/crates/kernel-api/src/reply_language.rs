//! Agent 回复语言的 Host 读取端口（`session/readReplyLanguage` 反向请求）。
//!
//! 语言不进 system prompt：内核收集当步 attachment 时向 Host 读当前设置，只以 `language`
//! 输入附件公告、值变化才追加。端口只有桌面 app-server 入口装上（经 `Context::peer.request`
//! 转给 Host）；CLI/TUI 不装，装了端口才读、没装不读。见 docs/i18n/agent-reply-language.md。

use async_trait::async_trait;

use crate::ids::SessionId;

/// Host 应答的三态之外的传输语义：`Ok(Some)` 是 Host 的当前设置；`Ok(None)` 是没有设置
/// （已公告语言时发一次清除公告）；`Err` 是读取失败（超时、断连、校验失败）——结果未知，
/// 收集方跳过本次公告，绝不当 [`None`]（否则同一值来回抖动、前缀不稳定）。
#[async_trait]
pub trait ReplyLanguageSource: Send + Sync {
    async fn read(&self, session: &SessionId) -> Result<Option<String>, String>;
}
