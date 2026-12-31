export interface DefaultPluginMarketplace {
  id: string;
  source: string;
  name: string;
  description: string;
  pluginCount: number;
  lastUpdated?: string;
}

export const NIBI_OFFICIAL_PLUGIN_MARKETPLACE_ID = "nibi-official";

export const CLAUDE_OFFICIAL_PLUGIN_MARKETPLACE_ID = "claude-plugins-official";

/** Built-in local capability plugins enabled by default (fully offline). */
export const DEFAULT_ENABLED_OFFICIAL_PLUGIN_IDS: ReadonlySet<string> = new Set([
  "browser-use@nibi-official",
  "design@nibi-official",
  "documents@nibi-official",
  "pdf@nibi-official",
  "presentations@nibi-official",
  "spreadsheets@nibi-official",
  "node-repl-host@nibi-official",
  "skill-creator@nibi-official",
  "plugin-creator@nibi-official",
  "nibi-guide@nibi-official",
  "visualize@nibi-official",
]);

export const HIDDEN_DEFAULT_PLUGIN_MARKETPLACE_IDS: ReadonlySet<string> = new Set([
  CLAUDE_OFFICIAL_PLUGIN_MARKETPLACE_ID,
]);

/**
 * Decentralized Route B: zero built-in remote marketplace URLs.
 * Local built-in capabilities run fully offline; users can add any custom GitHub / URL / local source.
 */
const ALL_DEFAULT_PLUGIN_MARKETPLACES: readonly DefaultPluginMarketplace[] = [];

export const DEFAULT_PLUGIN_MARKETPLACES: DefaultPluginMarketplace[] = [];

export function hiddenDefaultPluginMarketplaces(): readonly DefaultPluginMarketplace[] {
  return ALL_DEFAULT_PLUGIN_MARKETPLACES.filter((marketplace) =>
    HIDDEN_DEFAULT_PLUGIN_MARKETPLACE_IDS.has(marketplace.id),
  );
}

export const PUBLIC_STORE_MARKETPLACE_IDS = [NIBI_OFFICIAL_PLUGIN_MARKETPLACE_ID] as const;

export function isPublicStoreMarketplaceId(id: string): boolean {
  return (PUBLIC_STORE_MARKETPLACE_IDS as readonly string[]).includes(id);
}

export const NIBI_PLUGIN_MANIFEST_FILE = "plugin.json";
export const NIBI_PLUGIN_EXTENSION_KEY = "com.nibistudio.nibi";

export const PLUGIN_MANIFEST_RELATIVE_PATHS = [
  NIBI_PLUGIN_MANIFEST_FILE,
  ".claude-plugin/plugin.json",
  ".codex-plugin/plugin.json",
  ".zcode-plugin/plugin.json",
] as const;

export function flattenPluginManifest(raw: unknown): Record<string, unknown> | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const manifest = raw as Record<string, unknown>;
  const extensions =
    typeof manifest.extensions === "object" &&
    manifest.extensions !== null &&
    !Array.isArray(manifest.extensions)
      ? (manifest.extensions as Record<string, unknown>)
      : null;
  const extension = extensions?.[NIBI_PLUGIN_EXTENSION_KEY];
  if (typeof extension !== "object" || extension === null || Array.isArray(extension)) {
    return manifest;
  }
  const fields = extension as Record<string, unknown>;
  return {
    ...fields,
    name: manifest.name,
    version: manifest.version,
    description: manifest.description,
    author: manifest.author,
    homepage: manifest.homepage,
    repository: manifest.repository,
    license: manifest.license,
    keywords: manifest.keywords,
    ...(typeof fields.descriptionI18n === "object" && fields.descriptionI18n !== null
      ? { description_i18n: fields.descriptionI18n }
      : {}),
  };
}
