import { mkdtemp, readFile, rm, writeFile, mkdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  loadPreinstalledToolsCatalogFile,
  readPreinstalledToolsState,
  removePreinstalledToolEntries,
  PreinstalledToolsCatalogUnavailableError,
} from "../src/main/desktopPreinstalledTools.js";

// 与 shared 测试同一目录形状：<数据根>/preinstalled-tools/<release>/。
const dataRoots: string[] = [];
async function makeDataRoot(): Promise<string> {
  const root = await mkdtemp(join(tmpdir(), "nibi-preinstalled-tools-"));
  dataRoots.push(root);
  return root;
}
afterEach(async () => {
  await Promise.all(dataRoots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

const release = "development" as const;

const catalogFile = {
  schemaVersion: 1,
  tools: [
    {
      toolId: "libreoffice",
      displayName: "LibreOffice",
      version: "25.8.2",
      installDir: join(tmpdir(), "nibi-lo"),
      entries: [{ name: "soffice", target: join(tmpdir(), "nibi-lo", "program", "soffice.com") }],
    },
    {
      toolId: "other-tool",
      displayName: "Other",
      version: "1.0",
      installDir: join(tmpdir(), "nibi-other"),
      entries: [{ name: "other-entry", target: join(tmpdir(), "nibi-other", "bin", "other") }],
    },
  ],
};

async function writeCatalog(root: string, catalog: unknown): Promise<void> {
  const dir = join(root, "preinstalled-tools", release);
  await mkdir(dir, { recursive: true });
  await writeFile(join(dir, "catalog.json"), JSON.stringify(catalog), "utf8");
}

describe("loadPreinstalledToolsCatalogFile（fail-safe 装配）", () => {
  it("清单不存在返回 null（正常空态），不抛错", async () => {
    const root = await makeDataRoot();
    expect(await loadPreinstalledToolsCatalogFile({ dataRoot: root, release })).toBeNull();
  });

  it("清单损坏（非法 JSON / 未知 schemaVersion）返回 null，绝不压成空列表", async () => {
    const root = await makeDataRoot();
    const dir = join(root, "preinstalled-tools", release);
    await mkdir(dir, { recursive: true });
    await writeFile(join(dir, "catalog.json"), "{ not json", "utf8");
    expect(await loadPreinstalledToolsCatalogFile({ dataRoot: root, release })).toBeNull();

    await writeCatalog(root, { schemaVersion: 99, tools: [] });
    expect(await loadPreinstalledToolsCatalogFile({ dataRoot: root, release })).toBeNull();
  });

  it("合法清单原样装配", async () => {
    const root = await makeDataRoot();
    await writeCatalog(root, catalogFile);
    const catalog = await loadPreinstalledToolsCatalogFile({ dataRoot: root, release });
    expect(catalog?.tools.map((tool) => tool.toolId)).toEqual(["libreoffice", "other-tool"]);
  });
});

describe("readPreinstalledToolsState（清单 + bin 实扫）", () => {
  it("清单不可用：catalogAvailable=false 且 tools=null，不标注任何无主文件", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    await writeFile(join(binDir, "stray"), "x", "utf8");
    const state = await readPreinstalledToolsState({ dataRoot: root, release });
    expect(state.catalogAvailable).toBe(false);
    expect(state.tools).toBeNull();
    expect(state.unmanagedEntryNames).toEqual([]);
    expect(state.binDir).toBe(binDir);
  });

  it("入口在位：present=true；bin 里的陌生文件进 unmanagedEntryNames（点文件除外）", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    await writeCatalog(root, catalogFile);
    await writeFile(join(binDir, "soffice"), "#!/bin/sh\n", "utf8");
    await writeFile(join(binDir, "other-entry"), "#!/bin/sh\n", "utf8");
    await writeFile(join(binDir, "stray"), "x", "utf8");
    await writeFile(join(binDir, ".catalog.json-tmp"), "x", "utf8");
    const state = await readPreinstalledToolsState({ dataRoot: root, release });
    expect(state.catalogAvailable).toBe(true);
    const libreoffice = state.tools?.find((tool) => tool.toolId === "libreoffice");
    expect(libreoffice?.entryOutOfSync).toBe(false);
    expect(libreoffice?.entries[0]?.present).toBe(true);
    expect(state.unmanagedEntryNames).toEqual(["stray"]);
  });

  it("入口缺席：entryOutOfSync=true（入口是记录的派生文件，缺了要如实标出）", async () => {
    const root = await makeDataRoot();
    await writeCatalog(root, catalogFile);
    const state = await readPreinstalledToolsState({ dataRoot: root, release });
    const libreoffice = state.tools?.find((tool) => tool.toolId === "libreoffice");
    expect(libreoffice?.entries[0]?.present).toBe(false);
    expect(libreoffice?.entryOutOfSync).toBe(true);
  });
});

describe("removePreinstalledToolEntries（只回收归属入口）", () => {
  it("清单不可用：抛 CatalogUnavailable，磁盘零改动", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    await writeFile(join(binDir, "soffice"), "#!/bin/sh\n", "utf8");
    await expect(
      removePreinstalledToolEntries({ dataRoot: root, release, toolId: "libreoffice" }),
    ).rejects.toBeInstanceOf(PreinstalledToolsCatalogUnavailableError);
    // fail-safe 逐字语义：未回收任何入口。
    await expect(readFile(join(binDir, "soffice"), "utf8")).resolves.toBe("#!/bin/sh\n");
  });

  it("只删本工具入口文件；其他工具入口与无关文件原样保留，清单同步去掉该工具", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    await writeCatalog(root, catalogFile);
    await writeFile(join(binDir, "soffice"), "#!/bin/sh\n", "utf8");
    await writeFile(join(binDir, "other-entry"), "#!/bin/sh\n", "utf8");
    await writeFile(join(binDir, "keep-me"), "x", "utf8");

    const result = await removePreinstalledToolEntries({
      dataRoot: root,
      release,
      toolId: "libreoffice",
    });
    expect(result.removedEntryNames).toEqual(["soffice"]);
    await expect(readFile(join(binDir, "soffice"), "utf8")).rejects.toMatchObject({
      code: "ENOENT",
    });
    // 他工具入口与无主文件不动。
    await expect(readFile(join(binDir, "other-entry"), "utf8")).resolves.toBe("#!/bin/sh\n");
    await expect(readFile(join(binDir, "keep-me"), "utf8")).resolves.toBe("x");
    const updated = await loadPreinstalledToolsCatalogFile({ dataRoot: root, release });
    expect(updated?.tools.map((tool) => tool.toolId)).toEqual(["other-tool"]);
  });

  it("未知 toolId 报错且不改动磁盘", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    await writeCatalog(root, catalogFile);
    await writeFile(join(binDir, "soffice"), "#!/bin/sh\n", "utf8");
    await expect(
      removePreinstalledToolEntries({ dataRoot: root, release, toolId: "ghost" }),
    ).rejects.toThrow("清单里没有这个工具：ghost");
    await expect(readFile(join(binDir, "soffice"), "utf8")).resolves.toBe("#!/bin/sh\n");
  });

  it("已移除的工具再移除（过期 UI）：报「清单里没有这个工具」且不改动磁盘（fail-closed）", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    await writeCatalog(root, catalogFile);
    const first = await removePreinstalledToolEntries({
      dataRoot: root,
      release,
      toolId: "libreoffice",
    });
    expect(first.removedEntryNames).toEqual(["soffice"]);
    await expect(
      removePreinstalledToolEntries({ dataRoot: root, release, toolId: "libreoffice" }),
    ).rejects.toThrow("清单里没有这个工具：libreoffice");
    // 第一次移除写入的清单更新不受过期请求影响。
    const updated = await loadPreinstalledToolsCatalogFile({ dataRoot: root, release });
    expect(updated?.tools.map((tool) => tool.toolId)).toEqual(["other-tool"]);
  });
});
