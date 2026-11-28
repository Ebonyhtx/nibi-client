import { isNibiAgentProvider, type NibiProvider } from "@nibi/shared";
import type { ModelSelectionView } from "@nibi/services";
import type { ModelSelectGroup } from "@/ModelConfigSelect.js";
import { decodeCustomModelValue, encodeCustomModelValue } from "@/lib/nibiCustomModelValue.js";
import { shouldShowModelVisionBadge } from "@/lib/modelVisionBadge.js";

export interface ModelProviderGroupLabelOptions {
  apiKeyLabel?: string;
  apiKeyBadgeLabel?: string;
}

function supportsRegistryApiFormat(
  selectedProvider: NibiProvider,
  apiFormat: string | null | undefined,
): boolean {
  if (!apiFormat) return false;
  // 仅剩 NIBI Agent provider；三方 CLI 的 api format 差异已随 provider 下线。
  return isNibiAgentProvider(selectedProvider);
}

export function buildRegistryModelSelectGroups(
  selectedProvider: NibiProvider,
  view: ModelSelectionView,
  labels: ModelProviderGroupLabelOptions = {},
): ModelSelectGroup[] {
  return view.providers.flatMap((provider) => {
    if (!supportsRegistryApiFormat(selectedProvider, provider.config.api?.type)) {
      return [];
    }

    // 合并菜单仍需区分同名供应商的接入方式；API 标识直接来自 access，不能从名称猜测。
    const labelBadge =
      provider.config.access?.type === "api-key" ||
      provider.config.access?.type === "zhipu-coding-plan-api-key"
        ? (labels.apiKeyBadgeLabel ?? "API")
        : undefined;

    return [
      {
        key: `registry-provider:${provider.providerId}`,
        label: provider.providerName?.trim() || provider.providerId,
        ...(provider.config.logo ? { logo: provider.config.logo } : {}),
        ...(labelBadge ? { labelBadge } : {}),
        items: provider.models.map(({ modelId, config }) => ({
          key: `registry-provider:${provider.providerId}:${modelId}`,
          value: encodeCustomModelValue(provider.providerId, modelId),
          name: modelId,
          ...(shouldShowModelVisionBadge(
            modelId,
            config.properties?.inputFormat?.supportsImage,
          )
            ? { supportsVisionInput: true }
            : {}),
        })),
      },
    ];
  });
}

export function resolveModelDisplayName(
  modelGroups: readonly ModelSelectGroup[],
  value: string,
): string | null {
  for (const group of modelGroups) {
    const matched = group.items.find((item) => item.value === value);
    if (matched) return matched.name;
  }

  return decodeCustomModelValue(value)?.modelName ?? null;
}

/**
 * 模型菜单搜索过滤：只匹配显示名，大小写不敏感、trim 后子串匹配；query 为空白时原样返回。
 * ComposerModelMenu 与 ModelConfigSelect 两个菜单面共用，保证过滤语义只有一份。
 */
export function filterModelSelectItems<T extends { name: string }>(
  items: readonly T[],
  query: string,
): readonly T[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return items;
  return items.filter((item) => item.name.toLowerCase().includes(needle));
}

/**
 * 按搜索词过滤模型分组：逐组过滤 items，过滤后没有任何项的整组隐藏；
 * 分组标签与徽标不参与匹配。query 为空白时原样返回，不复制分组。
 */
export function filterModelSelectGroups(
  groups: readonly ModelSelectGroup[],
  query: string,
): readonly ModelSelectGroup[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return groups;
  return groups.flatMap((group) => {
    const items = group.items.filter((item) => item.name.toLowerCase().includes(needle));
    return items.length > 0 ? [{ ...group, items }] : [];
  });
}
