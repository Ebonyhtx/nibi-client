//! 子进程环境的投影（shell-permissions.md §2.3）与 `SHELL` 的唯一来源（修复线 F58，README §4.1）。

use std::collections::BTreeMap;

use crate::LocalEnvironment;
use crate::shell::ShellConfig;

fn snapshot(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn environment(pairs: &[(&str, &str)]) -> LocalEnvironment {
    LocalEnvironment::new(None).with_shell(ShellConfig {
        env: snapshot(pairs).into(),
        ..ShellConfig::default()
    })
}

/// git、pdf、worktree 的子进程继承 `SHELL`，没有缺省值（继承进程环境）。以前没设时写成空串。
#[test]
fn git_children_get_shell_only_when_it_is_set() {
    let unset = environment(&[("PATH", "/usr/bin")]).git_env();
    assert_eq!(unset.get("SHELL"), None, "{unset:?}");
    let set = environment(&[("PATH", "/usr/bin"), ("SHELL", "/bin/zsh")]).git_env();
    assert_eq!(set.get("SHELL").map(String::as_str), Some("/bin/zsh"));
}

/// MCP stdio 服务器同样继承，没有 `/bin/sh` 的缺省值；配置的 `env` 在后。
#[test]
fn mcp_servers_get_shell_only_when_it_is_set() {
    let none = BTreeMap::new();
    let unset = crate::mcp::stdio::child_env(
        &snapshot(&[("PATH", "/usr/bin")]),
        &Default::default(),
        &none,
    );
    assert_eq!(unset.get("SHELL"), None, "{unset:?}");
    let set = crate::mcp::stdio::child_env(
        &snapshot(&[("SHELL", "/bin/zsh")]),
        &Default::default(),
        &none,
    );
    assert_eq!(set.get("SHELL").map(String::as_str), Some("/bin/zsh"));
    let configured = BTreeMap::from([("SHELL".to_owned(), "/bin/fish".to_owned())]);
    let overridden = crate::mcp::stdio::child_env(
        &snapshot(&[("SHELL", "/bin/zsh")]),
        &Default::default(),
        &configured,
    );
    assert_eq!(
        overridden.get("SHELL").map(String::as_str),
        Some("/bin/fish")
    );
}

/// Bash 命令写实际执行的 shell（不变）。
#[test]
fn commands_get_the_shell_that_runs_them() {
    let env = super::project(&snapshot(&[("SHELL", "/bin/zsh")]), Some("/bin/bash"));
    assert_eq!(env.get("SHELL").map(String::as_str), Some("/bin/bash"));
    assert_eq!(env.get("GIT_EDITOR").map(String::as_str), Some("true"));
    assert_eq!(env.get("ZCODE"), None);
    // 工具子进程默认 UTF-8（Node `applyExecutionTextEnv` 同口径）：Windows 上 Python 否则按
    // cp936 写 stdout，一个 `✓` 就 UnicodeEncodeError。
    assert_eq!(
        env.get("PYTHONIOENCODING").map(String::as_str),
        Some("utf-8")
    );
    assert_eq!(env.get("PYTHONUTF8").map(String::as_str), Some("1"));
}

/// MCP node fallback（docs/design/v2/mcp-node-fallback.md）：Host 注入的两个变量必须随
/// PATH 一起投影给 stdio 子进程，否则 shim 以 127 失败；它们不是凭据。
#[test]
fn mcp_children_get_the_node_fallback_variables() {
    let snapshot = snapshot(&[
        ("PATH", "/opt/nibi/node-fallback/v1:/usr/bin"),
        ("NIBI_NODE_FALLBACK_EXEC_PATH", "/Applications/NIBI.app/NIBI"),
        ("NIBI_NODE_FALLBACK_NPM_ROOT", "/Applications/NIBI.app/nibi/node-runtime/npm"),
    ]);
    let env = crate::mcp::stdio::child_env(&snapshot, &Default::default(), &BTreeMap::new());
    assert_eq!(
        env.get("PATH").map(String::as_str),
        Some("/opt/nibi/node-fallback/v1:/usr/bin")
    );
    assert_eq!(
        env.get("NIBI_NODE_FALLBACK_EXEC_PATH").map(String::as_str),
        Some("/Applications/NIBI.app/NIBI")
    );
    assert_eq!(
        env.get("NIBI_NODE_FALLBACK_NPM_ROOT").map(String::as_str),
        Some("/Applications/NIBI.app/nibi/node-runtime/npm")
    );
}

/// 预装工具哨兵（桌面 Host 注入的 NIBI_PREINSTALLED_TOOLS_AVAILABLE=1）：与 PATH 一起
/// 投影给用户命令与 MCP 子进程，插件提示判定用；它不是凭据，远端/独立 CLI 不注入，
/// 继承到同名值也不会由内核放行。
#[test]
fn children_see_the_preinstalled_tools_sentinel() {
    let bin_path = r"C:\Users\u\AppData\Local\nibi\preinstalled-tools\production\bin";
    let full_path =
        r"C:\Users\u\AppData\Local\nibi\preinstalled-tools\production\bin;C:\Windows\System32";
    let snapshot = snapshot(&[
        ("PATH", full_path),
        ("NIBI_PREINSTALLED_TOOLS_AVAILABLE", "1"),
        // 非白名单的邻居变量照旧被剔除（不因加一个白名单项而放宽）。
        ("NIBI_API_KEY", "secret"),
    ]);
    let env = super::project(&snapshot, None);
    assert_eq!(
        env.get("NIBI_PREINSTALLED_TOOLS_AVAILABLE")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(env.get("NIBI_API_KEY"), None);
    assert_eq!(env.get("PATH").map(String::as_str), Some(full_path));
    // PATH 第一项就是预装入口目录（Host 前置），投影不改顺序。
    assert_eq!(full_path.split(';').next(), Some(bin_path));
}
