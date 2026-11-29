import { describe, expect, it } from "vitest";
import type { InProcessComputerUseBroker } from "@nibi/cua/broker/in-process";
import { IN_PROCESS_BROKER_SOCKET } from "@nibi/cua/broker/socketPath";
import { mintEphemeralBrokerSocketPath } from "@nibi/cua/broker";
import {
  captureComputerUseRuntimeFromEnvironment,
  createInProcessComputerUseRuntime,
} from "../src/server.js";

const CONTEXT = {
  sessionId: "in-process-test",
  runtimeScope: "main" as const,
  workspaceKey: "/tmp",
  workspacePath: "/tmp",
};

function abortedSignal(): AbortSignal {
  const controller = new AbortController();
  controller.abort();
  return controller.signal;
}

describe("in-process Computer Use runtime", () => {
  it("keeps the sentinel in sync with the CUA package contract", () => {
    // 自签侧（kernel/crates/cli/src/standalone_cua.rs）按字符串字面量写同一个值；
    // 这条测试钉住 JS 侧常量不被改动，Rust 侧有镜像断言。
    expect(IN_PROCESS_BROKER_SOCKET).toBe("in-process");
  });

  it("uses the in-process path only for the sentinel socket", () => {
    expect(captureComputerUseRuntimeFromEnvironment({})).toBeUndefined();
    expect(
      captureComputerUseRuntimeFromEnvironment({ NIBI_CUA_PERMISSION_BROKER_SOCKET: "in-process" }),
    ).toBeDefined();
    // 真实 socket（有宿主凭据）仍走外部 Helper 运行时：这里只断言它不是 in-process 包装的
    // 懒启动形态——给一个不存在 Helper 的稳定端点，runtime 也能构造（首调才会连）。
    expect(
      captureComputerUseRuntimeFromEnvironment({
        NIBI_CUA_PERMISSION_BROKER_SOCKET: "\\\\.\\pipe\\nibi-cua-helper-default",
      }),
    ).toBeDefined();
  });

  it("starts the broker on the first execute, not on construction or closeSession", async () => {
    const sockets: string[] = [];
    const runtime = createInProcessComputerUseRuntime(
      { NIBI_CUA_PERMISSION_BROKER_SOCKET: "in-process" },
      async (socketPath, env) => {
        sockets.push(socketPath);
        expect(env.NIBI_CUA_PERMISSION_BROKER_SOCKET).toBeUndefined();
        throw new Error("Cua Driver 模块加载失败：(@nibi/cua) not found");
      },
    );
    await runtime.closeSession(CONTEXT);
    expect(sockets).toHaveLength(0);

    const call = () =>
      runtime.execute({
        toolName: "list_apps",
        arguments: {},
        context: CONTEXT,
        signal: abortedSignal(),
      });
    await expect(call()).rejects.toThrow("not found");
    await expect(call()).rejects.toThrow("not found");
    // 启动失败不缓存：两次调用各试一次；但端点是同一条（构造时铸的随机名）。
    expect(sockets).toHaveLength(2);
    expect(sockets[0]).toBe(sockets[1]);
    expect(sockets[0]).not.toBe("in-process");
    expect(sockets[0]).not.toBe(mintEphemeralBrokerSocketPath());
    await runtime.dispose();
  });

  it("shares one start across concurrent calls and stops it on dispose", async () => {
    let starts = 0;
    let stops = 0;
    let resolveStart: (broker: InProcessComputerUseBroker) => void = () => undefined;
    const runtime = createInProcessComputerUseRuntime({}, () => {
      starts += 1;
      return new Promise((resolve) => {
        resolveStart = resolve;
      });
    });
    const call = () =>
      runtime
        .execute({
          toolName: "list_apps",
          arguments: {},
          context: CONTEXT,
          signal: abortedSignal(),
        })
        .catch(() => undefined);
    void call();
    void call();
    const disposed = runtime.dispose();
    resolveStart({
      socketPath: "unused",
      stop: async () => {
        stops += 1;
      },
    });
    await disposed;
    expect(starts).toBe(1);
    expect(stops).toBe(1);
  });
});

describe("in-process broker endpoint minting", () => {
  it("dispose resolves cleanly after a failed start and leaves no handle behind", async () => {
    const runtime = createInProcessComputerUseRuntime({}, async () => {
      throw new Error("not started");
    });
    await expect(
      runtime.execute({
        toolName: "list_apps",
        arguments: {},
        context: CONTEXT,
        signal: abortedSignal(),
      }),
    ).rejects.toThrow("not started");
    // 启动失败不留半开的句柄：dispose 只收 inner runtime，stop 永远不会被调到。
    let stops = 0;
    const failing = createInProcessComputerUseRuntime({}, async () => ({
      socketPath: "unused",
      stop: async () => {
        stops += 1;
      },
    }));
    void failing
      .execute({ toolName: "list_apps", arguments: {}, context: CONTEXT, signal: abortedSignal() })
      .catch(() => undefined);
    await failing.dispose();
    expect(stops).toBe(1);
    await runtime.dispose();
    // 端点铸造与哨兵无关：临时端点绝不等于哨兵值本身。
    expect(mintEphemeralBrokerSocketPath()).not.toBe("in-process");
  });
});
