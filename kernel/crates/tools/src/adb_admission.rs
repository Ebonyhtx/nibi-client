//! 内核 Bash 工具的 adb 直接执行准入（P1 #23；上游 apps/zcode-cli v4.0.0 `04-bash.md` 的 adb 准入语义）。
//!
//! 边界（与上游摘要逐条对应）：
//! - 只处理「命令词位置」的 adb：直接调用与透传 wrapper（[`WRAPPERS`]，内核已有的 wrapper 剥离表
//!   `shell_strip` 的名单加上上游点名的 `exec` / `env` / `sudo`）后面的 adb。引号参数、heredoc 正文、
//!   其余参数文本里的 "adb" 不是命令词，不改写不拦截。
//! - 裸名 adb 先搜 Android SDK 位置（`ANDROID_HOME`、`ANDROID_SDK_ROOT`、平台缺省位置），再搜**绝对**
//!   PATH 项；跳过空项、相对项与工作区内的 PATH 项。不跑 `which` / `where`、不跑工作区内可执行、
//!   不读 shell 启动文件——只做文件系统探测。
//! - 工作区边界：字面候选与 canonical realpath 都必须在工作区根之外。工作区内符号链接到外部 SDK 仍拒
//!   （字面在工作区内就是 workspace 控制）；外部符号链接进工作区也拒（realpath 在工作区内）。
//! - 判决：workspace → 拒绝（审批不能绕过，判定挂在权限判决之前的 `validate_input`）；missing → 拒绝；
//!   resolved → 只把命令词替换为校验后的 canonical 绝对路径（单引号包裹），检查与执行同一目标。
//!   Windows 上路径含 `[%!"\r\n]` 时显式拒绝（无法安全引用）。
//! - 复合命令里所有 adb 词（含命令替换里拆得出的子命令，与 policy `bash_subst::segments` 同构）全部
//!   先检查完才允许任何段执行；一个 workspace / missing 就整条拒绝。前后台同检（两条入口共用这里）。
//! - `command -v/-V adb`（查找类）整条豁免；`command adb` 这类透传照判。
//! - 上游声明不在边界内的：脚本体、解释器程序（`bash -c`、`xargs` 等）、动态展开（`$ADB` 之类的
//!   结构化词）、进程替换与 heredoc 里的隐藏替换（内核解析器给不出内层命令文本）。Android MCP 插件
//!   走自己的 child_process，有自己的加固，不归这里。

use std::collections::BTreeMap;
use std::path::Path;

use nibi_kernel_api::env_files::PathStyle;
use nibi_kernel_api::env_path::git_bash_spelling;
use nibi_kernel_policy::{Invocation, SubstitutionKind};

/// 工作区 adb 的拒绝文案（上游 v4.0.0 原文）。权限判决链在 `validate_input` 之后，allow 审批
/// 放行不了这里——判定放在权限之前的入口（不可绕过的权限关卡）。
pub(crate) const WORKSPACE_MESSAGE: &str =
    "Workspace-controlled adb execution is blocked. Use an installed SDK outside the workspace.";

/// 工作区外找不到 adb 的拒绝文案（上游 v4.0.0 原文）。
pub(crate) const NOT_FOUND_MESSAGE: &str = "adb was not found outside the workspace. Configure Android SDK/PATH or use an installed SDK absolute path.";

/// 替换里拆子命令的最多层数（与 policy `bash_subst` 一致）：更深的嵌套解析不出可靠的内层文本。
const MAX_DEPTH: usize = 8;

/// 透传 wrapper：这些名字后面的命令词还是命令词（[`command_word_index`]）。与内核规则匹配已有的
/// wrapper 剥离表（`shell_strip::strip_safe_wrappers`：timeout/time/nice/stdbuf/nohup/command/
/// builtin/noglob + 安全前缀赋值）保持一致，另加 `exec` / `env` / `sudo`（上游点名）。
const WRAPPERS: [&str; 10] = [
    "command", "builtin", "noglob", "exec", "env", "sudo", "time", "nice", "nohup", "stdbuf",
];

/// `timeout` 也透传，但它带必填的时长参数，扫描逻辑单独写（[`timeout_flags`]）。
const TIME_WRAPPER: &str = "timeout";

/// 一次判决的事实。cwd 与 `BashTool::run` 起 `StartCommand` 的选择一致；style 按工作区根的写法推断
/// （本机执行环境的根与本机平台一致；远端机器不经这里，`BashTool` 按 `machine.is_local()` 跳过）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Facts {
    /// 命令的起始目录（显式相对路径按它解析）。
    pub cwd: String,
    /// 工作区根：边界比较的基准。
    pub workspace_root: String,
    /// 用户 home（POSIX 缺省 SDK 位置与 `~` 展开用）。
    pub home: Option<String>,
    /// 路径风格（`Posix` / `Windows`）。Windows 上边界比较与钉死文本都换 Git Bash 写法
    /// （与 policy 的路径规则同一约定，`git_bash_spelling`）。
    pub style: PathStyle,
}

/// 进程环境变量的读取。测试经 [`admit_with_env`] 注入假环境（`+ Sync` 是因为探测跨 `.await`）。
pub(crate) type Env<'a> = &'a (dyn Fn(&str) -> Option<String> + Sync);

/// 准入判决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// 没有 adb 命令词，或全部 adb 命令词都在工作区外解析成功。
    Allow {
        /// 命令词钉死为校验后的 canonical 绝对路径之后的命令；没有 adb 词（或只有替换里的词）时
        /// 与原命令相同。
        rewritten: String,
    },
    /// 命令词位置的 adb 解析到了工作区内（含 realpath）。
    WorkspaceBlocked,
    /// 工作区外找不到 adb。
    NotFound,
    /// Windows 上解析出的路径含无法安全引用的字符（`[%!"\r\n]`）。
    Unquotable { path: String },
}

impl Outcome {
    /// 判决 → 放行时是（可能钉死了 adb 词的）命令，拒绝时是说明文字。两个入口共用：
    /// `validate_input` 取 `Err` 变 `Validation::Invalid`，起命令处取整个结果。
    pub(crate) fn decided(self) -> Result<String, String> {
        match self {
            Self::Allow { rewritten } => Ok(rewritten),
            Self::WorkspaceBlocked => Err(WORKSPACE_MESSAGE.to_owned()),
            Self::NotFound => Err(NOT_FOUND_MESSAGE.to_owned()),
            Self::Unquotable { path } => Err(format!(
                "adb was found outside the workspace, but its path cannot be quoted safely for execution: {path}"
            )),
        }
    }
}

/// 进程环境读取（P1 #23 的取舍）：工具层拿不到入口捕获的 `EnvSnapshot`，而 adb 的 SDK / PATH 解析
/// 需要执行环境的变量；本机执行环境的 shell 继承内核进程的同一份环境，判定与执行一致。远端机器
/// 不经这里（`BashTool` 按 `machine.is_local()` 跳过），报告里记了取舍。
#[expect(
    clippy::disallowed_methods,
    reason = "P1 #23：tools 不是环境入口，adb 准入按任务取舍直接读进程环境（报告已记）"
)]
pub(crate) fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// 生产入口：用当前进程环境判决。
pub(crate) async fn admit(command: &str, facts: &Facts) -> Outcome {
    admit_with_env(command, facts, &process_env).await
}

/// 一次准入判决：找出命令里所有「命令词位置」的 adb，全部解析完才出判决（点 5：一个
/// workspace / missing 就整条拒绝；全解析成功时给出钉死后的命令）。
pub(crate) async fn admit_with_env(command: &str, facts: &Facts, env: Env<'_>) -> Outcome {
    let analysis = nibi_kernel_policy::analyze(command);
    if analysis.has_parse_errors {
        // 解析失败时词的位置不可信（可能漏、可能错切）。交给权限判决链（解析失败的命令不会被
        // 静态检查放行）；这里不猜词、不改写。
        return Outcome::Allow {
            rewritten: command.to_owned(),
        };
    }
    // 顶层命令词（有原文 span，可改写）+ 命令替换里拆得出的子命令词（没有可靠的原文位置：只判不改写）。
    let mut edits: Vec<Edit> = Vec::new();
    let mut probes: Vec<Probe> = Vec::new();
    for invocation in &analysis.commands {
        collect_target(invocation, facts, Rewritable::Yes, &mut edits, &mut probes);
    }
    collect_substitution_targets(&analysis.commands, facts, 0, &mut probes);
    if probes.is_empty() {
        return Outcome::Allow {
            rewritten: command.to_owned(),
        };
    }

    // 解析（同一 (裸名/显式, 值) 只探一次），全部收集完才判决（点 5：先检查完，再谈执行）。
    let mut results: BTreeMap<(Kind, String), Resolution> = BTreeMap::new();
    for probe in &probes {
        let key = (probe.kind, probe.value.clone());
        if results.contains_key(&key) {
            continue;
        }
        results.insert(key, resolve(&probe.value, probe.kind, facts, env).await);
    }

    let mut workspace = false;
    let mut missing = false;
    let mut unquotable: Option<String> = None;
    for probe in &probes {
        let key = (probe.kind, probe.value.clone());
        match &results[&key] {
            Resolution::Pinned(_) => {}
            Resolution::Workspace => workspace = true,
            Resolution::Missing => missing = true,
            Resolution::Unquotable { path } => {
                unquotable.get_or_insert_with(|| path.clone());
            }
        }
    }
    // workspace 优先（安全边界）；其余按 missing > 无法安全引用。
    if workspace {
        return Outcome::WorkspaceBlocked;
    }
    if missing {
        return Outcome::NotFound;
    }
    if let Some(path) = unquotable {
        return Outcome::Unquotable { path };
    }
    // 顶层命令词替换成钉死文本；替换里的词不动（见 [`collect_substitution_targets`]）。
    let pinned = edits
        .iter()
        .filter_map(|edit| {
            let text = match &results[&(edit.kind, edit.value.clone())] {
                Resolution::Pinned(text) => text.clone(),
                _ => return None,
            };
            Some(((edit.start, edit.end), text))
        })
        .collect::<BTreeMap<(usize, usize), String>>();
    Outcome::Allow {
        rewritten: splice(command, pinned),
    }
}

/// 词的种类：裸名（`adb`）还是显式路径（`./adb`、`/x/adb`、`C:\...\adb`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Bare,
    Explicit,
}

/// 词能不能改写：顶层命令词有原文 span（能钉死）；命令替换里的词的位置在外层引号结构里，
/// 重新拼接会破坏结构，只判不改写。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rewritable {
    Yes,
    No,
}

/// 一处待探测的 adb 命令词（顶层与替换里的都收集，按 (kind, value) 去重）。
#[derive(Debug)]
struct Probe {
    kind: Kind,
    /// 命令词的静态字面值（裸名或显式路径原文）。
    value: String,
}

/// 一处要替换的词（顶层命令词，有原文 span）。
#[derive(Debug)]
struct Edit {
    /// 词在原文里的字节范围。
    start: usize,
    end: usize,
    kind: Kind,
    value: String,
}

/// 解析一个 adb 命令词的结果。
#[derive(Debug, Clone)]
enum Resolution {
    /// 在工作区外解析成功；`text` 是替换进命令的钉死文本（已按方言引用）。
    Pinned(String),
    /// 解析到了工作区内（字面或 realpath）。
    Workspace,
    /// 工作区外不存在。
    Missing,
    /// Windows 上无法安全引用。
    Unquotable { path: String },
}

/// 从一条命令里收集 adb 命令词：命令词的位置按 wrapper 扫描（[`command_word_index`]），词的
/// 原文必须是静态字面（动态展开不判，点 7）。
fn collect_target(
    invocation: &Invocation,
    facts: &Facts,
    rewritable: Rewritable,
    edits: &mut Vec<Edit>,
    probes: &mut Vec<Probe>,
) {
    let index = match command_word_index(&invocation.argv) {
        CommandWord::At(index) => index,
        // 查找类（`command -v adb`）整条豁免；只有 wrapper 没有命令（`exec >f`）、不认识的
        // wrapper 写法（运行时会因 getopt 出错）——都没有要判的命令词。
        CommandWord::Lookup | CommandWord::None => return,
    };
    // `time` 关键字是解析器补的词（没有原文位置），words 比 argv 多这一位。
    let Some(word) = invocation.words.get(index + timed_offset(invocation)) else {
        return;
    };
    // 原文去引号后必须与解析器的 argv 一致才算静态字面（含 `$`、反引号、未闭合引号的词取不到值）。
    let Some(literal) = static_literal(&word.text) else {
        return;
    };
    if invocation.argv.get(index).map(String::as_str) != Some(literal.as_str()) {
        return;
    }
    let Some(kind) = adb_word_kind(&literal, facts.style) else {
        return;
    };
    if rewritable == Rewritable::Yes {
        // 解析器补出来的哨兵词（`time` 关键字）没有原文位置，替换只认有 span 的词。
        if word.has_span() {
            edits.push(Edit {
                start: word.start,
                end: word.end,
                kind,
                value: literal.clone(),
            });
        }
    }
    probes.push(Probe {
        kind,
        value: literal,
    });
}

/// 命令替换里拆得出的子命令（与 policy `bash_subst::segments` 同构）：里面的 adb 词同样执行，
/// 判决要生效；它的位置在外层引号结构里，重新拼接会破坏结构，所以只判不改写。
fn collect_substitution_targets(
    commands: &[Invocation],
    facts: &Facts,
    depth: usize,
    probes: &mut Vec<Probe>,
) {
    if depth >= MAX_DEPTH {
        return;
    }
    for invocation in commands {
        for substitution in &invocation.substitutions {
            // Hidden（藏在别的展开、heredoc 正文）与 Process 的内层文本为空，判不了（点 7 声明）。
            if substitution.inner.is_empty()
                || !matches!(
                    substitution.kind,
                    SubstitutionKind::Command | SubstitutionKind::Quoted
                )
            {
                continue;
            }
            let inner = nibi_kernel_policy::analyze(&substitution.inner);
            if inner.has_parse_errors {
                continue;
            }
            for invocation in &inner.commands {
                collect_target(invocation, facts, Rewritable::No, &mut Vec::new(), probes);
            }
            collect_substitution_targets(&inner.commands, facts, depth + 1, probes);
        }
    }
}

/// 命令词扫描的结论。
enum CommandWord {
    /// 命令词在 argv 里的下标。
    At(usize),
    /// 查找类（`command -v/-V adb`）：整条豁免。
    Lookup,
    /// 没有可判的命令词。
    None,
}

/// 命令词在 argv 里的下标：前缀只由透传 wrapper 与它们的已知旗标组成时跳过；遇到不认识的旗标
/// 就放弃（getopt 式的 wrapper 运行时会因未知旗标出错，命令不会执行，判不判都不放行）。
fn command_word_index(argv: &[String]) -> CommandWord {
    let mut at = 0;
    loop {
        let Some(word) = argv.get(at) else {
            // 只有 wrapper 没有命令（`exec >f`、`sudo -k`）。
            return CommandWord::None;
        };
        let name = word.as_str();
        if !WRAPPERS.contains(&name) && name != TIME_WRAPPER {
            return CommandWord::At(at);
        }
        match name {
            "command" => {
                at += 1;
                // command [-p] [-v|-V] 命令：-v / -V 是查找，整条豁免。
                let mut lookup = false;
                while let Some(flag) = argv.get(at) {
                    match flag.as_str() {
                        "-p" => at += 1,
                        "-v" | "-V" => {
                            lookup = true;
                        }
                        "--" => {
                            at += 1;
                            break;
                        }
                        _ => break,
                    }
                    if lookup {
                        break;
                    }
                }
                if lookup {
                    return CommandWord::Lookup;
                }
            }
            "builtin" => {
                at += 1;
                if argv.get(at).map(String::as_str) == Some("--") {
                    at += 1;
                }
            }
            "noglob" => at += 1,
            "exec" => {
                at += 1;
                // exec [-c] [-l] [-a 名字] 命令：-a 的值单独占一个词（其余旗标都不带值）。
                let Some(taken) = exec_flags(argv, at) else {
                    return CommandWord::None;
                };
                at += taken;
            }
            "env" => {
                at += 1;
                let Some(taken) = env_flags(argv, at) else {
                    return CommandWord::None;
                };
                at += taken;
            }
            "sudo" => {
                at += 1;
                let Some(taken) = sudo_flags(argv, at) else {
                    return CommandWord::None;
                };
                at += taken;
            }
            "time" => {
                at += 1;
                // time [-p] [--] 命令；`time` 关键字已由解析器吃掉，这里匹配到的是 `time` 二进制。
                let Some(taken) = plain_flags(argv, at, &["-p", "--"]) else {
                    return CommandWord::None;
                };
                at += taken;
            }
            "nice" => {
                at += 1;
                let Some(taken) = nice_flags(argv, at) else {
                    return CommandWord::None;
                };
                at += taken;
            }
            "nohup" => {
                at += 1;
                let Some(taken) = plain_flags(argv, at, &["--"]) else {
                    return CommandWord::None;
                };
                at += taken;
            }
            "stdbuf" => {
                at += 1;
                let Some(taken) = stdbuf_flags(argv, at) else {
                    return CommandWord::None;
                };
                at += taken;
            }
            _ => {
                // timeout [旗标] 时长 命令：时长必填。
                at += 1;
                let Some(taken) = timeout_flags(argv, at) else {
                    return CommandWord::None;
                };
                at += taken;
                if at < argv.len() {
                    at += 1;
                }
            }
        }
    }
}

/// 跳过一串不带值的旗标（`known` 之外的旗标一律放弃）。返回消费的词数；None = 有不认识的旗标。
fn plain_flags(argv: &[String], mut at: usize, known: &[&str]) -> Option<usize> {
    let mut taken = 0;
    while let Some(word) = argv.get(at) {
        let word = word.as_str();
        if known.contains(&word) {
            at += 1;
            taken += 1;
        } else if word.starts_with('-') && word != "-" {
            return None;
        } else {
            break;
        }
    }
    Some(taken)
}

/// `exec` 的旗标：`-a 名字` 的值单独占一个词，其余（`-c`、`-l`、`--`）不带值。
fn exec_flags(argv: &[String], mut at: usize) -> Option<usize> {
    let mut taken = 0;
    while let Some(word) = argv.get(at) {
        let word = word.as_str();
        if matches!(word, "-c" | "-l" | "--") {
            at += 1;
            taken += 1;
        } else if word == "-a" {
            // 值单独占词；没有值时 exec 运行时会出错。
            argv.get(at + 1)?;
            at += 2;
            taken += 2;
        } else if word.starts_with('-') && word != "-" {
            return None;
        } else {
            break;
        }
    }
    Some(taken)
}

/// `env` 的旗标：`-u/-S/-C` 的值单独占词（`env -u adb adb devices` 的第一个 adb 是变量名）、
/// `--unset=NAME` 等长旗标（`=值` 在同一个词里）、`NAME=值` 形式的赋值，其余是布尔旗标。
fn env_flags(argv: &[String], mut at: usize) -> Option<usize> {
    const VALUED: [&str; 3] = ["-u", "-S", "-C"];
    const PLAIN: [&str; 4] = ["-i", "-0", "-v", "--"];
    const LONG: [&str; 8] = [
        "--unset",
        "--split-string",
        "--chdir",
        "--default-signal",
        "--ignore-signal",
        "--block-signal",
        "--ignore-environment",
        "--null",
    ];
    let mut taken = 0;
    while let Some(word) = argv.get(at) {
        let word = word.as_str();
        if VALUED.contains(&word) {
            // 带值的短旗标：值单独占一个词。
            argv.get(at + 1)?;
            at += 2;
            taken += 2;
        } else if PLAIN.contains(&word) || long_flag(word, &LONG) || is_assignment(word) {
            at += 1;
            taken += 1;
        } else if word.starts_with('-') && word != "-" {
            return None;
        } else {
            break;
        }
    }
    Some(taken)
}

/// `sudo` 的旗标。带值的短旗标逐个列出（`sudo -u adb adb devices` 的第一个 adb 是用户名）；
/// 不认识的写法放弃——sudo 运行时会因未知旗标出错，命令不会执行。
fn sudo_flags(argv: &[String], mut at: usize) -> Option<usize> {
    const VALUED: [&str; 10] = ["-a", "-c", "-C", "-D", "-g", "-h", "-p", "-r", "-T", "-u"];
    const PLAIN: [&str; 15] = [
        "-A", "-B", "-b", "-E", "-e", "-H", "-i", "-k", "-K", "-l", "-n", "-P", "-s", "-S", "-v",
    ];
    const LONG_VALUED: [&str; 11] = [
        "--auth-type",
        "--close-from",
        "--chdir",
        "--group",
        "--host",
        "--other-user",
        "--prompt",
        "--role",
        "--type",
        "--command-timeout",
        "--user",
    ];
    const LONG_PLAIN: [&str; 16] = [
        "--askpass",
        "--background",
        "--bell",
        "--edit",
        "--noexec",
        "--preserve-env",
        "--set-home",
        "--login",
        "--remove-timestamp",
        "--reset-timestamp",
        "--list",
        "--non-interactive",
        "--preserve-groups",
        "--shell",
        "--stdin",
        "--validate",
    ];
    let mut taken = 0;
    while let Some(word) = argv.get(at) {
        let word = word.as_str();
        if VALUED.contains(&word) {
            // 带值的短旗标：值单独占一个词。
            argv.get(at + 1)?;
            at += 2;
            taken += 2;
        } else if PLAIN.contains(&word)
            || long_flag(word, &LONG_VALUED)
            || long_flag(word, &LONG_PLAIN)
        {
            at += 1;
            taken += 1;
        } else if word.starts_with('-') && word != "-" {
            // 不认识的旗标：放弃——sudo 运行时会因未知旗标出错，命令不会执行。
            return None;
        } else {
            // 不是旗标：这是命令词。
            break;
        }
    }
    Some(taken)
}

/// `nice` 的旗标：`-n 调整值`（值单独占词）、附着写法 `-5`、`--adjustment=5`。
fn nice_flags(argv: &[String], mut at: usize) -> Option<usize> {
    let mut taken = 0;
    while let Some(word) = argv.get(at) {
        let word = word.as_str();
        if word == "-n" {
            // 调整值单独占一个词。
            argv.get(at + 1)?;
            at += 2;
            taken += 2;
        } else if word == "--"
            || long_flag(word, &["--adjustment"])
            || is_signed_number(word)
        {
            at += 1;
            taken += 1;
        } else if word.starts_with('-') && word != "-" {
            return None;
        } else {
            break;
        }
    }
    Some(taken)
}

/// `stdbuf` 的旗标：值附着在旗标上（`-o0`、`-eL`），长旗标 `--output=MODE` 等。
fn stdbuf_flags(argv: &[String], mut at: usize) -> Option<usize> {
    const LONG: [&str; 3] = ["--input", "--output", "--error"];
    let mut taken = 0;
    while let Some(word) = argv.get(at) {
        let word = word.as_str();
        let attached = word.len() > 2
            && word.starts_with('-')
            && matches!(word.as_bytes().get(1), Some(b'i' | b'o' | b'e'));
        if attached || word == "--" || long_flag(word, &LONG) {
            at += 1;
            taken += 1;
        } else if word.starts_with('-') && word != "-" {
            return None;
        } else {
            break;
        }
    }
    Some(taken)
}

/// `timeout` 的旗标（时长必填，由调用处再跳过一个词）。
fn timeout_flags(argv: &[String], mut at: usize) -> Option<usize> {
    const VALUED: [&str; 2] = ["-k", "-s"];
    const PLAIN: [&str; 4] = ["--foreground", "--preserve-status", "--verbose", "--"];
    const LONG_VALUED: [&str; 2] = ["--kill-after", "--signal"];
    let mut taken = 0;
    while let Some(word) = argv.get(at) {
        let word = word.as_str();
        if VALUED.contains(&word) {
            // 信号值单独占一个词。
            argv.get(at + 1)?;
            at += 2;
            taken += 2;
        } else if PLAIN.contains(&word) || long_flag(word, &LONG_VALUED) {
            at += 1;
            taken += 1;
        } else if word.starts_with('-') && word != "-" {
            return None;
        } else {
            break;
        }
    }
    Some(taken)
}

/// `--flag` / `--flag=值`（`names` 之一）：长旗标名去掉 `=` 之后的值部分再比较。
fn long_flag(word: &str, names: &[&str]) -> bool {
    let name = word.split('=').next().unwrap_or(word);
    word.starts_with("--") && names.contains(&name)
}

/// `NAME=值` 形式的环境赋值（`env` 的参数）。
fn is_assignment(word: &str) -> bool {
    let Some(at) = word.find('=') else {
        return false;
    };
    let name = &word[..at];
    !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `-5`、`+5` 这种带符号的数字（`nice` 的旧写法调整值）。
fn is_signed_number(word: &str) -> bool {
    let rest = word.strip_prefix(['-', '+']).unwrap_or(word);
    rest.len() < word.len() && !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

/// 解析器给管道补的 `time` 关键字让 words 比 argv 多一个（在最前面，哨兵没有原文位置）。
fn timed_offset(invocation: &Invocation) -> usize {
    let first = invocation.words.first();
    usize::from(
        invocation.words.len() == invocation.argv.len() + 1
            && first.is_some_and(|word| !word.has_span()),
    )
}

/// 词原文的静态字面值：词只由字面字符、引号与转义组成（没有 `$`、反引号，引号都闭合）时返回
/// 去引号后的值；动态展开（点 7 不判）与写法可疑的词返回 None。
fn static_literal(raw: &str) -> Option<String> {
    #[derive(Clone, Copy, PartialEq)]
    enum Quote {
        None,
        Single,
        Double,
    }
    let mut quote = Quote::None;
    let mut out = String::with_capacity(raw.len());
    // shell_strip 的 unquote_first_word 同款扫法：按下标走，转义看下一个字符。
    let chars: Vec<char> = raw.chars().collect();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        at += 1;
        match quote {
            Quote::Single => {
                // 单引号里没有转义（`'\''` 是关闭、转义、再打开三个词素，这里自然接上）。
                if c == '\'' {
                    quote = Quote::None;
                } else {
                    out.push(c);
                }
            }
            Quote::Double => match c {
                '"' => quote = Quote::None,
                '\\' => match chars.get(at) {
                    // 双引号里只有这几个字符可转义；其余反斜杠是字面值。
                    Some('$' | '`' | '"' | '\\') => {
                        out.push(chars[at]);
                        at += 1;
                    }
                    Some('\n') => return None,
                    _ => out.push('\\'),
                },
                // 动态展开：整词不判。
                '$' | '`' => return None,
                other => out.push(other),
            },
            Quote::None => match c {
                '\'' => quote = Quote::Single,
                '"' => quote = Quote::Double,
                '\\' => match chars.get(at) {
                    // 词层面的行继续符让词的边界不可靠：不判。
                    Some('\n') => return None,
                    Some(_) => {
                        out.push(chars[at]);
                        at += 1;
                    }
                    None => return None,
                },
                // 动态展开：整词不判。
                '$' | '`' => return None,
                other => out.push(other),
            },
        }
    }
    (quote == Quote::None).then_some(out)
}

/// 命令词是不是 adb：裸名 `adb`，或显式路径的基名是 `adb`（Windows 写法另认 `adb.exe`）。
/// 其余参数文本里的 "adb" 不会走到这——只有命令词位置的值才进来。
fn adb_word_kind(value: &str, style: PathStyle) -> Option<Kind> {
    // 裸名：adb（Windows 的 Git Bash 另认 adb.exe）。
    if value == "adb" || (style == PathStyle::Windows && value == "adb.exe") {
        return Some(Kind::Bare);
    }
    let has_separator = value.contains('/') || (style == PathStyle::Windows && value.contains('\\'));
    if !has_separator {
        return None;
    }
    let name = value.rsplit(['/', '\\']).next().unwrap_or(value);
    let matches = name == "adb" || (style == PathStyle::Windows && name == "adb.exe");
    matches.then_some(Kind::Explicit)
}

/// 解析一个 adb 命令词：显式路径按 invocation cwd 解析；裸名先搜 SDK 位置再搜绝对 PATH 项。
/// 判决只看第一个存在的候选——shell 的 PATH 搜索也是第一个命中生效，落到后面的候选会钉死
/// 一个与实际执行不同的文件。
async fn resolve(value: &str, kind: Kind, facts: &Facts, env: Env<'_>) -> Resolution {
    match kind {
        Kind::Explicit => {
            probe(&facts.style.resolve(&facts.cwd, value, facts.home.as_deref()), facts)
                .await
                .unwrap_or(Resolution::Missing)
        }
        Kind::Bare => {
            let mut candidates = sdk_candidates(facts, env);
            candidates.extend(path_candidates(facts, env));
            for candidate in candidates {
                if let Some(resolution) = probe(&candidate, facts).await {
                    return resolution;
                }
            }
            Resolution::Missing
        }
    }
}

/// 探测一个候选：存在（普通文件）才有判决；字面或 realpath 落在工作区根之内都是 workspace 控制。
async fn probe(candidate: &str, facts: &Facts) -> Option<Resolution> {
    if !nibi_kernel_fs::is_file(Path::new(candidate)).await {
        return None;
    }
    if facts.style.is_within(candidate, &facts.workspace_root) {
        return Some(Resolution::Workspace);
    }
    // realpath 也必须在工作区外：外部符号链接进工作区同样拒（点 3）。
    let Some(real) = nibi_kernel_fs::canonicalize(Path::new(candidate)).await else {
        // 悬空链接等读不到真实路径的候选按不存在继续找。
        return None;
    };
    let real = real.to_string_lossy().into_owned();
    if facts.style.is_within(&real, &facts.workspace_root) {
        return Some(Resolution::Workspace);
    }
    // 无法安全引用（Windows 的 `[%!"\r\n]`）是显式拒绝，不是“不存在”。
    match pin(&real, facts.style) {
        Some(text) => Some(Resolution::Pinned(text)),
        None => Some(Resolution::Unquotable { path: real }),
    }
}

/// 钉死文本：POSIX 单引号包裹（`'` → `'\''`）；Windows 换 Git Bash 写法（`\` → `/`，盘符 →
/// `/c/x`）后同样单引号包裹，路径含 `[%!"\r\n]` 时显式拒绝。端到端测试用同一函数算期望值。
pub(crate) fn pin(path: &str, style: PathStyle) -> Option<String> {
    let text = match style {
        PathStyle::Posix => path.to_owned(),
        PathStyle::Windows => {
            if path.contains(['%', '!', '"', '\r', '\n']) {
                return None;
            }
            git_bash_spelling(path)
        }
    };
    Some(quote_posix(&text))
}

/// POSIX 单引号包裹：`'` 写成 `'\''`。
fn quote_posix(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// 裸名搜索的 SDK 候选目录：`ANDROID_HOME`、`ANDROID_SDK_ROOT`，再加平台缺省位置
/// （Windows 的 `%LOCALAPPDATA%\Android\Sdk`，POSIX 的 `~/Library/Android/sdk` 与 `~/Android/Sdk`），
/// 都拼 `platform-tools`。相对的 SDK 位置跳过（没有可靠的基准目录）。
fn sdk_candidates(facts: &Facts, env: Env<'_>) -> Vec<String> {
    let mut dirs = Vec::new();
    for name in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(dir) = env(name)
            && facts.style.is_absolute(&dir)
        {
            dirs.push(dir);
        }
    }
    match facts.style {
        PathStyle::Windows => {
            if let Some(base) = env("LOCALAPPDATA")
                && facts.style.is_absolute(&base)
            {
                dirs.push(facts.style.join(&base, &["Android", "Sdk"]));
            }
        }
        PathStyle::Posix => {
            if let Some(home) = facts.home.as_deref() {
                dirs.push(facts.style.join(home, &["Library", "Android", "sdk"]));
                dirs.push(facts.style.join(home, &["Android", "Sdk"]));
            }
        }
    }
    let names: &[&str] = match facts.style {
        // Windows 的候选按 Git Bash 的解析顺序：先 `adb.exe`，再无后缀的 `adb`。
        PathStyle::Windows => &["adb.exe", "adb"],
        PathStyle::Posix => &["adb"],
    };
    let mut candidates = Vec::new();
    for dir in dirs {
        for name in names {
            candidates.push(facts.style.join(&dir, &["platform-tools", name]));
        }
    }
    candidates
}

/// 裸名搜索的 PATH 候选：按风格拆分，跳过空项、相对项与工作区内的项（点 2）。Windows 的条目
/// 去掉首尾的双引号（上游 `04-bash.md` 的 PATH 拆分约定）。
fn path_candidates(facts: &Facts, env: Env<'_>) -> Vec<String> {
    let Some(path) = env("PATH") else {
        return Vec::new();
    };
    let separator = match facts.style {
        PathStyle::Windows => ';',
        PathStyle::Posix => ':',
    };
    let names: &[&str] = match facts.style {
        PathStyle::Windows => &["adb.exe", "adb"],
        PathStyle::Posix => &["adb"],
    };
    let mut candidates = Vec::new();
    for entry in path.split(separator) {
        let entry = match facts.style {
            PathStyle::Windows => entry.trim_matches('"'),
            PathStyle::Posix => entry,
        };
        if entry.is_empty()
            || !facts.style.is_absolute(entry)
            || facts.style.is_within(entry, &facts.workspace_root)
        {
            continue;
        }
        for name in names {
            candidates.push(facts.style.join(entry, &[name]));
        }
    }
    candidates
}

/// 按 span 把钉死文本拼回命令。范围越界或落在 UTF-8 字符边界之外（理论上不会，解析器按词元切）
/// 时放弃那一段替换，按原文保留。
fn splice(command: &str, pinned: BTreeMap<(usize, usize), String>) -> String {
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    for ((start, end), text) in pinned {
        if start < at || end > command.len() {
            continue;
        }
        let Some(head) = command.get(at..start) else {
            continue;
        };
        out.push_str(head);
        out.push_str(&text);
        at = end;
    }
    let Some(tail) = command.get(at..) else {
        return command.to_owned();
    };
    out.push_str(tail);
    out
}

#[cfg(test)]
#[path = "adb_admission_tests.rs"]
mod tests;
