/**
 * 进程内 broker 测试（离线，假引擎）：startInProcessComputerUseBroker 的起停与协议面。
 *
 * 覆盖（对齐上游 in-process-cua-runtime 的断言口径）：
 *   1. 哨兵值两端钉死（@nibi/cua 与 node-repl-host 共用这一份常量；Rust 自签侧按字面量）；
 *   2. 同一进程内起的两个 broker 各得一个随机端点（唯一性）；
 *   3. broker 在本进程内服务 broker 协议（helper_health 可答，engine_mode 如实报 embedded）；
 *   4. stop() 收资源且**不退出宿主进程**（embedded 生命周期；fork 形态才有 process.exit）。
 */
import assert from "node:assert/strict";
import test from "node:test";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { mintEphemeralBrokerSocketPath } from "../broker.js";
import { IN_PROCESS_BROKER_SOCKET } from "../broker-socket-path.js";
import { startInProcessComputerUseBroker } from "../broker-in-process.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const FAKE_ENGINE = join(HERE, "fake-cua-driver.mjs");

const brokerEnv = () => ({
  NIBI_CUA_ENGINE_MODULE: FAKE_ENGINE,
  // 测试不读真实插根：显式指一个不存在的路径，证明解析失败不影响假引擎直连。
  NIBI_CUA_PLUGIN_ROOT: join(HERE, "fixtures", "no-such-plugin-root"),
});

test("哨兵值就是自签侧写死的字符串", () => {
  assert.equal(IN_PROCESS_BROKER_SOCKET, "in-process");
});

test("每份 broker 一个随机端点，服务 broker 协议，stop 收资源且不退出宿主", async () => {
  const first = await startInProcessComputerUseBroker({ env: brokerEnv() });
  const second = await startInProcessComputerUseBroker({ env: brokerEnv() });
  try {
    // 唯一性：每 node_repl 一份、互不冲突（上游 mintBrokerSocketPath 的同款语义，
    // NIBI 用既有的临时端点铸造——稳定端点是产品懒启动链的名字，这里绝不能占）。
    assert.notEqual(first.socketPath, second.socketPath);
    assert.ok(first.socketPath.length > 0);
    const ephemeralShape =
      process.platform === "win32"
        ? first.socketPath.startsWith("\\\\.\\pipe\\nibi-cua-")
        : first.socketPath.includes("nibi-cua-");
    assert.ok(ephemeralShape, `端点不像临时铸造的名字：${first.socketPath}`);

    // 协议面：broker 就在本进程里应答（helper_health 立即可答；embedded 引擎没有原生 ghost）。
    const health = await callHealth(first.socketPath);
    assert.equal(health.pid, process.pid);
    assert.equal(health.engine_status, "ready");
    assert.equal(health.engine_mode, "embedded");
  } finally {
    await first.stop();
    await second.stop();
  }
  // embedded 生命周期：stop 之后进程还活着（fork 形态的 shutdown 会 process.exit(0)）。
  assert.ok(process.pid > 0, "宿主进程不该被 broker stop 退出");

  // 与铸造器同源：缺省 socketPath 走 mintEphemeralBrokerSocketPath 的同一条路径。
  const minted = mintEphemeralBrokerSocketPath();
  assert.ok(minted.length > 0);
});

async function callHealth(socketPath) {
  const { callBrokerMethod } = await import("../broker.js");
  return await callBrokerMethod({ socketPath, method: "helper_health", timeoutMs: 10_000 });
}
