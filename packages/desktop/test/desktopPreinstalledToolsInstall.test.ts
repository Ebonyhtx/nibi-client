import { createServer, type Server } from "node:http";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { mkdir, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { c as tarCreate } from "tar";
import { afterEach, describe, expect, it } from "vitest";
import { installPreinstalledTool } from "../src/main/desktopPreinstalledToolsInstall.js";
import { loadBuiltinPreinstalledCatalog } from "../src/main/desktopPreinstalledToolsBuiltin.js";
import { resolvePreinstalledToolsPaths } from "@nibi/shared/preinstalled-tools";
import type {
  PreinstalledToolInstallProgress,
  PreinstalledToolsBuiltinCatalog,
  PreinstalledToolResource,
} from "@nibi/shared/preinstalled-tools";

// 安装事务单测（fixture archive 全链路）：好包 / 坏 sha / rewrite 改写 / 入口 shim+sh
// 双形态 / 升级 retire / 验收失败回滚不回收 / 损坏清单拒绝 / 已发布归档复用。
// 运行检查的 fixture 目标：win32 用 node.exe 副本（真 PE 可执行），POSIX 用 755 的
// sh 脚本——两条路都真跑（与运行检查「输出含 expectedOutput 才算过」的口径一致）。

const release = "development" as const;
const TOOL_ID = "synthetic";
const ENTRY_NAME = "synthetic-entry";

const roots: string[] = [];
const servers: Server[] = [];

afterEach(async () => {
  await Promise.all(servers.splice(0).map((server) => closeServer(server)));
  await Promise.all(
    roots
      .splice(0)
      .map((root) => rm(root, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })),
  );
});

function closeServer(server: Server): Promise<void> {
  server.closeAllConnections();
  return new Promise((done) => server.close(() => done()));
}

/** fixture CDN：按 catalog download.path 归档路径回字节；记录命中次数（归档复用断言用）。 */
async function startFixtureCdn(archive: { path: string; bytes: Buffer }): Promise<{
  baseUrl: string;
  hits: () => number;
}> {
  let requests = 0;
  const server = createServer((request, response) => {
    const url = new URL(request.url ?? "/", "http://fixture.test");
    requests += 1;
    if (url.pathname !== `/${archive.path.split("/").map(encodeURIComponent).join("/")}`) {
      response.writeHead(404).end("missing");
      return;
    }
    response.writeHead(200, {
      "content-length": archive.bytes.length,
      "content-type": "application/gzip",
    });
    response.end(archive.bytes);
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  servers.push(server);
  const port = (server.address() as { port: number }).port;
  return { baseUrl: `http://127.0.0.1:${port}`, hits: () => requests };
}

const WIN32 = process.platform === "win32";
/** fixture 资源的目标相对路径与运行检查参数（按平台分流，见文件头注释）。 */
const TARGET_REL = WIN32 ? "bin/tool.exe" : "bin/tool";

async function makeDataRoot(): Promise<string> {
  const root = await mkdtemp();
  roots.push(root);
  return root;
}

function mkdtemp(): Promise<string> {
  // 与既有 preinstalled 测试同款：<数据根>/preinstalled-tools/<release>/。
  return import("node:fs/promises").then((fs) => fs.mkdtemp(join(tmpdir(), "nibi-preinstall-")));
}

/**
 * 造一个工具资源 fixture：归档内容含 fixture 目标（可执行）、rewrite 标记文件、
 * nibi-tool-resource.json；返回可直接进 builtinCatalog 的 resource（含 download 元数据）。
 */
async function buildResourceFixture(input: {
  version: string;
  expectedOutput: string;
  resourceId?: string;
  withRewriteMarker?: boolean;
}): Promise<{ resource: PreinstalledToolResource; archiveBytes: Buffer; cdnPath: string }> {
  const resourceId = input.resourceId ?? `synthetic-${input.version}-win32-x64-r1`;
  const stage = join(await mkdtemp(), "stage");
  mkdirSync(join(stage, "bin"), { recursive: true });
  if (WIN32) {
    copyFileSync(process.execPath, join(stage, "bin/tool.exe"));
  } else {
    writeFileSync(join(stage, "bin/tool"), `#!/bin/sh\necho ${input.expectedOutput}\n`, {
      mode: 0o755,
    });
    chmodSync(join(stage, "bin/tool"), 0o755);
  }
  if (input.withRewriteMarker !== false) {
    mkdirSync(join(stage, "overlay"), { recursive: true });
    writeFileSync(join(stage, "overlay/pyvenv.cfg"), `home = /__nibi_py_install__\n`, "utf8");
  }
  writeFileSync(join(stage, "nibi-tool-resource.json"), `{"resourceId": "${resourceId}"}`, "utf8");
  const archiveFile = join(stage, "archive.tar.gz");
  await tarCreate({ file: archiveFile, cwd: stage, gzip: true, portable: true }, ["."]);
  const archiveBytes = await readFile(archiveFile);
  await rm(stage, { recursive: true, force: true });

  const cdnPath = `preinstalled-tools/${TOOL_ID}/${resourceId}.tar.gz`;
  const checkArgs = WIN32
    ? ["-e", `process.stdout.write(${JSON.stringify(input.expectedOutput)})`]
    : [];
  const resource: PreinstalledToolResource = {
    toolId: TOOL_ID,
    displayName: "Synthetic Tool",
    resourceId,
    version: input.version,
    platforms: [{ platform: process.platform, arch: process.arch }],
    binaryArch: process.arch,
    installedSizeBytes: 4096,
    requiredFiles: [TARGET_REL, "nibi-tool-resource.json"],
    rewrite: [{ path: "overlay/pyvenv.cfg", placeholder: "/__nibi_py_install__", mode: "text" }],
    entries: [
      {
        name: ENTRY_NAME,
        target: TARGET_REL,
        args: [],
        env: [
          { name: "SYNTHETIC_HOME", action: "set", value: "${INSTALL_DIR}" },
          { name: "PYTHONHOME", action: "unset" },
        ],
      },
    ],
    runtimeChecks: [
      {
        entry: ENTRY_NAME,
        args: checkArgs,
        expectedOutput: input.expectedOutput,
        timeoutMs: 30000,
      },
    ],
    download: {
      format: "tar.gz",
      sizeBytes: archiveBytes.length,
      sha256: createHash("sha256").update(archiveBytes).digest("hex"),
      path: cdnPath,
    },
  };
  return { resource, archiveBytes, cdnPath };
}

function builtinCatalogFixture(
  resource: PreinstalledToolResource,
): PreinstalledToolsBuiltinCatalog {
  return [{ toolId: TOOL_ID, displayName: "Synthetic Tool", resources: [resource] }];
}

const install = (input: {
  root: string;
  resource: PreinstalledToolResource;
  baseUrl: string;
  shimSource?: string | null;
  platform?: NodeJS.Platform;
  arch?: string;
  onProgress?: (progress: PreinstalledToolInstallProgress) => void;
}) =>
  installPreinstalledTool({
    dataRoot: input.root,
    release,
    toolId: TOOL_ID,
    env: { NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL: input.baseUrl },
    builtinCatalog: builtinCatalogFixture(input.resource),
    shimSource: input.shimSource ?? null,
    platform: input.platform,
    arch: input.arch,
    onProgress: input.onProgress,
  });

const toolDir = (root: string) =>
  resolvePreinstalledToolsPaths({ dataRoot: root, release }).toolsDir;
const binDir = (root: string) => resolvePreinstalledToolsPaths({ dataRoot: root, release }).binDir;
const catalogPath = (root: string) => join(root, "preinstalled-tools", release, "catalog.json");
const localCatalog = async (root: string) =>
  JSON.parse(await readFile(catalogPath(root), "utf8")) as {
    schemaVersion: number;
    tools: Array<{
      toolId: string;
      version: string;
      installDir: string;
      form?: string;
      entries: Array<{ name: string; target: string; form: string }>;
      download: { sha256: string };
    }>;
  };

describe("installPreinstalledTool（CDN 安装事务）", () => {
  it("好包：下载 → 解包 → rewrite → 发布 → 验收 → 入口 → 登记（全链路 + sidecar + 进度相位）", async () => {
    const root = await makeDataRoot();
    const { resource, archiveBytes, cdnPath } = await buildResourceFixture({
      version: "1.0.0",
      expectedOutput: "synthetic-ok-1.0.0",
    });
    const cdn = await startFixtureCdn({ path: cdnPath, bytes: archiveBytes });
    const phases: PreinstalledToolInstallProgress[] = [];
    const result = await install({
      root,
      resource,
      baseUrl: cdn.baseUrl,
      onProgress: (progress) => phases.push(progress),
    });

    const installDir = join(toolDir(root), TOOL_ID, resource.resourceId);
    expect(result.installDir).toBe(installDir);
    expect(result.entryNames).toEqual([ENTRY_NAME]);
    expect(result.entryForm).toBe("script"); // shimSource 未注入 → sh 脚本回退
    // 验收证据：运行检查真跑且通过。
    expect(result.runtimeChecks).toHaveLength(1);
    expect(result.runtimeChecks[0]).toMatchObject({ ok: true, timedOut: false });

    // 发布目录：rewrite 占位符已改写为安装目录（正斜杠），无残留。
    const pyvenv = await readFile(join(installDir, "overlay/pyvenv.cfg"), "utf8");
    expect(pyvenv).toBe(`home = ${installDir.replace(/\\/g, "/")}\n`);
    await expect(stat(join(installDir, "nibi-tool-resource.json"))).resolves.toBeTruthy();

    // 入口：sh 脚本，exec 目标指向安装目录内目标（posix 斜杠），env 声明展开
    //（${INSTALL_DIR} 按原生分隔符展开，与制作管线验收 expandCheckPlaceholders 同语义）。
    const entry = await readFile(join(binDir(root), ENTRY_NAME), "utf8");
    expect(entry).toContain("#!/bin/sh");
    expect(entry).toContain(
      `exec '${join(installDir, ...TARGET_REL.split("/")).replace(/\\/g, "/")}'`,
    );
    expect(entry).toContain(`export SYNTHETIC_HOME='${installDir}'`);
    expect(entry).toContain("unset PYTHONHOME");

    // 登记：本地清单记录 + sha256 sidecar 同步维护；记录保留 download 元数据。
    const catalog = await localCatalog(root);
    expect(catalog.schemaVersion).toBe(1);
    const record = catalog.tools.find((tool) => tool.toolId === TOOL_ID);
    expect(record).toMatchObject({
      version: "1.0.0",
      installDir,
      download: { sha256: resource.download.sha256 },
    });
    expect(record?.entries[0]?.form).toBe("script");
    const sidecar = await readFile(`${catalogPath(root)}.sha256`, "utf8");
    const catalogBytes = await readFile(catalogPath(root), "utf8");
    expect(sidecar).toBe(`${createHash("sha256").update(catalogBytes).digest("hex")}\n`);

    // 进度相位：下载（带字节）→ 解包 → 发布 → 验收 → 登记。
    const phaseNames = phases.map((progress) => progress.phase);
    expect(phaseNames).toContain("downloading");
    expect(phaseNames).toContain("unpacking");
    expect(phaseNames).toContain("publishing");
    expect(phaseNames).toContain("checking");
    expect(phaseNames).toContain("registering");
    const downloading = phases.find((progress) => progress.phase === "downloading");
    expect(downloading?.totalBytes).toBe(archiveBytes.length);
  });

  it("坏 sha：下载校验失败 → download 阶段失败（kind=checksum），发布目录/入口/清单零改动", async () => {
    const root = await makeDataRoot();
    const { resource, archiveBytes, cdnPath } = await buildResourceFixture({
      version: "1.0.0",
      expectedOutput: "synthetic-ok-1.0.0",
    });
    const cdn = await startFixtureCdn({ path: cdnPath, bytes: archiveBytes });
    const badResource = {
      ...resource,
      download: { ...resource.download, sha256: "0".repeat(64) },
    };
    await expect(
      install({ root, resource: badResource, baseUrl: cdn.baseUrl }),
    ).rejects.toMatchObject({
      name: "PreinstalledToolInstallPhaseError",
      phase: "download",
      kind: "checksum",
    });
    // 发布目录不存在：tools 目录已为空间预检建好（空），其下没有该工具的任何文件。
    await expect(readdir(toolDir(root))).resolves.toEqual([]);
    await expect(stat(join(binDir(root), ENTRY_NAME))).rejects.toMatchObject({ code: "ENOENT" });
    await expect(stat(catalogPath(root))).rejects.toMatchObject({ code: "ENOENT" });
  });

  it("验收失败：新目录回滚（旧目录还原），既有入口与清单原样保留（失败不回收）", async () => {
    const root = await makeDataRoot();
    const v1 = await buildResourceFixture({
      version: "1.0.0",
      expectedOutput: "synthetic-ok-1.0.0",
    });
    const cdn1 = await startFixtureCdn({ path: v1.cdnPath, bytes: v1.archiveBytes });
    const first = await install({ root, resource: v1.resource, baseUrl: cdn1.baseUrl });
    const entryBefore = await readFile(join(binDir(root), ENTRY_NAME), "utf8");
    const catalogBefore = await readFile(catalogPath(root), "utf8");

    // v2：运行检查永远不通过（expectedOutput 是坏包不会输出的标记）。
    const v2 = await buildResourceFixture({
      version: "2.0.0",
      expectedOutput: "synthetic-ok-2.0.0",
      resourceId: "synthetic-2.0.0-win32-x64-r2",
    });
    const cdn2 = await startFixtureCdn({ path: v2.cdnPath, bytes: v2.archiveBytes });
    const brokenV2 = {
      ...v2.resource,
      runtimeChecks: [
        {
          entry: ENTRY_NAME,
          args: v2.resource.runtimeChecks[0]!.args,
          expectedOutput: "this-output-never-appears",
          timeoutMs: 30000,
        },
      ],
    };
    await expect(
      install({ root, resource: brokenV2, baseUrl: cdn2.baseUrl }),
    ).rejects.toMatchObject({
      name: "PreinstalledToolInstallPhaseError",
      phase: "runtime-check",
    });

    // v1 一切原样：入口、清单、安装目录、验收证据都在，v2 目录被回滚删除。
    expect(first.runtimeChecks[0]?.ok).toBe(true);
    await expect(readFile(join(binDir(root), ENTRY_NAME), "utf8")).resolves.toBe(entryBefore);
    await expect(readFile(catalogPath(root), "utf8")).resolves.toBe(catalogBefore);
    await expect(stat(join(toolDir(root), TOOL_ID, v1.resource.resourceId))).resolves.toBeTruthy();
    await expect(
      stat(join(toolDir(root), TOOL_ID, "synthetic-2.0.0-win32-x64-r2")),
    ).rejects.toMatchObject({ code: "ENOENT" });
    // 失败清单零改动：版本仍是 1.0.0。
    const catalog = await localCatalog(root);
    expect(catalog.tools[0]?.version).toBe("1.0.0");
  });

  // 升级替换断言的是 Windows shim 形态（.exe 字节 + .shim 配置 + retire 清理）；POSIX 装的是
  // sh 脚本入口，由下一条「回退 sh 脚本形态」用例覆盖。
  it.skipIf(process.platform !== "win32")(
    "升级：新版本目录/入口/清单全量替换，旧 .exe 按 retire 语义移走后清理",
    async () => {
      const root = await makeDataRoot();
      const shimV1 = join(root, "shim-v1.exe");
      const shimV2 = join(root, "shim-v2.exe");
      writeFileSync(shimV1, Buffer.from("MZ-shim-bytes-v1"), "utf8");
      writeFileSync(shimV2, Buffer.from("MZ-shim-bytes-v2"), "utf8");
      const v1 = await buildResourceFixture({
        version: "1.0.0",
        expectedOutput: "synthetic-ok-1.0.0",
      });
      const cdn1 = await startFixtureCdn({ path: v1.cdnPath, bytes: v1.archiveBytes });
      const first = await install({
        root,
        resource: v1.resource,
        baseUrl: cdn1.baseUrl,
        shimSource: shimV1,
      });
      expect(first.entryForm).toBe("shim");
      const v1Dir = join(toolDir(root), TOOL_ID, v1.resource.resourceId);
      await expect(stat(join(v1Dir, TARGET_REL))).resolves.toBeTruthy();
      await expect(readFile(join(binDir(root), `${ENTRY_NAME}.exe`), "utf8")).resolves.toBe(
        "MZ-shim-bytes-v1",
      );

      const v2 = await buildResourceFixture({
        version: "2.0.0",
        expectedOutput: "synthetic-ok-2.0.0",
        resourceId: "synthetic-2.0.0-win32-x64-r2",
      });
      const cdn2 = await startFixtureCdn({ path: v2.cdnPath, bytes: v2.archiveBytes });
      const second = await install({
        root,
        resource: v2.resource,
        baseUrl: cdn2.baseUrl,
        shimSource: shimV2,
      });

      // 新版本目录发布；旧目录、旧归档被清理（同工具被替代产物）。
      const v2Dir = join(toolDir(root), TOOL_ID, v2.resource.resourceId);
      expect(second.version).toBe("2.0.0");
      expect(second.installDir).toBe(v2Dir);
      await expect(stat(join(v2Dir, TARGET_REL))).resolves.toBeTruthy();
      await expect(stat(v1Dir)).rejects.toMatchObject({ code: "ENOENT" });
      await expect(stat(join(toolDir(root), TOOL_ID, "1.0.0.tar.gz"))).rejects.toMatchObject({
        code: "ENOENT",
      });

      // 入口：.exe 已替换成新 shim 字节（旧副本走 retire 且被尽力清理），.shim 指向新目录。
      await expect(readFile(join(binDir(root), `${ENTRY_NAME}.exe`), "utf8")).resolves.toBe(
        "MZ-shim-bytes-v2",
      );
      const shimConfig = JSON.parse(
        await readFile(join(binDir(root), `${ENTRY_NAME}.shim`), "utf8"),
      ) as {
        schemaVersion: number;
        target: string;
        args: string[];
        env: Array<{ name: string; action: string; value?: string }>;
      };
      expect(shimConfig.schemaVersion).toBe(1);
      expect(shimConfig.target).toBe(join(v2Dir, ...TARGET_REL.split("/")));
      // env 声明在 .shim 里展开：INSTALL_DIR → 新安装目录（原生分隔符）；unset 不带 value。
      expect(shimConfig.env).toContainEqual({
        name: "SYNTHETIC_HOME",
        action: "set",
        value: v2Dir,
      });
      expect(shimConfig.env).toContainEqual({ name: "PYTHONHOME", action: "unset" });

      // 清单：form=shim、新 installDir；.retired 清理后为空。
      const catalog = await localCatalog(root);
      expect(catalog.tools).toHaveLength(1);
      expect(catalog.tools[0]).toMatchObject({ version: "2.0.0", installDir: v2Dir });
      expect(catalog.tools[0]?.entries[0]?.form).toBe("shim");
      const retired = await readdir(join(binDir(root), ".retired")).catch(() => []);
      expect(retired).toEqual([]);
    },
  );

  it("shim 不在场/路径无效 → 回退 sh 脚本形态；非 win32 平台即便给了 shim 也用 sh 形态", async () => {
    const root = await makeDataRoot();
    const { resource, archiveBytes, cdnPath } = await buildResourceFixture({
      version: "1.0.0",
      expectedOutput: "synthetic-ok-1.0.0",
    });
    const cdn = await startFixtureCdn({ path: cdnPath, bytes: archiveBytes });
    const missing = join(root, "missing-shim.exe");
    const result = await install({ root, resource, baseUrl: cdn.baseUrl, shimSource: missing });
    expect(result.entryForm).toBe("script");
    await expect(readFile(join(binDir(root), ENTRY_NAME), "utf8")).resolves.toContain("#!/bin/sh");

    // 非 win32 形态分支：资源声明 linux 平台可装（同 win32 归档），install 按 linux 走，
    // 即便 shimSource 指向真实文件也不写 shim 入口（登记链同一决策语义：POSIX 一律 sh 脚本）。
    const dualPlatformResource = {
      ...resource,
      platforms: [...resource.platforms, { platform: "linux", arch: "x64" }],
    };
    const posixRoot = await makeDataRoot();
    const posixShim = join(posixRoot, "fake-shim.exe");
    writeFileSync(posixShim, Buffer.from("MZ-fake"), "utf8");
    const resultPosix = await install({
      root: posixRoot,
      resource: dualPlatformResource,
      baseUrl: cdn.baseUrl,
      shimSource: posixShim,
      platform: "linux",
      // 资源只声明 linux-x64：显式给 arch，避免 macOS arm64 CI 解析成 linux-arm64 而找不到资源。
      arch: "x64",
    });
    expect(resultPosix.entryForm).toBe("script");
    await expect(readFile(join(binDir(posixRoot), ENTRY_NAME), "utf8")).resolves.toContain(
      "#!/bin/sh",
    );
    await expect(stat(join(binDir(posixRoot), `${ENTRY_NAME}.exe`))).rejects.toMatchObject({
      code: "ENOENT",
    });
  });

  it("本地清单损坏（存在但装配失败）→ 拒绝安装，磁盘零改动（fail-safe：归属未知不重建）", async () => {
    const root = await makeDataRoot();
    const dir = join(root, "preinstalled-tools", release);
    await mkdir(dir, { recursive: true });
    await writeFile(join(dir, "catalog.json"), "{ not json", "utf8");
    const bin = join(binDir(root));
    await mkdir(bin, { recursive: true });
    await writeFile(join(bin, "someone-elses-entry"), "keep", "utf8");

    const { resource, archiveBytes, cdnPath } = await buildResourceFixture({
      version: "1.0.0",
      expectedOutput: "synthetic-ok-1.0.0",
    });
    const cdn = await startFixtureCdn({ path: cdnPath, bytes: archiveBytes });
    await expect(install({ root, resource, baseUrl: cdn.baseUrl })).rejects.toMatchObject({
      name: "PreinstalledToolInstallPhaseError",
      phase: "local-catalog",
    });
    // 损坏清单原样、别人的入口原样、没有 staging 残留。
    await expect(readFile(join(dir, "catalog.json"), "utf8")).resolves.toBe("{ not json");
    await expect(readFile(join(bin, "someone-elses-entry"), "utf8")).resolves.toBe("keep");
    await expect(readdir(toolDir(root))).rejects.toMatchObject({ code: "ENOENT" });
  });

  it("已发布归档字节一致 → 复用不回源；字节不符 → 走下载事务", async () => {
    const root = await makeDataRoot();
    const { resource, archiveBytes, cdnPath } = await buildResourceFixture({
      version: "1.0.0",
      expectedOutput: "synthetic-ok-1.0.0",
    });
    const cdn = await startFixtureCdn({ path: cdnPath, bytes: archiveBytes });
    const first = await install({ root, resource, baseUrl: cdn.baseUrl });
    expect(first.version).toBe("1.0.0");
    const hitsAfterFirst = cdn.hits();

    // 模拟安装目录丢失（重装场景）：只删资源目录，保留已发布归档。
    // 验收刚执行过 bin/tool.exe，Windows 上进程句柄释放有延迟（负载高的 runner 实测 EBUSY），
    // 用有界重试等句柄释放。
    const removeInstalledTree = (path: string) =>
      rm(path, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    await removeInstalledTree(join(toolDir(root), TOOL_ID, resource.resourceId));
    const second = await install({ root, resource, baseUrl: cdn.baseUrl });
    expect(second.version).toBe("1.0.0");
    expect(cdn.hits()).toBe(hitsAfterFirst); // 归档复用：CDN 零请求
    await expect(
      stat(join(toolDir(root), TOOL_ID, resource.resourceId, TARGET_REL)),
    ).resolves.toBeTruthy();

    // 归档被改坏（字节不符）→ 回源重新下载。
    await writeFile(join(toolDir(root), TOOL_ID, "1.0.0.tar.gz"), Buffer.from("corrupted"), "utf8");
    await removeInstalledTree(join(toolDir(root), TOOL_ID, resource.resourceId));
    const third = await install({ root, resource, baseUrl: cdn.baseUrl });
    expect(third.version).toBe("1.0.0");
    expect(cdn.hits()).toBeGreaterThan(hitsAfterFirst);
  });

  it("入口重命名（旧记录里有新资源不再声明的入口名）→ 升级时旧入口文件被撤下", async () => {
    const root = await makeDataRoot();
    const v1 = await buildResourceFixture({
      version: "1.0.0",
      expectedOutput: "synthetic-ok-1.0.0",
    });
    const cdn1 = await startFixtureCdn({ path: v1.cdnPath, bytes: v1.archiveBytes });
    // v1 用一个不同的入口名（模拟旧版本登记过 legacy-entry；运行检查同步指向它）。
    const v1WithLegacyEntry = {
      ...v1.resource,
      entries: [
        {
          name: "legacy-entry",
          target: TARGET_REL,
          args: [],
          env: [] as PreinstalledToolResource["entries"][number]["env"],
        },
      ],
      runtimeChecks: v1.resource.runtimeChecks.map((check) => ({
        ...check,
        entry: "legacy-entry",
      })),
    };
    await install({ root, resource: v1WithLegacyEntry, baseUrl: cdn1.baseUrl });
    await expect(stat(join(binDir(root), "legacy-entry"))).resolves.toBeTruthy();

    const v2 = await buildResourceFixture({
      version: "2.0.0",
      expectedOutput: "synthetic-ok-2.0.0",
      resourceId: "synthetic-2.0.0-win32-x64-r2",
    });
    const cdn2 = await startFixtureCdn({ path: v2.cdnPath, bytes: v2.archiveBytes });
    await install({ root, resource: v2.resource, baseUrl: cdn2.baseUrl });
    // 旧入口名不再在新资源里 → 撤下；新入口在位。
    await expect(stat(join(binDir(root), "legacy-entry"))).rejects.toMatchObject({
      code: "ENOENT",
    });
    await expect(stat(join(binDir(root), ENTRY_NAME))).resolves.toBeTruthy();
    const catalog = await localCatalog(root);
    expect(catalog.tools[0]?.entries.map((entry) => entry.name)).toEqual([ENTRY_NAME]);
  });
});

describe("loadBuiltinPreinstalledCatalog（随包静态清单装配）", () => {
  it("随包 catalog 解析通过：7 个工具、全部 win32-x64 资源、download 元数据齐备", () => {
    const catalog = loadBuiltinPreinstalledCatalog();
    expect(catalog).toHaveLength(7);
    expect(catalog?.map((tool) => tool.toolId)).toEqual([
      "qpdf",
      "pandoc",
      "poppler",
      "libreoffice",
      "python",
      "nibi-math-venv",
      "nibi-math-tex",
    ]);
    for (const tool of catalog ?? []) {
      for (const resource of tool.resources) {
        expect(resource.platforms).toContainEqual({ platform: "win32", arch: "x64" });
        expect(resource.download.format).toBe("tar.gz");
        expect(resource.download.path).toMatch(/^preinstalled-tools\//);
        expect(resource.runtimeChecks.length).toBeGreaterThan(0);
        expect(resource.entries.length).toBeGreaterThan(0);
      }
    }
  });
});
