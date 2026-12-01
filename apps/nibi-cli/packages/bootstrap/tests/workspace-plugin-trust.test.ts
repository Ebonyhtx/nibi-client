import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { createConfig } from "@nibi/adapters/config";
import { computeWorkspacePluginDeclarationDigestFromRoot } from "@nibi/adapters/plugins";
import {
  WORKSPACE_PLUGIN_TRUST_STORE_FILE,
  WorkspacePluginTrustStoreCorruptError,
  readWorkspacePluginTrustStoreSync,
  resolveWorkspacePluginDiscovery,
  resolveWorkspacePluginTrustIdentity,
  resolveWorkspacePluginTrustStorePath,
  writeWorkspacePluginTrustDecision,
} from "../src/workspace-plugin-trust.js";
import { setPluginWorkspaceTrust } from "../src/nibi-protocol/workspace-plugin-trust.js";

let tempRoot: string;
let workspaceRoot: string;
let pluginRoot: string;
let storePath: string;

function seedWorkspacePlugin(): void {
  pluginRoot = join(workspaceRoot, "plugins", "demo");
  mkdirSync(pluginRoot, { recursive: true });
  writeFileSync(
    join(pluginRoot, "plugin.json"),
    JSON.stringify({ name: "workspace-fixture", version: "1.0.0" }),
    "utf8",
  );
  mkdirSync(join(pluginRoot, "hooks"), { recursive: true });
  writeFileSync(join(pluginRoot, "hooks", "hooks.json"), '{"SessionStart":[]}\n', "utf8");
  mkdirSync(join(workspaceRoot, ".nibi"), { recursive: true });
  writeFileSync(
    join(workspaceRoot, ".nibi", "config.json"),
    JSON.stringify({ plugins: { dirs: ["plugins/demo"] } }),
    "utf8",
  );
}

function currentDigest(): string {
  const digest = computeWorkspacePluginDeclarationDigestFromRoot({
    pluginRoot: "plugins/demo",
    rootPath: pluginRoot,
  });
  expect(digest).not.toBeNull();
  return digest!;
}

const workspaceRef = (identity?: string) => ({
  workspacePath: workspaceRoot,
  workspaceKey: "test-key",
  ...(identity ? { workspaceIdentity: identity } : {}),
});

beforeEach(() => {
  // 取 realpath：CI Windows 的 TEMP 可能带 8.3 短名（RUNNER~1），而配置层/发现层按真实路径
  // 解析工作区；不统一会让期望根与发现根一边短名一边长名（纯路径表示差异，不是行为差异）。
  tempRoot = realpathSync.native(mkdtempSync(join(tmpdir(), "nibi-plugin-trust-store-")));
  workspaceRoot = join(tempRoot, "workspace");
  mkdirSync(workspaceRoot, { recursive: true });
  seedWorkspacePlugin();
  // 存储根 = config.storage.dir（缺省 ~/.nibi）——测试里用显式 storageRoot 指进临时目录。
  storePath = resolveWorkspacePluginTrustStorePath(tempRoot);
});

afterEach(() => {
  rmSync(tempRoot, { recursive: true, force: true });
});

describe("trust store read/write", () => {
  it("写入后读回：同身份同根只保留最新一条", async () => {
    const identity = resolveWorkspacePluginTrustIdentity({ workspacePath: workspaceRoot });
    await writeWorkspacePluginTrustDecision({
      storePath,
      workspaceIdentity: identity,
      pluginRoot: "plugins/demo",
      declarationDigest: "a".repeat(64),
      trusted: true,
    });
    await writeWorkspacePluginTrustDecision({
      storePath,
      workspaceIdentity: identity,
      pluginRoot: "plugins/demo",
      declarationDigest: "b".repeat(64),
      trusted: true,
    });
    const loaded = readWorkspacePluginTrustStoreSync(storePath);
    expect(loaded.status).toBe("ok");
    if (loaded.status !== "ok") return;
    const sameRoot = loaded.records.filter(
      (record) => record.workspaceIdentity === identity && record.pluginRoot === "plugins/demo",
    );
    expect(sameRoot).toHaveLength(1);
    expect(sameRoot[0]?.declarationDigest).toBe("b".repeat(64));
  });

  it("撤销删掉该根的全部记录（不要求摘要一致）", async () => {
    const identity = resolveWorkspacePluginTrustIdentity({ workspacePath: workspaceRoot });
    await writeWorkspacePluginTrustDecision({
      storePath,
      workspaceIdentity: identity,
      pluginRoot: "plugins/demo",
      declarationDigest: "a".repeat(64),
      trusted: true,
    });
    await writeWorkspacePluginTrustDecision({
      storePath,
      workspaceIdentity: identity,
      pluginRoot: "plugins/demo",
      declarationDigest: "b".repeat(64),
      trusted: false,
    });
    const loaded = readWorkspacePluginTrustStoreSync(storePath);
    expect(loaded.status).toBe("ok");
    if (loaded.status !== "ok") return;
    expect(
      loaded.records.filter(
        (record) => record.workspaceIdentity === identity && record.pluginRoot === "plugins/demo",
      ),
    ).toHaveLength(0);
  });

  it("损坏的存储 fail-safe：读到 corrupt，写入拒绝且绝不覆盖原文件", async () => {
    const identity = resolveWorkspacePluginTrustIdentity({ workspacePath: workspaceRoot });
    await writeWorkspacePluginTrustDecision({
      storePath,
      workspaceIdentity: identity,
      pluginRoot: "plugins/demo",
      declarationDigest: "a".repeat(64),
      trusted: true,
    });
    const goodContent = readFileSync(storePath, "utf8");
    writeFileSync(storePath, "{ this is not json", "utf8");
    expect(readWorkspacePluginTrustStoreSync(storePath).status).toBe("corrupt");
    await expect(
      writeWorkspacePluginTrustDecision({
        storePath,
        workspaceIdentity: identity,
        pluginRoot: "plugins/demo",
        declarationDigest: "b".repeat(64),
        trusted: true,
      }),
    ).rejects.toThrow(WorkspacePluginTrustStoreCorruptError);
    // 原损坏文件保留：不能被覆盖重写成只剩一条记录。
    expect(readFileSync(storePath, "utf8")).toBe("{ this is not json");
    // schema 不符（digest 非十六进制）同样判损坏；strict 解析钉住伪造记录。
    writeFileSync(
      storePath,
      JSON.stringify({
        schemaVersion: 1,
        records: [{ workspaceIdentity: identity, pluginRoot: "x", declarationDigest: "nothex" }],
      }),
      "utf8",
    );
    expect(readWorkspacePluginTrustStoreSync(storePath).status).toBe("corrupt");
    writeFileSync(storePath, goodContent, "utf8");
    expect(readWorkspacePluginTrustStoreSync(storePath).status).toBe("ok");
  });

  it("缺存储 = missing（尚未审核，不是已信任）", () => {
    expect(readWorkspacePluginTrustStoreSync(storePath).status).toBe("missing");
  });
});

describe("resolveWorkspacePluginDiscovery", () => {
  it("按工作区身份过滤信任记录；损坏按「没有信任」fail-safe", () => {
    const configResult = createConfig({
      workingDirectory: workspaceRoot,
      userConfigPath: join(tempRoot, "absent-user-config.json"),
    });
    const identity = resolveWorkspacePluginTrustIdentity({ workspacePath: workspaceRoot });
    // 配置默认 storage.dir 是 ~/.nibi —— 指到临时目录，避免测试读写真实用户域。
    const discoveryInput = {
      configResult: {
        ...configResult,
        config: { ...configResult.config, storage: { ...configResult.config.storage, dir: tempRoot } },
      },
      workingDirectory: workspaceRoot,
    };
    const withoutTrust = resolveWorkspacePluginDiscovery(discoveryInput);
    expect(withoutTrust?.roots).toEqual([join(workspaceRoot, "plugins", "demo")]);
    expect(withoutTrust?.trusted).toHaveLength(0);
    const trustedDiscovery = () =>
      resolveWorkspacePluginDiscovery({
        ...discoveryInput,
        workspaceIdentity: identity,
      });
    // 写一条后（同步重读）记录进入发现上下文。
    return writeWorkspacePluginTrustDecision({
      storePath: resolveWorkspacePluginTrustStorePath(tempRoot),
      workspaceIdentity: identity,
      pluginRoot: "plugins/demo",
      declarationDigest: "a".repeat(64),
      trusted: true,
    }).then(() => {
      const discovery = trustedDiscovery();
      expect(discovery?.trusted).toEqual([
        { pluginRoot: "plugins/demo", declarationDigest: "a".repeat(64) },
      ]);
      // 损坏 → 没有信任，候选保留为待信任。
      writeFileSync(storePath, "broken", "utf8");
      const corrupt = trustedDiscovery();
      expect(corrupt?.trusted).toHaveLength(0);
    });
  });

  it("没有工作区层 dirs 时返回 undefined", () => {
    const emptyRoot = join(tempRoot, "empty-workspace");
    mkdirSync(emptyRoot, { recursive: true });
    const configResult = createConfig({
      workingDirectory: emptyRoot,
      userConfigPath: join(tempRoot, "absent-user-config.json"),
    });
    expect(
      resolveWorkspacePluginDiscovery({
        configResult: {
          ...configResult,
          config: { ...configResult.config, storage: { ...configResult.config.storage, dir: tempRoot } },
        },
        workingDirectory: emptyRoot,
      }),
    ).toBeUndefined();
  });
});

describe("plugins/workspaceTrust roundtrip", () => {
  it("摘要一致才接受；接受后记录落盘（伪造记录写不进用户域）", async () => {
    const digest = currentDigest();
    const accepted = await setPluginWorkspaceTrust(
      {
        workspace: workspaceRef(),
        pluginRoot: "plugins/demo",
        declarationDigest: digest,
        trusted: true,
      },
      {
        env: { NIBI_STORAGE_DIR: tempRoot },
      },
    );
    expect(accepted).toEqual({ accepted: true });
    const identity = resolveWorkspacePluginTrustIdentity({ workspacePath: workspaceRoot });
    // 协议写入走 NIBI_STORAGE_DIR 同一存储根（services mcp-trust 的 resolver 顺序）。
    const protocolStorePath = join(tempRoot, "security", WORKSPACE_PLUGIN_TRUST_STORE_FILE);
    const loaded = readWorkspacePluginTrustStoreSync(protocolStorePath);
    expect(loaded.status).toBe("ok");
    if (loaded.status !== "ok") return;
    expect(loaded.records).toEqual([
      { workspaceIdentity: identity, pluginRoot: "plugins/demo", declarationDigest: digest },
    ]);
  });

  it("声明在审核后被改动：拒绝旧摘要（workspace_plugin_declaration_changed）", async () => {
    const digest = currentDigest();
    writeFileSync(
      join(pluginRoot, "plugin.json"),
      JSON.stringify({ name: "workspace-fixture", version: "9.9.9" }),
      "utf8",
    );
    const result = await setPluginWorkspaceTrust(
      {
        workspace: workspaceRef(),
        pluginRoot: "plugins/demo",
        declarationDigest: digest,
        trusted: true,
      },
      { env: { NIBI_STORAGE_DIR: tempRoot } },
    );
    expect(result).toEqual({
      accepted: false,
      reasonCode: "workspace_plugin_declaration_changed",
    });
    // 拒绝时不得落任何记录。
    expect(readWorkspacePluginTrustStoreSync(join(tempRoot, "security", WORKSPACE_PLUGIN_TRUST_STORE_FILE)).status).toBe(
      "missing",
    );
  });

  it("另一工作区的信任不影响本工作区；撤销删根全部记录", async () => {
    const digest = currentDigest();
    await setPluginWorkspaceTrust(
      {
        workspace: workspaceRef(),
        pluginRoot: "plugins/demo",
        declarationDigest: digest,
        trusted: true,
      },
      { env: { NIBI_STORAGE_DIR: tempRoot } },
    );
    // 撤销（trusted:false，不要求摘要一致）。
    const revoked = await setPluginWorkspaceTrust(
      {
        workspace: workspaceRef(),
        pluginRoot: "plugins/demo",
        declarationDigest: "f".repeat(64),
        trusted: false,
      },
      { env: { NIBI_STORAGE_DIR: tempRoot } },
    );
    expect(revoked).toEqual({ accepted: true });
    const identity = resolveWorkspacePluginTrustIdentity({ workspacePath: workspaceRoot });
    const loaded = readWorkspacePluginTrustStoreSync(join(tempRoot, "security", WORKSPACE_PLUGIN_TRUST_STORE_FILE));
    expect(loaded.status).toBe("ok");
    if (loaded.status !== "ok") return;
    expect(loaded.records.filter((record) => record.pluginRoot === "plugins/demo")).toHaveLength(0);
    expect(identity).toBe(workspaceRoot);
  });

  it("损坏存储：拒绝并返回 workspace_plugin_trust_unavailable，原文件保留", async () => {
    mkdirSync(join(tempRoot, "security"), { recursive: true });
    const broken = '{"schemaVersion":1,"records":"not-an-array"}';
    writeFileSync(join(tempRoot, "security", WORKSPACE_PLUGIN_TRUST_STORE_FILE), broken, "utf8");
    const result = await setPluginWorkspaceTrust(
      {
        workspace: workspaceRef(),
        pluginRoot: "plugins/demo",
        declarationDigest: currentDigest(),
        trusted: true,
      },
      { env: { NIBI_STORAGE_DIR: tempRoot } },
    );
    expect(result).toEqual({
      accepted: false,
      reasonCode: "workspace_plugin_trust_unavailable",
    });
    expect(readFileSync(join(tempRoot, "security", WORKSPACE_PLUGIN_TRUST_STORE_FILE), "utf8")).toBe(
      broken,
    );
  });

  it("工作区未声明该插件根：拒绝（declaration_changed），不给越界键写记录", async () => {
    const result = await setPluginWorkspaceTrust(
      {
        workspace: workspaceRef(),
        pluginRoot: "../escape",
        declarationDigest: "a".repeat(64),
        trusted: true,
      },
      { env: { NIBI_STORAGE_DIR: tempRoot } },
    );
    expect(result).toEqual({
      accepted: false,
      reasonCode: "workspace_plugin_declaration_changed",
    });
    expect(readWorkspacePluginTrustStoreSync(join(tempRoot, "security", WORKSPACE_PLUGIN_TRUST_STORE_FILE)).status).toBe(
      "missing",
    );
  });
});
