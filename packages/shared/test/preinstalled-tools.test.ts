import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV,
  preinstalledToolsReleaseSchema,
} from "../src/preinstalled-tools/contract.js";
import {
  resolvePreinstalledToolsBinDir,
  resolvePreinstalledToolsPaths,
  resolvePreinstalledToolsRelease,
} from "../src/preinstalled-tools/node.js";

// Windows 上绝对路径形如 C:\…，POSIX 上是 /…；目录断言用 join 拼接保持平台无关。
const dataRoot = process.platform === "win32" ? "C:\\data\\.nibi" : "/data/.nibi";

describe("preinstalled tools contract", () => {
  it("哨兵变量名是 NIBI_ 前缀", () => {
    expect(NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV).toBe("NIBI_PREINSTALLED_TOOLS_AVAILABLE");
  });

  it("release 枚举闭合 production/preview/development", () => {
    expect(preinstalledToolsReleaseSchema.safeParse("production").success).toBe(true);
    expect(preinstalledToolsReleaseSchema.safeParse("preview").success).toBe(true);
    expect(preinstalledToolsReleaseSchema.safeParse("development").success).toBe(true);
    expect(preinstalledToolsReleaseSchema.safeParse("beta").success).toBe(false);
  });
});

describe("resolvePreinstalledToolsPaths", () => {
  it("目录形状：<数据根>/preinstalled-tools/<release>/bin|tools", () => {
    const paths = resolvePreinstalledToolsPaths({ dataRoot, release: "production" });
    expect(paths.rootDir).toBe(join(dataRoot, "preinstalled-tools", "production"));
    expect(resolvePreinstalledToolsBinDir({ dataRoot, release: "production" })).toBe(
      join(dataRoot, "preinstalled-tools", "production", "bin"),
    );
    expect(paths.toolsDir).toBe(join(dataRoot, "preinstalled-tools", "production", "tools"));
  });

  it("发布身份进目录名：development 与 preview 隔离", () => {
    expect(resolvePreinstalledToolsBinDir({ dataRoot, release: "development" })).toBe(
      join(dataRoot, "preinstalled-tools", "development", "bin"),
    );
    expect(resolvePreinstalledToolsBinDir({ dataRoot, release: "preview" })).toBe(
      join(dataRoot, "preinstalled-tools", "preview", "bin"),
    );
  });

  it("数据根必须是绝对路径（相对根会把入口目录钉到进程 cwd 上）", () => {
    expect(() =>
      resolvePreinstalledToolsPaths({ dataRoot: "relative/root", release: "production" }),
    ).toThrow();
  });
});

describe("resolvePreinstalledToolsRelease", () => {
  it("development/test runtimeEnv → development", () => {
    expect(resolvePreinstalledToolsRelease({ runtimeEnv: "development" })).toBe("development");
    expect(resolvePreinstalledToolsRelease({ runtimeEnv: "test" })).toBe("development");
  });

  it("生产 runtime 按安装包身份分 preview / production", () => {
    expect(
      resolvePreinstalledToolsRelease({ runtimeEnv: "production", productFlavor: "preview" }),
    ).toBe("preview");
    expect(
      resolvePreinstalledToolsRelease({ runtimeEnv: "production", productFlavor: "production" }),
    ).toBe("production");
  });
});

describe("@nibi/shared browser safety", () => {
  it("根入口仅暴露浏览器安全导出，不夹带 preinstalled-tools/node", async () => {
    const sharedRoot = await import("../src/index.js");
    expect(sharedRoot.NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV).toBe(
      "NIBI_PREINSTALLED_TOOLS_AVAILABLE",
    );
    expect("resolvePreinstalledToolsPaths" in sharedRoot).toBe(false);
    expect("computePreinstalledToolsCatalogChecksum" in sharedRoot).toBe(false);
  });
});
