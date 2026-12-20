//! 原生壳统一路径解析（W0-02）。
//!
//! 与 Electron Host / Rust 内核同一口径（见 `docs/desktop/gpui-shell-paths.md`）：
//! - `setting.json` 位于 `NIBI_SETTINGS_DIR` 或 `<home>/.nibi/v2`，是 bootstrap 指针，不跟随 dataBaseDir 迁移；
//! - `NIBI_DATA_BASE_DIR` → bootstrap `setting.json.dataBaseDir` → `<home>` 决定 `<data_base>/.nibi/v2`
//!   （凭据、`provider_config.json`、`tasks-index.sqlite` 与壳自己的配置文件）；
//! - `NIBI_STORAGE_DIR` → `<home>/.nibi` 是 CLI 存储根（`<storage_root>/cli/...`）。
//!
//! 各模块不得再自行拼接 `~/.nibi/v2`；内核不读取 `NIBI_HOME`，壳也不传递它。

use std::path::{Path, PathBuf};

use serde_json::Value;

const DOT_DIR: &str = ".nibi";
const CONFIG_ROOT: &str = "v2";
#[allow(dead_code, reason = "CLI 存储根访问器供后续 Host 模块使用")]
const CLI_DIR: &str = "cli";
const MAX_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;

pub const SETTINGS_FILE: &str = "setting.json";
pub const THEME_FILE: &str = "gpui-desktop.json";
pub const TASK_INDEX_FILE: &str = "gpui-task-index.json";
#[allow(dead_code, reason = "tasks-index.sqlite 路径访问器供 W1-04 使用")]
pub const TASKS_INDEX_SQLITE: &str = "tasks-index.sqlite";
pub const PROVIDER_CONFIG_FILE: &str = "provider_config.json";
pub const CREDENTIALS_FILE: &str = "credentials.json";

/// 路径解析需要的进程环境值（可注入，便于测试）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathEnv {
    pub home: Option<String>,
    pub data_base_dir: Option<String>,
    pub storage_dir: Option<String>,
    pub settings_dir: Option<String>,
}

impl PathEnv {
    pub fn from_process() -> Self {
        let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        #[cfg(windows)]
        let mut home = std::env::var(home_var).ok();
        #[cfg(not(windows))]
        let home = std::env::var(home_var).ok();
        #[cfg(windows)]
        {
            if home.as_deref().map(str::trim).is_none_or(str::is_empty)
                && let (Ok(drive), Ok(path)) =
                    (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH"))
            {
                home = Some(format!("{drive}{path}"));
            }
        }
        Self {
            home,
            data_base_dir: std::env::var("NIBI_DATA_BASE_DIR").ok(),
            storage_dir: std::env::var("NIBI_STORAGE_DIR").ok(),
            settings_dir: std::env::var("NIBI_SETTINGS_DIR").ok(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellPaths {
    home: PathBuf,
    data_base: PathBuf,
    storage_root: PathBuf,
    settings_dir: PathBuf,
    config_dir: PathBuf,
    data_base_explicit: bool,
}

impl ShellPaths {
    /// 读取进程环境与 bootstrap `setting.json`。
    pub fn resolve() -> Option<Self> {
        let env = PathEnv::from_process();
        let home = trimmed(&env.home).map(PathBuf::from)?;
        let bootstrap = if env_value(&env.data_base_dir, &home).is_none() {
            let settings_dir =
                env_value(&env.settings_dir, &home).unwrap_or_else(|| config_root(&home));
            read_bootstrap_data_base_dir(&settings_dir)
        } else {
            None
        };
        Self::resolve_with(&env, bootstrap.as_deref())
    }

    /// 纯函数解析（bootstrap 值由调用方给出）。
    pub fn resolve_with(env: &PathEnv, bootstrap_data_base: Option<&str>) -> Option<Self> {
        let home = PathBuf::from(trimmed(&env.home)?);
        let data_base_from_env = env_value(&env.data_base_dir, &home);
        let data_base_explicit = data_base_from_env.is_some();
        let data_base = data_base_from_env
            .or_else(|| {
                bootstrap_data_base
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| expand_home(value, &home))
            })
            .unwrap_or_else(|| home.clone());
        let storage_root = env_value(&env.storage_dir, &home).unwrap_or_else(|| home.join(DOT_DIR));
        let settings_dir =
            env_value(&env.settings_dir, &home).unwrap_or_else(|| config_root(&home));
        let config_dir = config_root(&data_base);
        Some(Self {
            home,
            data_base,
            storage_root,
            settings_dir,
            config_dir,
            data_base_explicit,
        })
    }

    #[allow(dead_code, reason = "路径访问器：测试与后续 Host 模块共用")]
    pub fn home(&self) -> &Path {
        &self.home
    }

    #[allow(dead_code, reason = "路径访问器：测试与后续 Host 模块共用")]
    /// `<dataBaseDir>`：`.nibi/v2` 的父目录（`NIBI_DATA_BASE_DIR` / bootstrap / home）。
    pub fn data_base(&self) -> &Path {
        &self.data_base
    }

    #[allow(dead_code, reason = "路径访问器：测试与后续 Host 模块共用")]
    /// CLI 存储根（默认 `<home>/.nibi`）。
    pub fn storage_root(&self) -> &Path {
        &self.storage_root
    }

    #[allow(dead_code, reason = "路径访问器：测试与后续 Host 模块共用")]
    /// `setting.json` 所在目录（`NIBI_SETTINGS_DIR` 或 `<home>/.nibi/v2`）。
    pub fn settings_dir(&self) -> &Path {
        &self.settings_dir
    }

    #[allow(dead_code, reason = "路径访问器：测试与后续 Host 模块共用")]
    /// `<dataBaseDir>/.nibi/v2`：凭据、Provider 配置、任务索引与壳配置文件。
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// 本机桌面数据根 `<dataBaseDir>/.nibi`（`v2` 的父目录；预装工具与内核环境共用）。
    pub fn nibi_data_root(&self) -> PathBuf {
        self.config_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.data_base.join(DOT_DIR))
    }

    pub fn settings_file(&self) -> PathBuf {
        self.settings_dir.join(SETTINGS_FILE)
    }

    pub fn theme_file(&self) -> PathBuf {
        self.config_dir.join(THEME_FILE)
    }

    pub fn task_index_file(&self) -> PathBuf {
        self.config_dir.join(TASK_INDEX_FILE)
    }

    #[allow(dead_code, reason = "路径访问器：测试与后续 Host 模块共用")]
    pub fn tasks_index_sqlite(&self) -> PathBuf {
        self.config_dir.join(TASKS_INDEX_SQLITE)
    }

    pub fn provider_config_file(&self) -> PathBuf {
        self.config_dir.join(PROVIDER_CONFIG_FILE)
    }

    pub fn credentials_file(&self) -> PathBuf {
        self.config_dir.join(CREDENTIALS_FILE)
    }

    #[allow(dead_code, reason = "路径访问器：测试与后续 Host 模块共用")]
    pub fn cli_root(&self) -> PathBuf {
        self.storage_root.join(CLI_DIR)
    }

    /// bootstrap `dataBaseDir` 生效时，需要向内核 / CLI 子进程注入的 `NIBI_DATA_BASE_DIR`。
    pub fn kernel_data_base_override(&self) -> Option<&Path> {
        (!self.data_base_explicit && self.data_base != self.home)
            .then_some(self.data_base.as_path())
    }

    /// 把统一环境映射应用到子进程命令（目前只有 bootstrap 的 `NIBI_DATA_BASE_DIR`）。
    pub fn apply_child_env(&self, command: &mut std::process::Command) {
        if let Some(dir) = self.kernel_data_base_override() {
            command.env("NIBI_DATA_BASE_DIR", dir);
        }
    }
}

/// 解析进程环境并对子进程命令应用统一映射；找不到 home 时不做任何事。
pub fn apply_child_env(command: &mut std::process::Command) {
    if let Some(paths) = ShellPaths::resolve() {
        paths.apply_child_env(command);
    }
}

/// 从 `settings_dir/setting.json` 读取 bootstrap `dataBaseDir`（只读字符串，展开留给调用方）。
pub fn read_bootstrap_data_base_dir(settings_dir: &Path) -> Option<String> {
    let path = settings_dir.join(SETTINGS_FILE);
    let metadata = std::fs::metadata(&path).ok()?;
    if metadata.len() > MAX_SETTINGS_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let raw = value.get("dataBaseDir")?.as_str()?.trim();
    (!raw.is_empty()).then(|| raw.to_owned())
}

/// 只展开 `~`、`~/…`、`~\…`；相对路径按 `home` 解析（与内核 `NibiPaths` 同口径）。
pub fn expand_home(value: &str, home: &Path) -> PathBuf {
    let value = value.trim();
    if value == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        return home.join(rest.trim_start_matches(['/', '\\']));
    }
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        home.join(path)
    }
}

fn config_root(base: &Path) -> PathBuf {
    base.join(DOT_DIR).join(CONFIG_ROOT)
}

fn trimmed(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn env_value(value: &Option<String>, home: &Path) -> Option<PathBuf> {
    trimmed(value).map(|raw| expand_home(raw, home))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "nibi-gpui-paths-{label}-{}-{suffix}",
            std::process::id()
        ))
    }

    fn env(home: &str) -> PathEnv {
        PathEnv {
            home: Some(home.to_owned()),
            ..Default::default()
        }
    }

    #[test]
    fn defaults_match_node_and_kernel_layout() {
        let dir = temp_dir("defaults");
        let home = dir.join("home");
        let home_text = home.to_string_lossy().into_owned();
        let paths = ShellPaths::resolve_with(&env(&home_text), None).expect("paths");
        assert_eq!(paths.home(), home);
        assert_eq!(paths.data_base(), home);
        assert_eq!(paths.storage_root(), home.join(".nibi"));
        assert_eq!(paths.settings_dir(), home.join(".nibi").join("v2"));
        assert_eq!(paths.config_dir(), home.join(".nibi").join("v2"));
        assert_eq!(
            paths.settings_file(),
            home.join(".nibi").join("v2").join("setting.json")
        );
        assert_eq!(
            paths.theme_file(),
            home.join(".nibi").join("v2").join("gpui-desktop.json")
        );
        assert_eq!(
            paths.task_index_file(),
            home.join(".nibi").join("v2").join("gpui-task-index.json")
        );
        assert_eq!(
            paths.tasks_index_sqlite(),
            home.join(".nibi").join("v2").join("tasks-index.sqlite")
        );
        assert_eq!(
            paths.provider_config_file(),
            home.join(".nibi").join("v2").join("provider_config.json")
        );
        assert_eq!(
            paths.credentials_file(),
            home.join(".nibi").join("v2").join("credentials.json")
        );
        assert_eq!(paths.cli_root(), home.join(".nibi").join("cli"));
        assert_eq!(paths.kernel_data_base_override(), None);
    }

    #[test]
    fn env_overrides_are_independent() {
        let dir = temp_dir("overrides");
        let home = dir.join("home");
        let data = dir.join("data");
        let store = dir.join("store");
        let settings = dir.join("settings");
        let env = PathEnv {
            home: Some(home.to_string_lossy().into_owned()),
            data_base_dir: Some(data.to_string_lossy().into_owned()),
            storage_dir: Some(store.to_string_lossy().into_owned()),
            settings_dir: Some(settings.to_string_lossy().into_owned()),
        };
        let paths = ShellPaths::resolve_with(&env, Some("ignored")).expect("paths");
        assert_eq!(paths.data_base(), data);
        assert_eq!(paths.storage_root(), store);
        assert_eq!(paths.settings_dir(), settings);
        assert_eq!(paths.config_dir(), data.join(".nibi").join("v2"));
        assert_eq!(
            paths.credentials_file(),
            data.join(".nibi").join("v2").join("credentials.json")
        );
        assert_eq!(paths.cli_root(), store.join("cli"));
        assert_eq!(paths.settings_file(), settings.join("setting.json"));
        assert_eq!(paths.kernel_data_base_override(), None);
    }

    #[test]
    fn blank_env_values_fall_back_to_defaults() {
        let dir = temp_dir("blank");
        let home = dir.join("home");
        let env = PathEnv {
            home: Some(format!("  {}  ", home.to_string_lossy())),
            data_base_dir: Some("   ".to_owned()),
            storage_dir: Some(String::new()),
            settings_dir: Some("\t".to_owned()),
        };
        let paths = ShellPaths::resolve_with(&env, None).expect("paths");
        assert_eq!(paths.data_base(), home);
        assert_eq!(paths.storage_root(), home.join(".nibi"));
        assert_eq!(paths.settings_dir(), home.join(".nibi").join("v2"));
    }

    #[test]
    fn bootstrap_data_base_applies_without_env_override() {
        let dir = temp_dir("bootstrap");
        let home = dir.join("home");
        let target = dir.join("custom");
        let env = env(&home.to_string_lossy());
        let paths = ShellPaths::resolve_with(&env, Some(&target.to_string_lossy())).expect("paths");
        assert_eq!(paths.data_base(), target);
        assert_eq!(paths.config_dir(), target.join(".nibi").join("v2"));
        assert_eq!(
            paths.settings_dir(),
            home.join(".nibi").join("v2"),
            "setting.json 锚定在家目录，不跟随 dataBaseDir"
        );
        assert_eq!(
            paths.kernel_data_base_override(),
            Some(target.as_path()),
            "bootstrap 生效时要向内核/CLI 子进程注入 NIBI_DATA_BASE_DIR"
        );

        let explicit_env = PathEnv {
            data_base_dir: Some(dir.join("env-root").to_string_lossy().into_owned()),
            ..env.clone()
        };
        let explicit = ShellPaths::resolve_with(&explicit_env, Some(&target.to_string_lossy()))
            .expect("paths");
        assert_eq!(explicit.data_base(), dir.join("env-root"));
        assert_eq!(explicit.kernel_data_base_override(), None);
    }

    #[test]
    fn tilde_and_relative_paths_expand_against_home() {
        let dir = temp_dir("expand");
        let home = dir.join("home");
        assert_eq!(expand_home("~", &home), home);
        assert_eq!(expand_home("~/data", &home), home.join("data"));
        assert_eq!(expand_home("~\\data", &home), home.join("data"));
        assert_eq!(expand_home("rel/data", &home), home.join("rel/data"));
        let absolute = dir.join("abs").join("data");
        assert_eq!(expand_home(&absolute.to_string_lossy(), &home), absolute);

        let env = PathEnv {
            home: Some(home.to_string_lossy().into_owned()),
            data_base_dir: Some("~/data".to_owned()),
            storage_dir: Some("~".to_owned()),
            settings_dir: Some("~\\settings".to_owned()),
        };
        let paths = ShellPaths::resolve_with(&env, None).expect("paths");
        assert_eq!(paths.data_base(), home.join("data"));
        assert_eq!(paths.storage_root(), home);
        assert_eq!(paths.settings_dir(), home.join("settings"));
    }

    #[test]
    fn reads_bootstrap_data_base_from_settings_file() {
        let dir = temp_dir("bootstrap-file");
        fs::create_dir_all(&dir).expect("mkdir");
        assert_eq!(read_bootstrap_data_base_dir(&dir), None);

        let file = dir.join("setting.json");
        fs::write(
            &file,
            json!({"dataBaseDir": "  D:/nibi-data  "}).to_string(),
        )
        .expect("write");
        assert_eq!(
            read_bootstrap_data_base_dir(&dir),
            Some("D:/nibi-data".to_owned())
        );

        fs::write(&file, json!({"dataBaseDir": "   "}).to_string()).expect("write");
        assert_eq!(read_bootstrap_data_base_dir(&dir), None);

        fs::write(&file, json!({"dataBaseDir": 42}).to_string()).expect("write");
        assert_eq!(read_bootstrap_data_base_dir(&dir), None);

        fs::write(&file, b"not json").expect("write");
        assert_eq!(read_bootstrap_data_base_dir(&dir), None);

        let oversized = fs::File::create(&file).expect("create");
        oversized.set_len(MAX_SETTINGS_BYTES + 1).expect("set_len");
        assert_eq!(read_bootstrap_data_base_dir(&dir), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_home_yields_none() {
        let mut env = env("");
        assert_eq!(ShellPaths::resolve_with(&env, None), None);
        env.home = None;
        assert_eq!(ShellPaths::resolve_with(&env, None), None);
    }
}
