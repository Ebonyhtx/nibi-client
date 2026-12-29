//! 网络出口的唯一入口（docs/specs/rust-cli/README.md §4，细则见 docs/specs/rust-cli/model.md §2）。
//!
//! 模型请求、WebFetch、MCP HTTP、插件下载、OAuth、账号 API 都经这里发出：
//!
//! - [`Egress`]：持有出口策略 [`NetworkPolicy`] 与按它构造的 HTTP 客户端。策略整份热替换
//!   （R4 快照），每个请求开始时读一次快照；以后要给所有请求加 header，只改策略。代理、不走代理的规则
//!   （[`NoProxy`]）与根证书（[`TrustRoots`]）由入口按环境变量算出（docs/specs/rust-cli/config.md §2.4），
//!   net 不读进程环境。
//! - [`HttpRequest`] / [`HttpResponse`]：发送请求、按块读取响应字节流。上层不接触 reqwest。
//! - [`sse`]：SSE 解码（复制自 `apps/nibi-cli-rust/crates/model/src/sse.rs`）。
//! - [`uds`]：本机的 Unix 域套接字（跨会话的收件箱，docs/specs/rust-cli/cross-session.md §2.1）。
//! - [`retry`]：与协议无关的退避策略、Retry-After 与 `x-should-retry` 解析。哪些错误可以重试由
//!   协议适配器决定（例如 Anthropic 的 `overloaded_error`）。
//! - [`timeout`]：每种请求的单次超时（只等响应头），按服务各有来源，只定义在这里（F58）。
//! - [`websocket`]：WebSocket 客户端（Monitor 的 ws 来源，docs/specs/rust-cli/tools-more.md §19.7，F83），经
//!   [`Egress::websocket`] 用同一个 HTTP 客户端升级。
//!
//! 审计日志只记方法、脱敏后的 URL、状态码与耗时；header 值不进日志，错误文本按值脱敏
//! （`nibi_kernel_base::redact`）。

mod android_trust;
mod egress;
mod error;
pub mod header;
mod http;
pub mod local;
mod no_proxy;
pub mod retry;
mod roots;
mod sha1;
pub mod sse;
pub mod tcp;
pub mod timeout;
pub mod uds;
pub mod websocket;

pub use bytes::Bytes;
pub use egress::{Egress, EgressObserver, NetworkPolicy};
pub use error::NetError;
pub use http::{HeaderValue, HttpRequest, HttpResponse, Method, ResponseHeaders};
pub use no_proxy::NoProxy;
pub use roots::{CaBundle, TrustRoots};

/// SHA-1 摘要（仅用于 RFC 6455 WebSocket 握手 `Sec-WebSocket-Accept` 等非安全用途，复用 [`sha1`] 实现）。
pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    sha1::digest(data)
}

/// RFC 6455 §4.2.2 服务端握手 `Sec-WebSocket-Accept` 计算（复用 [`websocket::accept_key`]）。
pub fn websocket_accept(key: &str) -> String {
    websocket::accept_key(key)
}
