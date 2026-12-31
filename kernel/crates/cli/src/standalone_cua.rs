//! 独立 CLI 的进程内 Computer Use 凭据自签（上游对应物
//! `docs/design/v2/cua-standalone-in-process-broker.md`「形态判定」，NIBI 化）。
//!
//! 裸终端跑 `nibi`（本二进制）时没有桌面 Host 注入的 broker 凭据，`node_repl` 宿主拿不到
//! `NIBI_CUA_PERMISSION_BROKER_SOCKET`，Computer Use 整条链路不存在。上游的形态是 Node 顶层
//! CLI 在进程内快照自签；NIBI 的顶层 CLI 是本 crate——自签进入口的环境快照（`EnvSnapshot`，
//! 只改快照、不写真实进程环境），借道既有链路到达 node_repl 子进程：
//!
//!   本入口（TUI / `-p`，darwin / win32，快照里没有 broker socket）
//!     │ 自签 { socket: "in-process", pluginAuthority: <随机>, host: node_repl 执行面 }
//!     ▼
//!   node_repl_env 快照投影（runtime/src/node_repl.rs 的 CUA_ENV 白名单复制）
//!     ▼
//!   node-repl-host（node_repl 子进程）── socket == "in-process" ──▶ 本进程内 broker
//!
//! 不新增环境变量：socket 字段用哨兵值 `in-process`，复用既有的
//! `NIBI_CUA_PERMISSION_BROKER_SOCKET` / `NIBI_CUA_PLUGIN_AUTHORITY` 键名（TS 侧常量
//! `IN_PROCESS_BROKER_SOCKET` 在 `packages/computer-use/broker-socket-path.js`，测试钉住两边相等）。
//!
//! ## 安全边界与已接受风险（对齐上游风险声明的格式）
//!
//! 进程内 broker（`startInProcessComputerUseBroker`，与 Helper 同一份 `startHelper` 实现）
//! 监听一个本机 socket，连接后**不校验对端身份、没有 token 握手**，收到请求就以本进程的身份
//! 执行 UI 读取、截图与输入。这是已接受的风险，不是"没有风险"：
//!
//! | 平台 | 能挡住谁 | 挡不住谁 | 后果 |
//! |---|---|---|---|
//! | macOS | 其他用户（临时目录按 uid 隔离、0700） | 同 uid 的任意进程（随机名挡不住 `readdir`） | 没有 TCC 授权的同 uid 进程可以借用**运行 CLI 的终端 App** 的辅助功能与屏幕录制授权 |
//! | Windows | 依赖命名管道默认 ACL（未单独核实对其他用户的效果） | 同用户的任意进程 | 同用户、同完整性级别的进程本来就能直接调 UIA 和发送输入，不构成额外提权 |
//!
//! 暴露窗口：从 node_repl 的首次 CUA 调用到该子进程退出；没用过 CUA 的会话不监听。
//! 接受理由：需求是"拿到一个二进制就能用"，第一阶段不做外部鉴权；影响面只限主动在终端运行
//! 独立 CLI 并（macOS 上）给终端授过权的用户。以下任一条件成立时必须先补对端校验：独立 CLI
//! 默认开启 computer-use / 面向外部用户发布 / 暴露窗口变长（常驻后台）。可选补法（未实现）：
//! 校验对端 pid 等于 node_repl 子进程的 pid；或要求连接先出示 pluginAuthority。
//!
//! 凭据到达面：快照会投影到 MCP stdio 子进程的白名单（CUA_ENV 只复制给 node_repl）与 Bash 的
//! shell 快照。内核的 Bash 子进程环境暂无 Node 侧 `sanitizeNibiRuntimeEnv` 的同款剔除（既有
//! 缺口，桌面注入的真实凭据今天同样在 shell 快照里），哨兵值与 provenance 随机数经 Bash 子进程
//! 可见不构成新能力——同名 uid 进程本来就能连上无鉴权的 broker（已接受风险覆盖）。

use std::path::Path;

use nibi_kernel_base::secret::EnvSnapshot;

use crate::Startup;
use crate::args::Mode;

/// 哨兵 socket 值：node_repl 宿主据此在本进程内自起 broker。
/// 与 `packages/computer-use/broker-socket-path.js` 的 `IN_PROCESS_BROKER_SOCKET` 钉成相等。
const IN_PROCESS_BROKER_SOCKET: &str = "in-process";
/// 复用桌面注入用的既有键名（不新增环境变量）。
const BROKER_SOCKET_ENV: &str = "NIBI_CUA_PERMISSION_BROKER_SOCKET";
const PLUGIN_AUTHORITY_ENV: &str = "NIBI_CUA_PLUGIN_AUTHORITY";
/// 执行面声明键（与桌面 Host 注入的同一组；非机密，见 packages/shared/src/runtimeEnv.ts）。
const HOST_NODE_REPL_ENV: &str = "NIBI_HOST_NODE_REPL";
const NODE_EXEC_PATH_ENV: &str = "NIBI_NODE_EXEC_PATH";

/// 形态判定（对齐上游三条件）：交互会话入口（TUI / `-p`，`run()` 只服务 Job::Session；
/// `app-server` / `executor` 有自己的装配路径，一律不自签——桌面、远端都经它们走注入凭据）、
/// 本机桌面平台（macOS 的 TCC 主体是启动 CLI 的终端 App；Windows 没有 TCC）。
fn eligible(mode: &Mode) -> bool {
    matches!(mode, Mode::Tui | Mode::Print) && (cfg!(windows) || cfg!(target_os = "macos"))
}

/// 快照里已有 broker socket（桌面凭据、或半组凭据的残留）时绝不覆盖：宿主注入是权威来源，
/// 自签只在**没有**宿主凭据时生效（上游同款："不覆盖宿主凭据"）。
#[must_use]
pub(crate) async fn mint_if_eligible(startup: Startup, mode: &Mode) -> Startup {
    if !eligible(mode) || !should_self_sign(&startup.env) {
        return startup;
    }
    // 执行面缺席（找不到可用的 node）时 fail-closed：node_repl 装不出来，CUA 无处附着，
    // 自签一组没人消费的凭据只会让诊断更绕。
    let Some(node) = resolve_node(&startup.env).await else {
        return startup;
    };
    let authority = mint_authority();
    Startup {
        env: mint_into_env(startup.env, &node, &authority),
        ..startup
    }
}

/// 没有宿主凭据才自签：socket 键缺席或空值（半组残留/正在轮换）都不覆盖、不补半组——
/// 上游的 capture 语义（"半组说明上游注入不完整，fail-closed 不能复用另一半"）在这里
/// 落成"不去自签覆盖它"。
fn should_self_sign(env: &EnvSnapshot) -> bool {
    env.get(BROKER_SOCKET_ENV)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none()
}

/// 自签的四键写进快照（只改快照、不写真实进程环境——凭据不回写任何子进程继承面，
/// node_repl 拿到的方式与桌面形态相同：白名单投影）。
fn mint_into_env(env: EnvSnapshot, node: &str, authority: &str) -> EnvSnapshot {
    env.with_var(BROKER_SOCKET_ENV, IN_PROCESS_BROKER_SOCKET)
        .with_var(PLUGIN_AUTHORITY_ENV, authority)
        .with_var(HOST_NODE_REPL_ENV, "1")
        .with_var(NODE_EXEC_PATH_ENV, node)
}

/// pluginAuthority：config-provenance 随机数（桌面用 `randomBytes(16).toString("hex")` 的同一
/// 形状）。随机源按 README §4 取 base 的 random——本类值（token/锁随机串）的既定入口；
/// 加密强度随机只在 platform（ring），provenance 标记不属于那类。
fn mint_authority() -> String {
    format!(
        "{:016x}{:016x}",
        nibi_kernel_base::random::u64(),
        nibi_kernel_base::random::u64()
    )
}

/// node 可执行路径，解析顺序：
///   1. 快照里显式的 `NIBI_NODE_EXEC_PATH`（桌面/用户注入；无凭据但显式给了执行面时沿用）；
///   2. 本二进制同目录的 `node[.exe]`（npm 全局/nvm 布局里 bin 目录与 shim 同层）；
///   3. 快照 PATH 逐目录找（`nibi` 经 npm 安装的用户必有 node 在 PATH 上）。
///
/// 只做存在性检查（`nibi-kernel-fs` 的同款口径）；node 损坏时 node_repl MCP 启动失败会把真实
/// 原因暴露出来，首调 CUA 报错可见。
async fn resolve_node(env: &EnvSnapshot) -> Option<String> {
    if let Some(existing) = explicit_node(env) {
        return Some(existing);
    }
    let exe_dir = current_exe_dir()?;
    if let Some(found) = node_at(&exe_dir).await {
        return Some(found);
    }
    let search_path = env.get("PATH")?;
    node_on_path(search_path).await
}

/// 快照里显式声明的执行面：去空白后非空才算。
fn explicit_node(env: &EnvSnapshot) -> Option<String> {
    env.get(NODE_EXEC_PATH_ENV)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[expect(
    clippy::disallowed_methods,
    reason = "入口 crate 是唯一读取进程事实的位置（README §4）"
)]
fn current_exe_dir() -> Option<std::path::PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

async fn node_at(dir: &Path) -> Option<String> {
    let candidate = dir.join(if cfg!(windows) { "node.exe" } else { "node" });
    nibi_kernel_fs::is_file(&candidate)
        .await
        .then(|| candidate.to_string_lossy().into_owned())
}

async fn node_on_path(search_path: &str) -> Option<String> {
    let separator = if cfg!(windows) { ';' } else { ':' };
    for dir in search_path.split(separator).filter(|dir| !dir.is_empty()) {
        if let Some(found) = node_at(Path::new(dir)).await {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
#[path = "standalone_cua_tests.rs"]
mod tests;
