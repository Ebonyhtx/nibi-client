import { resolve } from "node:path";
import type { Logger } from "@nibi/contracts";
import { createConfig } from "@nibi/adapters/config";
import { computeWorkspacePluginDeclarationDigestFromRoot } from "@nibi/adapters/plugins";
import {
  nibiPluginsWorkspaceTrustParamsSchema,
  nibiPluginsWorkspaceTrustResultSchema,
  type NibiPluginsWorkspaceTrustResult,
} from "@nibi/shared";
import { withPluginStorageLock } from "../lib/plugin-storage-lock.js";
// normalizePluginRootForComparison 是 nibi-protocol/plugins.ts 的既有导出（Windows
// 大小写/分隔符归一），信任写入的 roots 命中判定沿用同一比较键。
import { normalizePluginRootForComparison } from "./plugins.js";
import {
  WorkspacePluginTrustStoreCorruptError,
  resolveWorkspacePluginTrustIdentity,
  resolveWorkspacePluginTrustStorePath,
  toWorkspacePluginRootKey,
  writeWorkspacePluginTrustDecision,
} from "../workspace-plugin-trust.js";

type SetPluginWorkspaceTrustResult = NibiPluginsWorkspaceTrustResult;

/**
 * `plugins/workspaceTrust`：信任/撤销一条工作区目录插件的声明摘要。
 *
 * 可信 Host 只能提交设置页看到的精确摘要；真正授权前在文件锁内重读项目配置与插件
 * 声明，摘要必须与设置页看到的一致——声明在审核后又被改动就拒绝
 * （workspace_plugin_declaration_changed），避免「批准 A、执行 B」。
 * 撤销（trusted:false）不要求摘要一致。存储损坏按不可用拒绝，绝不覆盖重写。
 */
export async function setPluginWorkspaceTrust(
  rawParams: unknown,
  dependencies: { logger?: Logger; env?: NodeJS.ProcessEnv } = {},
): Promise<SetPluginWorkspaceTrustResult> {
  const params = nibiPluginsWorkspaceTrustParamsSchema.parse(rawParams);
  const workspacePath = resolve(params.workspace.workspacePath);
  const identity = resolveWorkspacePluginTrustIdentity({
    workspacePath,
    ...(params.workspace.workspaceIdentity !== undefined
      ? { workspaceIdentity: params.workspace.workspaceIdentity }
      : {}),
  });
  try {
    return await withPluginStorageLock(workspacePath, async () => {
      // 文件锁内重读项目配置：workspaceRoot 与 roots 与发现层同一解析面。
      const configResult = createConfig({
        ...(dependencies.env !== undefined ? { env: dependencies.env } : {}),
        workingDirectory: workspacePath,
      });
      const rootPath = resolve(workspacePath, params.pluginRoot);
      const roundTrippedKey = toWorkspacePluginRootKey(workspacePath, rootPath);
      if (
        roundTrippedKey !== params.pluginRoot ||
        !configResult.sources.plugins.dirs.workspace.some(
          (root) => normalizePluginRootForComparison(root) === normalizePluginRootForComparison(rootPath),
        )
      ) {
        // 工作区已不再声明这个插件根（或键越界）：声明与审核时不一致。
        return nibiPluginsWorkspaceTrustResultSchema.parse({
          accepted: false,
          reasonCode: "workspace_plugin_declaration_changed",
        });
      }
      if (params.trusted) {
        const declarationDigest = computeWorkspacePluginDeclarationDigestFromRoot({
          pluginRoot: params.pluginRoot,
          rootPath,
        });
        // 摘要与用户审核的那一条不一致（清单缺失/不可解析也算变化）：拒绝旧摘要。
        if (declarationDigest !== params.declarationDigest) {
          return nibiPluginsWorkspaceTrustResultSchema.parse({
            accepted: false,
            reasonCode: "workspace_plugin_declaration_changed",
          });
        }
        await writeWorkspacePluginTrustDecision({
          storePath: resolveWorkspacePluginTrustStorePath(configResult.config.storage.dir),
          workspaceIdentity: identity,
          pluginRoot: params.pluginRoot,
          declarationDigest,
          trusted: true,
        });
        return nibiPluginsWorkspaceTrustResultSchema.parse({ accepted: true });
      }
      await writeWorkspacePluginTrustDecision({
        storePath: resolveWorkspacePluginTrustStorePath(configResult.config.storage.dir),
        workspaceIdentity: identity,
        pluginRoot: params.pluginRoot,
        trusted: false,
      });
      return nibiPluginsWorkspaceTrustResultSchema.parse({ accepted: true });
    });
  } catch (error) {
    if (error instanceof WorkspacePluginTrustStoreCorruptError) {
      dependencies.logger?.warn("Workspace plugin trust store corrupt; decision rejected", {
        storePath: error.storePath,
      });
      return nibiPluginsWorkspaceTrustResultSchema.parse({
        accepted: false,
        reasonCode: "workspace_plugin_trust_unavailable",
      });
    }
    dependencies.logger?.warn("Workspace plugin trust decision failed", {
      error: error instanceof Error ? error.message : String(error),
    });
    return nibiPluginsWorkspaceTrustResultSchema.parse({
      accepted: false,
      reasonCode: "workspace_plugin_trust_unavailable",
    });
  }
}
