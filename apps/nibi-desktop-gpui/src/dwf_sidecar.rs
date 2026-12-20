//! DWF（动态工作流）Node sidecar 的启动配置（W2-05）。
//!
//! 运行时的 TS 编译器/沙箱/journal 仍住在 Node 侧车（路线 C），由 Rust 内核
//! `SidecarEngine` 按 `NIBI_DWF_ENGINE_CMD`（JSON `{command,args,env}`）惰性拉起并监督。
//! 原生壳没有 Electron 自带 Node，因此要在拉起内核子进程前把可用的 Node + `nibi.cjs`
//! 打包成同一条命令注入；同时把随包 `dynamic-workflows` 技能目录经
//! `NIBI_BUNDLED_SKILLS_DIR` 交给内核，`/workflow` 展开后模型才加载得到技能。
//!
//! 优先级与 fail-closed：
//! - 用户/宿主已设 `NIBI_DWF_ENGINE_CMD` 时原样保留（不覆盖显式配置）；
//! - 否则依次解析显式 `NIBI_DWF_ENGINE_BUNDLE`、随包 `resources/nibi/nibi.cjs`（macOS 额外
//!   `../Resources/nibi/nibi.cjs`）、源码树 `apps/nibi-cli/packages/cli/dist/nibi.cjs`；
//! - Node 可执行文件依次取 `NIBI_NODE_BINARY`、随包 `node-runtime/node[.exe]`、PATH 上的
//!   `node`/`node.exe`；找不到任何可用组合时不注入变量（内核侧 DWF 命令按
//!   `capabilityUnsupported` 降级，不阻断 App 启动）。
//!
//! 监督仍归内核：`dwf_engine_client.rs` 独占 sidecar 进程的读线程/stdin 锁/退出回收，
//! 进程异常退出后下一次调用自动重启。原生壳只负责启动配置与日志，不另起第二份 sidecar。

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

/// 内核识别的 sidecar 启动命令环境变量（JSON `{command,args,env}`）。
pub const DWF_ENGINE_CMD_ENV: &str = "NIBI_DWF_ENGINE_CMD";
/// 随包内置技能根目录（`packages/bundled-skills/skills`）。
pub const BUNDLED_SKILLS_DIR_ENV: &str = "NIBI_BUNDLED_SKILLS_DIR";
/// 显式指定 `nibi.cjs` 路径（开发/测试用）。
pub const DWF_ENGINE_BUNDLE_ENV: &str = "NIBI_DWF_ENGINE_BUNDLE";
/// Node 可执行文件覆盖。
pub const NODE_BINARY_ENV: &str = "NIBI_NODE_BINARY";
/// sidecar 的隐藏子命令名（与 `apps/nibi-cli` 的 `dwf-engine-command.ts` 同值）。
pub const DWF_ENGINE_SUBCOMMAND: &str = "__nibi-dwf-engine";
const BUNDLE_NAME: &str = "nibi.cjs";

/// 解析后的注入值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DwfChildEnv {
    /// `NIBI_DWF_ENGINE_CMD` 的 JSON 文本（仅当需要由本端构造时）。
    pub engine_cmd_json: Option<String>,
    /// `NIBI_BUNDLED_SKILLS_DIR` 的绝对路径。
    pub bundled_skills_dir: Option<PathBuf>,
}

/// 解析外部环境输入（便于测试注入，不直接读进程环境）。
#[derive(Debug, Clone, Default)]
pub struct SidecarEnvInputs {
    pub configured_engine_cmd: Option<String>,
    pub configured_bundle: Option<String>,
    pub configured_node: Option<String>,
    pub path_env: Option<String>,
}

/// 描述一次解析的结论，供日志与测试使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSidecar {
    pub node: PathBuf,
    pub bundle: PathBuf,
}

/// 为内核子进程追加 DWF 相关环境变量；仅在找到完整组合时写入，不覆盖既有显式配置。
pub fn apply_child_env(command: &mut Command) {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    let inputs = SidecarEnvInputs {
        configured_engine_cmd: std::env::var(DWF_ENGINE_CMD_ENV).ok(),
        configured_bundle: std::env::var(DWF_ENGINE_BUNDLE_ENV).ok(),
        configured_node: std::env::var(NODE_BINARY_ENV).ok(),
        path_env: std::env::var("PATH").ok(),
    };
    let env = resolve_child_env(&inputs, exe_dir.as_deref(), cwd.as_deref());
    if let Some(engine_cmd) = env.engine_cmd_json {
        crate::logging::info("dwf", &format!("已为内核配置 DWF sidecar：{engine_cmd}"));
        command.env(DWF_ENGINE_CMD_ENV, engine_cmd);
    } else if !has_text(inputs.configured_engine_cmd.as_deref()) {
        crate::logging::warn(
            "dwf",
            "未找到可用的 Node/nibi.cjs，工作流引擎能力将以 capabilityUnsupported 降级",
        );
    }
    if let Some(dir) = env.bundled_skills_dir {
        crate::logging::info("dwf", &format!("内置技能目录：{}", dir.display()));
        command.env(BUNDLED_SKILLS_DIR_ENV, dir);
    }
}

/// 纯函数：根据输入与候选目录解析要注入的环境。不读进程环境、不改全局状态。
pub fn resolve_child_env(
    inputs: &SidecarEnvInputs,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
) -> DwfChildEnv {
    let bundle = resolve_bundle(inputs.configured_bundle.as_deref(), exe_dir, cwd);
    let bundled_skills_dir = resolve_bundled_skills_dir(bundle.as_deref(), exe_dir, cwd);
    let engine_cmd_json = if has_text(inputs.configured_engine_cmd.as_deref()) {
        None
    } else {
        bundle
            .as_deref()
            .and_then(|bundle| {
                resolve_node(
                    inputs.configured_node.as_deref(),
                    exe_dir,
                    inputs.path_env.as_deref(),
                )
                .map(|node| ResolvedSidecar {
                    node,
                    bundle: bundle.to_path_buf(),
                })
            })
            .map(|resolved| sidecar_command_json(&resolved.node, &resolved.bundle))
    };
    DwfChildEnv {
        engine_cmd_json,
        bundled_skills_dir,
    }
}

/// 构造内核 `SidecarCommand::parse` 接受的 JSON。
pub fn sidecar_command_json(node: &Path, bundle: &Path) -> String {
    json!({
        "command": node.to_string_lossy(),
        "args": [bundle.to_string_lossy(), DWF_ENGINE_SUBCOMMAND],
    })
    .to_string()
}

fn has_text(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.trim().is_empty())
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

fn resolve_bundle(
    configured: Option<&str>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(configured) = configured.map(str::trim).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(configured);
        return path.is_file().then(|| strip_verbatim_prefix(&path));
    }
    if let Some(dir) = exe_dir {
        for candidate in packaged_bundle_candidates(dir) {
            if candidate.is_file() {
                return Some(strip_verbatim_prefix(&candidate));
            }
        }
    }
    for root in search_roots(cwd, exe_dir) {
        let candidate = root
            .join("apps")
            .join("nibi-cli")
            .join("packages")
            .join("cli")
            .join("dist")
            .join(BUNDLE_NAME);
        if candidate.is_file() {
            return Some(strip_verbatim_prefix(&candidate));
        }
    }
    None
}

fn packaged_bundle_candidates(exe_dir: &Path) -> Vec<PathBuf> {
    #[allow(unused_mut)]
    let mut candidates = vec![
        exe_dir.join("resources").join("nibi").join(BUNDLE_NAME),
        exe_dir.join("resources").join("cli").join(BUNDLE_NAME),
    ];
    #[cfg(target_os = "macos")]
    candidates.push(
        exe_dir
            .join("..")
            .join("Resources")
            .join("nibi")
            .join(BUNDLE_NAME),
    );
    // 单元测试在 Linux/macOS 也验证 macOS 布局时用不到；保留平台相关候选即可。
    candidates
}

fn resolve_node(
    configured: Option<&str>,
    exe_dir: Option<&Path>,
    path_env: Option<&str>,
) -> Option<PathBuf> {
    if let Some(configured) = configured.map(str::trim).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(strip_verbatim_prefix(&path));
        }
        // 允许显式配置的是 PATH 上的命令名（如 `node`）。
        if !path.is_absolute()
            && let Some(found) = find_on_path(configured, path_env)
        {
            return Some(found);
        }
        return None;
    }
    if let Some(dir) = exe_dir {
        let name = node_executable_name();
        for candidate in [
            dir.join("resources")
                .join("nibi")
                .join("node-runtime")
                .join(name),
            dir.join("resources").join("node").join(name),
            dir.join("resources").join(name),
        ] {
            if candidate.is_file() {
                return Some(strip_verbatim_prefix(&candidate));
            }
        }
        #[cfg(target_os = "macos")]
        {
            let name = node_executable_name();
            let candidate = dir
                .join("..")
                .join("Resources")
                .join("nibi")
                .join("node-runtime")
                .join(name);
            if candidate.is_file() {
                return Some(strip_verbatim_prefix(&candidate));
            }
        }
    }
    find_on_path("node", path_env)
}

fn node_executable_name() -> &'static str {
    if cfg!(windows) { "node.exe" } else { "node" }
}

fn find_on_path(name: &str, path_env: Option<&str>) -> Option<PathBuf> {
    let path_env = path_env?;
    let binary = if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(&binary);
        if candidate.is_file() {
            return Some(strip_verbatim_prefix(&candidate));
        }
    }
    None
}

fn resolve_bundled_skills_dir(
    bundle: Option<&Path>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(bundle) = bundle
        && let Some(parent) = bundle.parent()
    {
        let packaged = parent
            .join("packages")
            .join("bundled-skills")
            .join("skills");
        if packaged.is_dir() {
            return Some(strip_verbatim_prefix(&packaged));
        }
    }
    if let Some(dir) = exe_dir {
        #[allow(unused_mut)]
        let mut candidates = vec![
            dir.join("resources")
                .join("nibi")
                .join("packages")
                .join("bundled-skills")
                .join("skills"),
        ];
        #[cfg(target_os = "macos")]
        candidates.push(
            dir.join("..")
                .join("Resources")
                .join("nibi")
                .join("packages")
                .join("bundled-skills")
                .join("skills"),
        );
        for candidate in candidates {
            if candidate.is_dir() {
                return Some(strip_verbatim_prefix(&candidate));
            }
        }
    }
    for root in search_roots(cwd, exe_dir) {
        let candidate = root
            .join("apps")
            .join("nibi-cli")
            .join("packages")
            .join("bundled-skills")
            .join("skills");
        if candidate.is_dir() {
            return Some(strip_verbatim_prefix(&candidate));
        }
    }
    None
}

fn search_roots(cwd: Option<&Path>, exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(cwd) = cwd {
        roots.extend(cwd.ancestors().map(Path::to_path_buf));
    }
    if let Some(exe_dir) = exe_dir {
        roots.extend(exe_dir.ancestors().map(Path::to_path_buf));
    }
    roots
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::Value;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nibi-dwf-sidecar-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn packaged_layout_resolves_node_bundle_and_skills() {
        let root = temp_dir("packaged");
        let exe_dir = root.join("bin");
        let nibi_dir = exe_dir.join("resources").join("nibi");
        fs::create_dir_all(&nibi_dir).expect("nibi dir");
        let bundle = nibi_dir.join("nibi.cjs");
        fs::write(&bundle, "// bundle").expect("bundle");
        let node = nibi_dir.join("node-runtime").join(node_executable_name());
        fs::create_dir_all(node.parent().expect("node parent")).expect("node dir");
        fs::write(&node, "").expect("node");
        let skills = nibi_dir
            .join("packages")
            .join("bundled-skills")
            .join("skills");
        fs::create_dir_all(&skills).expect("skills");

        let env = resolve_child_env(&SidecarEnvInputs::default(), Some(&exe_dir), None);
        let json = env.engine_cmd_json.expect("engine cmd");
        let parsed: Value = serde_json::from_str(&json).expect("json");
        assert_eq!(parsed["command"], node.to_string_lossy().as_ref());
        assert_eq!(parsed["args"][0], bundle.to_string_lossy().as_ref());
        assert_eq!(parsed["args"][1], DWF_ENGINE_SUBCOMMAND);
        assert_eq!(env.bundled_skills_dir, Some(skills));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dev_layout_finds_cli_dist_and_bundled_skills() {
        let root = temp_dir("dev");
        let cli_dist = root
            .join("apps")
            .join("nibi-cli")
            .join("packages")
            .join("cli")
            .join("dist");
        fs::create_dir_all(&cli_dist).expect("dist");
        let bundle = cli_dist.join("nibi.cjs");
        fs::write(&bundle, "// bundle").expect("bundle");
        let skills = root
            .join("apps")
            .join("nibi-cli")
            .join("packages")
            .join("bundled-skills")
            .join("skills");
        fs::create_dir_all(&skills).expect("skills");
        let node = root.join(node_executable_name());
        fs::write(&node, "").expect("node");
        let nested = root.join("apps").join("nibi-desktop-gpui");

        let env = resolve_child_env(
            &SidecarEnvInputs {
                configured_node: Some(node.to_string_lossy().into_owned()),
                ..SidecarEnvInputs::default()
            },
            None,
            Some(&nested),
        );
        let json = env.engine_cmd_json.expect("engine cmd");
        let parsed: Value = serde_json::from_str(&json).expect("json");
        assert_eq!(parsed["args"][0], bundle.to_string_lossy().as_ref());
        assert_eq!(parsed["args"][1], DWF_ENGINE_SUBCOMMAND);
        assert!(
            parsed["command"]
                .as_str()
                .is_some_and(|path| !path.is_empty())
        );
        assert_eq!(env.bundled_skills_dir, Some(skills));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn explicit_engine_cmd_is_preserved_and_missing_node_degrades() {
        let root = temp_dir("explicit");
        let bundle = root.join(BUNDLE_NAME);
        fs::write(&bundle, "// bundle").expect("bundle");
        let node = root.join(node_executable_name());
        fs::write(&node, "").expect("node");

        let preserved = resolve_child_env(
            &SidecarEnvInputs {
                configured_engine_cmd: Some("{\"command\":\"custom\"}".to_owned()),
                configured_bundle: Some(bundle.to_string_lossy().into_owned()),
                configured_node: Some(node.to_string_lossy().into_owned()),
                path_env: None,
            },
            None,
            None,
        );
        assert!(preserved.engine_cmd_json.is_none());

        let missing_node = resolve_child_env(
            &SidecarEnvInputs {
                configured_bundle: Some(bundle.to_string_lossy().into_owned()),
                configured_node: Some("definitely-missing-node".to_owned()),
                path_env: Some(String::new()),
                ..SidecarEnvInputs::default()
            },
            None,
            None,
        );
        assert!(missing_node.engine_cmd_json.is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn explicit_bundle_and_node_override_wins() {
        let root = temp_dir("override");
        let bundle = root.join("custom.cjs");
        fs::write(&bundle, "// bundle").expect("bundle");
        let node = root.join(node_executable_name());
        fs::write(&node, "").expect("node");
        let env = resolve_child_env(
            &SidecarEnvInputs {
                configured_bundle: Some(bundle.to_string_lossy().into_owned()),
                configured_node: Some(node.to_string_lossy().into_owned()),
                ..SidecarEnvInputs::default()
            },
            None,
            None,
        );
        let json = env.engine_cmd_json.expect("engine cmd");
        let parsed: Value = serde_json::from_str(&json).expect("json");
        assert_eq!(parsed["command"], node.to_string_lossy().as_ref());
        assert_eq!(parsed["args"][0], bundle.to_string_lossy().as_ref());
        let _ = fs::remove_dir_all(root);
    }
}
