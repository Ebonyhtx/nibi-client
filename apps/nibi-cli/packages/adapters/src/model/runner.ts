import type { ModelRequestSecurityState } from "./request-security.js";
// ============================================================
// Vercel AI SDK model runner
// ============================================================

import {
  ModelErrorCode,
  ModelProtocolError,
  getCurrentModelInvocationContext,
} from "@nibi/contracts";
import type {
  Logger,
  Model,
  ModelOptions,
  ModelRequestAuth,
  ModelRequestDependencies,
  ModelRequestAuthSourceInput,
  ModelStatusSink,
  ModelStreamEvent,
  ModelTextResult,
  ModelToolContract,
} from "@nibi/contracts";
import type { RegistryModelConfig, RegistryProviderConfig } from "@nibi/provider";
import {
  AiSdkModelExecution,
  type AiSdkResolvedModel,
  type AiSdkNetworkConfig,
  type AiSdkModelExecutionConfig,
  type EnvRecord,
} from "./model-execution.js";
import {
  resolveAiSdkModelRetryOptions,
  type AiSdkModelRetryOptions,
  type ResolvedAiSdkModelRetryOptions,
} from "./retry-policy.js";
import { resolveRetryOptionsForBudget } from "./retry-budget.js";
import { DEFAULT_MODEL_STREAM_IDLE_TIMEOUT_MS } from "./stream-idle-timeout.js";
import { runGenerateText } from "./runner-generate.js";
import { runStreamText } from "./runner-stream.js";
import {
  normalizeGoogleReplayHistory,
  normalizeOpenAiReasoningHistory,
  normalizeReasoningHistory,
} from "./reasoning-history-normalization.js";
import {
  defaultRuntime,
  type AiSdkModelRuntime,
  type AiSdkModelTextRequest,
  type ResolvedAiSdkModel,
} from "./runner-runtime.js";
import { resolveToolSearchCapability } from "./tool-search.js";
import { createModel, type ModelExecutionRequest } from "./model.js";

export type { AiSdkModelRetryOptions } from "./retry-policy.js";
export type {
  AiSdkGenerateTextOptions,
  AiSdkGenerateTextResult,
  AiSdkModelRuntime,
  AiSdkModelTextRequest,
  AiSdkStreamTextOptions,
  AiSdkStreamTextResult,
} from "./runner-runtime.js";
export { normalizeUsage, toModelStreamEvent } from "./runner-normalization.js";

export interface AiSdkModelAdapterOptions {
  defaultHeaders?: AiSdkModelExecutionConfig["defaultHeaders"];
  requestSecurityState?: ModelRequestSecurityState;
  endpointRoutingPort?: import("@nibi/contracts").ProviderEndpointRoutingPort;
  network?: AiSdkNetworkConfig;
  runtime?: AiSdkModelRuntime;
  env?: EnvRecord;
  debugDir?: string;
  logger?: Logger;
  retry?: AiSdkModelRetryOptions;
  statusSink?: ModelStatusSink;
  streamIdleTimeoutMs?: number;
  modelIoFullRetentionEnabled?: boolean;
}

export interface CreateAiSdkModelOptions {
  providerId: string;
  modelId: string;
  providerConfig: RegistryProviderConfig;
  modelConfig: RegistryModelConfig;
  displayName?: string;
  options?: ModelOptions;
  requestDependencies?: ModelRequestDependencies;
}

export class AiSdkModelAdapter {
  private readonly execution: AiSdkModelExecution;
  private readonly runtime: AiSdkModelRuntime;
  private readonly env: EnvRecord;
  private readonly debugDir?: string;
  private readonly logger?: Logger;
  private readonly retry: ResolvedAiSdkModelRetryOptions;
  private statusSink?: ModelStatusSink;
  private readonly streamIdleTimeoutMs: number;
  private modelIoFullRetentionEnabled: boolean;

  constructor(options: AiSdkModelAdapterOptions) {
    this.execution = new AiSdkModelExecution(
      {
        defaultHeaders: options.defaultHeaders,
        ...(options.endpointRoutingPort
          ? { endpointRoutingPort: options.endpointRoutingPort }
          : {}),
        ...(options.network ? { network: options.network } : {}),
        ...(options.env ? { env: options.env } : {}),
      },
      {
        ...(options.requestSecurityState
          ? { requestSecurityState: options.requestSecurityState }
          : {}),
        ...(options.logger ? { logger: options.logger } : {}),
      },
    );
    this.runtime = options.runtime ?? defaultRuntime;
    this.env = options.env ?? process.env;
    this.debugDir = options.debugDir;
    this.logger = options.logger;
    this.retry = resolveAiSdkModelRetryOptions(options.retry, this.env);
    this.statusSink = options.statusSink;
    this.streamIdleTimeoutMs = options.streamIdleTimeoutMs ?? DEFAULT_MODEL_STREAM_IDLE_TIMEOUT_MS;
    this.modelIoFullRetentionEnabled = options.modelIoFullRetentionEnabled ?? false;
  }

  setModelIoFullRetentionEnabled(enabled: boolean): void {
    this.modelIoFullRetentionEnabled = enabled;
  }

  addStatusSink(sink: ModelStatusSink): void {
    const current = this.statusSink;
    if (!current || current === sink) {
      this.statusSink = sink;
      return;
    }
    this.statusSink = {
      async publish(event) {
        // 多个 sink 必须独立执行：任一 sink 失败不得连带影响其他 sink，
        // 也不能阻塞原有调用链。
        const results = await Promise.allSettled([
          Promise.resolve().then(() => current.publish(event)),
          Promise.resolve().then(() => sink.publish(event)),
        ]);
        const failed = results.find(
          (result): result is PromiseRejectedResult => result.status === "rejected",
        );
        if (failed) throw failed.reason;
      },
    };
  }

  createModel(options: CreateAiSdkModelOptions): Model {
    const boundResolution = this.execution.bindModel({
      providerId: options.providerId,
      modelId: options.modelId,
      providerConfig: options.providerConfig,
      supportsJsonSchemaOutput: options.modelConfig.properties.supportsJsonSchemaOutput,
      optionSpecs: options.modelConfig.optionSpecs,
    });
    const properties = options.modelConfig.properties;
    const resolved = {
      ...boundResolution.resolved,
      properties,
      ...(options.providerConfig.access.type === "zhipu-account"
        ? { accountAccess: options.providerConfig.access }
        : {}),
    };
    const optionSpecs = options.modelConfig.optionSpecs;
    const toLegacyRequest = (request: ModelExecutionRequest): AiSdkModelTextRequest => {
      const context = getCurrentModelInvocationContext();
      const {
        refreshRuntimeHeadersBeforeAttempt: contextRefreshRuntimeHeadersBeforeAttempt,
        ...invocationContext
      } = context ?? {};
      const shouldAttachReasoningTelemetry = request.options.reasoningLevel !== undefined;
      const selectedReasoningLevel = request.options.reasoningLevel;
      const requestAuthDependency = options.requestDependencies?.requestAuth;
      // 调用级 runtime header Port 只服务绑定完整 Account Access 的账号型 Model；
      // 普通 API-key Model 若也消费该 Port，会把静态鉴权误送到 Host 刷新并在请求前失败。
      const refreshRuntimeHeadersBeforeAttempt = requestAuthDependency
        ? async (input: ModelRequestAuthSourceInput) => {
            const requestAuth = await requestAuthDependency.source?.resolve(input);
            if (!hasRequestAuth(requestAuth)) {
              throw new ModelProtocolError(
                ModelErrorCode.ModelRequestAuthMissing,
                `Model request auth is unavailable: ${resolved.providerId}/${resolved.modelId}`,
              );
            }
            return { headersApplied: true, requestAuth };
          }
        : options.providerConfig.access.type === "zhipu-account"
          ? (contextRefreshRuntimeHeadersBeforeAttempt ??
            (async () => {
              throw new ModelProtocolError(
                ModelErrorCode.ModelRequestAuthMissing,
                `Account model request auth is unavailable: ${resolved.providerId}/${resolved.modelId}`,
              );
            }))
          : undefined;
      return {
        toolSearchEnabled: request.toolSearchEnabled,
        messages: request.messages,
        tools: request.tools,
        responseJsonSchema: request.responseJsonSchema,
        abortSignal: request.abortSignal,
        maxOutputTokens: request.options.maxOutputTokens,
        ...invocationContext,
        ...(shouldAttachReasoningTelemetry
          ? {
              modelCall: {
                ...invocationContext.modelCall,
                reasoning: {
                  ...invocationContext.modelCall?.reasoning,
                  // 过去按 none/off 等档位名称猜测 enabled/disabled，导致 Telemetry
                  // 把 Provider 方言当成统一语义。这里只记录请求实际选择的公开档位。
                  ...(selectedReasoningLevel ? { requestedLevel: selectedReasoningLevel } : {}),
                },
              },
            }
          : {}),
        ...(refreshRuntimeHeadersBeforeAttempt
          ? {
              refreshRuntimeHeadersBeforeAttempt: (input) =>
                refreshRuntimeHeadersBeforeAttempt({
                  ...input,
                  ...(options.providerConfig.access.type === "zhipu-account"
                    ? { accountAccess: options.providerConfig.access }
                    : {}),
                }),
            }
          : {}),
      };
    };
    const resolveForRequest = (
      request: AiSdkModelTextRequest,
      optionValues: Required<ModelOptions>,
    ): ((requestAuth?: ModelRequestAuth) => ResolvedAiSdkModel) => {
      const maxOutputTokens = requireMaxOutputTokens(optionValues);
      return request.refreshRuntimeHeadersBeforeAttempt
        ? (requestAuth) => ({
            ...assertSameBoundModel(
              resolved,
              boundResolution.resolveRequest({
                options: {
                  maxOutputTokens,
                  reasoningLevel: optionValues.reasoningLevel,
                },
                requestAuth,
              }),
            ),
            properties,
            ...(options.providerConfig.access.type === "zhipu-account"
              ? { accountAccess: options.providerConfig.access }
              : {}),
          })
        : () => ({
            ...boundResolution.resolveRequest({
              options: {
                maxOutputTokens,
                reasoningLevel: optionValues.reasoningLevel,
              },
            }),
            properties,
            ...(options.providerConfig.access.type === "zhipu-account"
              ? { accountAccess: options.providerConfig.access }
              : {}),
          });
    };
    return createModel({
      requestCapabilities: {
        toolSearch: resolveToolSearchCapability(
          options.providerConfig.api.type,
          options.providerConfig.access,
        ),
      },
      providerId: resolved.providerId,
      modelId: resolved.modelId,
      displayName: options.displayName,
      properties,
      optionSpecs: {
        maxOutputTokens: optionSpecs.maxOutputTokens,
        reasoningLevel: optionSpecs.reasoningLevel,
      },
      options: options.options,
      executor: {
        generateText: (request) => {
          const legacyRequest = toLegacyRequest(request);
          return this.generateTextWithResolved(
            legacyRequest,
            resolved,
            resolveForRequest(legacyRequest, request.options),
          );
        },
        streamText: (request) => {
          const legacyRequest = toLegacyRequest(request);
          return this.streamTextWithResolved(
            legacyRequest,
            resolved,
            resolveForRequest(legacyRequest, request.options),
          );
        },
      },
    });
  }

  private generateTextWithResolved(
    request: AiSdkModelTextRequest,
    resolved: ResolvedAiSdkModel,
    resolveModel: () => ResolvedAiSdkModel,
  ): Promise<ModelTextResult> {
    const projectedRequest = this.projectLogicalRequest(request, resolved);
    return runGenerateText({
      debugDir: this.debugDir,
      env: this.env,
      logger: this.logger,
      request: projectedRequest,
      resolveModel,
      resolved,
      retry: resolveRetryOptionsForBudget(this.retry, projectedRequest.modelRetryBudget),
      runtime: this.runtime,
      statusSink: this.statusSink,
      modelIoFullRetentionEnabled: this.modelIoFullRetentionEnabled,
    });
  }

  private async *streamTextWithResolved(
    request: AiSdkModelTextRequest,
    resolved: ResolvedAiSdkModel,
    resolveModel: () => ResolvedAiSdkModel,
  ): AsyncGenerator<ModelStreamEvent> {
    const projectedRequest = this.projectLogicalRequest(request, resolved);
    yield* runStreamText({
      debugDir: this.debugDir,
      env: this.env,
      logger: this.logger,
      request: projectedRequest,
      resolveModel,
      resolved,
      // single-attempt 预算（带 selectionFallback 的执行作用域句柄）把 maxAttempts 收敛为 1。
      retry: resolveRetryOptionsForBudget(this.retry, projectedRequest.modelRetryBudget),
      runtime: this.runtime,
      statusSink: this.statusSink,
      streamIdleTimeoutMs: this.streamIdleTimeoutMs,
      modelIoFullRetentionEnabled: this.modelIoFullRetentionEnabled,
    });
  }

  /** 逻辑请求入口：每次逻辑请求只投影一次，adapter 内的物理重试复用这份结果。 */
  private projectLogicalRequest(
    request: AiSdkModelTextRequest,
    resolved: ResolvedAiSdkModel,
  ): AiSdkModelTextRequest {
    return projectRequestHistory(toWellFormedModelRequest(request, this.logger), resolved);
  }
}

function requireMaxOutputTokens(options: ModelOptions): number {
  if (options.maxOutputTokens === undefined) {
    throw new ModelProtocolError(
      ModelErrorCode.InvalidModelRequest,
      "maxOutputTokens requires an explicit request value",
    );
  }
  return options.maxOutputTokens;
}

function hasRequestAuth(
  requestAuth: ModelRequestAuth | undefined,
): requestAuth is ModelRequestAuth {
  if (requestAuth?.apiKey?.trim()) return true;
  return Object.values(requestAuth?.headers ?? {}).some((value) => value.trim().length > 0);
}

function assertSameBoundModel(
  bound: ResolvedAiSdkModel,
  refreshed: AiSdkResolvedModel,
): AiSdkResolvedModel {
  if (bound.providerId !== refreshed.providerId || bound.modelId !== refreshed.modelId) {
    throw new Error("Runtime header refresh changed the bound model identity.");
  }
  return refreshed;
}

function projectRequestHistory(
  request: AiSdkModelTextRequest,
  resolved: ResolvedAiSdkModel,
): AiSdkModelTextRequest {
  const targetModel = { providerId: resolved.providerId, modelId: resolved.modelId };
  if (resolved.providerKind === "openai") {
    const messages = normalizeOpenAiReasoningHistory(request.messages, targetModel);
    return messages === request.messages ? request : { ...request, messages };
  }
  if (resolved.providerKind === "google") {
    const messages = normalizeGoogleReplayHistory(request.messages, targetModel);
    return messages === request.messages ? request : { ...request, messages };
  }
  if (resolved.providerKind !== "anthropic") return request;

  // 结构归一化过去位于每次物理请求都会经过的 serializer，签名修复重试
  // 因而会再次删除上一轮刚补出的 assistant 占位并合并 user。逻辑请求入口只投影一次，
  // 后续 attempt 只能复用或从这份 request-local history 派生。
  const messages = normalizeReasoningHistory(request.messages, targetModel);
  return messages === request.messages ? request : { ...request, messages };
}

const LONE_SURROGATE_SANITIZED_EVENT = "model.request.lone_surrogate_sanitized";

interface WellFormedCounter {
  replacedStrings: number;
}

type WellFormedContainer = Record<string | number, unknown>;

interface WellFormedFrame {
  readonly source: WellFormedContainer;
  readonly keys: readonly string[] | undefined;
  readonly size: number;
  readonly keyInParent: string | number | undefined;
  next: number;
  copy: WellFormedContainer | undefined;
}

/**
 * 把出站请求里的孤立 UTF-16 代理项替换为 U+FFFD。
 * 只生成发送用的副本：没有变化的分支复用原对象，不写回 history；替换结果确定，不破坏缓存前缀。
 */
export function toWellFormedModelRequest(
  request: AiSdkModelTextRequest,
  logger?: Logger,
): AiSdkModelTextRequest {
  const counter: WellFormedCounter = { replacedStrings: 0 };
  const messages = toWellFormedValue(request.messages, counter);
  const tools = toWellFormedTools(request.tools, counter);
  const responseJsonSchema = toWellFormedValue(request.responseJsonSchema, counter);
  if (counter.replacedStrings === 0) return request;

  const querySource = request.metadata?.querySource;
  logger?.warn("Model request contained unpaired UTF-16 surrogates; replaced with U+FFFD", {
    event: LONE_SURROGATE_SANITIZED_EVENT,
    ...(typeof querySource === "string" ? { querySource } : {}),
    replacedStrings: counter.replacedStrings,
  });
  return {
    ...request,
    messages,
    ...(tools === undefined ? {} : { tools }),
    ...(responseJsonSchema === undefined ? {} : { responseJsonSchema }),
  };
}

function toWellFormedTools(
  tools: ModelToolContract[] | undefined,
  counter: WellFormedCounter,
): ModelToolContract[] | undefined {
  if (!tools) return tools;
  let copy: ModelToolContract[] | undefined;
  for (const [index, tool] of tools.entries()) {
    const next = toWellFormedTool(tool, counter);
    if (next !== tool) (copy ??= [...tools])[index] = next;
  }
  return copy ?? tools;
}

/** 只检查发给 provider 的字段，与 tool-transform.ts 一致；outputSchema 等字段原样保留。 */
function toWellFormedTool(tool: ModelToolContract, counter: WellFormedCounter): ModelToolContract {
  const name = toWellFormedValue(tool.name, counter);
  const description = toWellFormedValue(tool.description, counter);
  const inputSchema = toWellFormedValue(tool.inputSchema, counter);
  if (name === tool.name && description === tool.description && inputSchema === tool.inputSchema) {
    return tool;
  }
  return { ...tool, name, inputSchema, ...(description === undefined ? {} : { description }) };
}

/** 用显式栈做后序遍历 + 写时复制，避免深层嵌套栈溢出与循环引用死循环。 */
function toWellFormedValue<T>(root: T, counter: WellFormedCounter): T {
  if (typeof root === "string") return toWellFormedString(root, counter) as T;
  if (!isWellFormedContainer(root)) return root;
  const stack: WellFormedFrame[] = [createWellFormedFrame(root, undefined)];
  const onPath = new Set<WellFormedContainer>([root]);
  let result: WellFormedContainer = root;
  while (stack.length > 0) {
    const frame = stack[stack.length - 1]!;
    if (frame.next < frame.size) {
      const key = frame.keys ? frame.keys[frame.next]! : frame.next;
      frame.next += 1;
      const value = frame.source[key];
      if (typeof value === "string") {
        const next = toWellFormedString(value, counter);
        if (next !== value) ensureWellFormedCopy(frame)[key] = next;
      } else if (isWellFormedContainer(value) && !onPath.has(value)) {
        stack.push(createWellFormedFrame(value, key));
        onPath.add(value);
      }
      continue;
    }
    stack.pop();
    onPath.delete(frame.source);
    if (frame.copy === undefined) continue;
    const parent = stack.at(-1);
    if (parent) ensureWellFormedCopy(parent)[frame.keyInParent!] = frame.copy;
    else result = frame.copy;
  }
  return result as T;
}

function toWellFormedString(value: string, counter: WellFormedCounter): string {
  if (value.isWellFormed()) return value;
  counter.replacedStrings += 1;
  return value.toWellFormed();
}

function createWellFormedFrame(
  source: WellFormedContainer,
  keyInParent: string | number | undefined,
): WellFormedFrame {
  if (Array.isArray(source)) {
    return { source, keys: undefined, size: source.length, keyInParent, next: 0, copy: undefined };
  }
  const keys = Object.keys(source);
  return { source, keys, size: keys.length, keyInParent, next: 0, copy: undefined };
}

function ensureWellFormedCopy(frame: WellFormedFrame): WellFormedContainer {
  if (frame.copy === undefined) {
    frame.copy = Array.isArray(frame.source)
      ? (frame.source.slice() as unknown as WellFormedContainer)
      : { ...frame.source };
  }
  return frame.copy;
}

/** 只进入数组和普通对象；Uint8Array 等二进制和其他类实例原样保留，即使实例字段里有孤立代理项。 */
function isWellFormedContainer(value: unknown): value is WellFormedContainer {
  if (Array.isArray(value)) return true;
  if (value === null || typeof value !== "object") return false;
  const prototype: unknown = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}
