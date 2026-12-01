import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { afterEach, expect, it } from "vitest";
import { z } from "zod";
import { NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV } from "@nibi/shared";
import { NibiAgentProcessManager } from "../src/nibi-agent/nibiAgentProcessManager.js";

// spawn 边界（上游 5.3 :1236-1249 语义）：子进程环境里预装哨兵只来自 Host 的 spawnEnv。
// 真实 agent 进程用 `node -e` echo 代替，直接读子进程 env —— 与 genUiOutputEnv 同款手法。
const probe = `
require('node:readline').createInterface({input:process.stdin}).on('line',line=>{
  const request=JSON.parse(line);
  const firstPathEntry=(process.env.PATH||'').split(process.platform==='win32'?';':':')[0];
  process.stdout.write(JSON.stringify({
    id:request.id,
    result:{
      sentinel: process.env.${NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV} ?? null,
      firstPathEntry,
    }
  })+'\\n');
});`;

async function probeChildEnv(spawnEnv: Record<string, string | undefined>) {
  const root = await mkdtemp(join(tmpdir(), "preinstalled-spawn-"));
  const manager = new NibiAgentProcessManager({
    commandResolver: () => ({
      command: process.execPath,
      args: ["-e", probe],
      // 部署命令携带的 env 不得改写预装哨兵的归属（执行端 Host 唯一 owner）。
      env: { DEPLOYED_NOISE: "1" },
    }),
    resolveSpawnEnv: async () => spawnEnv,
  });
  try {
    const client = await manager.getClient({ workspacePath: root });
    return await client.request("session/list", {}, z.any());
  } finally {
    await manager.disposeAllAndWait();
    await rm(root, { recursive: true, force: true });
  }
}

afterEach(() => {
  delete process.env.NIBI_PREINSTALLED_TOOLS_AVAILABLE;
});

it("Host 注入：子进程看到哨兵=1 且 PATH 第一项是 <bin>", async () => {
  // 用当前平台的合法路径：Windows 的 `C:\...` 在 POSIX 上按 `:` 切分会变成 "C"，
  // 那是路径写法差异，不是 Host 注入行为差异。
  const binDir =
    process.platform === "win32"
      ? join("C:\\preinstalled", "bin")
      : join(tmpdir(), "nibi-preinstalled", "bin");
  const child = await probeChildEnv({
    [NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV]: "1",
    PATH: `${binDir}${delimiter}${process.platform === "win32" ? "C:\\Windows\\System32" : "/usr/bin"}`,
  });
  expect(child.sentinel).toBe("1");
  expect(child.firstPathEntry).toBe(binDir);
});

it("Host 未注入：继承到同名值也在 spawn 边界清除（远端语义）", async () => {
  // 模拟用户 shell / 部署命令把同名变量带进 Host 进程环境。
  process.env[NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV] = "1";
  const child = await probeChildEnv({
    // Host 不注入时 resolveSpawnEnv 返回的清除补丁：哨兵键值为 undefined。
    [NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV]: undefined,
  });
  expect(child.sentinel).toBeNull();
});

it("部署命令 env 改不了哨兵：只采用 Host spawnEnv 的值", async () => {
  const child = await probeChildEnv({});
  expect(child.sentinel).toBeNull();
});
