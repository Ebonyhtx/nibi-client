//! `standalone_cua` 的形态判定、执行面解析与快照自签。
#![allow(
    clippy::disallowed_methods,
    reason = "测试准备临时目录里的假 node 可执行文件"
)]

use nibi_kernel_base::secret::EnvSnapshot;

use super::{
    eligible, explicit_node, mint_authority, mint_into_env, node_at, node_on_path, should_self_sign,
};
use crate::args::Mode;

fn snapshot(pairs: &[(&str, &str)]) -> EnvSnapshot {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn eligibility_follows_the_upstream_shape_rules() {
    // 交互会话入口（TUI / -p）才自签；version/help 不建会话。
    // 自签还要求本机桌面平台（Windows/macOS）才有 CUA 宿主面：Linux 一律不自签。
    let desktop_platform = cfg!(windows) || cfg!(target_os = "macos");
    assert_eq!(eligible(&Mode::Tui), desktop_platform);
    assert_eq!(eligible(&Mode::Print), desktop_platform);
    assert!(!eligible(&Mode::Version));
    assert!(!eligible(&Mode::Help));
}

#[test]
fn authority_is_hex_and_unique_per_call() {
    let first = mint_authority();
    let second = mint_authority();
    assert_eq!(first.len(), 32);
    assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(first, second);
}

#[test]
fn mint_writes_the_sentinel_socket_and_execution_plane() {
    let env = mint_into_env(snapshot(&[]), "/usr/local/bin/node", "abcd1234");
    assert_eq!(
        env.get("NIBI_CUA_PERMISSION_BROKER_SOCKET"),
        Some("in-process")
    );
    assert_eq!(env.get("NIBI_CUA_PLUGIN_AUTHORITY"), Some("abcd1234"));
    assert_eq!(env.get("NIBI_HOST_NODE_REPL"), Some("1"));
    assert_eq!(env.get("NIBI_NODE_EXEC_PATH"), Some("/usr/local/bin/node"));
    // with_var 的替换口径：同名键自签只换值（半组残留/重入都不会留两份）。
    let again = mint_into_env(env, "/other/node", "ff00");
    assert_eq!(again.get("NIBI_NODE_EXEC_PATH"), Some("/other/node"));
    assert_eq!(again.get("NIBI_CUA_PLUGIN_AUTHORITY"), Some("ff00"));
}

#[test]
fn self_sign_only_without_host_credentials() {
    // 无凭据 → 自签。
    assert!(should_self_sign(&snapshot(&[])));
    // 桌面注入的真实 socket 在场 → 绝不自签（上游："自签只在无宿主凭据时生效，不覆盖宿主凭据"）。
    assert!(!should_self_sign(&snapshot(&[(
        "NIBI_CUA_PERMISSION_BROKER_SOCKET",
        "\\\\.\\pipe\\nibi-cua-helper-default"
    )])));
    // 已是哨兵值（重复进入）→ 也不重签。
    assert!(!should_self_sign(&snapshot(&[
        ("NIBI_CUA_PERMISSION_BROKER_SOCKET", "in-process"),
        ("NIBI_CUA_PLUGIN_AUTHORITY", "a1b2")
    ])));
    // 空值/半组残留 → 保持 fail-closed，不覆盖也不补组。
    assert!(should_self_sign(&snapshot(&[(
        "NIBI_CUA_PERMISSION_BROKER_SOCKET",
        "   "
    )])));
}

#[test]
fn explicit_node_exec_path_wins_over_discovery() {
    let env = snapshot(&[("NIBI_NODE_EXEC_PATH", "  /custom/node  ")]);
    assert_eq!(explicit_node(&env).as_deref(), Some("/custom/node"));
    let empty = snapshot(&[("NIBI_NODE_EXEC_PATH", "   ")]);
    assert_eq!(explicit_node(&empty), None);
    assert_eq!(explicit_node(&snapshot(&[])), None);
}

#[tokio::test]
async fn node_resolves_beside_a_directory_then_on_path() {
    let temp = std::env::temp_dir().join(format!("nibi-standalone-cua-{}", std::process::id()));
    let bin = temp.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let node = bin.join(if cfg!(windows) { "node.exe" } else { "node" });
    std::fs::write(&node, b"fake").unwrap();
    // 同目录命中。
    let found = node_at(&bin).await;
    assert_eq!(found.as_deref(), node.to_str());
    // PATH 命中（分隔符按平台；空段跳过）。
    let separator = if cfg!(windows) { ';' } else { ':' };
    let search = format!("/nowhere{separator}{separator}{}", bin.to_string_lossy());
    let on_path = node_on_path(&search).await;
    assert_eq!(on_path.as_deref(), node.to_str());
    // 都不命中 → None（fail-closed，不自签）。
    let miss = node_at(&temp.join("empty")).await;
    assert!(miss.is_none());
    let miss_on_path = node_on_path("/nowhere-a;/nowhere-b").await;
    assert!(miss_on_path.is_none());
    std::fs::remove_dir_all(&temp).ok();
}
