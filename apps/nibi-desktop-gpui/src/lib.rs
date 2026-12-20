//! NIBI Desktop（GPUI）库根：窗口层 `app` 与 Host/协议/平台/启动/日志模块。
//!
//! 二进制入口在 `src/main.rs`；库目标供集成测试（fake-kernel 契约、启动参数等）直接使用。

mod account;
pub mod app;
pub mod app_control;
mod artifact_data;
mod artifact_preview;
mod attachment_upload;
mod attachments;
mod commands;
mod credentials;
mod debug;
mod deletion;
mod documents;
mod files;
mod git;
mod git_checkpoint;
mod hooks;
pub mod host;
pub mod kernel;
pub mod launch;
pub mod logging;
mod mentions;
mod model;
mod models;
mod notifications;
pub mod paths;
mod plans;
pub mod platform;
mod project_storage;
mod prompt_history;
mod providers;
mod resources;
pub mod reverse;
mod settings;
pub mod single_instance;
mod storage;
mod subagents;
mod task_groups;
mod task_index;
pub mod terminal;
mod theme;
mod usage;
mod workflows;
mod workspace;
mod worktree;
mod worktree_service;
