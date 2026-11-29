import { execFile, spawn } from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

/**
 * Windows 入口 shim 行为验收（语义参照上游 preinstalledEntryShim.test.ts 与
 * docs/preinstalled-tools/windows-entry-shim.md 的验收表）。
 * 目标用 node.exe：能回显收到的参数和环境，也能派生后代进程。
 * 前置：shim 已由 `pnpm --filter @nibi/desktop prepare:preinstalled-entry-shim` 构建
 * （测试内 --ensure 命中缓存为秒级；未构建时先跑一轮真实编译）。
 */
const execFileAsync = promisify(execFile);
const desktopRoot = resolve(import.meta.dirname, "..");
const builtShim = join(
  desktopRoot,
  "bundled-tools",
  `win32-${process.arch}`,
  "preinstalled-entry-shim",
  "nibi-preinstalled-entry-shim.exe",
);
const buildScript = join(desktopRoot, "scripts", "build-windows-preinstalled-entry-shim.mjs");

const echoProgram = [
  "process.stdout.write(JSON.stringify({",
  "argv:process.argv.slice(1),",
  "fixedDefault:process.env.SHIM_DEFAULT,",
  "fixedSet:process.env.SHIM_SET,",
  "unset:process.env.SHIM_UNSET,",
  "}));",
].join("");
const backgroundChildProgram = [
  "const child=require('node:child_process').spawn(process.execPath,['-e','setTimeout(()=>{},60000)'],{stdio:'ignore',detached:true});",
  "child.unref();",
  "console.log(child.pid);",
].join("");
/** 目标保持存活并打印后代 pid：供「结束 shim → 作业对象连坐」用例。 */
const longRunningTargetProgram = [
  "const child=require('node:child_process').spawn(process.execPath,['-e','setTimeout(()=>{},60000)'],{stdio:'ignore',detached:true});",
  "child.unref();",
  "console.log(child.pid);",
  "setInterval(()=>{},1000);",
].join("");
const isAlive = (pid: number) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};
/** 轮询直到条件给出非空结果；超时抛错（避免 stdout data 与 exit 事件的缓冲竞态）。 */
async function waitForValue(read: () => string | undefined, timeoutMs = 15000): Promise<string> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = read();
    if (value !== undefined) return value;
    if (Date.now() > deadline) throw new Error("等待条件超时");
    await new Promise((done) => setTimeout(done, 50));
  }
}

let root: string;
let counter = 0;
const roots: string[] = [];

beforeAll(async () => {
  // shim 未就绪时现场构建（--ensure 有缓存即复用，秒级返回）。
  await execFileAsync(process.execPath, [buildScript, "--ensure"], { timeout: 300000 });
}, 360000);

afterAll(async () => {
  await Promise.all(roots.splice(0).map((path) => rm(path, { recursive: true, force: true })));
});

async function entry(config: {
  target?: string;
  args?: string[];
  env?: unknown[];
  raw?: string;
  noExe?: boolean;
}) {
  counter += 1;
  const directory = join(root, `entry-${counter}`);
  await mkdir(directory, { recursive: true });
  const exe = join(directory, "tool.exe");
  if (!config.noExe) await copyFile(builtShim, exe);
  await writeFile(
    join(directory, "tool.shim"),
    config.raw ??
      JSON.stringify({
        schemaVersion: 1,
        target: config.target ?? process.execPath,
        args: config.args ?? ["-e", echoProgram],
        env: config.env ?? [],
      }),
  );
  return { directory, exe };
}

describe.skipIf(process.platform !== "win32")("Windows 入口 shim", () => {
  beforeAll(async () => {
    root = await mkdtemp(join(tmpdir(), "nibi-entry-shim-"));
    roots.push(root);
  });

  it("启动目标并回显参数与调用方原文（参数原样追加，不重新解析）", async () => {
    const { exe } = await entry({ args: ["-e", echoProgram] });
    const { stdout } = await execFileAsync(exe, ["a b", `"quoted"`, "--flag=x"], {
      timeout: 30000,
    });
    const echoed = JSON.parse(stdout) as { argv: string[] };
    // -e 模式下 process.argv.slice(1) 就是调用方参数：逐字透传（含空格与内嵌引号）。
    expect(echoed.argv).toEqual(["a b", `"quoted"`, "--flag=x"]);
  });

  it("环境三态：set 覆盖 / default 只在变量不存在时设置（空值存在也不覆盖）/ unset 删除", async () => {
    const { exe } = await entry({
      args: ["-e", echoProgram],
      env: [
        { name: "SHIM_SET", action: "set", value: "from-shim" },
        { name: "SHIM_DEFAULT", action: "default", value: "from-shim" },
        { name: "SHIM_UNSET", action: "unset" },
      ],
    });
    const withDefaults = await execFileAsync(exe, [], {
      timeout: 30000,
      env: { ...process.env, SHIM_SET: "from-caller", SHIM_UNSET: "from-caller" },
    });
    const echoed = JSON.parse(withDefaults.stdout) as Record<string, string>;
    expect(echoed.fixedSet).toBe("from-shim");
    expect(echoed.fixedDefault).toBe("from-shim");
    expect(echoed.unset).toBeUndefined();

    const withExistingDefault = await execFileAsync(exe, [], {
      timeout: 30000,
      env: { ...process.env, SHIM_SET: "from-caller", SHIM_DEFAULT: "", SHIM_UNSET: "" },
    });
    expect((JSON.parse(withExistingDefault.stdout) as Record<string, string>).fixedDefault).toBe(
      "",
    );
  });

  it("退出码透传：目标非零退出 → shim 返回同一退出码", async () => {
    const { exe } = await entry({ args: ["-e", "process.exit(7)"] });
    await expect(execFileAsync(exe, [], { timeout: 30000 })).rejects.toMatchObject({ code: 7 });
  });

  it("配置缺失 / 目标不存在 / 配置非法：stderr 一行原因 + 固定退出码 127", async () => {
    const { exe, directory } = await entry({ raw: "" });
    // 空配置（无 schemaVersion）：shim 运行到解析失败，127。
    await expect(execFileAsync(exe, [], { timeout: 30000 })).rejects.toMatchObject({ code: 127 });
    // 目标不存在：shim 先探测目标文件，127（spawn 层错误发生在 shim 自身缺失时，另行冒烟）。
    await writeFile(
      join(directory, "tool.shim"),
      JSON.stringify({ schemaVersion: 1, target: "missing-target.exe", args: [], env: [] }),
      "utf8",
    );
    await expect(execFileAsync(exe, [], { timeout: 30000 })).rejects.toMatchObject({ code: 127 });
    await writeFile(join(directory, "tool.shim"), JSON.stringify({ schemaVersion: 2 }), "utf8");
    await expect(execFileAsync(exe, [], { timeout: 30000 })).rejects.toMatchObject({ code: 127 });
  });

  it("结束 shim（作业对象）：目标及其后代一起结束，不留孤儿", async () => {
    const { exe } = await entry({ args: ["-e", longRunningTargetProgram] });
    const child = spawn(exe, [], { stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    child.stdout!.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
    });
    // 目标保持存活并打印后代 pid；拿到 pid 即说明目标与后代都在作业内。
    const grandchildPid = Number(await waitForValue(() => /(\d+)/.exec(stdout)?.[1]));
    expect(isAlive(grandchildPid)).toBe(true);
    // 结束 shim：作业对象关闭，目标与其派生的后代一起结束。
    child.kill("SIGKILL");
    await new Promise((done) => child.once("close", done));
    await new Promise((done) => setTimeout(done, 500));
    expect(isAlive(grandchildPid)).toBe(false);
  });

  it("目标正常结束：它有意留在后台的后代进程不被连坐", async () => {
    const { exe } = await entry({ args: ["-e", backgroundChildProgram] });
    const { stdout } = await execFileAsync(exe, [], { timeout: 30000 });
    const grandchildPid = Number(/(\d+)/.exec(stdout)?.[1]);
    expect(Number.isFinite(grandchildPid)).toBe(true);
    await new Promise((done) => setTimeout(done, 300));
    expect(isAlive(grandchildPid)).toBe(true);
    process.kill(grandchildPid, "SIGKILL");
  });
});
