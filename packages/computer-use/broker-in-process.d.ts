export interface StartInProcessComputerUseBrokerOptions {
  /** 缺省时铸临时端点（每进程随机：win 命名管道 / 0700 目录下的 unix socket）。 */
  socketPath?: string;
  /** 引擎与 Helper 语义层的进程环境；调用方应剔除哨兵 socket 值本身。 */
  env?: NodeJS.ProcessEnv;
}

export interface InProcessComputerUseBroker {
  readonly socketPath: string;
  /** 收资源（引擎 + socket server）；embedded 形态绝不退出宿主进程。 */
  stop(): Promise<void>;
}

export declare function startInProcessComputerUseBroker(
  options?: StartInProcessComputerUseBrokerOptions,
): Promise<InProcessComputerUseBroker>;
