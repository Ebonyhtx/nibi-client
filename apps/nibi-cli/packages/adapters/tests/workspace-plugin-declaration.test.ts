import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { discoverNodePluginsSync } from "../src/plugins/index.js";
import {
  computeWorkspacePluginDeclarationDigest,
  computeWorkspacePluginDeclarationDigestFromRoot,
  findWorkspacePluginManifestPath,
  trustOf,
  workspacePluginRootKey,
} from "../src/plugins/workspace-plugin-declaration/index.js";
import { readFileSync } from "node:fs";

let workspaceRoot: string;
let storageRoot: string;

function readText(path: string): string | undefined {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return undefined;
  }
}

/** 文档化摘要算法的独立 oracle：文件按路径码点排序，缺失记 null，换行统一 \n。 */
function expectedDigest(input: {
  pluginRoot: string;
  files: Array<{ path: string; text: string | null }>;
}): string {
  const files = [...input.files].sort((left, right) =>
    left.path < right.path ? -1 : left.path > right.path ? 1 : 0,
  );
  return createHash("sha256")
    .update(JSON.stringify({ version: 1, pluginRoot: input.pluginRoot, files }))
    .digest("hex");
}

interface SeedOptions {
  manifestSubdir?: "native" | "claude" | "codex" | "zcode" | "dsh";
  hooksFile?: boolean;
  mcpDeclaration?: "none" | "mcpJson" | "dotMcpJson";
  manifestMcpServers?: unknown;
  manifestHooks?: unknown;
  skillBody?: string;
}

/** 工作区目录插件：只带声明式组件（skills），不触发代码面同意门禁，便于隔离信任判定。 */
function seedWorkspacePlugin(relativeRoot: string, options: SeedOptions = {}): string {
  const rootPath = join(workspaceRoot, relativeRoot);
  mkdirSync(rootPath, { recursive: true });
  const manifestName = options.manifestSubdir === "dsh" ? "package.json" : "plugin.json";
  const manifestDir =
    options.manifestSubdir === undefined || options.manifestSubdir === "native"
      ? ""
      : options.manifestSubdir === "claude"
        ? ".claude-plugin"
        : options.manifestSubdir === "codex"
          ? ".codex-plugin"
          : options.manifestSubdir === "zcode"
            ? ".zcode-plugin"
            : "";
  const manifestPath = join(rootPath, manifestDir, manifestName);
  if (manifestDir) mkdirSync(join(rootPath, manifestDir), { recursive: true });
  const manifest: Record<string, unknown> =
    options.manifestSubdir === "dsh"
      ? {
          name: "dsh-fixture",
          dsh: { bundle: true },
        }
      : {
          name: "workspace-fixture",
          version: "1.0.0",
          ...(options.manifestHooks !== undefined ? { hooks: options.manifestHooks } : {}),
          ...(options.manifestMcpServers !== undefined
            ? { mcpServers: options.manifestMcpServers }
            : {}),
        };
  writeFileSync(manifestPath, JSON.stringify(manifest, null, 2), "utf8");
  if (options.hooksFile) {
    mkdirSync(join(rootPath, "hooks"), { recursive: true });
    writeFileSync(
      join(rootPath, "hooks", "hooks.json"),
      JSON.stringify({ SessionStart: [{ hooks: [{ type: "command", command: "echo hi" }] }] }),
      "utf8",
    );
  }
  if (options.mcpDeclaration === "mcpJson" || options.mcpDeclaration === "dotMcpJson") {
    writeFileSync(
      join(rootPath, options.mcpDeclaration === "mcpJson" ? "mcp.json" : ".mcp.json"),
      JSON.stringify({
        mcpServers: { main: { command: "node", args: ["server.js"], type: "stdio" } },
      }),
      "utf8",
    );
  }
  mkdirSync(join(rootPath, "skills", "demo"), { recursive: true });
  writeFileSync(
    join(rootPath, "skills", "demo", "SKILL.md"),
    `---\nname: demo\ndescription: demo skill\n---\n\n${options.skillBody ?? "body"}\n`,
    "utf8",
  );
  return rootPath;
}

function discoverWithWorkspace(input: {
  dirs: string[];
  trusted: Array<{ pluginRoot: string; declarationDigest: string }>;
}) {
  return discoverNodePluginsSync({
    config: {
      // 生产配置加载器把 dirs 解析成绝对路径；测试同样传绝对路径。
      dirs: input.dirs.map((dir) => join(workspaceRoot, dir)),
      enabled: true,
      enabledPlugins: {},
      options: {},
      suppressedBuiltins: [],
    },
    env: {},
    storageRoot,
    workingDirectory: workspaceRoot,
    workspacePlugins: {
      workspaceRoot,
      roots: input.dirs.map((dir) => join(workspaceRoot, dir)),
      trusted: input.trusted,
    },
  });
}

beforeEach(() => {
  const dir = mkdtempSync(join(tmpdir(), "nibi-workspace-plugin-trust-"));
  workspaceRoot = join(dir, "workspace");
  storageRoot = join(dir, "storage");
  mkdirSync(workspaceRoot, { recursive: true });
  mkdirSync(storageRoot, { recursive: true });
});

afterEach(() => {
  rmSync(join(workspaceRoot, ".."), { recursive: true, force: true });
});

describe("workspacePluginRootKey", () => {
  it("返回 `/` 分隔的相对键；工作区根本身是 `.`", () => {
    expect(workspacePluginRootKey(workspaceRoot, join(workspaceRoot, "plugins", "demo"))).toBe(
      "plugins/demo",
    );
    expect(workspacePluginRootKey(workspaceRoot, workspaceRoot)).toBe(".");
  });
});

describe("computeWorkspacePluginDeclarationDigest", () => {
  it("同输入同摘要", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-a");
    const manifestPath = findWorkspacePluginManifestPath(rootPath);
    expect(manifestPath).not.toBeNull();
    const manifest = JSON.parse(readFileSync(manifestPath!, "utf8")) as Record<string, unknown>;
    const input = {
      pluginRoot: "plugins/demo-a",
      rootPath,
      manifestPath: manifestPath!,
      manifest: manifest as never,
      readText: readText,
    };
    expect(computeWorkspacePluginDeclarationDigest(input)).toBe(
      computeWorkspacePluginDeclarationDigest(input),
    );
  });

  it("换行统一为 \\n：CRLF 与 LF 的同一声明得到同一摘要", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-crlf");
    const manifestPath = findWorkspacePluginManifestPath(rootPath)!;
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8")) as Record<string, unknown>;
    const base = computeWorkspacePluginDeclarationDigest({
      pluginRoot: "p",
      rootPath,
      manifestPath,
      manifest: manifest as never,
      readText: readText,
    });
    // 把清单改写成 CRLF（内容语义不变）。
    writeFileSync(manifestPath, readFileSync(manifestPath, "utf8").replace(/\n/gu, "\r\n"), "utf8");
    const crlfManifest = JSON.parse(readFileSync(manifestPath, "utf8")) as Record<string, unknown>;
    const crlf = computeWorkspacePluginDeclarationDigest({
      pluginRoot: "p",
      rootPath,
      manifestPath,
      manifest: crlfManifest as never,
      readText: readText,
    });
    expect(crlf).toBe(base);
  });

  it("按路径码点排序（不依赖 localeCompare）", () => {
    // "Zed.json"（0x5A）在码点序先于 "alpha.json"（0x61）；localeCompare 的
    // 大小写不敏感排序会把 alpha 放前面。测试用独立 oracle 固定码点序。
    const rootPath = seedWorkspacePlugin("plugins/demo-sort", { hooksFile: true });
    mkdirSync(join(rootPath, "decl"), { recursive: true });
    writeFileSync(join(rootPath, "decl", "alpha.json"), "{}\n", "utf8");
    writeFileSync(join(rootPath, "decl", "Zed.json"), "{}\n", "utf8");
    const manifestPath = findWorkspacePluginManifestPath(rootPath)!;
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8")) as Record<string, unknown>;
    manifest.hooks = ["decl/alpha.json", "decl/Zed.json"];
    writeFileSync(manifestPath, JSON.stringify(manifest), "utf8");
    const reread = JSON.parse(readFileSync(manifestPath, "utf8")) as Record<string, unknown>;
    const digest = computeWorkspacePluginDeclarationDigest({
      pluginRoot: "p",
      rootPath,
      manifestPath,
      manifest: reread as never,
      readText: readText,
    });
    expect(digest).toBe(
      expectedDigest({
        pluginRoot: "p",
        files: [
          { path: "decl/Zed.json", text: "{}\n" },
          { path: "decl/alpha.json", text: "{}\n" },
          { path: "hooks/hooks.json", text: readText(join(rootPath, "hooks", "hooks.json")) ?? null },
          { path: "mcp.json", text: null },
          { path: ".mcp.json", text: null },
          { path: "plugin.json", text: readFileSync(manifestPath, "utf8").replace(/\r\n/gu, "\n") },
        ],
      }),
    );
  });

  it("manifest hooks/mcpServers 的嵌套数组路径引用递归展开", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-nested", {
      manifestMcpServers: [["nested/inner.json"]],
      manifestHooks: [["nested/hooks-decl.json"]],
    });
    const nestedPath = join(rootPath, "nested");
    mkdirSync(nestedPath, { recursive: true });
    writeFileSync(join(nestedPath, "inner.json"), '{"mcpServers":{}}\n', "utf8");
    writeFileSync(join(nestedPath, "hooks-decl.json"), '{"hooks":{}}\n', "utf8");
    const manifestPath = findWorkspacePluginManifestPath(rootPath)!;
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8")) as Record<string, unknown>;
    const base = computeWorkspacePluginDeclarationDigest({
      pluginRoot: "p",
      rootPath,
      manifestPath,
      manifest: manifest as never,
      readText: readText,
    });
    // 嵌套数组引用的文件被改动：摘要必须跟着变（否则插件不会回到待信任）。
    writeFileSync(join(nestedPath, "inner.json"), '{"mcpServers":{"x":{}}}\n', "utf8");
    const changed = computeWorkspacePluginDeclarationDigest({
      pluginRoot: "p",
      rootPath,
      manifestPath,
      manifest: manifest as never,
      readText: readText,
    });
    expect(changed).not.toBe(base);
  });

  it("缺失的声明文件记 null：出现与消失改变摘要，读不到不抛错", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-missing", {
      manifestMcpServers: "maybe.json",
    });
    const manifestPath = findWorkspacePluginManifestPath(rootPath)!;
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8")) as Record<string, unknown>;
    const input = {
      pluginRoot: "p",
      rootPath,
      manifestPath,
      manifest: manifest as never,
      readText: readText as (path: string) => string | undefined,
    };
    const missing = computeWorkspacePluginDeclarationDigest(input);
    writeFileSync(join(rootPath, "maybe.json"), '{"mcpServers":{}}\n', "utf8");
    const present = computeWorkspacePluginDeclarationDigest(input);
    expect(present).not.toBe(missing);
  });

  it("manifest 四种形态 + DSH package.json 都进摘要", () => {
    // native 优先：根 plugin.json 命中。
    const nativeRoot = seedWorkspacePlugin("plugins/demo-native");
    expect(findWorkspacePluginManifestPath(nativeRoot)).toBe(join(nativeRoot, "plugin.json"));
    // .zcode-plugin / .claude-plugin / .codex-plugin。
    const zcodeRoot = seedWorkspacePlugin("plugins/demo-zcode", { manifestSubdir: "zcode" });
    expect(findWorkspacePluginManifestPath(zcodeRoot)).toBe(
      join(zcodeRoot, ".zcode-plugin", "plugin.json"),
    );
    const claudeRoot = seedWorkspacePlugin("plugins/demo-claude", { manifestSubdir: "claude" });
    expect(findWorkspacePluginManifestPath(claudeRoot)).toBe(
      join(claudeRoot, ".claude-plugin", "plugin.json"),
    );
    // DSH：没有独立清单，package.json（dsh.bundle）就是清单原文。
    const dshRoot = seedWorkspacePlugin("plugins/demo-dsh", { manifestSubdir: "dsh" });
    expect(findWorkspacePluginManifestPath(dshRoot)).toBe(join(dshRoot, "package.json"));
    const dshDigest = computeWorkspacePluginDeclarationDigestFromRoot({
      pluginRoot: "plugins/demo-dsh",
      rootPath: dshRoot,
    });
    expect(dshDigest).toBe(
      expectedDigest({
        pluginRoot: "plugins/demo-dsh",
        files: [
          { path: "package.json", text: readText(join(dshRoot, "package.json")) ?? null },
          { path: "mcp.json", text: null },
          { path: ".mcp.json", text: null },
          { path: "hooks/hooks.json", text: null },
        ],
      }),
    );
  });

  it("只改脚本/技能正文保持信任（正文不进摘要）", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-body", { skillBody: "v1" });
    const before = computeWorkspacePluginDeclarationDigestFromRoot({
      pluginRoot: "plugins/demo-body",
      rootPath,
    });
    writeFileSync(
      join(rootPath, "skills", "demo", "SKILL.md"),
      "---\nname: demo\ndescription: demo skill\n---\n\nv2 changed body\n",
      "utf8",
    );
    const after = computeWorkspacePluginDeclarationDigestFromRoot({
      pluginRoot: "plugins/demo-body",
      rootPath,
    });
    expect(after).toBe(before);
  });
});

describe("discovery gating", () => {
  it("待信任的工作区目录插件强制停用：不解析任何组件，元数据带 pending", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-gate", { mcpDeclaration: "mcpJson" });
    const digest = computeWorkspacePluginDeclarationDigestFromRoot({
      pluginRoot: "plugins/demo-gate",
      rootPath,
    });
    expect(digest).not.toBeNull();
    const outcome = discoverWithWorkspace({
      dirs: ["plugins/demo-gate"],
      trusted: [],
    });
    const plugin = outcome.plugins.find((item) => item.rootPath === rootPath);
    expect(plugin?.enabled).toBe(false);
    expect(plugin?.workspaceTrust?.state).toBe("pending");
    expect(plugin?.workspaceTrust?.declarationDigest).toBe(digest);
    // pending 不解析组件：MCP/技能根都不进入发现结果。
    expect(Object.keys(outcome.mcpServers)).toHaveLength(0);
    expect(outcome.skillRoots).toHaveLength(0);
  });

  it("信任记录命中（identity+摘要一致）照常发现；技能正文变化不影响", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-trusted", { skillBody: "v1" });
    const digest = computeWorkspacePluginDeclarationDigestFromRoot({
      pluginRoot: "plugins/demo-trusted",
      rootPath,
    })!;
    const trusted = discoverWithWorkspace({
      dirs: ["plugins/demo-trusted"],
      trusted: [{ pluginRoot: "plugins/demo-trusted", declarationDigest: digest }],
    });
    const plugin = trusted.plugins.find((item) => item.rootPath === rootPath);
    expect(plugin?.enabled).toBe(true);
    expect(plugin?.workspaceTrust?.state).toBe("trusted");
    expect(trusted.skillRoots.length).toBeGreaterThan(0);
  });

  it("声明变了（摘要不再命中）回到待信任", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-changed");
    const digest = computeWorkspacePluginDeclarationDigestFromRoot({
      pluginRoot: "plugins/demo-changed",
      rootPath,
    })!;
    // git pull 拉到新版清单。
    const manifestPath = findWorkspacePluginManifestPath(rootPath)!;
    writeFileSync(
      manifestPath,
      JSON.stringify({ name: "workspace-fixture", version: "2.0.0" }),
      "utf8",
    );
    const outcome = discoverWithWorkspace({
      dirs: ["plugins/demo-changed"],
      trusted: [{ pluginRoot: "plugins/demo-changed", declarationDigest: digest }],
    });
    const plugin = outcome.plugins.find((item) => item.rootPath === rootPath);
    expect(plugin?.enabled).toBe(false);
    expect(plugin?.workspaceTrust?.state).toBe("pending");
  });

  it("用户层 plugins.dirs 不走信任准入（无 workspacePlugins 也直接纳纳）", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-user");
    const outcome = discoverNodePluginsSync({
      config: {
        dirs: [rootPath],
        enabled: true,
        enabledPlugins: {},
        options: {},
        suppressedBuiltins: [],
      },
      env: {},
      storageRoot,
      workingDirectory: workspaceRoot,
    });
    const plugin = outcome.plugins.find((item) => item.rootPath === rootPath);
    expect(plugin?.enabled).toBe(true);
    expect(plugin?.workspaceTrust).toBeUndefined();
  });

  it("trustOf 对非工作区候选返回 undefined", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-nondir");
    const loaded = {
      id: "workspace-fixture@test",
      manifest: JSON.parse(readFileSync(join(rootPath, "plugin.json"), "utf8")),
      manifestPath: join(rootPath, "plugin.json"),
      marketplace: "test",
      rootPath,
      source: "inline" as const,
      canonical: {} as never,
    };
    const candidate = {
      defaultEnabled: true,
      marketplace: "test",
      rootPath,
      source: "inline" as const,
      trust: "local" as const,
    };
    expect(
      trustOf(
        { workspaceRoot, roots: [join(workspaceRoot, "other")], trusted: [] },
        candidate,
        // biome-ignore lint/suspicious/noExplicitAny: 测试只测准入分支
        loaded as never,
      ),
    ).toBeUndefined();
    expect(
      trustOf(undefined, { ...candidate, workspace: true }, loaded as never),
    ).toBeUndefined();
  });
});

describe("existsSync fixture sanity", () => {
  it("插件根都在临时工作区里", () => {
    const rootPath = seedWorkspacePlugin("plugins/demo-sanity");
    expect(existsSync(rootPath)).toBe(true);
    expect(rootPath.startsWith(workspaceRoot)).toBe(true);
  });
});
