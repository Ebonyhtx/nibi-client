import { createServer, type Server } from "node:http";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  classifyPreinstalledToolDownloadFailure,
  joinPreinstalledDownloadUrl,
  preparePreinstalledToolDownload,
  PreinstalledToolDownloadFailure,
  resolvePreinstalledToolsCdnBaseUrls,
} from "../src/main/desktopPreinstalledToolsDownload.js";
import { resolvePreinstalledToolsPaths } from "@nibi/shared/preinstalled-tools";

// 语义参照（上游 E2E builtin-cdn / faults 已转正用例 → 单测 fixture）：好清单/坏 checksum/
// 断线/半截文件四类，外加候选回退与「失败不回收任何入口」。
// 故障只发生在 HTTP 边界：ok 全量 / http-error 503 / truncated 半截（干净收尾）/
// interrupt 半截后断开 / oversize 超长。
const roots: string[] = [];
const servers: Server[] = [];

afterEach(async () => {
  await Promise.all(servers.splice(0).map((server) => closeServer(server)));
  await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

function closeServer(server: Server): Promise<void> {
  server.closeAllConnections();
  return new Promise((done) => server.close(() => done()));
}

/** 归档内容固定，便于预计算 sha256 与大小。 */
const ARCHIVE_BYTES = Buffer.from([...Array(4096).keys()].map((value) => value % 251));
const ARCHIVE_SHA256 = createHash("sha256").update(ARCHIVE_BYTES).digest("hex");
const ARCHIVE_PATH = "synthetic/synthetic-1.0.0/synthetic-1.0.0.tar.gz";

type Mode = "ok" | "http-error" | "truncated" | "interrupt" | "oversize";

/** 假 CDN：每个基址对应一个故障方式（照上游 preinstalled-tools-fault-server 的分候选语义）。 */
async function startFixtureCdn(modes: readonly Mode[]): Promise<string> {
  const server = createServer((request, response) => {
    const base = Number(
      new URL(request.url ?? "/", "http://fixture.test").searchParams.get("base") ?? 0,
    );
    const mode = modes[base] ?? "ok";
    if (mode === "http-error") {
      response.writeHead(503).end("unavailable");
      return;
    }
    const body =
      mode === "truncated"
        ? ARCHIVE_BYTES.subarray(0, Math.floor(ARCHIVE_BYTES.length / 2))
        : mode === "oversize"
          ? Buffer.concat([ARCHIVE_BYTES, Buffer.from("x")])
          : ARCHIVE_BYTES;
    response.writeHead(200, {
      "content-length": body.length,
      "content-type": "application/gzip",
    });
    if (mode === "interrupt") {
      // 放行一半后断开：流读取阶段出错（不是干净收尾）。
      response.write(body.subarray(0, Math.floor(body.length / 2)), () => {
        response.destroy();
      });
      return;
    }
    response.end(body);
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  servers.push(server);
  const port = (server.address() as { port: number }).port;
  return `http://127.0.0.1:${port}`;
}

const release = "development" as const;

async function makeRoot(input: { sha256: string; sizeBytes?: number }): Promise<string> {
  const root = await mkdtemp(join(tmpdir(), "nibi-preinstalled-download-"));
  roots.push(root);
  const dir = join(root, "preinstalled-tools", release);
  await mkdir(dir, { recursive: true });
  const catalog = {
    schemaVersion: 1,
    tools: [
      {
        toolId: "synthetic",
        displayName: "Synthetic Tool",
        version: "1.0.0",
        installDir: join(root, "real-install"),
        entries: [{ name: "synthetic-entry", target: join(root, "real-install", "bin", "tool") }],
        download: {
          format: "tar.gz",
          sizeBytes: input.sizeBytes ?? ARCHIVE_BYTES.length,
          sha256: input.sha256,
          path: ARCHIVE_PATH,
        },
      },
    ],
  };
  await writeFile(join(dir, "catalog.json"), JSON.stringify(catalog), "utf8");
  const { binDir } = resolvePreinstalledToolsPaths({ dataRoot: root, release });
  await mkdir(binDir, { recursive: true });
  await writeFile(join(binDir, "synthetic-entry"), "#!/bin/sh\n", "utf8");
  return root;
}

const run = (root: string, baseUrls: readonly string[]) =>
  preparePreinstalledToolDownload({
    dataRoot: root,
    release,
    toolId: "synthetic",
    env: { NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL: baseUrls.join(",") },
  });

/** 显式错配的 env（无合法候选 → 基址为空），用于「未配置」语义的用例（不发真实网络请求）。 */
const runInvalid = (root: string) =>
  preparePreinstalledToolDownload({
    dataRoot: root,
    release,
    toolId: "synthetic",
    env: { NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL: "ftp://x/y, /nope" },
  });

describe("resolvePreinstalledToolsCdnBaseUrls", () => {
  it("未设置/空白 → 默认分发域名（NIBI_PREINSTALLED_TOOLS_DEFAULT_CDN_BASE_URL）；显式错配 → 空列表不回退", () => {
    // 默认基址（env 未设置）：
    expect(resolvePreinstalledToolsCdnBaseUrls({})).toEqual(["https://dl.nibistudio.cn"]);
    expect(
      resolvePreinstalledToolsCdnBaseUrls({ NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL: "  " }),
    ).toEqual(["https://dl.nibistudio.cn"]);
    // env 设置了非法值（无 http/https 候选）：视为未配置并记录，不回退默认。
    expect(
      resolvePreinstalledToolsCdnBaseUrls({
        NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL: "ftp://x/y, /nope",
      }),
    ).toEqual([]);
  });
  it("逗号分隔多候选按序去重；env override 整体替换默认基址（上游 override 语义）", () => {
    expect(
      resolvePreinstalledToolsCdnBaseUrls({
        NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL:
          " https://a.test/x , https://b.test/y , https://a.test/x ",
      }),
    ).toEqual(["https://a.test/x", "https://b.test/y"]);
  });
  it("URL 拼接：基址去尾斜杠 + 路径逐段编码（版本号可能带 +）", () => {
    expect(joinPreinstalledDownloadUrl("https://cdn.test/base/", "a b/v+1/file.tar.gz")).toBe(
      "https://cdn.test/base/a%20b/v%2B1/file.tar.gz",
    );
  });
});

describe("preparePreinstalledToolDownload（CDN 下载事务）", () => {
  it("好清单：下载 → sha256 校验 → 原子发布到 <toolsDir>/<toolId>/<version>.tar.gz；入口与清单零改动", async () => {
    const root = await makeRoot({ sha256: ARCHIVE_SHA256 });
    const base = await startFixtureCdn(["ok"]);
    const binBefore = await readFile(
      join(root, "preinstalled-tools", release, "bin", "synthetic-entry"),
      "utf8",
    );
    const catalogBefore = await readFile(
      join(root, "preinstalled-tools", release, "catalog.json"),
      "utf8",
    );
    const result = await run(root, [base]);
    const { toolsDir } = resolvePreinstalledToolsPaths({ dataRoot: root, release });
    const published = join(toolsDir, "synthetic", "1.0.0.tar.gz");
    expect(result.archivePath).toBe(published);
    expect(result.sizeBytes).toBe(ARCHIVE_BYTES.length);
    expect(result.sha256).toBe(ARCHIVE_SHA256);
    expect(await readFile(published)).toEqual(ARCHIVE_BYTES);
    // 失败不回收任何入口的反面：成功路径同样不碰入口与清单。
    expect(
      await readFile(join(root, "preinstalled-tools", release, "bin", "synthetic-entry"), "utf8"),
    ).toBe(binBefore);
    expect(await readFile(join(root, "preinstalled-tools", release, "catalog.json"), "utf8")).toBe(
      catalogBefore,
    );
  });

  it("坏 checksum：清单声明的 sha256 与内容不符 → checksum 失败，不发布文件，临时文件清理", async () => {
    const root = await makeRoot({
      sha256: "0".repeat(64),
    });
    const base = await startFixtureCdn(["ok"]);
    await expect(run(root, [base])).rejects.toMatchObject({
      name: "PreinstalledToolDownloadFailure",
      kind: "checksum",
    });
    const { toolsDir } = resolvePreinstalledToolsPaths({ dataRoot: root, release });
    // 校验失败发生在发布前：tools 目录下没有该工具的任何文件。
    await expect(readdir(join(toolsDir, "synthetic"))).rejects.toMatchObject({ code: "ENOENT" });
    // 入口仍在：失败不回收任何入口。
    await expect(
      readFile(join(root, "preinstalled-tools", release, "bin", "synthetic-entry"), "utf8"),
    ).resolves.toBe("#!/bin/sh\n");
  });

  it("半截文件（干净收尾）→ checksum（大小不符）；超长内容在流读阶段就按 checksum 拒绝", async () => {
    const root = await makeRoot({ sha256: ARCHIVE_SHA256 });
    const base = await startFixtureCdn(["truncated"]);
    await expect(run(root, [base])).rejects.toMatchObject({ kind: "checksum" });
    const oversizeRoot = await makeRoot({ sha256: ARCHIVE_SHA256 });
    const oversizeBase = await startFixtureCdn(["oversize"]);
    await expect(run(oversizeRoot, [oversizeBase])).rejects.toMatchObject({ kind: "checksum" });
  });

  it("断线（传输中断开）→ interrupted；候选回退：坏候选失败后用好候选成功", async () => {
    const bad = await startFixtureCdn(["interrupt"]);
    const good = await startFixtureCdn(["ok"]);
    const root = await makeRoot({ sha256: ARCHIVE_SHA256 });
    const result = await run(root, [bad, good]);
    expect(result.sizeBytes).toBe(ARCHIVE_BYTES.length);
    const published = await readFile(result.archivePath);
    expect(createHash("sha256").update(published).digest("hex")).toBe(ARCHIVE_SHA256);
  });

  it("HTTP 错误 → network；全部候选失败时抛「最深」错误（checksum > interrupted > network）", async () => {
    const root = await makeRoot({ sha256: ARCHIVE_SHA256 });
    const bad503 = await startFixtureCdn(["http-error"]);
    await expect(run(root, [bad503])).rejects.toMatchObject({ kind: "network" });
    // checksum（候选2）比 network（候选1）深：全部失败时抛 checksum。
    const truncated = await startFixtureCdn(["truncated"]);
    await expect(run(root, [bad503, truncated])).rejects.toMatchObject({ kind: "checksum" });
  });

  it("CDN 显式错配（env 无合法候选）→ 空基址：network 失败且文案点名配置位；失败后清单与入口原样", async () => {
    const root = await makeRoot({ sha256: ARCHIVE_SHA256 });
    const catalogBefore = await readFile(
      join(root, "preinstalled-tools", release, "catalog.json"),
      "utf8",
    );
    // 显式设置非法值（视为未配置，不回退默认基址——否则本用例会发起真实网络请求）。
    await expect(runInvalid(root)).rejects.toThrow("NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL");
    expect(await readFile(join(root, "preinstalled-tools", release, "catalog.json"), "utf8")).toBe(
      catalogBefore,
    );
    await expect(
      readFile(join(root, "preinstalled-tools", release, "bin", "synthetic-entry"), "utf8"),
    ).resolves.toBe("#!/bin/sh\n");
  });

  it("清单未声明 download 元数据：明确报错，磁盘零改动；清单损坏 fail-safe（归属未知）", async () => {
    const root = await makeRoot({ sha256: ARCHIVE_SHA256 });
    const dir = join(root, "preinstalled-tools", release);
    const catalog = JSON.parse(await readFile(join(dir, "catalog.json"), "utf8"));
    delete catalog.tools[0].download;
    await writeFile(join(dir, "catalog.json"), JSON.stringify(catalog), "utf8");
    const base = await startFixtureCdn(["ok"]);
    await expect(run(root, [base])).rejects.toThrow("download 元数据缺失");
    await expect(
      readdirSafe(join(resolvePreinstalledToolsPaths({ dataRoot: root, release }).toolsDir)),
    ).resolves.toEqual([]);

    const corruptRoot = await mkdtemp(join(tmpdir(), "nibi-preinstalled-download-"));
    roots.push(corruptRoot);
    await mkdir(join(corruptRoot, "preinstalled-tools", release), { recursive: true });
    await writeFile(
      join(corruptRoot, "preinstalled-tools", release, "catalog.json"),
      "{ not json",
      "utf8",
    );
    await expect(run(corruptRoot, [base])).rejects.toBeInstanceOf(Error);
  });

  it("重复下载：同一版本重下覆盖旧归档（发布前先清旧文件再原子改名）", async () => {
    const root = await makeRoot({ sha256: ARCHIVE_SHA256 });
    const base = await startFixtureCdn(["ok"]);
    const first = await run(root, [base]);
    const second = await run(root, [base]);
    expect(second.archivePath).toBe(first.archivePath);
    expect(await readFile(second.archivePath)).toEqual(ARCHIVE_BYTES);
  });
});

describe("classifyPreinstalledToolDownloadFailure", () => {
  it("ENOSPC 归类 disk-space 且穿透 cause 链；其他错误保持 fallback", () => {
    const enospc = Object.assign(new Error("write"), { code: "ENOSPC" });
    const wrapped = new PreinstalledToolDownloadFailure("network", "outer", { cause: enospc });
    expect(classifyPreinstalledToolDownloadFailure(wrapped, "network")).toBe("disk-space");
    expect(classifyPreinstalledToolDownloadFailure(new Error("x"), "interrupted")).toBe(
      "interrupted",
    );
    expect(
      classifyPreinstalledToolDownloadFailure(
        new PreinstalledToolDownloadFailure("checksum", "x"),
        "network",
      ),
    ).toBe("checksum");
  });
});

async function readdirSafe(directory: string): Promise<string[]> {
  try {
    return await readdir(directory);
  } catch {
    return [];
  }
}
