//! 分享导入的本地状态（NIBI 的 `sharedContextImport` 快照字段与 `discardSharedContext`）。
//!
//! 形状对齐 NIBI 的 `sharedContextImportV2StateSchema`（`contextId` / `title` / `shareUrl` /
//! `status`）。存储是 `session_entry`（`type = "v4/shared_context_import"`），Node 与 Rust 导入
//! 共用同一形状；读写经 `SessionStore` 的前端记录端口（`session_entry` 的同一张表）。

use serde::{Deserialize, Serialize};

/// 一个会话的分享导入状态（`pending` / `reserved` / `attached` / `discarded`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedContextImportState {
    pub context_id: String,
    pub title: String,
    pub share_url: String,
    /// `pending` / `reserved` / `attached` / `discarded`（NIBI 的四个值）。
    pub status: String,
}

/// 首次发送附加共享上下文所需的载荷：正文（模型上下文里的 Meta 消息）、provenance（去掉正文）
/// 与更新后的快照状态（缺标题/分享地址时为 None，但状态写入照常发生）。
#[derive(Debug, Clone, PartialEq)]
pub struct SharedContextAttach {
    pub markdown: String,
    pub provenance: serde_json::Value,
    pub state: Option<SharedContextImportState>,
}
