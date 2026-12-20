//! app 动作子模块（W0-01）：按内核/会话/设置/面板/文件/Git/工作流/Composer 分组。

mod account;
mod app_control;
pub(in crate::app) mod automations;
mod changes;
mod composer;
pub(in crate::app) mod extensions;
mod files;
mod git;
mod kernel;
mod launch;
mod native_shell;
mod panels;
mod resources;
mod session;
mod settings;
mod settings_integration;
mod subagents;
pub(in crate::app) mod tasks;
mod terminal;
mod turns;
mod workflows;
mod workspace;
mod worktree;
