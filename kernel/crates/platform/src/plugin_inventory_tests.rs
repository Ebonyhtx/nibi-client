//! Node 已安装插件与官方内置缓存的清单（docs/specs/rust-cli/ext.md §4.1、§4.2）。
use std::path::{Path, PathBuf};

use nibi_kernel_paths::StoragePaths;

use super::*;
use crate::test_support::write;

fn storage(dir: &Path) -> StoragePath {
    StoragePaths::resolve(&Default::default(), dir, dir).plugin_storage(None, dir)
}

#[tokio::test]
async fn installed_plugins_read_the_node_array_format() {
    let dir = tempfile::tempdir().unwrap();
    let root = storage(dir.path());
    assert!(installed_plugins(&root).await.is_empty());
    write(
        &root.as_path().join("installed_plugins.json"),
        r#"{"version": 1, "plugins": [
            {"id": "kit@market", "name": "kit", "marketplace": "market", "version": "1.2.0",
             "installPath": "/Users/dev/kit", "installedAt": "2026-10-01T00:00:00.000Z", "scope": "user"},
            {"id": "bad@market", "name": "bad", "marketplace": "market", "version": "1.0.0",
             "installPath": "/Users/dev/bad", "installedAt": "2026-10-01T00:00:00.000Z", "scope": "project"},
            {"id": "x y@my market", "name": "x y", "marketplace": "my market", "version": "0.1 beta",
             "installPath": "", "installedAt": "2026-10-01T00:00:00.000Z", "scope": "workspace"}
        ]}"#,
    )
    .await;
    let found = installed_plugins(&root).await;
    // `scope` 只能是 user / workspace（Node `isInstalledPluginRecord`），不合格的记录跳过。
    let ids: Vec<&str> = found.iter().map(|plugin| plugin.id.as_str()).collect();
    assert_eq!(ids, ["kit@market", "x y@my market"]);
    assert_eq!(found[0].marketplace, "market");
    assert_eq!(
        installed_root(&root, &found[0]),
        PathBuf::from("/Users/dev/kit")
    );
    // `installPath` 为空时用净化过的缓存目录（Node `getPluginCacheDir`）。
    assert_eq!(
        installed_root(&root, &found[1]),
        root.as_path().join("cache/my-market/x-y/0.1-beta")
    );
}

#[tokio::test]
async fn removed_tombstones_are_not_installed_plugins() {
    let dir = tempfile::tempdir().unwrap();
    let root = storage(dir.path());
    write(
        &root.as_path().join("installed_plugins.json"),
        r#"{"version": 1, "plugins": [
            {"id": "live@market", "name": "live", "marketplace": "market", "version": "1.0.0",
             "installPath": "/Users/dev/live", "installedAt": "2026-10-01T00:00:00.000Z", "scope": "user"},
            {"id": "gone@market", "name": "gone", "marketplace": "market", "version": "1.0.0",
             "installPath": "/Users/dev/gone", "installedAt": "2026-10-01T00:00:00.000Z", "scope": "user",
             "state": "removed", "removedAt": "2026-11-20T00:00:00.000Z"}
        ]}"#,
    )
    .await;
    // 墓碑保留 30 天是为了重装复用身份，不代表仍然安装：Node 的对外视图会过滤，
    // Rust 必须同口径，否则桌面（Rust 内核）卸载后插件仍会被加载。
    let found = installed_plugins(&root).await;
    let ids: Vec<&str> = found.iter().map(|plugin| plugin.id.as_str()).collect();
    assert_eq!(ids, ["live@market"]);
}

#[tokio::test]
async fn plugin_read_root_prefers_the_materialized_view_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = storage(dir.path());
    let plugin = InstalledPlugin {
        id: "kit@market".into(),
        install_path: "/Users/dev/kit".into(),
        marketplace: "market".into(),
        name: "kit".into(),
        paid: false,
        version: "1.2.0".into(),
    };
    // 视图根不存在时读安装目录（Rust CLI 可能在没被 Node 物化过的机器上直接跑）。
    assert_eq!(plugin_read_root(&root, &plugin).await, PathBuf::from("/Users/dev/kit"));

    // 只有目录还不够：必须含规范 `plugin.json`，否则可能是崩溃残留或别的插件目录。
    let view_root = root.as_path().join("views").join("kit@market");
    write(&view_root.join(".marker"), "").await;
    assert_eq!(plugin_read_root(&root, &plugin).await, PathBuf::from("/Users/dev/kit"));

    write(&view_root.join("plugin.json"), r#"{"name": "kit"}"#).await;
    // 物化后两端读同一个根：Node 的 NIBI_PLUGIN_ROOT / hooks cwd 与 Rust 一致。
    assert_eq!(plugin_read_root(&root, &plugin).await, view_root);
}

#[tokio::test]
async fn plugin_read_root_rejects_dangerous_ids() {
    let dir = tempfile::tempdir().unwrap();
    let root = storage(dir.path());
    for id in ["", ".", ".."] {
        let plugin = InstalledPlugin {
            id: id.into(),
            install_path: "/Users/dev/kit".into(),
            marketplace: "market".into(),
            name: "kit".into(),
            paid: false,
            version: "1.2.0".into(),
        };
        // 不能因为净化后的 id 是 `..` 就把读取根指到存储根之上。
        assert_eq!(plugin_read_root(&root, &plugin).await, PathBuf::from("/Users/dev/kit"));
    }
}

#[tokio::test]
async fn installed_plugins_read_the_map_format() {
    let dir = tempfile::tempdir().unwrap();
    let root = storage(dir.path());
    let file = root.as_path().join("installed_plugins.json");
    write(
        &file,
        r#"{"version": 2, "plugins": {
            "kit@market": [{"installPath": "/Users/dev/kit", "version": "1.0.0", "scope": "project"}],
            "solo@other": {"installPath": "/Users/dev/solo", "scope": "user"},
            "empty@market": [{"installPath": ""}],
            "noat": [{"installPath": "/Users/dev/noat"}],
            "trailing@": [{"installPath": "/Users/dev/trailing"}]
        }}"#,
    )
    .await;
    let found = installed_plugins(&root).await;
    let summary: Vec<(&str, &str, &str, &str)> = found
        .iter()
        .map(|plugin| {
            (
                plugin.id.as_str(),
                plugin.name.as_str(),
                plugin.marketplace.as_str(),
                plugin.version.as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("kit@market", "kit", "market", "1.0.0"),
            ("solo@other", "solo", "other", "0.0.0"),
        ]
    );
    write(&file, "{not json").await;
    assert!(installed_plugins(&root).await.is_empty());
    write(&file, r#"{"plugins": 3}"#).await;
    assert!(installed_plugins(&root).await.is_empty());
}

#[tokio::test]
async fn official_roots_come_from_the_bundled_partition() {
    let dir = tempfile::tempdir().unwrap();
    let root = storage(dir.path());
    let cache = root.as_path().join("cache/nibi-official");
    let partition = root
        .as_path()
        .join("marketplaces/nibi-official/bundled-marketplace.json");
    let entry = |name: &str, path: &Path| serde_json::json!({"name": name, "cachePath": path.to_string_lossy(), "version": "1"});
    let manifest = serde_json::json!({"version": 1, "manifest": {
        "name": "nibi-official",
        "plugins": [
            entry("nibi-guide", &cache.join("nibi-guide/0.3.0")),
            // 越出该插件的缓存目录、指向插件目录本身、名字越出缓存目录：都不认。
            entry("evil", &cache.join("evil/../../outside")),
            entry("skill-creator", &cache.join("skill-creator")),
            entry("..", &cache.join("../x/1")),
            {"name": "no-path"},
            entry("skill-creator", &cache.join("skill-creator/0.1.0")),
        ]
    }});
    write(&partition, manifest.to_string()).await;
    assert_eq!(
        official_plugin_roots(&root).await,
        [
            cache.join("nibi-guide/0.3.0"),
            cache.join("skill-creator/0.1.0")
        ]
    );
}

#[tokio::test]
async fn official_roots_scan_the_cache_without_a_partition() {
    let dir = tempfile::tempdir().unwrap();
    let root = storage(dir.path());
    assert!(official_plugin_roots(&root).await.is_empty());
    let cache = root.as_path().join("cache/nibi-official");
    write(
        &cache.join("nibi-guide/0.3.0/plugin.json"),
        "{}",
    )
    .await;
    write(
        &cache.join("nibi-guide/0.2.0/plugin.json"),
        "{}",
    )
    .await;
    write(
        &cache.join("browser-use/0.5.1/plugin.json"),
        "{}",
    )
    .await;
    write(&cache.join("stray.json"), "{}").await;
    // 版本不是 1 的分片按没有处理（Node `readBundledPartition`）。
    write(
        &root
            .as_path()
            .join("marketplaces/nibi-official/bundled-marketplace.json"),
        r#"{"version": 2, "manifest": {"plugins": []}}"#,
    )
    .await;
    assert_eq!(
        official_plugin_roots(&root).await,
        [
            cache.join("browser-use/0.5.1"),
            cache.join("nibi-guide/0.2.0"),
            cache.join("nibi-guide/0.3.0"),
        ]
    );
}
