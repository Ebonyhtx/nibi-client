//! DWF（动态工作流）内核环境配置（W2-05，Wave 5B 收口为纯 Rust 默认引擎）。
//!
//! 内核 `nibi-rs` 已内置纯 Rust [`RustWorkflowEngine`] 并作为缺省工作流引擎，因此原生壳
//! 默认**不再**自动扫描 `node` / `nibi.cjs` 或注入 `NIBI_DWF_ENGINE_CMD`；同时仍会无条件
//! 解析随包 `dynamic-workflows` 技能目录并经 `NIBI_BUNDLED_SKILLS_DIR` 交给内核，确保
//! `/workflow` 展开后模型仍可加载内置技能。
//!
//! 遗留 Node sidecar 仅在显式 opt-in 时启用：
//! - 用户/宿主已设 `NIBI_DWF_ENGINE_CMD`（非空）时原样保留（不覆盖显式配置）；
//! - 否则仅当 `NIBI_DWF_LEGACY_NODE_SIDECAR` 为真值（`1` 或 `true`，去空白、大小写不敏感）时，
//!   才解析 `NIBI_DWF_ENGINE_BUNDLE` / 随包 `nibi.cjs` / 源码树 `apps/nibi-cli/packages/cli/dist/nibi.cjs`
//!   与 `NIBI_NODE_BINARY` / 随包 Node / PATH 上的 `node` 并注入 `NIBI_DWF_ENGINE_CMD`；
//! - 默认或非真值时直接留空，不扫描 Node、也不因缺少 Node 打印误报警。
//!
//! 监督仍归内核：`dwf_engine_client.rs` 独占 sidecar 进程的读线程/stdin 锁/退出回收，
//! 原生壳只负责启动配置与日志，不另起第二份 sidecar。

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

/// 内核识别的 sidecar 启动命令环境变量（JSON `{command,args,env}`）。
pub const DWF_ENGINE_CMD_ENV: &str = "NIBI_DWF_ENGINE_CMD";
/// 显式开启遗留 Node DWF sidecar 自动探测的 opt-in 开关（仅 `1` 或 `true` 生效）。
pub const DWF_LEGACY_NODE_SIDECAR_ENV: &str = "NIBI_DWF_LEGACY_NODE_SIDECAR";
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
    /// `NIBI_DWF_ENGINE_CMD` 的 JSON 文本（仅在显式开启遗留 Node sidecar 且找到完整组合时）。
    pub engine_cmd_json: Option<String>,
    /// `NIBI_BUNDLED_SKILLS_DIR` 的绝对路径。
    pub bundled_skills_dir: Option<PathBuf>,
}

/// 解析外部环境输入（便于测试注入，不直接读进程环境）。
#[derive(Debug, Clone, Default)]
pub struct SidecarEnvInputs {
    pub configured_engine_cmd: Option<String>,
    pub legacy_node_sidecar: Option<String>,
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

/// 为内核子进程追加 DWF 相关环境变量。
///
/// 默认不注入 `NIBI_DWF_ENGINE_CMD`（走内核内置纯 Rust `RustWorkflowEngine`），仅在
/// `NIBI_DWF_LEGACY_NODE_SIDECAR` 显式为真值且未设置 `NIBI_DWF_ENGINE_CMD` 时构造 sidecar 命令；
/// `NIBI_BUNDLED_SKILLS_DIR` 始终独立解析并写入。
pub fn apply_child_env(command: &mut Command) {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    let inputs = SidecarEnvInputs {
        configured_engine_cmd: std::env::var(DWF_ENGINE_CMD_ENV).ok(),
        legacy_node_sidecar: std::env::var(DWF_LEGACY_NODE_SIDECAR_ENV).ok(),
        configured_bundle: std::env::var(DWF_ENGINE_BUNDLE_ENV).ok(),
        configured_node: std::env::var(NODE_BINARY_ENV).ok(),
        path_env: std::env::var("PATH").ok(),
    };
    let env = resolve_child_env(&inputs, exe_dir.as_deref(), cwd.as_deref());
    if let Some(engine_cmd) = env.engine_cmd_json {
        crate::logging::info(
            "dwf",
            &format!(
                "已按 {DWF_LEGACY_NODE_SIDECAR_ENV} 显式启用遗留 DWF Node sidecar：{engine_cmd}"
            ),
        );
        command.env(DWF_ENGINE_CMD_ENV, engine_cmd);
    } else if has_text(inputs.configured_engine_cmd.as_deref()) {
        crate::logging::info("dwf", "保留显式配置的 NIBI_DWF_ENGINE_CMD");
    } else if is_truthy_env(inputs.legacy_node_sidecar.as_deref()) {
        crate::logging::warn(
            "dwf",
            "已显式开启 NIBI_DWF_LEGACY_NODE_SIDECAR，但未找到可用的 Node/nibi.cjs，将回退内核内置纯 Rust DWF 引擎",
        );
    } else {
        crate::logging::info(
            "dwf",
            "默认使用内核内置纯 Rust DWF 引擎（RustWorkflowEngine），未注入 NIBI_DWF_ENGINE_CMD",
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
    let legacy_enabled = is_truthy_env(inputs.legacy_node_sidecar.as_deref());
    let engine_cmd_json = if has_text(inputs.configured_engine_cmd.as_deref()) || !legacy_enabled {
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

fn is_truthy_env(value: Option<&str>) -> bool {
    value.is_some_and(|text| {
        let trimmed = text.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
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
    fn default_mode_skips_auto_injecting_node_sidecar_and_keeps_skills() {
        let root = temp_dir("default-rust");
        let exe_dir = root.join("bin");
        let nibi_dir = exe_dir.join("resources").join("nibi");
        fs::create_dir_all(&nibi_dir).expect("nibi dir");
        fs::write(nibi_dir.join("nibi.cjs"), "// bundle").expect("bundle");
        let node = nibi_dir.join("node-runtime").join(node_executable_name());
        fs::create_dir_all(node.parent().expect("node parent")).expect("node dir");
        fs::write(&node, "").expect("node");
        let skills = nibi_dir
            .join("packages")
            .join("bundled-skills")
            .join("skills");
        fs::create_dir_all(&skills).expect("skills");

        let env = resolve_child_env(&SidecarEnvInputs::default(), Some(&exe_dir), None);
        assert!(env.engine_cmd_json.is_none());
        assert_eq!(env.bundled_skills_dir, Some(skills));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn packaged_layout_resolves_node_bundle_and_skills_when_legacy_opt_in() {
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

        let env = resolve_child_env(
            &SidecarEnvInputs {
                legacy_node_sidecar: Some("1".to_owned()),
                ..SidecarEnvInputs::default()
            },
            Some(&exe_dir),
            None,
        );
        let json = env.engine_cmd_json.expect("engine cmd");
        let parsed: Value = serde_json::from_str(&json).expect("json");
        assert_eq!(parsed["command"], node.to_string_lossy().as_ref());
        assert_eq!(parsed["args"][0], bundle.to_string_lossy().as_ref());
        assert_eq!(parsed["args"][1], DWF_ENGINE_SUBCOMMAND);
        assert_eq!(env.bundled_skills_dir, Some(skills));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dev_layout_finds_cli_dist_and_bundled_skills_when_legacy_opt_in() {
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
                legacy_node_sidecar: Some(" TRUE ".to_owned()),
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
    fn non_truthy_legacy_flag_never_injects_sidecar() {
        let root = temp_dir("falsy");
        let bundle = root.join(BUNDLE_NAME);
        fs::write(&bundle, "// bundle").expect("bundle");
        let node = root.join(node_executable_name());
        fs::write(&node, "").expect("node");

        for flag in ["", "0", "false", "FALSE", "yes", "on"] {
            let env = resolve_child_env(
                &SidecarEnvInputs {
                    legacy_node_sidecar: Some(flag.to_owned()),
                    configured_bundle: Some(bundle.to_string_lossy().into_owned()),
                    configured_node: Some(node.to_string_lossy().into_owned()),
                    ..SidecarEnvInputs::default()
                },
                None,
                None,
            );
            assert!(
                env.engine_cmd_json.is_none(),
                "flag {flag:?} should not enable legacy sidecar"
            );
        }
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
                legacy_node_sidecar: Some("1".to_owned()),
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
                legacy_node_sidecar: Some("true".to_owned()),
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
    fn explicit_bundle_and_node_override_wins_with_legacy_opt_in() {
        let root = temp_dir("override");
        let bundle = root.join("custom.cjs");
        fs::write(&bundle, "// bundle").expect("bundle");
        let node = root.join(node_executable_name());
        fs::write(&node, "").expect("node");
        let env = resolve_child_env(
            &SidecarEnvInputs {
                legacy_node_sidecar: Some("true".to_owned()),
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

    #[test]
    fn bundled_skills_dir_resolves_without_node_or_bundle() {
        let root = temp_dir("skills-only");
        let exe_dir = root.join("bin");
        let packaged_skills = exe_dir
            .join("resources")
            .join("nibi")
            .join("packages")
            .join("bundled-skills")
            .join("skills");
        fs::create_dir_all(&packaged_skills).expect("packaged skills");

        let packaged_env = resolve_child_env(&SidecarEnvInputs::default(), Some(&exe_dir), None);
        assert!(packaged_env.engine_cmd_json.is_none());
        assert_eq!(packaged_env.bundled_skills_dir, Some(packaged_skills));

        let dev_skills = root
            .join("apps")
            .join("nibi-cli")
            .join("packages")
            .join("bundled-skills")
            .join("skills");
        fs::create_dir_all(&dev_skills).expect("dev skills");
        let nested = root.join("apps").join("nibi-desktop-gpui");
        let dev_env = resolve_child_env(&SidecarEnvInputs::default(), None, Some(&nested));
        assert!(dev_env.engine_cmd_json.is_none());
        assert_eq!(dev_env.bundled_skills_dir, Some(dev_skills));
        let _ = fs::remove_dir_all(root);
    }
}
