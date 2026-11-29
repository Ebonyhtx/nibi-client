export declare function resolveBrokerSocketPath(options?: {
  dir?: string;
  env?: Record<string, string | undefined>;
}): string;

/** 哨兵 socket 值（见 broker-socket-path.js 的注释）；自签侧的 Rust 常量与之钉成相等。 */
export declare const IN_PROCESS_BROKER_SOCKET: "in-process";
