import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { expect, it, describe } from "vitest";
import {
  parsePluginManifest,
  pluginManifestName,
} from "../src/plugins/helpers.js";
import { createNodePluginAdapter } from "../src/plugins/index.js";

describe("plugin manifest identity contract", () => {
  it("rejects invalid plugin identities at the shared discovery boundary", () => {
    expect(() => parsePluginManifest({ name: "../outside" })).toThrow("Invalid plugin name");
    expect(pluginManifestName({ name: "../outside" })).toBeUndefined();
    expect(pluginManifestName({ name: "Nope" })).toBeUndefined();
    expect(parsePluginManifest({ name: "example", mcpServers: "./mcp.json" })).toMatchObject({
      name: "example",
      mcpServers: "./mcp.json",
      version: "0.0.0",
    });
  });

  it("trims the manifest name before validating it", () => {
    expect(parsePluginManifest({ name: "  example  " }).name).toBe("example");
    expect(pluginManifestName({ name: "  example  " })).toBe("example");
  });

  it("keeps string versions and replaces non-string ones with the default", () => {
    expect(parsePluginManifest({ name: "example", version: "1.2.3" }).version).toBe("1.2.3");
    expect(parsePluginManifest({ name: "example", version: 42 }).version).toBe("0.0.0");
    expect(parsePluginManifest({ name: "example", version: null }).version).toBe("0.0.0");
  });

  it("requires a JSON object manifest", () => {
    expect(() => parsePluginManifest("example")).toThrow();
    expect(() => parsePluginManifest(["example"])).toThrow();
    expect(pluginManifestName("example")).toBeUndefined();
  });

  it("strips userConfig extension fields while keeping the sensitive flag", () => {
    const manifest = parsePluginManifest({
      name: "example",
      userConfig: {
        token: {
          title: "Token",
          description: "API token",
          required: true,
          sensitive: true,
          type: "string",
          default: "seed",
          vendorExtension: "must-not-leak",
        },
      },
    });
    expect(manifest.userConfig).toEqual({
      token: {
        title: "Token",
        description: "API token",
        required: true,
        sensitive: true,
        type: "string",
        default: "seed",
      },
    });
  });

  it("rejects malformed userConfig shapes instead of passing them through", () => {
    expect(() => parsePluginManifest({ name: "example", userConfig: "nope" })).toThrow(
      "Plugin userConfig must be an object",
    );
    expect(() =>
      parsePluginManifest({ name: "example", userConfig: { token: "nope" } }),
    ).toThrow("Plugin userConfig option must be an object: token");
  });
});

describe("bad plugin manifests stay isolated during discovery", () => {
  it("skips the broken plugins with diagnostics and keeps loading the rest", async () => {
    const rootPath = await mkdtemp(join(tmpdir(), "nibi-manifest-contract-"));
    try {
      // 每个配置目录就是一个插件根。三个坏插件各坏在一层：
      // 名字非法 / JSON 读不出 / 名字合法但 userConfig 校验失败（这一层还能带 pluginId）。
      const goodRoot = join(rootPath, "good-plugin");
      const badNameRoot = join(rootPath, "bad-name-plugin");
      const badJsonRoot = join(rootPath, "bad-json-plugin");
      const badUserConfigRoot = join(rootPath, "bad-userconfig-plugin");
      const manifests: ReadonlyArray<[string, unknown]> = [
        [goodRoot, { name: "good-plugin", version: "1.0.0" }],
        [badNameRoot, { name: "../outside" }],
        [badUserConfigRoot, { name: "bad-userconfig", userConfig: "nope" }],
      ];
      for (const [root, manifest] of manifests) {
        await mkdir(root, { recursive: true });
        await writeFile(join(root, "plugin.json"), JSON.stringify(manifest));
      }
      await mkdir(badJsonRoot, { recursive: true });
      await writeFile(join(badJsonRoot, "plugin.json"), "{ not json");

      const adapter = createNodePluginAdapter({ storageRoot: join(rootPath, ".storage") });
      const outcome = await adapter.discoverPlugins({
        config: {
          dirs: [goodRoot, badNameRoot, badJsonRoot, badUserConfigRoot],
          enabled: true,
          enabledPlugins: {},
          options: {},
          suppressedBuiltins: [],
        },
        env: {},
        storageRoot: join(rootPath, ".storage"),
        workingDirectory: rootPath,
      });

      expect(outcome.plugins.map((plugin) => plugin.name)).toEqual(["good-plugin"]);

      const invalid = outcome.diagnostics.filter(
        (diagnostic) => diagnostic.code === "plugin_manifest_invalid",
      );
      expect(invalid).toHaveLength(3);
      for (const diagnostic of invalid) {
        expect(diagnostic.severity).toBe("error");
        expect(diagnostic.path?.endsWith("plugin.json")).toBe(true);
      }
      // 名字还认得出来的清单，诊断归到具体插件；名字非法或读不出的只给路径。
      expect(invalid.find((diagnostic) => diagnostic.pluginId !== undefined)?.pluginId).toBe(
        "bad-userconfig@inline",
      );
      expect(invalid.filter((diagnostic) => diagnostic.pluginId === undefined)).toHaveLength(2);
    } finally {
      await rm(rootPath, { force: true, recursive: true });
    }
  });
});
