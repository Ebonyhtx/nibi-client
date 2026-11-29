/**
 * 进程内 broker（独立 CLI 形态；上游对应物 `@zcode/zcode-cua/broker/in-process` 的
 * `startInProcessComputerUseBroker`）。裸终端跑 `nibi`（Rust 内核 `nibi-rs`）时没有桌面
 * Host 注入的 broker socket——自签的哨兵值（`in-process`）让 node_repl 宿主在**本进程内**
 * 自起一份 broker，自己连自己：
 *
 *   nibi-rs（顶层 CLI，darwin / win32，无宿主凭据）
 *     │ 自签 { socket: "in-process", pluginAuthority: <随机> }（standalone_cua.rs）
 *     ▼
 *   node_repl 宿主（node-repl-host bundle）── 首次 CUA 调用 ──▶ startInProcessComputerUseBroker
 *     └─ createComputerUseRuntime ── 随机 socket / 命名管道 ──▶ 同进程 broker
 *
 * 与外部 Helper 的关系（与上游边界一致）：socket 是真实端点时照旧走 Helper 懒启动；
 * 只有哨兵值走这份实现。生命周期跟随 node_repl 进程：首次调用才起（启动失败不缓存，
 * 下次调用重试），`stop()` 收资源（不退出宿主进程），不注册 exit/信号钩子。
 *
 * ## 安全边界与已接受风险（对齐上游声明的格式）
 *
 * broker 监听一个本机 socket，连接后**不校验对端身份、没有 token 握手**，收到请求就以本进程
 * 的身份执行 UI 读取、截图与输入。这是已接受的风险，不是"没有风险"：
 *
 * | 平台 | 能挡住谁 | 挡不住谁 | 后果 |
 * |---|---|---|---|
 * | macOS | 其他用户（临时目录按 uid 隔离、0700） | 同 uid 的任意进程（随机名挡不住 `readdir`） | 没有 TCC 授权的同 uid 进程可以借用**运行 CLI 的终端 App** 的辅助功能与屏幕录制授权 |
 * | Windows | 依赖命名管道默认 ACL（未单独核实对其他用户的效果） | 同用户的任意进程 | 同用户、同完整性级别的进程本来就能直接调 UIA 和发送输入，不构成额外提权 |
 *
 * 暴露窗口：从首次 CUA 调用到 node_repl 退出；没用过 CUA 的会话不监听。
 * 接受理由与上游一致：需求是"拿到一个二进制就能用"，第一阶段不做外部鉴权；影响面只限主动
 * 在终端运行独立 CLI 并（macOS 上）给终端授过权的用户。以下任一条件成立时必须先补对端校验：
 * 独立 CLI 默认开启 computer-use / 面向外部用户发布 / 暴露窗口变长（常驻后台）。
 * 可选补法（未实现）：校验对端 pid 等于本进程 pid；或要求连接先出示 pluginAuthority。
 */

import { mintEphemeralBrokerSocketPath } from "./broker.js";
import { startHelper } from "./helper/main.js";

/**
 * @param {{ socketPath?: string, env?: NodeJS.ProcessEnv }} options
 *   `socketPath` 缺省时铸一个临时端点（每进程随机：win 命名管道 / unix socket 落在按 uid
 *   隔离的 0700 目录）；测试与多宿主并发各得各的名字。`env` 传给引擎与 Helper 语义层
 *   （调用方应剔除哨兵 socket 值本身，其余如 `NIBI_CUA_PLUGIN_ROOT` / `NIBI_CUA_ENGINE_MODULE`
 *   原样透传）。
 * @returns {Promise<{ socketPath: string, stop: () => Promise<void> }>}
 */
export async function startInProcessComputerUseBroker(options = {}) {
  const env = options.env ?? process.env;
  const socketPath = options.socketPath ?? mintEphemeralBrokerSocketPath({ env });
  const handle = await startHelper({ socketPath, env, lifecycle: "embedded" });
  return {
    socketPath: handle.socketPath,
    stop: () => handle.shutdown(),
  };
}
