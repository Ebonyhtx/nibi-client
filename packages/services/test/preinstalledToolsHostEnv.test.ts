import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  buildPreinstalledToolsHostEnv,
  prependPathEntries,
  resolvePreinstalledToolsBinDirForTest,
} from "../src/nibi-agent/preinstalledToolsHostEnv.js";

describe("buildPreinstalledToolsHostEnv", () => {
  it("注入：哨兵=1 且 PATH 第一项是 <bin>", () => {
    const env = buildPreinstalledToolsHostEnv({
      preinstalledToolsBinDir: "C:\\data\\.nibi\\preinstalled-tools\\production\\bin",
      processEnv: { PATH: "C:\\Windows\\System32;C:\\Tools" },
      platform: "win32",
    });
    expect(env.NIBI_PREINSTALLED_TOOLS_AVAILABLE).toBe("1");
    expect(env.PATH).toBe(
      "C:\\data\\.nibi\\preinstalled-tools\\production\\bin;C:\\Windows\\System32;C:\\Tools",
    );
    // Windows 的继承 `Path` 变体必须显式清掉，spawn 后子进程只剩一个 PATH。
    expect(env.Path).toBeUndefined();
  });

  it("注入（posix）：`: ` 分隔、不动 Path 键", () => {
    const bin = "/home/u/.nibi/preinstalled-tools/production/bin";
    const env = buildPreinstalledToolsHostEnv({
      preinstalledToolsBinDir: bin,
      processEnv: { PATH: "/usr/bin:/bin" },
      platform: "linux",
    });
    expect(env.NIBI_PREINSTALLED_TOOLS_AVAILABLE).toBe("1");
    expect(env.PATH).toBe(`${bin}:/usr/bin:/bin`);
    expect(env.Path).toBeUndefined();
  });

  it("未注入（远端/非桌面）：哨兵显式清除，继承到同名值也不保留；PATH 不改写", () => {
    const env = buildPreinstalledToolsHostEnv({
      processEnv: {
        PATH: "/usr/bin",
        // 模拟继承：用户 shell 或部署命令里带了同名值。
        NIBI_PREINSTALLED_TOOLS_AVAILABLE: "1",
      },
      platform: "linux",
    });
    expect(env.NIBI_PREINSTALLED_TOOLS_AVAILABLE).toBeUndefined();
    expect("NIBI_PREINSTALLED_TOOLS_AVAILABLE" in env).toBe(true);
    expect(env.PATH).toBeUndefined();
    expect("PATH" in env).toBe(false);
    // Windows 入口 shim 同属哨兵纪律：未注入时显式清除继承的同名值。
    expect(env.NIBI_PREINSTALLED_ENTRY_SHIM).toBeUndefined();
    expect("NIBI_PREINSTALLED_ENTRY_SHIM" in env).toBe(true);
  });

  it("注入 Windows 入口 shim：NIBI_PREINSTALLED_ENTRY_SHIM 原样透传；缺席时显式清除", () => {
    const injected = buildPreinstalledToolsHostEnv({
      preinstalledToolsBinDir: "C:\\data\\.nibi\\preinstalled-tools\\production\\bin",
      preinstalledEntryShimPath:
        "C:\\app\\resources\\preinstalled-entry-shim\\nibi-preinstalled-entry-shim.exe",
      processEnv: { PATH: "C:\\Windows\\System32" },
      platform: "win32",
    });
    expect(injected.NIBI_PREINSTALLED_ENTRY_SHIM).toBe(
      "C:\\app\\resources\\preinstalled-entry-shim\\nibi-preinstalled-entry-shim.exe",
    );
    const absent = buildPreinstalledToolsHostEnv({
      preinstalledToolsBinDir: "C:\\data\\.nibi\\preinstalled-tools\\production\\bin",
      processEnv: { PATH: "C:\\Windows\\System32" },
      platform: "win32",
    });
    // shim 未构建/未分发：键显式置 undefined，登记链回退 sh 脚本形态。
    expect(absent.NIBI_PREINSTALLED_ENTRY_SHIM).toBeUndefined();
    expect("NIBI_PREINSTALLED_ENTRY_SHIM" in absent).toBe(true);
  });
});

describe("prependPathEntries", () => {
  it("空继承 PATH 时只含前置项", () => {
    expect(prependPathEntries("", ["/a/b"], "linux")).toEqual({ PATH: "/a/b" });
    expect(prependPathEntries("", ["C:\\bin"], "win32")).toEqual({
      PATH: "C:\\bin",
      Path: undefined,
    });
  });
});

describe("resolvePreinstalledToolsBinDirForTest", () => {
  it("目录解析透传 shared 单源", () => {
    const dataRoot = process.platform === "win32" ? "C:\\data\\.nibi" : "/data/.nibi";
    const resolved = resolvePreinstalledToolsBinDirForTest({
      dataRoot,
      release: "preview",
    });
    expect(resolved.binDir).toContain(join("preinstalled-tools", "preview", "bin"));
    expect(resolved.toolsDir).toContain(join("preinstalled-tools", "preview", "tools"));
  });
});
