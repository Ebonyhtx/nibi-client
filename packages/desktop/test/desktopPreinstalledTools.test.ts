import { execFile, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, readdir, rm, writeFile, mkdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { createHash } from "node:crypto";
import { promisify } from "node:util";
import { join, resolve } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  loadPreinstalledToolsCatalogFile,
  readPreinstalledToolsState,
  removePreinstalledToolEntries,
  PreinstalledToolsCatalogUnavailableError,
} from "../src/main/desktopPreinstalledTools.js";

const execFileAsync = promisify(execFile);
/** 真实构建的 shim（存在时才跑 retire 实测；构建见 prepare:preinstalled-entry-shim）。 */
const builtShim = resolve(
  import.meta.dirname,
  "../bundled-tools/win32-x64/preinstalled-entry-shim/nibi-preinstalled-entry-shim.exe",
);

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

describe("清单完整性（sha256 sidecar）与入口形态", () => {
  it("sidecar 在场且匹配：装配通过；sidecar 被篡改：按清单不可用处理（fail-safe）", async () => {
    const root = await makeDataRoot();
    const dir = join(root, "preinstalled-tools", release);
    await mkdir(dir, { recursive: true });
    const content = `${JSON.stringify(catalogFile, null, 2)}
`;
    await writeFile(join(dir, "catalog.json"), content, "utf8");
    await writeFile(
      join(dir, "catalog.json.sha256"),
      `${createHash("sha256").update(content).digest("hex")}
`,
      "utf8",
    );
    await expect(
      loadPreinstalledToolsCatalogFile({ dataRoot: root, release }),
    ).resolves.toBeTruthy();

    await writeFile(
      join(dir, "catalog.json.sha256"),
      `${"0".repeat(64)}
`,
      "utf8",
    );
    await expect(loadPreinstalledToolsCatalogFile({ dataRoot: root, release })).resolves.toBeNull();
  });

  it("sidecar 缺席 = 无签名清单：降级接受；清单内容与 sidecar 不符同样拒绝", async () => {
    const root = await makeDataRoot();
    await writeCatalog(root, catalogFile);
    // 无 sidecar：接受（本地清单降级语义，上游无清单签名语义）。
    await expect(
      loadPreinstalledToolsCatalogFile({ dataRoot: root, release }),
    ).resolves.toBeTruthy();

    const dir = join(root, "preinstalled-tools", release);
    // 先补一个与当前内容匹配的 sidecar，再篡改内容：sidecar 还指向旧内容 → 拒绝。
    const content = await readFile(join(dir, "catalog.json"), "utf8");
    await writeFile(
      join(dir, "catalog.json.sha256"),
      `${createHash("sha256").update(content).digest("hex")}\n`,
      "utf8",
    );
    await writeFile(join(dir, "catalog.json"), `${content}\n`, "utf8");
    await expect(loadPreinstalledToolsCatalogFile({ dataRoot: root, release })).resolves.toBeNull();
  });

  it("移除工具后 sidecar 同步更新（旧 sidecar 不会把读取方锁死在清单不可用）", async () => {
    const root = await makeDataRoot();
    const dir = join(root, "preinstalled-tools", release);
    const binDir = join(dir, "bin");
    await mkdir(binDir, { recursive: true });
    const content = `${JSON.stringify(catalogFile, null, 2)}
`;
    await writeFile(join(dir, "catalog.json"), content, "utf8");
    await writeFile(
      join(dir, "catalog.json.sha256"),
      `${createHash("sha256").update(content).digest("hex")}
`,
      "utf8",
    );
    await writeFile(join(binDir, "soffice"), "#!/bin/sh\n", "utf8");
    await removePreinstalledToolEntries({ dataRoot: root, release, toolId: "libreoffice" });
    const updated = await loadPreinstalledToolsCatalogFile({ dataRoot: root, release });
    expect(updated?.tools.map((tool) => tool.toolId)).toEqual(["other-tool"]);
  });

  // .exe + .shim 是 Windows 打包形态；撤下时的多形态清理也只发生在 win32（见
  // preinstalledToolEntryRemovalFiles 的平台参数），其他平台没有这个入口形态可测。
  it.skipIf(process.platform !== "win32")("shim 形态入口：在位 = .exe 与 .shim 同时存在；移除撤全部形态文件", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    await writeCatalog(root, {
      schemaVersion: 1,
      tools: [
        {
          toolId: "shimmed",
          displayName: "Shimmed",
          version: "1.0",
          installDir: join(tmpdir(), "nibi-shimmed"),
          entries: [{ name: "tool-a", target: "C:/engine/tool-a.cmd", form: "shim" }],
        },
      ],
    });
    // 只有 .exe（配置缺失）：失同步。
    await writeFile(join(binDir, "tool-a.exe"), "MZ", "utf8");
    let state = await readPreinstalledToolsState({ dataRoot: root, release });
    let tool = state.tools?.find((candidate) => candidate.toolId === "shimmed");
    expect(tool?.entryOutOfSync).toBe(true);
    await writeFile(join(binDir, "tool-a.shim"), "{}", "utf8");
    state = await readPreinstalledToolsState({ dataRoot: root, release });
    tool = state.tools?.find((candidate) => candidate.toolId === "shimmed");
    expect(tool?.entryOutOfSync).toBe(false);
    await removePreinstalledToolEntries({ dataRoot: root, release, toolId: "shimmed" });
    await expect(readFile(join(binDir, "tool-a.exe"), "utf8")).rejects.toMatchObject({
      code: "ENOENT",
    });
    await expect(readFile(join(binDir, "tool-a.shim"), "utf8")).rejects.toMatchObject({
      code: "ENOENT",
    });
  });
});

describe("CDN 配置与可下载视图", () => {
  it("CDN 基址：env 未设置用默认分发域名（cdnConfigured=true）；显式错配=false；downloadable 随 download 元数据", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    await writeCatalog(root, {
      schemaVersion: 1,
      tools: [
        {
          toolId: "downloadable",
          displayName: "Downloadable",
          version: "3.4.5",
          installDir: join(tmpdir(), "nibi-dl"),
          entries: [{ name: "dl-entry", target: join(tmpdir(), "nibi-dl", "bin", "dl") }],
          download: {
            format: "tar.gz",
            sizeBytes: 173350995,
            sha256: "40af8ac9b17f3e5662532e06b92b865846846d9292e0d9437a9941c640db9750",
            path: "downloadable/downloadable-3.4.5.tar.gz",
          },
        },
        {
          ...catalogFile.tools[0]!,
        },
      ],
    });
    await writeFile(join(binDir, "dl-entry"), "x", "utf8");
    // env 未设置：默认基址在场（dl.nibistudio.cn）→ cdnConfigured=true。
    const defaultBase = await readPreinstalledToolsState({
      dataRoot: root,
      release,
      env: {},
    });
    expect(defaultBase.cdnConfigured).toBe(true);
    const tools = defaultBase.tools!;
    expect(tools.find((tool) => tool.toolId === "downloadable")?.downloadable).toBe(true);
    expect(tools.find((tool) => tool.toolId === "libreoffice")?.downloadable).toBe(false);

    // env 显式错配（无合法候选）：视为未配置 → cdnConfigured=false。
    const misconfigured = await readPreinstalledToolsState({
      dataRoot: root,
      release,
      env: { NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL: "ftp://x/y" },
    });
    expect(misconfigured.cdnConfigured).toBe(false);

    // env override：整体替换默认基址。
    const configured = await readPreinstalledToolsState({
      dataRoot: root,
      release,
      env: {
        NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL:
          "https://cdn.example.test/a, https://cdn.example.test/b",
      },
    });
    expect(configured.cdnConfigured).toBe(true);
  });

  it("可装区：内置 catalog 有当前平台资源的条目全部列出，状态按本地清单版本比对", async () => {
    const root = await makeDataRoot();
    const binDir = join(root, "preinstalled-tools", release, "bin");
    await mkdir(binDir, { recursive: true });
    // 本地清单登记了一个 qpdf 旧版本（builtin 是 12.4.2）→ 状态 update。
    await writeCatalog(root, {
      schemaVersion: 1,
      tools: [
        {
          toolId: "qpdf",
          displayName: "qpdf",
          version: "12.3.0",
          installDir: join(tmpdir(), "nibi-qpdf"),
          entries: [{ name: "qpdf", target: join(tmpdir(), "nibi-qpdf", "bin", "qpdf.exe") }],
        },
      ],
    });
    // 内置 catalog 当前只随 win32-x64 资源：显式给平台视角，避免测试在 linux/macOS CI 上取主机平台。
    const state = await readPreinstalledToolsState({
      dataRoot: root,
      release,
      env: {},
      platform: "win32",
      arch: "x64",
    });
    expect(state.installable.length).toBe(7);
    const statuses = new Map(state.installable.map((tool) => [tool.toolId, tool.status]));
    expect(statuses.get("qpdf")).toBe("update");
    for (const toolId of ["pandoc", "poppler", "libreoffice", "python", "nibi-math-venv", "nibi-math-tex"]) {
      expect(statuses.get(toolId)).toBe("install");
    }
    const qpdf = state.installable.find((tool) => tool.toolId === "qpdf")!;
    expect(qpdf.version).toBe("12.4.2");
    expect(qpdf.resourceId).toBe("qpdf-12.4.2-win32-x64-r1");
    expect(qpdf.downloadSizeBytes).toBeGreaterThan(0);
    expect(qpdf.installedSizeBytes).toBeGreaterThan(0);

    // fail-safe（清单损坏）：tools=null 但可装区照常给出（内置 catalog 是随包静态数据）。
    await writeFile(join(root, "preinstalled-tools", release, "catalog.json"), "{ not json", "utf8");
    const failSafe = await readPreinstalledToolsState({
      dataRoot: root,
      release,
      env: {},
      platform: "win32",
      arch: "x64",
    });
    expect(failSafe.catalogAvailable).toBe(false);
    expect(failSafe.tools).toBeNull();
    expect(failSafe.installable.length).toBe(7);
  });

  it("可装区平台过滤：非 win32/x64 视角没有匹配资源（当前 catalog 只随 win32-x64 资源）", async () => {
    const root = await makeDataRoot();
    const state = await readPreinstalledToolsState({
      dataRoot: root,
      release,
      env: {},
      platform: "linux",
      arch: "arm64",
    });
    expect(state.installable).toEqual([]);
  });
});

describe("retire 语义（Windows 运行中的 .exe）", () => {
  it.skipIf(process.platform !== "win32" || !existsSync(builtShim))(
    "撤下运行中的 shim 入口：.exe 改名进 .retired（立即不可见），配置已删；入口维护清理 .retired",
    async () => {
      const root = await makeDataRoot();
      const binDir = join(root, "preinstalled-tools", release, "bin");
      await mkdir(binDir, { recursive: true });
      await writeCatalog(root, {
        schemaVersion: 1,
        tools: [
          {
            toolId: "runner",
            displayName: "Runner",
            version: "1.0",
            installDir: join(tmpdir(), "nibi-runner"),
            entries: [
              {
                name: "runner-tool",
                target: process.execPath,
                args: ["-e", "setInterval(()=>{},1000)"],
                form: "shim",
              },
            ],
          },
          {
            toolId: "bystander",
            displayName: "Bystander",
            version: "1.0",
            installDir: join(tmpdir(), "nibi-bystander"),
            entries: [{ name: "bystander-tool", target: process.execPath, form: "shim" }],
          },
        ],
      });
      for (const name of ["runner-tool", "bystander-tool"]) {
        await copyShim(binDir, name);
        await writeFile(
          join(binDir, `${name}.shim`),
          JSON.stringify({
            schemaVersion: 1,
            target: process.execPath,
            args: ["-e", "setInterval(()=>{},60000)"],
            env: [],
          }),
          "utf8",
        );
      }
      // runner-tool 的 shim 正在运行（目标长期驻留）。
      const child = spawn(join(binDir, "runner-tool.exe"), [], { stdio: "ignore" });
      try {
        await new Promise((done) => setTimeout(done, 800));
        const result = await removePreinstalledToolEntries({
          dataRoot: root,
          release,
          toolId: "runner",
        });
        expect(result.removedEntryNames).toEqual(["runner-tool"]);
        // 运行中的 .exe 已被改名移出 bin（新调用立即找不到入口）；配置与清单同步撤下。
        await expect(readFile(join(binDir, "runner-tool.exe"))).rejects.toMatchObject({
          code: "ENOENT",
        });
        await expect(readFile(join(binDir, "runner-tool.shim"))).rejects.toMatchObject({
          code: "ENOENT",
        });
        const retired = await readdir(join(binDir, ".retired"));
        expect(retired.length).toBe(1);
        const updated = await loadPreinstalledToolsCatalogFile({ dataRoot: root, release });
        expect(updated?.tools.map((tool) => tool.toolId)).toEqual(["bystander"]);
      } finally {
        child.kill("SIGKILL");
        await new Promise((done) => child.once("close", done));
      }
      // 下一次入口维护尽力清理：进程已结束的 .retired 副本被删除。
      await removePreinstalledToolEntries({ dataRoot: root, release, toolId: "bystander" });
      const retiredAfter = await readdir(join(binDir, ".retired")).catch(() => []);
      expect(retiredAfter).toEqual([]);
    },
    30000,
  );

  async function copyShim(binDir: string, name: string): Promise<void> {
    await writeFile(join(binDir, `${name}.shim`), "{}", "utf8");
    await execFileAsync("cmd.exe", ["/c", "copy", "/y", builtShim, join(binDir, `${name}.exe`)], {
      windowsHide: true,
    });
    await rm(join(binDir, `${name}.shim`), { force: true });
  }
});
