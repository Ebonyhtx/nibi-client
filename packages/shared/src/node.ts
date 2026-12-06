/**
 * Node-only shared utilities.
 *
 * This subpath must not be imported by renderer/browser bundles.
 */
export { acquireFileLock } from "./node/atomicFileLock.js";
export {
  loadOrCreateInstallKeySync,
  readInstallKeySync,
  resolveInstallKeyPathForCredentialsFile,
} from "./node/credentialInstallKey.js";
export {
  chooseEgressProxyUrl,
  isImplicitDirectUrl,
  matchesNoProxyRule,
  mergeImplicitNoProxy,
  mergeNoProxyRules,
  normalizeEgressProxyUrl,
  resolveEgressProxyForUrl,
  resolveHttpProxyMode,
  withEffectiveEgressProxy,
  type EgressProxySettings,
  type HttpProxyMode,
} from "./node/egressProxy.js";
export {
  clearSystemProxyCache,
  detectSystemProxy,
  parseMacBypassOutput,
  parseMacProxyOutput,
  parseWindowsBypassOutput,
  parseWindowsProxyOutput,
  resolveSystemProxy,
  resolveSystemProxyUrl,
  type SystemProxyDetection,
} from "./node/systemProxy.js";
export { createNodeNetworkCapture, withoutNetworkCapture } from "./node/networkCapture.js";
export {
  GEN_UI_OUTPUT_ROOT_ENV,
  GEN_UI_OUTPUT_DIRECTORY,
  getGenUiOutputDirectory,
} from "./node/genUiPaths.js";
export { scanOfficialPluginCacheRoots } from "./node/officialPluginCache.js";
export {
  NIBI_CONTENT_SIGNING_DEFAULT_KID,
  NIBI_CONTENT_SIGNING_PUBLIC_KEYS,
  NIBI_CONTENT_SIGNING_PUBLIC_KEY_SPKI_BASE64,
  isNibiSignedContentUrl,
  verifyContentSignatureWithKey,
  verifyNibiContentSignature,
  type NibiContentSignatureVerifyOptions,
} from "./node/nibiContentSignature.js";
export {
  migrateUserSubagentMarkdown,
  migrateSubagentStateFile,
} from "./node/subagentMarkdownMigration.js";
export {
  atomicWritePrivateTextFile,
  backupCorruptFile,
  withFileLock,
  type SharedFileLockOptions,
} from "./node/privateFilePersistence.js";
export {
  createNodeSelfResourceSampler,
  NODE_SELF_RESOURCE_SAMPLE_INTERVAL_MS,
  type NodeSelfResourceSampler,
  type NodeSelfResourceSamplerOptions,
} from "./node/nodeSelfResourceTelemetry.js";
export {
  discoverWindowsGitBash,
  type WindowsGitBashDiscoveryOptions,
  type WindowsGitBashInstallation,
} from "./node/windowsGitBashDiscovery/contract.js";
