// Host 进程可导入的插件管理边界。
//
// 这不是第二套实现：Host 与 CLI/agent 共用 `nibi-protocol/plugins.ts` 的同一批处理器，
// 只是把上下文收窄成 `PluginManagementContext`（logger + env）。会话权威的
// `plugins/referenceCatalog`（带 sessionId）不在导出面内，仍必须由持有 session 的
// 内核/agent 回答；Host 只做转发。
//
// 插件运行时（MCP/hooks/skills/commands/UI）不在这里，也不因管理面下沉而改变。
export {
  addPluginMarketplace,
  configurePlugin,
  describePlugin,
  getPluginsBootstrap,
  getPluginsOverview,
  installPlugin,
  listPluginAudit,
  listPlugins,
  removePluginMarketplace,
  resetPluginConfig,
  restoreBuiltinPlugin,
  setPluginConsent,
  setPluginEnabled,
  toPluginInfo,
  uninstallPlugin,
  updatePlugin,
  updatePluginMarketplace,
  validatePlugin,
  resolvePluginStorageRoot,
  type PluginManagementContext,
} from "./nibi-protocol/plugins.js";
// 工作区目录插件信任：与上面同一批 Host 直答处理器，写在独立文件（照 workspace-hook-trust
// 的先例），因为写入需要文件锁内的重读比对逻辑。
export { setPluginWorkspaceTrust } from "./nibi-protocol/workspace-plugin-trust.js";
export { listPluginUiSurfaces } from "./nibi-protocol/plugin-ui-surfaces.js";
export {
  activatePluginExtensions,
  resolveNibiPlugins,
  type PluginExtensionHost,
  type PluginExtensionHostHandlers,
} from "./plugins.js";
export { seedOfficialPlugins } from "./plugins.js";
