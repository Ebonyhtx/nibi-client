//! adb 直接执行准入的判定（P1 #23）：命令词识别、工作区边界、SDK / PATH 解析、钉死替换。
//! 端到端（走 Bash 工具、校验与执行的同一目标）在 `bash_tests.rs`。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use nibi_kernel_api::env_files::PathStyle;

use super::*;

/// 搭测试用的假 SDK / 工作区目录：真实文件，让探测走真实的文件系统。
#[expect(
    clippy::disallowed_methods,
    reason = "测试需要真实文件：adb 准入探测的是真实路径（工作区边界、realpath）"
)]
fn plant(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, b"#!/bin/sh\nexit 0\n").unwrap();
}

#[cfg(unix)]
#[expect(
    clippy::disallowed_methods,
    reason = "测试创建符号链接，验证工作区边界的双向拒绝"
)]
fn link(target: &Path, at: &Path) {
    if let Some(parent) = at.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::os::unix::fs::symlink(target, at).unwrap();
}

#[cfg(unix)]
#[expect(
    clippy::disallowed_methods,
    reason = "测试移除已种植的假 SDK 可执行文件，覆盖回退顺位"
)]
fn remove_file(path: &Path) {
    std::fs::remove_file(path).unwrap();
}

/// 判定事实：style 按工作区根的写法推断（与 [`super::bash`] 的生产路径一致）。
fn facts(root: &Path, cwd: &Path) -> Facts {
    Facts {
        cwd: cwd.to_string_lossy().into_owned(),
        workspace_root: root.to_string_lossy().into_owned(),
        home: None,
        style: PathStyle::infer(&root.to_string_lossy()),
    }
}

/// 命令词里的路径用 `/` 分隔（bash 的反斜杠是转义符）：`C:/x` 与 `/x` 两种风格的绝对形式都认。
fn word(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// 假环境：按名字取值（闭包持有拷贝，不借用 `vars`；`use<>` 声明不捕获入参生命周期）。
fn env_of(vars: &[(&str, String)]) -> impl Fn(&str) -> Option<String> + Sync + use<> {
    let map: BTreeMap<String, String> = vars
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    move |name| map.get(name).cloned()
}

/// PATH 值：按事实的风格拼接（Windows `;`、POSIX `:`）。
fn path_env(entries: &[String], style: PathStyle) -> String {
    let separator = match style {
        PathStyle::Windows => ';',
        PathStyle::Posix => ':',
    };
    entries.join(&separator.to_string())
}

/// 解析出的钉死文本（测试算期望值用：canonicalize + 与生产同一的钉死函数）。
async fn expected_pinned(file: &Path, style: PathStyle) -> String {
    let canonical = nibi_kernel_fs::canonicalize(file).await.unwrap();
    pin(&canonical.to_string_lossy(), style).unwrap()
}

#[tokio::test]
async fn commands_without_adb_command_words_are_untouched() {
    let root = tempfile::tempdir().unwrap();
    let facts = facts(root.path(), root.path());
    // adb 出现在引号参数与普通参数里：不是命令词，不改写不拦截。
    for command in [
        "echo adb",
        "echo 'adb'",
        r#"echo "run adb now""#,
        "grep adb file.txt",
        "which adb",
        "adb-devices --help",
        "cat <<'EOF'\nadb devices\nEOF",
        "",
    ] {
        let outcome = admit_with_env(command, &facts, &env_of(&[])).await;
        assert_eq!(
            outcome,
            Outcome::Allow {
                rewritten: command.to_owned()
            },
            "{command}"
        );
    }
}

#[tokio::test]
async fn workspace_relative_adb_is_blocked() {
    let workspace = tempfile::tempdir().unwrap();
    plant(&workspace.path().join("adb"));
    let facts = facts(workspace.path(), workspace.path());
    let outcome = admit_with_env("./adb devices", &facts, &env_of(&[])).await;
    assert_eq!(outcome, Outcome::WorkspaceBlocked);
    // 拒绝文案与上游逐字一致。
    assert_eq!(outcome.decided().err().as_deref(), Some(WORKSPACE_MESSAGE));
}

#[tokio::test]
async fn workspace_absolute_adb_is_blocked() {
    let workspace = tempfile::tempdir().unwrap();
    plant(&workspace.path().join("adb"));
    let facts = facts(workspace.path(), workspace.path());
    let outcome = admit_with_env(
        &format!("{} devices", word(workspace.path().join("adb").as_path())),
        &facts,
        &env_of(&[]),
    )
    .await;
    assert_eq!(outcome, Outcome::WorkspaceBlocked);
}

#[tokio::test]
async fn outside_adb_is_pinned_and_the_command_is_spliced_verbatim() {
    // 工作区（空）与 adb 所在目录分开：adb 在工作区外。
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("adb");
    plant(&file);
    let facts = facts(workspace.path(), workspace.path());
    let expected = expected_pinned(&file, facts.style).await;
    let outcome = admit_with_env(
        &format!(
            "{} devices -s serial",
            word(outside.path().join("adb").as_path())
        ),
        &facts,
        &env_of(&[]),
    )
    .await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices -s serial")
        }
    );
}

#[tokio::test]
async fn missing_adb_reports_the_upstream_text() {
    let outside = tempfile::tempdir().unwrap();
    let facts = facts(outside.path(), outside.path());
    // 裸名：SDK 位置与 PATH 都没有。
    let outcome = admit_with_env("adb devices", &facts, &env_of(&[])).await;
    assert_eq!(outcome, Outcome::NotFound);
    assert_eq!(outcome.decided().err().as_deref(), Some(NOT_FOUND_MESSAGE));
    // 显式路径：工作区外不存在。
    let outcome = admit_with_env(
        &format!(
            "{} shell",
            word(outside.path().join("nope").join("adb").as_path())
        ),
        &facts,
        &env_of(&[]),
    )
    .await;
    assert_eq!(outcome, Outcome::NotFound);
}

#[tokio::test]
async fn compound_commands_are_judged_as_a_whole() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let style = PathStyle::infer(&workspace.path().to_string_lossy());
    plant(&workspace.path().join("adb"));
    let file = outside.path().join("adb");
    plant(&file);
    let facts = facts(workspace.path(), workspace.path());
    // 一个 workspace 就整条拒绝（workspace 优先于 missing）。
    let command = format!(
        "{} devices && {} logcat",
        word(outside.path().join("adb").as_path()),
        word(workspace.path().join("adb").as_path())
    );
    let outcome = admit_with_env(&command, &facts, &env_of(&[])).await;
    assert_eq!(outcome, Outcome::WorkspaceBlocked);
    // 一个 missing 也整条拒绝（裸名 adb 没有 SDK / PATH 可查）。
    let command = format!(
        "adb shell && {} devices",
        word(outside.path().join("adb").as_path())
    );
    let outcome = admit_with_env(&command, &facts, &env_of(&[])).await;
    assert_eq!(outcome, Outcome::NotFound);
    // 两处都在工作区外：两个命令词都钉死。
    let good = tempfile::tempdir().unwrap();
    plant(&good.path().join("adb"));
    let env = env_of(&[(
        "PATH",
        path_env(&[good.path().to_string_lossy().into_owned()], style),
    )]);
    let expected = expected_pinned(&good.path().join("adb"), style).await;
    let outcome = admit_with_env("adb devices && adb logcat -d", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices && {expected} logcat -d")
        }
    );
}

#[tokio::test]
async fn sdk_bare_names_resolve_from_the_env_locations() {
    let workspace = tempfile::tempdir().unwrap();
    let sdk = tempfile::tempdir().unwrap();
    let file = sdk.path().join("platform-tools").join("adb");
    plant(&file);
    let facts = facts(workspace.path(), workspace.path());
    let expected = expected_pinned(&file, facts.style).await;
    // ANDROID_HOME 优先。
    let env = env_of(&[(
        "ANDROID_HOME",
        sdk.path().to_string_lossy().into_owned(),
    )]);
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices")
        }
    );
    // ANDROID_SDK_ROOT 兜底。
    let env = env_of(&[(
        "ANDROID_SDK_ROOT",
        sdk.path().to_string_lossy().into_owned(),
    )]);
    let outcome = admit_with_env("adb shell", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} shell")
        }
    );
}

#[cfg(windows)]
#[tokio::test]
async fn windows_sdk_defaults_and_exe_preference() {
    // %LOCALAPPDATA%\Android\Sdk\platform-tools\adb.exe 是 Windows 上的缺省安装位置；裸名 adb
    // 先试 adb.exe。
    let appdata = tempfile::tempdir().unwrap();
    let exe = appdata
        .path()
        .join("Android")
        .join("Sdk")
        .join("platform-tools")
        .join("adb.exe");
    plant(&exe);
    let workspace = tempfile::tempdir().unwrap();
    let facts = facts(workspace.path(), workspace.path());
    let expected = expected_pinned(&exe, facts.style).await;
    let env = env_of(&[(
        "LOCALAPPDATA",
        appdata.path().to_string_lossy().into_owned(),
    )]);
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices")
        }
    );
    // 同目录同时有 adb.exe 与 adb 时先命中 adb.exe（Git Bash 的解析顺序）。
    plant(
        &appdata
            .path()
            .join("Android")
            .join("Sdk")
            .join("platform-tools")
            .join("adb"),
    );
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices")
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn posix_sdk_defaults_resolve_from_home() {
    // ~/Library/Android/sdk（macOS）与 ~/Android/Sdk（Linux）两个缺省位置。
    let home = tempfile::tempdir().unwrap();
    let library = home
        .path()
        .join("Library")
        .join("Android")
        .join("sdk")
        .join("platform-tools")
        .join("adb");
    plant(&library);
    let android = home
        .path()
        .join("Android")
        .join("Sdk")
        .join("platform-tools")
        .join("adb");
    plant(&android);
    let workspace = tempfile::tempdir().unwrap();
    let facts = Facts {
        home: Some(home.path().to_string_lossy().into_owned()),
        ..facts(workspace.path(), workspace.path())
    };
    let expected = expected_pinned(&library, facts.style).await;
    let outcome = admit_with_env("adb devices", &facts, &env_of(&[])).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices")
        }
    );
    // ANDROID_HOME 没有时才轮到缺省位置；两个缺省位置里 Library 在前。
    remove_file(&library);
    let expected = expected_pinned(&android, facts.style).await;
    let outcome = admit_with_env("adb devices", &facts, &env_of(&[])).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices")
        }
    );
}

#[tokio::test]
async fn path_entries_are_filtered() {
    let workspace = tempfile::tempdir().unwrap();
    let good = tempfile::tempdir().unwrap();
    plant(&workspace.path().join("adb"));
    plant(&good.path().join("adb"));
    let style = PathStyle::infer(&workspace.path().to_string_lossy());
    let facts = facts(workspace.path(), workspace.path());
    let expected = expected_pinned(&good.path().join("adb"), style).await;
    // 空项、相对项与工作区内的项都跳过：adb 只从工作区外的项解析。
    let entries = [
        String::new(),
        "relative-dir".to_owned(),
        workspace.path().to_string_lossy().into_owned(),
        good.path().to_string_lossy().into_owned(),
    ];
    let env = env_of(&[("PATH", path_env(&entries, style))]);
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices")
        }
    );
    // 只有工作区内的 PATH 项时有 adb 也算找不到（项被跳过，不是拒绝）。
    let entries = [workspace.path().to_string_lossy().into_owned()];
    let env = env_of(&[("PATH", path_env(&entries, style))]);
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(outcome, Outcome::NotFound);
}

#[tokio::test]
async fn sdk_dirs_inside_the_workspace_are_rejected_not_skipped() {
    // PATH 项里的工作区目录整段跳过（点 2）；SDK 位置落进工作区是 workspace 控制——存在即拒绝。
    let workspace = tempfile::tempdir().unwrap();
    plant(&workspace.path().join("platform-tools").join("adb"));
    plant(&workspace
        .path()
        .join("platform-tools")
        .join("adb.exe"));
    let facts = facts(workspace.path(), workspace.path());
    let env = env_of(&[(
        "ANDROID_HOME",
        workspace.path().to_string_lossy().into_owned(),
    )]);
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(outcome, Outcome::WorkspaceBlocked);
}

#[tokio::test]
async fn command_v_lookups_are_exempt_but_command_calls_are_not() {
    let workspace = tempfile::tempdir().unwrap();
    plant(&workspace.path().join("adb"));
    let facts = facts(workspace.path(), workspace.path());
    // 查找类整条豁免：`command -v adb` 不改写不拦截。
    for command in ["command -v adb", "command -V adb"] {
        let outcome = admit_with_env(command, &facts, &env_of(&[])).await;
        assert_eq!(
            outcome,
            Outcome::Allow {
                rewritten: command.to_owned()
            },
            "{command}"
        );
    }
    // `command ./adb` 是执行：照判（工作区内的显式路径拒绝）。
    let outcome = admit_with_env("command ./adb devices", &facts, &env_of(&[])).await;
    assert_eq!(outcome, Outcome::WorkspaceBlocked);
}

#[tokio::test]
async fn passthrough_wrappers_recognize_the_adb_word() {
    let workspace = tempfile::tempdir().unwrap();
    let good = tempfile::tempdir().unwrap();
    plant(&good.path().join("adb"));
    let style = PathStyle::infer(&workspace.path().to_string_lossy());
    let facts = facts(workspace.path(), workspace.path());
    let expected = expected_pinned(&good.path().join("adb"), style).await;
    let env = env_of(&[(
        "PATH",
        path_env(&[good.path().to_string_lossy().into_owned()], style),
    )]);
    // 透传 wrapper 后面的 adb 还是命令词；wrapper 与其余参数原样保留。
    for (command, rewritten) in [
        ("adb devices", format!("{expected} devices")),
        ("sudo adb devices", format!("sudo {expected} devices")),
        (
            "sudo -u root adb devices",
            format!("sudo -u root {expected} devices"),
        ),
        ("exec adb devices", format!("exec {expected} devices")),
        (
            "exec -a name adb devices",
            format!("exec -a name {expected} devices"),
        ),
        ("env adb devices", format!("env {expected} devices")),
        (
            "env -u adb adb devices",
            format!("env -u adb {expected} devices"),
        ),
        ("env A=1 adb devices", format!("env A=1 {expected} devices")),
        ("time -p adb devices", format!("time -p {expected} devices")),
        (
            "nice -n 5 adb devices",
            format!("nice -n 5 {expected} devices"),
        ),
        ("nohup adb devices", format!("nohup {expected} devices")),
        (
            "stdbuf -o0 adb devices",
            format!("stdbuf -o0 {expected} devices"),
        ),
        (
            "timeout 10 adb devices",
            format!("timeout 10 {expected} devices"),
        ),
        (
            "command adb devices",
            format!("command {expected} devices"),
        ),
        (
            "builtin adb devices",
            format!("builtin {expected} devices"),
        ),
    ] {
        let outcome = admit_with_env(command, &facts, &env).await;
        assert_eq!(outcome, Outcome::Allow { rewritten }, "{command}");
    }
}

#[tokio::test]
async fn the_time_keyword_keeps_its_parser_inserted_word() {
    // `time` 关键字由解析器吃掉并在 words 前面补哨兵词（没有原文位置）：替换只落在 adb 词上。
    let workspace = tempfile::tempdir().unwrap();
    let good = tempfile::tempdir().unwrap();
    plant(&good.path().join("adb"));
    let style = PathStyle::infer(&workspace.path().to_string_lossy());
    let facts = facts(workspace.path(), workspace.path());
    let expected = expected_pinned(&good.path().join("adb"), style).await;
    let env = env_of(&[(
        "PATH",
        path_env(&[good.path().to_string_lossy().into_owned()], style),
    )]);
    let outcome = admit_with_env("time adb devices", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("time {expected} devices")
        }
    );
    // 管道 + time：哨兵词不参与替换，adb 词照常。
    let outcome = admit_with_env("time adb devices | wc -l", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("time {expected} devices | wc -l")
        }
    );
}

#[tokio::test]
async fn quoted_command_words_are_still_adb() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("adb");
    plant(&file);
    let facts = facts(workspace.path(), workspace.path());
    let expected = expected_pinned(&file, facts.style).await;
    // 引号包着的命令词（含拼接）都是裸名 adb：整个词原文换成钉死文本。
    let env = env_of(&[(
        "PATH",
        outside.path().to_string_lossy().into_owned(),
    )]);
    for command in ["'adb' devices", "a'd'b devices", "\"adb\" devices"] {
        let outcome = admit_with_env(command, &facts, &env).await;
        assert_eq!(
            outcome,
            Outcome::Allow {
                rewritten: format!("{expected} devices")
            },
            "{command}"
        );
    }
}

#[tokio::test]
async fn dynamic_words_are_out_of_the_boundary() {
    // 动态展开（点 7 声明不在边界内）：解析器给不出静态字面值的词不判不改写。
    let workspace = tempfile::tempdir().unwrap();
    plant(&workspace.path().join("adb"));
    let facts = facts(workspace.path(), workspace.path());
    let outcome = admit_with_env("$ADB devices", &facts, &env_of(&[])).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: "$ADB devices".to_owned()
        }
    );
}

#[tokio::test]
async fn substitution_commands_are_judged_but_not_rewritten() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    plant(&workspace.path().join("adb"));
    plant(&outside.path().join("adb"));
    let facts = facts(workspace.path(), workspace.path());
    // 命令替换里的 adb 同样执行：判决生效（点 5：一个 workspace 整条拒绝）。替换里的命令词按
    // 同一 cwd 解析（`./adb` 显式路径落进工作区）。
    let outcome = admit_with_env("echo $(./adb devices)", &facts, &env_of(&[])).await;
    assert_eq!(outcome, Outcome::WorkspaceBlocked);
    // 解析成功时只判不改写：替换里的词没有可靠的原文位置，钉死它会破坏外层结构。
    let env = env_of(&[(
        "PATH",
        outside.path().to_string_lossy().into_owned(),
    )]);
    let outcome = admit_with_env("echo $(adb devices)", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: "echo $(adb devices)".to_owned()
        }
    );
}

#[tokio::test]
async fn unsupported_syntax_is_still_checked_where_it_parses() {
    // 解析器在复合结构处停止（unsupported）：已解析出的命令词照判，剩下的交给权限判决链。
    let workspace = tempfile::tempdir().unwrap();
    plant(&workspace.path().join("adb"));
    let facts = facts(workspace.path(), workspace.path());
    let outcome = admit_with_env("./adb devices; if true; then ls; fi", &facts, &env_of(&[])).await;
    assert_eq!(outcome, Outcome::WorkspaceBlocked);
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_symlinks_are_rejected_in_both_directions() {
    let outside = tempfile::tempdir().unwrap();
    let outside_adb = outside.path().join("adb");
    plant(&outside_adb);
    {
        // 工作区内的符号链接指向外部 SDK：字面在工作区内就是 workspace 控制，仍拒（点 3）。
        let workspace = tempfile::tempdir().unwrap();
        let facts = facts(workspace.path(), workspace.path());
        link(&outside_adb, &workspace.path().join("adb"));
        let outcome = admit_with_env("./adb devices", &facts, &env_of(&[])).await;
        assert_eq!(outcome, Outcome::WorkspaceBlocked);
    }
    {
        // 外部符号链接进工作区：realpath 落在工作区内，拒。指向工作区里的**真实文件**——
        // 若指向上面那条符号链接，realpath 会追到工作区外，就不是这条要验的情形了。
        // 链接本身也必须以 adb 命名（命令词识别看 basename），放在外部子目录里避开已用的 outside/adb。
        let workspace = tempfile::tempdir().unwrap();
        let facts = facts(workspace.path(), workspace.path());
        plant(&workspace.path().join("adb"));
        let into_workspace = outside.path().join("linked").join("adb");
        link(&workspace.path().join("adb"), &into_workspace);
        let outcome = admit_with_env(
            &format!("{} devices", word(&into_workspace)),
            &facts,
            &env_of(&[]),
        )
        .await;
        assert_eq!(outcome, Outcome::WorkspaceBlocked);
    }
    {
        // 工作区外的 PATH 项是符号链接、指进工作区：realpath 检查兜住（工作区里放真实 adb，
        // 让裸名搜索命中的是它而不是追到外面的链接）。
        let workspace = tempfile::tempdir().unwrap();
        let facts = facts(workspace.path(), workspace.path());
        plant(&workspace.path().join("adb"));
        let linked_dir = outside.path().join("linked-bin");
        link(workspace.path(), &linked_dir);
        let env = env_of(&[(
            "PATH",
            path_env(&[linked_dir.to_string_lossy().into_owned()], facts.style),
        )]);
        let outcome = admit_with_env("adb devices", &facts, &env).await;
        assert_eq!(outcome, Outcome::WorkspaceBlocked);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn dangling_candidates_are_skipped() {
    // 悬空符号链接与目录形态的候选按“不存在”继续找（shell 的 PATH 搜索同样只要可执行文件）。
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let facts = facts(workspace.path(), workspace.path());
    link(
        &outside.path().join("no-such-target"),
        &outside.path().join("adb"),
    );
    let good = tempfile::tempdir().unwrap();
    plant(&good.path().join("adb"));
    // PATH 先给悬空链接目录、再给好目录：悬空候选被跳过，继续找到后面的真 adb。
    let env = env_of(&[(
        "PATH",
        path_env(
            &[
                outside.path().to_string_lossy().into_owned(),
                good.path().to_string_lossy().into_owned(),
            ],
            facts.style,
        ),
    )]);
    let expected = expected_pinned(&good.path().join("adb"), facts.style).await;
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(
        outcome,
        Outcome::Allow {
            rewritten: format!("{expected} devices")
        }
    );
}

#[cfg(windows)]
#[tokio::test]
async fn unquotable_windows_paths_are_rejected() {
    // 解析出的路径含 `[%!"\r\n]` 时显式拒绝（无法安全引用）。目录名里放 `!`，
    // 工作区（root）放在另一处，让拒绝走到「无法安全引用」这一步。
    let workspace = tempfile::tempdir().unwrap();
    let marked = tempfile::Builder::new()
        .prefix("nibi-adb-!q")
        .tempdir_in(workspace.path().parent().unwrap())
        .unwrap();
    let file = marked.path().join("adb");
    plant(&file);
    let facts = facts(workspace.path(), workspace.path());
    let outcome = admit_with_env(&format!("{} devices", word(&file)), &facts, &env_of(&[])).await;
    let Outcome::Unquotable { path } = outcome else {
        panic!("expected Unquotable");
    };
    assert!(path.contains('!'));
    // 拒绝说明带上路径。
    let message = Outcome::Unquotable { path: path.clone() }
        .decided()
        .err()
        .unwrap();
    assert!(message.contains(&path));
}

#[test]
fn pinning_follows_the_dialect() {
    // POSIX：单引号包裹，`'` 转成 `'\''`。
    assert_eq!(
        pin("/opt/android sdk/platform-tools/adb", PathStyle::Posix).as_deref(),
        Some("'/opt/android sdk/platform-tools/adb'")
    );
    assert_eq!(
        pin("/opt/it's/adb", PathStyle::Posix).as_deref(),
        Some(r"'/opt/it'\''s/adb'")
    );
    // Windows：先换 Git Bash 写法（`\` → `/`，盘符小写 `/c/`）再单引号包裹。
    assert_eq!(
        pin(r"D:\Android\Sdk\platform-tools\adb", PathStyle::Windows).as_deref(),
        Some("'/d/Android/Sdk/platform-tools/adb'")
    );
    assert_eq!(
        pin("D:/Android/Sdk/platform-tools/adb.exe", PathStyle::Windows).as_deref(),
        Some("'/d/Android/Sdk/platform-tools/adb.exe'")
    );
    // 无法安全引用的字符显式拒绝。
    for bad in [r"D:\a!b\adb", r"D:\a%b\adb", r#"D:\a"b\adb"#] {
        assert_eq!(pin(bad, PathStyle::Windows), None, "{bad}");
    }
}

#[test]
fn adb_words_are_recognized_by_name_only() {
    // 裸名认 adb（Windows 的 Git Bash 另认 adb.exe）；带分隔符的词按基名认。
    assert_eq!(adb_word_kind("adb", PathStyle::Posix), Some(Kind::Bare));
    assert_eq!(adb_word_kind("adb", PathStyle::Windows), Some(Kind::Bare));
    assert_eq!(adb_word_kind("adb.exe", PathStyle::Posix), None);
    assert_eq!(adb_word_kind("adb.exe", PathStyle::Windows), Some(Kind::Bare));
    assert_eq!(
        adb_word_kind("/x/bin/adb.exe", PathStyle::Windows),
        Some(Kind::Explicit)
    );
    assert_eq!(adb_word_kind("adb-tool", PathStyle::Posix), None);
    assert_eq!(adb_word_kind("adb/", PathStyle::Posix), None);
    assert_eq!(
        adb_word_kind("/x/bin/adb", PathStyle::Posix),
        Some(Kind::Explicit)
    );
    assert_eq!(
        adb_word_kind(r"C:\x\adb", PathStyle::Windows),
        Some(Kind::Explicit)
    );
    // POSIX 风格不认反斜杠分隔（bash 里反斜杠是转义符，到不了这里）。
    assert_eq!(adb_word_kind(r"C:\x\adb", PathStyle::Posix), None);
}

#[test]
fn static_literals_cover_quotes_but_reject_expansions() {
    assert_eq!(static_literal("adb").as_deref(), Some("adb"));
    assert_eq!(static_literal("'adb'").as_deref(), Some("adb"));
    assert_eq!(static_literal(r#""adb""#).as_deref(), Some("adb"));
    assert_eq!(static_literal("a'd'b").as_deref(), Some("adb"));
    assert_eq!(static_literal(r"ad\b").as_deref(), Some("adb"));
    // 双引号里的 `\$` 是转义：字面值里有 $，但不是动态展开（与 bash 一致）。
    assert_eq!(static_literal(r#""ad"\$"b""#).as_deref(), Some("ad$b"));
    // 未转义的 $ 与反引号是动态展开：整词不判。
    assert_eq!(static_literal(r#""ad"$"b""#), None);
    assert_eq!(static_literal("$(adb)"), None);
    assert_eq!(static_literal("`adb`"), None);
    assert_eq!(static_literal("$ADB"), None);
    assert_eq!(static_literal("'adb"), None);
    assert_eq!(static_literal(r"adb\"), None);
}

#[test]
fn command_word_scan_finds_the_adb_position() {
    let index = |command: &str| {
        let analysis = nibi_kernel_policy::analyze(command);
        let invocation = &analysis.commands[0];
        match command_word_index(&invocation.argv) {
            CommandWord::At(index) => Some(index),
            CommandWord::Lookup | CommandWord::None => None,
        }
    };
    assert_eq!(index("adb devices"), Some(0));
    assert_eq!(index("sudo adb devices"), Some(1));
    assert_eq!(index("sudo -u root adb devices"), Some(3));
    assert_eq!(index("env -u adb adb devices"), Some(3));
    assert_eq!(index("exec -a name adb devices"), Some(3));
    // time 关键字（连同 -p）被解析器吃掉：argv 里直接是 adb。
    assert_eq!(index("time -p adb devices"), Some(0));
    assert_eq!(index("timeout 10 adb devices"), Some(2));
    assert_eq!(index("nice -n 5 adb devices"), Some(3));
    assert_eq!(index("stdbuf -o0 adb devices"), Some(2));
    // 不认识的旗标：放弃（运行时会因 getopt 出错）。
    assert_eq!(index("sudo --whatever adb devices"), None);
    // 查找类整条豁免。
    let analysis = nibi_kernel_policy::analyze("command -v adb");
    assert!(matches!(
        command_word_index(&analysis.commands[0].argv),
        CommandWord::Lookup
    ));
}

#[tokio::test]
async fn env_only_sdk_locations_must_be_absolute() {
    // 相对的 SDK 位置没有可靠的基准目录：跳过（不误钉到内核进程的 cwd 上）。
    let outside = tempfile::tempdir().unwrap();
    let facts = facts(outside.path(), outside.path());
    let env = env_of(&[("ANDROID_HOME", "relative-sdk".to_owned())]);
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(outcome, Outcome::NotFound);
}

#[tokio::test]
async fn empty_sdk_env_values_are_ignored() {
    let outside = tempfile::tempdir().unwrap();
    let facts = facts(outside.path(), outside.path());
    let env = env_of(&[
        ("ANDROID_HOME", String::new()),
        ("ANDROID_SDK_ROOT", String::new()),
    ]);
    let outcome = admit_with_env("adb devices", &facts, &env).await;
    assert_eq!(outcome, Outcome::NotFound);
}

/// `words` 的 span 是原文字节范围（P1 #23 的替换按它切）。
#[test]
fn word_spans_cover_the_original_text() {
    let command = "adb devices && './x/adb' logcat";
    let analysis = nibi_kernel_policy::analyze(command);
    let first = &analysis.commands[0];
    assert_eq!(first.words[0].text, "adb");
    assert_eq!(&command[first.words[0].start..first.words[0].end], "adb");
    let second = &analysis.commands[1];
    assert_eq!(second.words[0].text, "'./x/adb'");
    assert_eq!(
        &command[second.words[0].start..second.words[0].end],
        "'./x/adb'"
    );
}

/// 工作区边界比较用的同款 `PathStyle` 运算（`is_within` 的键与分隔符）。
#[test]
fn facts_compare_paths_within_the_workspace() {
    let root = if cfg!(windows) {
        PathBuf::from(r"C:\ws")
    } else {
        PathBuf::from("/ws")
    };
    let facts = Facts {
        cwd: root.to_string_lossy().into_owned(),
        workspace_root: root.to_string_lossy().into_owned(),
        home: None,
        style: PathStyle::infer(&root.to_string_lossy()),
    };
    let inside = if cfg!(windows) {
        r"C:\ws\platform-tools\adb"
    } else {
        "/ws/platform-tools/adb"
    };
    let outside = if cfg!(windows) {
        r"C:\other\adb"
    } else {
        "/other/adb"
    };
    assert!(facts.style.is_within(inside, &facts.workspace_root));
    assert!(!facts.style.is_within(outside, &facts.workspace_root));
}
