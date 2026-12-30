//! NIBI 自有平台层（本地路径、加密凭据、可选自托管 OIDC 与 MCP OAuth）。
//!
//! 本 crate 只放纯逻辑与本地 IO，不依赖 kernel-api，也不读全局 `process.env`（调用方注入），
//! 因此可以在没有桌面壳、没有网络、没有真实 `~/.nibi` 的单测里跑全判定表。
//!
//! 当前范围：
//! - [`paths`]：`.nibi` 数据根、`NIBI_*` env、凭据/钥匙/会话库路径；
//! - [`credentials`]：`enc:v2:` 信封、每安装随机钥匙、v1 读取与惰性迁移、丢钥匙 fail-closed；
//! - [`device_flow`]：可选自托管 OIDC Device Authorization Grant 的协议层与轮询（无内置官方默认域名）；
//! - [`mcp_oauth`]：MCP 服务器的 OAuth（RFC 9728/8414 发现、`client_credentials`、`refresh_token`
//!   换新、共享凭据里的记录形状），HTTP 同样由调用方注入；
//! - [`paid_plugin`]：开源版无付费插件锁，提供兼容的直通门禁接口。

pub mod credentials;
pub mod device_flow;
pub mod license_store;
pub mod mcp_oauth;
pub mod paid_plugin;
pub mod paths;
