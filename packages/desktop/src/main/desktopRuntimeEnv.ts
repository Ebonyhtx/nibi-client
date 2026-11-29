/* eslint-disable max-lines -- desktop runtime/env 解析需要集中维护 main/host/remote assets 的启动边界，拆分会扩大远程连接回归面。 */
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join, resolve, win32 } from "node:path";
import { listSSHConfigAliasesFromLocalConfig } from "@nibi/services/node";
import { DEV_HELPER_APP_NAME, HELPER_APP_NAME } from "@nibi/cua/broker/helperConstants";
import {
  NIBI_APP_VERSION_ENV,
  NIBI_BUILD_COMMIT_ID_ENV,
  NIBI_AGENT_RUNTIME,
  NIBI_COMMIT,
  NIBI_DYNAMIC_WORKFLOW_MODE_ENV,
  NIBI_ENV,
  NIBI_PRODUCT_FLAVOR,
  NIBI_RUNTIME_ENV_KEY,
  NIBI_VERSION,
  buildNibiToolEnvPassthroughEnv,
  resolveRuntimeNibiEndpointOrigin,
  resolveZaiBusinessBaseUrl,
  normalizeDynamicWorkflowMode,
  readNibiAgentTelemetryEnv,
  sanitizeNibiRuntimeEnv,
  type SourceServerArtifactPolicy,
  type NibiRuntimeEnv,
} from "@nibi/shared";
import { resolvePlatformKeyForPackagedApp } from "../../scripts/target-platform.mjs";
import {
  getAppConfigDir,
  getDataBaseDir,
  NIBI_CUA_BUNDLED_HELPER_APP_PATH_ENV,
  NIBI_WINDOWS_APP_INSTALL_DIR_ENV,
} from "@nibi/services/node";
import {
  resolveRemoteCdnBaseUrls as resolveOrderedRemoteCdnBaseUrls,
  type ResolveRemoteCdnOptions,
} from "./remoteCdn.js";
import { getElectronAppPath, isElectronAppPackaged } from "./desktopElectronApp.js";

declare const __NIBI_PACKAGED_AGENT_TELEMETRY_ENV__: Readonly<Record<string, string>> | undefined;

const isLocalDevelopmentRuntime = !isElectronAppPackaged();
export const desktopRuntimeEnv: NibiRuntimeEnv = isLocalDevelopmentRuntime
  ? "development"
  : "production";
// 身份看编译期 flavor 而不是 NIBI_ENV：NIBI_PREVIEW_IDENTITY=1 的生产后端构建同样是 Preview，
// 需要独立的应用名、Electron 数据目录和 Helper 安装子目录才能与正式版并排运行。
export const isPreviewPackagedRuntime =
  !isLocalDevelopmentRuntime && NIBI_PRODUCT_FLAVOR === "preview";

function readRuntimeEnvOverride(name: string): string | undefined {
  return process.env[name]?.trim() || undefined;
}

function isTruthyRuntimeEnvOverride(name: string): boolean {
  const value = readRuntimeEnvOverride(name)?.toLowerCase();
  return value === "1" || value === "true" || value === "yes" || value === "on";
}

// e2e 运行的是生产构建，默认会和本机正式版共用 app name / userData，
// 触发 Electron 单实例锁后只激活已有窗口，Chromedriver 无法接管测试进程。
// 这里允许测试显式隔离运行时身份，正常桌面/远控路径保持原来的默认值。
//
// 注意：这个字符串直接决定 `%APPDATA%\<name>`，换了就等于换一套用户数据目录 ——
// 与 desktop-product-identity.mjs 的 productName 必须保持同一套命名。
export const runtimeApplicationName =
  readRuntimeEnvOverride("NIBI_DESKTOP_APPLICATION_NAME") ??
  (isLocalDevelopmentRuntime ? "NIBI Dev" : isPreviewPackagedRuntime ? "NIBI Preview" : "NIBI");
// Electron 的 app.getPath("home") 不一定跟随测试进程里的 HOME 覆盖。
// e2e 默认工作区依赖 home 路径，因此提供显式覆盖，避免测试写到开发者真实 ~/NibiProject。
export const runtimeHomePath = readRuntimeEnvOverride("NIBI_DESKTOP_HOME_DIR");
// Chromedriver 管理 Electron 时会注入临时 userData；e2e 默认路径模式下导入期不能提前读取 appData。
export const shouldUseElectronDefaultUserDataPath = isTruthyRuntimeEnvOverride(
  "NIBI_DESKTOP_USE_ELECTRON_DEFAULT_USER_DATA",
);
/**
 * 开发态的孤立数据根（`<容器>/.nibi-desktop-dev`）由启动器创建。
 *
 * 为什么不能只认环境变量：Windows 用 `nibi://` 协议唤起应用时**不带任何环境**
 * （注册表命令行里只有 exe 和 args）。dev 实例的 userData 靠环境变量指向孤立目录，
 * 而深链拉起的进程会落回默认的 `%APPDATA%\NIBI Dev`；Electron 的单实例锁按 userData
 * 计算，于是深链会**另起一个应用**，原进程永远收不到 OAuth 回调
 * （2026-10-20 实测：点登录后弹出一个新的 dev 窗口，回调进不去，登录没法完成）。
 *
 * 因此在「本地开发 + 没有显式覆盖 + 启动器建过孤立目录」时，从应用入口目录推导同一份
 * userData/sessionData。生产构建不受影响（isLocalDevelopmentRuntime 为 false）。
 */
export function resolveDevProfileDirs(
  entry: string | undefined,
  cwd: string,
): { userData: string; sessionData: string } | undefined {
  if (!entry) {
    return undefined;
  }
  let candidate: string;
  try {
    candidate = resolve(cwd, entry);
  } catch {
    return undefined;
  }
  // 入口既可能是绝对路径，也可能是相对 cwd 的 "."（`pnpm dev` 从 packages/desktop 起）。
  // 向上找 `<client>/packages/desktop` 这个组合，避免 cwd 恰好是仓库根时把根算错。
  for (let depth = 0; depth < 4; depth += 1) {
    if (basename(candidate) === "desktop" && basename(resolve(candidate, "..")) === "packages") {
      break;
    }
    const parent = resolve(candidate, "..");
    if (parent === candidate) {
      return undefined;
    }
    candidate = parent;
  }
  if (basename(candidate) !== "desktop") {
    return undefined;
  }
  const clientRoot = resolve(candidate, "..", "..");
  const profileRoot = join(resolve(clientRoot, ".."), ".nibi-desktop-dev");
  // 目录存在才启用：别人的普通 checkout 不该被强行改到容器布局。
  if (!existsSync(profileRoot)) {
    return undefined;
  }
  return {
    userData: join(profileRoot, "userdata"),
    sessionData: join(profileRoot, "session"),
  };
}

const envUserDataPath = readRuntimeEnvOverride("NIBI_DESKTOP_USER_DATA_DIR");
const envSessionDataPath = readRuntimeEnvOverride("NIBI_DESKTOP_SESSION_DATA_DIR");
const devProfileDirs =
  isLocalDevelopmentRuntime && !shouldUseElectronDefaultUserDataPath && !envUserDataPath
    ? resolveDevProfileDirs(process.argv[1], process.cwd())
    : undefined;

export const runtimeUserDataPath =
  envUserDataPath ??
  (shouldUseElectronDefaultUserDataPath
    ? undefined
    : (devProfileDirs?.userData ?? join(getElectronAppPath("appData"), runtimeApplicationName)));
export const runtimeSessionDataPath =
  envSessionDataPath ??
  (runtimeUserDataPath
    ? devProfileDirs && !envUserDataPath
      ? devProfileDirs.sessionData
      : join(runtimeUserDataPath, "session")
    : undefined);
// Chromedriver 会注入临时 --user-data-dir，并在该目录等待 DevToolsActivePort。
// e2e 如果再用 app.setPath 覆盖 userData/sessionData，端口文件会被写到另一个目录，
// 导致 Electron 已启动但 WebDriver session 一直创建失败。测试态打开该开关后保留 Chromedriver 的目录。
export const hostModulePath = join(import.meta.dirname, "../host/index.js");
export const schedulerModulePath = join(import.meta.dirname, "../scheduler/index.js");
export function getCredentialsDir() {
  return getAppConfigDir();
}

export interface RemoteAssetDirs {
  mockCdnDir?: string;
  remoteCdnBaseUrl?: string;
  remoteCdnBaseUrls?: string[];
  remoteCacheDir?: string;
  sourceServerArtifactPolicy?: SourceServerArtifactPolicy;
}
type LocalRuntimeEnv = Record<string, string | undefined>;

export async function isDockerDaemonAvailable(): Promise<boolean> {
  const { isDockerAvailable } = await import("@nibi/server/remote");
  return isDockerAvailable();
}

export async function listAvailableWSLDistros() {
  const { listWSLDistros } = await import("@nibi/server/remote");
  return listWSLDistros();
}

export async function listAvailableDockerContainers() {
  const { listDockerContainers } = await import("@nibi/server/remote");
  return listDockerContainers();
}

export async function listSSHConfigAliases() {
  return await listSSHConfigAliasesFromLocalConfig();
}

function parseDotenv(content: string): Record<string, string> {
  const values: Record<string, string> = {};

  for (const rawLine of content.split("\n")) {
    const line = rawLine.trim();
    if (line === "" || line.startsWith("#")) {
      continue;
    }

    const normalized = line.startsWith("export ") ? line.slice("export ".length).trim() : line;
    const equalsIndex = normalized.indexOf("=");
    if (equalsIndex <= 0) {
      continue;
    }

    const key = normalized.slice(0, equalsIndex).trim();
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) {
      continue;
    }

    let value = normalized.slice(equalsIndex + 1).trim();
    if (
      (value.startsWith('"') && value.endsWith('"')) ||
      (value.startsWith("'") && value.endsWith("'"))
    ) {
      value = value.slice(1, -1);
    }

    values[key] = value;
  }

  return values;
}

function resolveWorkspaceRootForEnvFiles(): string | null {
  const workspaceRootCandidate = resolve(import.meta.dirname, "../../../..");
  return existsSync(join(workspaceRootCandidate, "pnpm-workspace.yaml"))
    ? workspaceRootCandidate
    : null;
}

export function loadHostProcessEnvFromLocalFiles(): Record<string, string> {
  if (isElectronAppPackaged()) {
    return resolvePackagedAgentTelemetryEnv();
  }

  const desktopRoot = resolve(import.meta.dirname, "../..");
  const workspaceRoot = resolveWorkspaceRootForEnvFiles();
  const fileCandidates = [
    ...(workspaceRoot
      ? [resolve(workspaceRoot, ".env"), resolve(workspaceRoot, ".env.local")]
      : []),
    // 开发态 host process 不经过 Vite，自行加载相同的 .env 文件以保持 OAuth 配置一致。
    ...(workspaceRoot && isLocalDevelopmentRuntime
      ? [
          resolve(workspaceRoot, ".env.development"),
          resolve(workspaceRoot, ".env.development.local"),
        ]
      : []),
    resolve(desktopRoot, ".env"),
    resolve(desktopRoot, ".env.local"),
    ...(isLocalDevelopmentRuntime
      ? [resolve(desktopRoot, ".env.development"), resolve(desktopRoot, ".env.development.local")]
      : []),
  ];

  const merged: Record<string, string> = {};
  const seen = new Set<string>();

  for (const candidate of fileCandidates) {
    if (seen.has(candidate)) {
      continue;
    }
    seen.add(candidate);

    if (!existsSync(candidate)) {
      continue;
    }

    // 之前按 cwd 向上级目录泛搜 .env，容易误读到工作区外的同名文件。
    // 这里将加载范围收敛为 workspace 根与 desktop 包目录，避免配置来源漂移。
    const parsed = parseDotenv(readFileSync(candidate, "utf-8"));
    Object.assign(merged, parsed);
  }

  return applySelectedNibiEnvLinks(merged);
}

export function resolvePackagedAgentTelemetryEnv(
  compiledEnv:
    | Readonly<Record<string, string>>
    | undefined = typeof __NIBI_PACKAGED_AGENT_TELEMETRY_ENV__ === "undefined"
    ? undefined
    : __NIBI_PACKAGED_AGENT_TELEMETRY_ENV__,
): Record<string, string> {
  if (!compiledEnv) {
    return {};
  }

  // 修复原因：开发版通过启动进程继承 OTLP 配置，正式安装包从 Finder/开始菜单启动时没有
  // 这组运行时环境，Agent 因而静默落入 Noop。构建默认值只允许连接字段进入 Main；
  // UID、Device MID 和 runtime surface 仍由 Host 的可信运行时上下文生成。
  return readNibiAgentTelemetryEnv({
    OTEL_EXPORTER_OTLP_ENDPOINT: compiledEnv.OTEL_EXPORTER_OTLP_ENDPOINT,
    OTEL_EXPORTER_OTLP_HEADERS: compiledEnv.OTEL_EXPORTER_OTLP_HEADERS,
    OTEL_SERVICE_NAME: compiledEnv.OTEL_SERVICE_NAME,
    NIBI_TELEMETRY_RUNTIME_DISTRIBUTION: compiledEnv.NIBI_TELEMETRY_RUNTIME_DISTRIBUTION,
  });
}

function resolveDevelopmentMockCdnDir(): string {
  return join(import.meta.dirname, "../../mock-cdn");
}

function resolveAvailableDevelopmentMockCdnDir(): string | undefined {
  const mockCdnDir = resolveDevelopmentMockCdnDir();
  const releaseDir = join(mockCdnDir, "releases", NIBI_VERSION);
  // 开发态 mock-cdn 是可选离线缓存。当前版本目录不存在时继续传 mockCdnDir，
  // 会让 WSL/SSH 重连先命中一个必然缺失的本地路径，遮蔽已有的 CDN/cache fallback。
  return existsSync(releaseDir) ? mockCdnDir : undefined;
}

function isTruthyEnvFlag(value: string | undefined): boolean {
  if (!value) {
    return false;
  }

  const normalized = value.trim().toLowerCase();
  return normalized === "1" || normalized === "true" || normalized === "yes" || normalized === "on";
}

function shouldUseRemoteCdnInDevelopment(localEnv: LocalRuntimeEnv = {}): boolean {
  return isTruthyEnvFlag(resolveEnvValue("NIBI_DEV_REMOTE_ASSET_USE_CDN", localEnv));
}

function resolveRemoteCdnBaseUrls(
  options: ResolveRemoteCdnOptions = {},
  localEnv: LocalRuntimeEnv = {},
): string[] {
  const raw = resolveEnvValue("NIBI_REMOTE_ASSET_CDN_BASE_URL", localEnv);
  return resolveOrderedRemoteCdnBaseUrls({
    ...options,
    env: NIBI_ENV,
    overrideBaseUrl: raw,
    version: NIBI_VERSION,
  });
}

function resolveEnvValue(envName: string, localEnv: LocalRuntimeEnv = {}): string | undefined {
  return process.env[envName]?.trim() || localEnv[envName]?.trim() || undefined;
}

export function resolveNibiEndpointEnvBaseOrigin(
  localEnv: LocalRuntimeEnv = {},
): string | undefined {
  const scopedEnvName =
    NIBI_ENV === "production" ? "NIBI_PRODUCTION_BASE_URL" : "NIBI_TEST_BASE_URL";
  // Bugfix: main 进程临时验证更新服务时不会重新写 .env，命令行传入的 endpoint 必须优先于本地文件。
  return (
    process.env["NIBI_BASE_URL"]?.trim() ||
    process.env["NIBI_ENDPOINT_ORIGIN"]?.trim() ||
    process.env[scopedEnvName]?.trim() ||
    localEnv.NIBI_BASE_URL?.trim() ||
    localEnv.NIBI_ENDPOINT_ORIGIN?.trim() ||
    localEnv[scopedEnvName]?.trim() ||
    undefined
  );
}

function readDefinedProcessEnv(): Record<string, string> {
  const values: Record<string, string> = {};
  for (const [key, value] of Object.entries(process.env)) {
    if (typeof value === "string") {
      values[key] = value;
    }
  }
  return values;
}

function applySelectedNibiEnvLinks(env: Record<string, string>): Record<string, string> {
  const endpointEnv = {
    ...env,
    NIBI_ENV,
  };

  return {
    ...env,
    NIBI_BASE_URL: env.NIBI_BASE_URL ?? resolveRuntimeNibiEndpointOrigin(endpointEnv),
    ZAI_BUSINESS_BASE_URL: env.ZAI_BUSINESS_BASE_URL ?? resolveZaiBusinessBaseUrl(endpointEnv),
  };
}

function resolveHostProcessNodeEnv(): NibiRuntimeEnv {
  return desktopRuntimeEnv;
}

function resolveRemoteAssetCacheDir(localEnv: LocalRuntimeEnv = {}): string {
  const overrideCacheDir = resolveEnvValue("NIBI_REMOTE_ASSET_CACHE_DIR", localEnv);
  if (overrideCacheDir) {
    // 开发态需要复用正式版 remote cache 验证下载判断，但不能整体切换 Electron userData。
    // 因此只允许覆盖 remote assets cache 目录，避免污染登录态、窗口状态等其它开发数据。
    return resolve(overrideCacheDir);
  }

  return join(getElectronAppPath("userData"), "remote-assets-cache");
}

export function resolveRemoteAssetDirs(
  options: ResolveRemoteCdnOptions = {},
  localEnv: LocalRuntimeEnv = {},
): RemoteAssetDirs {
  const remoteCdnBaseUrls = resolveRemoteCdnBaseUrls(options, localEnv);
  const remoteCdnBaseUrl = remoteCdnBaseUrls[0];

  // remote 资源之前和 desktop 本地 provider 资源共用安装包内路径，
  // 结果打包后会把整套 Linux 远程运行时一起塞进 .app，和“remote 资源走 CDN / mock-cdn”的职责边界冲突。
  // 这里改成显式分流：开发态只读仓库里的 mock-cdn；生产态统一走 CDN + 本地缓存目录，
  // 不再暴露任何安装包内 remote-assets 路径，避免 remote 资源再次被塞回安装包。
  // 功能开关：开发态默认继续走 mock-cdn，只有显式打开开关才切到公网 CDN。
  // 这样能兼容离线开发场景，同时允许在开发环境提前验证真实 CDN 下载链路。
  if (isElectronAppPackaged() || shouldUseRemoteCdnInDevelopment(localEnv)) {
    return {
      remoteCdnBaseUrl,
      remoteCdnBaseUrls,
      remoteCacheDir: resolveRemoteAssetCacheDir(localEnv),
    };
  }

  const developmentMockCdnDir = resolveAvailableDevelopmentMockCdnDir();
  return {
    ...(developmentMockCdnDir ? { mockCdnDir: developmentMockCdnDir } : {}),
    // Bug 原因：NIBI_ENV 表示测试/生产产品环境，dev:desktop 也可能取 production；
    // 同版本开发制品刷新必须由未打包 Electron 这一运行形态显式授权。
    sourceServerArtifactPolicy: "development-content-addressed",
    remoteCdnBaseUrl,
    remoteCdnBaseUrls,
    remoteCacheDir: resolveRemoteAssetCacheDir(localEnv),
  };
}

function resolveBundledAgentEntry(entrySegments: readonly string[]): string | undefined {
  const runtime = NIBI_AGENT_RUNTIME;
  const platformKey = resolvePlatformKeyForPackagedApp();
  const candidates = [
    isElectronAppPackaged()
      ? join(process.resourcesPath, runtime.bundledResourceDir, ...entrySegments)
      : null,
    // desktop 开发态的启动 cwd 可能是 packages/desktop，也可能是仓库根，
    // 之前这里只按 import.meta.dirname 的相对路径推导 bundled-agents，
    // 这里补齐和 services 侧一致的多候选根目录，避免开发/构建/重启入口不同导致资源解析漂移。
    join(
      process.cwd(),
      "bundled-agents",
      platformKey,
      runtime.bundledResourceDir,
      ...entrySegments,
    ),
    join(
      process.cwd(),
      "packages",
      "desktop",
      "bundled-agents",
      platformKey,
      runtime.bundledResourceDir,
      ...entrySegments,
    ),
    join(
      import.meta.dirname,
      "../../bundled-agents",
      platformKey,
      runtime.bundledResourceDir,
      ...entrySegments,
    ),
  ].filter((candidate): candidate is string => Boolean(candidate));

  return candidates.find((candidate) => existsSync(candidate));
}

/** 原生 nibi-agent 二进制（Node 内核退役后仅作旧包兜底）。 */
export function resolveBundledNibiAgentBinaryPath(): string | undefined {
  return resolveBundledAgentEntry(NIBI_AGENT_RUNTIME.resolveEntrySegments(process.platform));
}

/**
 * 随包 Node bundle（resources/nibi/nibi.cjs）。
 *
 * Node 内核退役后原生 nibi-agent 不再随包，但 Host 的官方插件 seed 与插件宿主入口仍要以
 * `nibi.cjs` 所在目录作为 `NIBI_BUNDLED_AGENT_RESOURCE_DIR`；过去直接复用原生二进制解析，
 * 缺原生二进制时整条 env 都不注入，干净 HOME 下 14 个内置插件因此一个都不播种。
 */
export function resolveBundledNibiAgentNodeBundlePath(): string | undefined {
  return resolveBundledAgentEntry(NIBI_AGENT_RUNTIME.resolveNodeBundleSegments());
}

function resolveBundledRuntimeToolBinaryPath(
  toolDir: string,
  binaryName: string,
): string | undefined {
  const candidateBinaryName = process.platform === "win32" ? `${binaryName}.exe` : binaryName;
  const candidates = [
    isElectronAppPackaged()
      ? join(process.resourcesPath, "tools", toolDir, candidateBinaryName)
      : null,
    join(
      import.meta.dirname,
      "../../bundled-tools",
      resolvePlatformKeyForPackagedApp(),
      toolDir,
      candidateBinaryName,
    ),
  ].filter((candidate): candidate is string => Boolean(candidate));

  return candidates.find((candidate) => existsSync(candidate));
}

function resolveBundledLarkCliBinaryPath(): string | undefined {
  return resolveBundledRuntimeToolBinaryPath("lark-cli", "lark-cli");
}

/**
 * 预装工具 Windows 入口 shim（随包 resources/preinstalled-entry-shim/…；开发用
 * bundled-tools/win32-<arch>/preinstalled-entry-shim/…，构建见
 * scripts/build-windows-preinstalled-entry-shim.mjs）。仅 win32 有意义；
 * 未构建/未分发时返回 undefined，Host 不注入，登记链回退 sh 脚本入口
 * （规格见 docs/preinstalled-tools/windows-entry-shim.md）。
 */
export function resolvePreinstalledEntryShimPath(): string | undefined {
  if (process.platform !== "win32") return undefined;
  const binaryName = "nibi-preinstalled-entry-shim.exe";
  const candidates = [
    isElectronAppPackaged()
      ? join(process.resourcesPath, "preinstalled-entry-shim", binaryName)
      : null,
    join(
      import.meta.dirname,
      "../../bundled-tools",
      resolvePlatformKeyForPackagedApp(),
      "preinstalled-entry-shim",
      binaryName,
    ),
  ].filter((candidate): candidate is string => Boolean(candidate));
  return candidates.find((candidate) => existsSync(candidate));
}

function resolveHostProcessBinaryEnv(
  envVar: string,
  hostProcessLocalEnv: Record<string, string>,
  bundledPath: string | undefined,
): string | undefined {
  // Nibi Agent 与 app 协议适配强绑定版本，生产包必须优先使用随包携带的固定 runtime。
  // 用户机器或本地 .env 里残留的 NIBI_AGENT_BINARY_PATH 即使存在，也可能版本不兼容。
  // 只有 bundled runtime 缺失时才把显式路径作为兜底，避免用户本机 CLI 覆盖内嵌版本。
  if (bundledPath) {
    return bundledPath;
  }
  const explicitPath = process.env[envVar]?.trim() || hostProcessLocalEnv[envVar]?.trim();
  if (explicitPath && existsSync(explicitPath)) {
    return explicitPath;
  }
  return undefined;
}

export function resolveWindowsAppInstallDirForDataBaseDirGuard(
  options: {
    platform?: NodeJS.Platform | string;
    isPackaged?: boolean;
    resourcesPath?: string;
  } = {},
): string | undefined {
  const platform = options.platform ?? process.platform;
  const packaged = options.isPackaged ?? isElectronAppPackaged();
  const resourcesPath = options.resourcesPath ?? process.resourcesPath;
  if (platform !== "win32" || !packaged) {
    return undefined;
  }

  const trimmedResourcesPath = resourcesPath?.trim();
  if (!trimmedResourcesPath) {
    return undefined;
  }

  return win32.dirname(trimmedResourcesPath);
}

/**
 * Dynamic Workflow 灰度的本地覆盖按构建档位分三层
 *
 *   - 未打包 dev：透传 shell 里的合法取值，方便手工切档；非法值直接丢弃而不是转发给 Host，
 *     Host 因此不必再判一次来源；
 *   - 打包 preview：固定写入 `alwaysOn`，忽略 shell，preview 用户始终拥有该功能；
 *   - 打包 production：不写入，且继承值必须被删除，否则本机环境变量就能自行打开灰度。
 * Main 是唯一决策者：对这个键只有「写」和「删」两种动作，绝不原样透传，
 * Host 端的 resolveDynamicWorkflowClientConfig 才能无条件相信读到的值。
 */
export function resolveDynamicWorkflowModeHostEnv(options: {
  inheritedValue: string | undefined;
  isPackaged: boolean;
  isPreview: boolean;
}): Record<string, string> {
  if (!options.isPackaged) {
    const mode = normalizeDynamicWorkflowMode(options.inheritedValue);
    return mode ? { [NIBI_DYNAMIC_WORKFLOW_MODE_ENV]: mode } : {};
  }
  if (options.isPreview) {
    return { [NIBI_DYNAMIC_WORKFLOW_MODE_ENV]: "alwaysOn" };
  }
  return {};
}

export function buildHostProcessEnv(hostProcessLocalEnv: Record<string, string>) {
  const agentBinaryPath = resolveBundledNibiAgentBinaryPath();
  const larkCliBinaryPath = resolveBundledLarkCliBinaryPath();
  const resolvedAgentBinaryPath = resolveHostProcessBinaryEnv(
    "NIBI_AGENT_BINARY_PATH",
    hostProcessLocalEnv,
    agentBinaryPath,
  );
  const resolvedLarkCliBinaryPath = resolveHostProcessBinaryEnv(
    "NIBI_LARK_CLI_BINARY",
    hostProcessLocalEnv,
    larkCliBinaryPath,
  );
  const dataBaseDir = getDataBaseDir();
  const rawInheritedEnv = {
    ...hostProcessLocalEnv,
    ...readDefinedProcessEnv(),
  };
  const packagedDesktop = isElectronAppPackaged();
  const bundledCuaHelperAppPath =
    process.platform !== "darwin"
      ? undefined
      : packagedDesktop
        ? join(process.resourcesPath, "cua-helper", HELPER_APP_NAME)
        : // Truthy grammar must match the producer's isUnsignedHelperLocalDevRequested
          // (1|true|on, case-insensitive). Accepting only the literal "1" silently
          // ignored `true`/`on` set by scripts following the documented dev flow.
          ["1", "true", "on"].includes(
              rawInheritedEnv.NIBI_CUA_HELPER_ALLOW_UNSIGNED_LOCAL?.trim().toLowerCase() ?? "",
            )
          ? rawInheritedEnv.NIBI_CUA_BUNDLED_HELPER_APP_PATH?.trim() ||
            join(
              rawInheritedEnv.NIBI_HOME?.trim() || join(homedir(), ".nibi"),
              "computer-use",
              "dev",
              DEV_HELPER_APP_NAME,
            )
          : undefined;
  const windowsAppInstallDir = resolveWindowsAppInstallDirForDataBaseDirGuard();
  const agentTelemetryEnv = readNibiAgentTelemetryEnv(rawInheritedEnv);
  // Desktop 身份由 host 从凭据仓库和本机状态读取后可信注入；外部环境只能配置 OTLP 连接，
  // 不能伪造 uid/device/runtime surface 或绕过本地 identity state 的隔离边界。
  for (const key of [
    "NIBI_TELEMETRY_USER_ID",
    "NIBI_TELEMETRY_USER_ID_HASH",
    "NIBI_TELEMETRY_USER_SUBJECT_ID",
    "NIBI_TELEMETRY_IDENTITY_STATE",
    "NIBI_TELEMETRY_DEVICE_MID",
    "NIBI_TELEMETRY_RUNTIME_SURFACE",
  ]) {
    delete agentTelemetryEnv[key];
  }
  const inheritedEnv = applySelectedNibiEnvLinks({
    ...sanitizeNibiRuntimeEnv(rawInheritedEnv),
    ...buildNibiToolEnvPassthroughEnv(rawInheritedEnv),
  });
  // A release app must never inherit the local unsigned-Helper escape hatch.
  // Otherwise a developer shell/launchctl variable can make the signed app
  // reject its verified bundled Helper and route onboarding to a stale dev app.
  if (packagedDesktop) {
    delete inheritedEnv.NIBI_CUA_HELPER_ALLOW_UNSIGNED_LOCAL;
  }
  const dynamicWorkflowModeHostEnv = resolveDynamicWorkflowModeHostEnv({
    inheritedValue: rawInheritedEnv[NIBI_DYNAMIC_WORKFLOW_MODE_ENV],
    isPackaged: packagedDesktop,
    isPreview: isPreviewPackagedRuntime,
  });
  // 三层里有两层不写这个键，空对象无法覆盖 inheritedEnv，所以先无条件删掉继承值再按决策 spread 回去。
  // 少了这一行，production 包和 dev 的非法取值都会原样穿透到 Host。
  delete inheritedEnv[NIBI_DYNAMIC_WORKFLOW_MODE_ENV];

  return {
    ...inheritedEnv,
    // OTLP 凭据只定向传到 host；host 初始化 services 时会立即捕获并从 process.env 清除，
    // 后续只在启动 Agent 时短暂注入，不会进入 Bash/MCP/tool env。
    ...agentTelemetryEnv,
    // Nibi 运行时不再使用 NODE_ENV；它会被用户 shell、包管理器和测试框架复用。
    // 这里显式下发 NIBI_RUNTIME_ENV，并在继承环境里清掉 NODE_ENV，避免 host/agent/Bash 被污染。
    [NIBI_RUNTIME_ENV_KEY]: resolveHostProcessNodeEnv(),
    // 显式注入编译期产品身份，保证主进程与 host 的身份语义一致；地址独立解析。
    // inheritedEnv 从 .env 通用变量补齐 Nibi/ZAI 链接，未覆盖时统一使用线上默认值。
    NIBI_ENV,
    // Preview 与生产版共享任务、配置和凭据，但不同版本的 Helper 不能互相覆盖或触发降级保护。
    // 只隔离 computer-use 下的运行组件，不改写 NIBI_HOME / NIBI_DATA_BASE_DIR 业务数据根。
    ...(isPreviewPackagedRuntime ? { NIBI_CUA_HELPER_INSTALL_VARIANT: "preview" } : {}),
    // Dynamic Workflow 灰度的本地覆盖：Main 决策后写入，production 包为空对象（继承值已在上面删除）。
    ...dynamicWorkflowModeHostEnv,
    // 模型请求默认 header 由 agent 进程构造，过去只继承 shell env 导致桌面启动时拿不到 app 版本。
    // 这里从 main 进程显式下发，agent 子进程继承 host env 后即可稳定写入请求 header。
    [NIBI_APP_VERSION_ENV]: NIBI_VERSION,
    // Telemetry 的构建身份必须来自 Desktop 编译期元数据，不能让 Agent 在运行时读取
    // 工作树或根据安装路径猜测；否则同一产品版本的不同修复包无法在 ARMS 中区分。
    [NIBI_BUILD_COMMIT_ID_ENV]: NIBI_COMMIT,
    ...(dataBaseDir !== homedir() ? { NIBI_DATA_BASE_DIR: dataBaseDir } : {}),
    ...(windowsAppInstallDir ? { [NIBI_WINDOWS_APP_INSTALL_DIR_ENV]: windowsAppInstallDir } : {}),
    ...(bundledCuaHelperAppPath
      ? { [NIBI_CUA_BUNDLED_HELPER_APP_PATH_ENV]: bundledCuaHelperAppPath }
      : {}),
    ...(resolvedAgentBinaryPath ? { NIBI_AGENT_BINARY_PATH: resolvedAgentBinaryPath } : {}),
    ...(resolvedLarkCliBinaryPath ? { NIBI_LARK_CLI_BINARY: resolvedLarkCliBinaryPath } : {}),
  };
}
