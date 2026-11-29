export { resolveBrokerSocketPath } from "./broker.js";

/**
 * 进程内 broker 的哨兵 socket 值（独立 CLI 形态，上游对应物见
 * apps/zcode-cli/docs/design/v2/cua-standalone-in-process-broker.md）：
 * `NIBI_CUA_PERMISSION_BROKER_SOCKET` 是这个值时，node_repl 宿主**不在本进程外找 Helper**，
 * 而是在首次 CUA 调用时于本进程内自起 broker（`startInProcessComputerUseBroker`，
 * 与 Helper 同一份实现），自己连自己。
 *
 * 本包与 `kernel/crates/cli/src/standalone_cua.rs`（自签侧）是这条契约的两端；
 * Rust 侧的同名常量按字符串字面量写死，测试钉住两边相等。
 */
export const IN_PROCESS_BROKER_SOCKET = "in-process";
