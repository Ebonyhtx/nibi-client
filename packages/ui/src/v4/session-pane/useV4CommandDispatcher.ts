import { useCallback, useMemo, type MutableRefObject } from "react";
import type { IServiceAccessor } from "@nibi/services";
import type { ModelSelection, NibiProvider, SessionCreateSource } from "@nibi/shared";
import type {
  CommandAck,
  CommandEnvelope,
  CommandType,
  ConversationSnapshot,
} from "@nibi/shared/nibi-protocol-v4";
import { isProviderNotReadyError } from "@/lib/chatPrepareError.js";
import { prepareComposerRecentReceipt } from "@/lib/composerRecent.js";
import type { ComposerScope } from "@/v4/composer/composerDraftStore.js";
import { createRemoteWorkspaceDisconnectedError } from "@/lib/remoteWorkspaceServiceError.js";
import { logger } from "@/logger.js";
import {
  readDirectoryTaskProjectId,
  type useOptionalProjectDirectory,
} from "@/project-sidebar/index.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { recordV4CommandAck } from "@/v4/commandAckObservability.js";
import { createCommandEnvelope } from "@/v4/commandFactory.js";
import type { ComposerSubmissionConfig } from "@/v4/composer/composerSubmissionConfig.js";
import { readPendingTaskDraft } from "@/v4/composer/composerDraftStore.js";
import { createConfigCommandBarrier } from "@/v4/configCommandBarrier.js";
import { requiresAcceptedInputProjection } from "@/v4/conversationProjectionStore.js";
import { pendingCommandRegistry } from "@/v4/pendingCommandRegistry.js";
import type { SessionLease } from "@/v4/sessionDataLayer.js";
import { shouldResyncForStaleAuthority } from "@/v4/staleAuthorityRecovery.js";
import { getLocalTtftObserver } from "@/v4/telemetry/localTtftObserver.js";
import {
  resolveSendAckSettlement,
  type ConversationPromptTelemetrySeed,
} from "@/v4/telemetry/conversationTelemetrySupervisor.js";
import type { useScopedConversationTelemetrySupervisor } from "@/v4/telemetry/ConversationTelemetryAttachment.js";
import { submissionConfigFromCommand, useStableObject } from "./helpers.js";
import type { DispatchCommandFn, DispatchConfigCasFn } from "./types.js";

export interface UseV4CommandDispatcherOptions {
  workspacePath: string;
  workspaceIdentity?: string;
  workspaceKey: string;
  sessionId: string | null;
  rootSessionId?: string;
  selectionSideChat: boolean;
  provider?: NibiProvider;
  remoteAvailable: boolean;
  lease: SessionLease | null;
  snapshotRef: MutableRefObject<ConversationSnapshot | null>;
  prewarmSessionIdRef: MutableRefObject<string | null>;
  newTaskComposerScope: ComposerScope;
  projectDirectoryRef: MutableRefObject<ReturnType<typeof useOptionalProjectDirectory>>;
  baseWorkspaceServices: IServiceAccessor;
  conversationTelemetry: ReturnType<typeof useScopedConversationTelemetrySupervisor>;
  sendCommand: (
    envelope: CommandEnvelope,
    options?: { projectId?: string | null },
  ) => Promise<CommandAck>;
  captureAcceptedModelSelection: (selection: ModelSelection) => () => void;
}

export function useV4CommandDispatcher(options: UseV4CommandDispatcherOptions): {
  configCommandBarrier: ReturnType<typeof createConfigCommandBarrier>;
  dispatchCommand: DispatchCommandFn;
  dispatchConfigCas: DispatchConfigCasFn;
} {
  const {
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    sessionId,
    rootSessionId,
    selectionSideChat,
    provider,
    remoteAvailable,
    lease,
    snapshotRef,
    prewarmSessionIdRef,
    newTaskComposerScope,
    projectDirectoryRef,
    baseWorkspaceServices,
    conversationTelemetry,
    sendCommand,
    captureAcceptedModelSelection,
  } = options;

  const configCommandBarrier = useMemo(() => createConfigCommandBarrier(), []);

  const dispatchCommand = useCallback<DispatchCommandFn>(
    async (
      type: CommandType,
      payload: Record<string, unknown>,
      targetSessionId: string | null,
      baseRevision?: number,
      baseLogEpoch?: string,
      telemetrySeed?: ConversationPromptTelemetrySeed,
      onEnvelopeCreated?: (envelope: CommandEnvelope) => void,
      creationProjectId?: string | null,
      sessionCreateSource?: SessionCreateSource,
      recentSubmissionOverride?: ComposerSubmissionConfig | null,
      creationTaskGroupId?: string | null,
      submittedDraftText?: string,
    ): Promise<CommandAck> => {
      // 离线点击/快捷键不得进入 accepted 命令恢复账本，更不能在重连后自动发送。
      if (!remoteAvailable) throw createRemoteWorkspaceDisconnectedError();
      const submission = submissionConfigFromCommand(type, payload);
      const recentSubmission = recentSubmissionOverride ?? submission;
      // 发送时固定组织归属；同 cwd 可属于多个项目，切页和迟到 ACK 不得改写目标。
      let recentScope =
        creationProjectId === undefined
          ? newTaskComposerScope
          : { ...newTaskComposerScope, projectId: creationProjectId };
      // 在异步查询归属前冻结选择与发起顺序，避免慢查询把早发命令排成最新。
      // 权限模式只在新任务页首发、且用户显式切换过时才记成默认；会话内跟进与继承来的默认
      // 都不改变下一次新建任务的模式。
      const recentReceipt = recentSubmission
        ? prepareComposerRecentReceipt(
            recentScope,
            recentSubmission,
            sessionId === null && recentSubmission.modeExplicit === true,
          )
        : undefined;
      if (recentSubmission && sessionId && targetSessionId) {
        // 辅助 child 不进主任务索引；Recent 查所属主会话，输入仍发给 child。
        // 普通会话和 fork 即使带 rootSessionId 也必须保留自身项目归属。
        const ownerTaskId =
          selectionSideChat && targetSessionId === sessionId && rootSessionId
            ? rootSessionId
            : targetSessionId;
        // 窗口目录已接收的权威组织态里就有归属，发送前不必再等远端往返。
        // 只有目录缺行（刚创建/移动，或目录尚未加载）时才向所属 Host 查询。
        const knownProjectId = readDirectoryTaskProjectId(projectDirectoryRef.current?.factTree, {
          taskId: ownerTaskId,
          hostId: recentScope.hostId,
          workspacePath,
          ...(workspaceIdentity ? { workspaceIdentity } : {}),
        });
        if (knownProjectId !== undefined) {
          recentScope = { ...recentScope, projectId: knownProjectId };
        } else {
          const projectService = baseWorkspaceServices.projectService;
          if (!projectService) throw new Error("project.service-unavailable");
          const directories = await projectService.resolveSessionDirectories(
            {
              workspacePath,
              workspaceIdentity,
              taskId: ownerTaskId,
            },
            recentScope.hostId,
          );
          recentScope = { ...recentScope, projectId: directories.projectId };
        }
      }
      if (recentReceipt) recentReceipt.scope = recentScope;
      const pendingDraft =
        sessionId === null && recentScope.projectId === null
          ? readPendingTaskDraft(recentScope)
          : null;
      const acceptSelection =
        submission && (sessionId === null || targetSessionId === sessionId)
          ? captureAcceptedModelSelection(submission.modelSelection)
          : undefined;
      const envelope = createCommandEnvelope({
        type,
        sessionId: targetSessionId,
        payload: payload as never,
        ...(baseRevision !== undefined ? { baseRevision } : {}),
        ...(baseLogEpoch ? { baseLogEpoch } : {}),
      });
      onEnvelopeCreated?.(envelope);
      const projectId =
        type === "createSession"
          ? creationProjectId !== undefined
            ? creationProjectId
            : useNibiSessionStore.getState().getWorkspaceState(workspacePath, workspaceIdentity)
                .draftProjectId
          : undefined;
      // 必须早于第一次上行：transport error/renderer refresh 后仍有可查询线索。
      pendingCommandRegistry.record(
        envelope,
        type === "createSession"
          ? {
              workspace: {
                workspacePath,
                ...(workspaceIdentity ? { workspaceIdentity } : {}),
              },
              ...(projectId !== undefined ? { projectId } : {}),
              ...(recentReceipt
                ? {
                    composer: {
                      ...recentReceipt,
                      submittedText: submittedDraftText,
                      ...(pendingDraft?.workspacePath === workspacePath
                        ? { draftId: pendingDraft.draftId }
                        : {}),
                    },
                  }
                : {}),
              taskGroupId:
                creationTaskGroupId !== undefined
                  ? creationTaskGroupId
                  : useNibiSessionStore
                      .getState()
                      .getWorkspaceState(workspacePath, workspaceIdentity).draftTaskGroupId,
              sessionCreateSource:
                sessionCreateSource ??
                useNibiSessionStore.getState().getWorkspaceState(workspacePath, workspaceIdentity)
                  .draftCreateSource,
            }
          : recentReceipt
            ? {
                workspace: { workspacePath, ...(workspaceIdentity ? { workspaceIdentity } : {}) },
                ...(sessionId === null
                  ? {
                      projectId: recentScope.projectId,
                      taskGroupId:
                        creationTaskGroupId ??
                        useNibiSessionStore
                          .getState()
                          .getWorkspaceState(workspacePath, workspaceIdentity).draftTaskGroupId,
                      sessionCreateSource:
                        sessionCreateSource ??
                        useNibiSessionStore
                          .getState()
                          .getWorkspaceState(workspacePath, workspaceIdentity).draftCreateSource,
                    }
                  : {}),
                composer: {
                  ...recentReceipt,
                  submittedText: submittedDraftText,
                  ...(pendingDraft?.workspacePath === workspacePath
                    ? { draftId: pendingDraft.draftId }
                    : {}),
                },
              }
            : undefined,
      );
      if (lease?.store && type !== "createSession") {
        lease.store.markCommandPending({
          commandId: envelope.commandId,
          type: envelope.type,
          issuedAt: envelope.issuedAt,
        });
      }
      let ack: CommandAck;
      try {
        if (telemetrySeed?.localTtft && !workspaceIdentity?.trim()) {
          envelope.ttft = getLocalTtftObserver()?.dispatch(
            telemetrySeed.localTtft,
            workspacePath,
            envelope.commandId,
            targetSessionId,
          );
        }
        ack =
          projectId !== undefined
            ? await sendCommand(envelope, { projectId })
            : await sendCommand(envelope);
        if (telemetrySeed?.localTtft && ack.reasonCode === "guard.heldQueueConfirmationStale") {
          getLocalTtftObserver()?.confirmationRetry(telemetrySeed.localTtft);
        } else if (telemetrySeed?.localTtft) {
          getLocalTtftObserver()?.ack(telemetrySeed.localTtft, ack.status, ack.ttftExcluded);
        }
      } catch (error) {
        if (telemetrySeed?.localTtft) {
          getLocalTtftObserver()?.exclude(telemetrySeed.localTtft, "failed");
        }
        if (lease?.store) {
          lease.store.settleCommand(envelope.commandId);
        }
        if (isProviderNotReadyError(error)) {
          // provider_not_ready 在 Host getClient 前确定性拒绝，CLI 不可能已经
          // admission。若继续保留 renderer 恢复账本，重连 query 必然得到 unknown；即使
          // unknown 现已静默清账，也不应为确定性拒绝留下无效的恢复记录。
          pendingCommandRegistry.rejectCommand(envelope.sessionId, envelope.commandId);
        }
        recordV4CommandAck({
          type,
          status: "transport-error",
          reasonCode: String(error),
          at: Date.now(),
        });
        // 发送漏斗落定：telemetrySeed 只有真实用户发送才携带，两步式 createSession
        // 与后台任务无 seed，天然不会伪造 send_result。
        if (telemetrySeed) {
          conversationTelemetry?.settleSendResult({
            seed: telemetrySeed,
            sessionId: targetSessionId,
            commandId: envelope.commandId,
            status: "fail",
            reasonCode: isProviderNotReadyError(error) ? "provider_not_ready" : "transport_error",
          });
        }
        throw error;
      }
      pendingCommandRegistry.applyAck(envelope, ack);
      if (ack.status === "accepted") {
        acceptSelection?.();
      }
      if (
        lease?.store &&
        requiresAcceptedInputProjection(type) &&
        (ack.status === "accepted" || ack.status === "duplicate")
      ) {
        // Bug 根因：editUserQuery 会先发布 branch cut；若 replacement user row 的 topic
        // 投影静默，UI 只剩截断结果。ACK 后必须和 sendText 一样等待权威输入投影；
        // watchdog 只重订阅，不伪造消息、不恢复旧分支，也不重放命令。
        lease.store.expectAcceptedInputProjection(envelope.commandId);
      }
      if (ack.status === "accepted" && telemetrySeed) {
        const acceptedSessionId =
          ack.result?.type === "createSelectionSideSession"
            ? ack.result.sessionId
            : (targetSessionId ??
              (ack.result?.type === "createSession" ? ack.result.sessionId : null));
        if (acceptedSessionId) {
          conversationTelemetry?.acceptPromptSeed({
            ...telemetrySeed,
            sessionId: acceptedSessionId,
            sourceCommandId: envelope.commandId,
            memoryEnabled: ack.memoryEnabled,
          });
        }
      }
      if (telemetrySeed) {
        // 队列二次确认的 ACK 返回 null（非终态），落定会让 first-wins 吃掉真实结果。
        const outcome = resolveSendAckSettlement(ack);
        if (outcome) {
          const settledSessionId =
            ack.result?.type === "createSelectionSideSession"
              ? ack.result.sessionId
              : (targetSessionId ??
                (ack.result?.type === "createSession" ? ack.result.sessionId : null));
          if (outcome.kind === "awaitRender") {
            // ACK 只代表 Host 收下了命令，用户气泡此刻还没画出来；
            // 等投影回流出 userInput row（或 30s 超时）再落定端到端耗时。
            conversationTelemetry?.awaitSendRender({
              seed: telemetrySeed,
              sessionId: settledSessionId,
              commandId: envelope.commandId,
              ackStatus: outcome.ackStatus,
            });
          } else {
            conversationTelemetry?.settleSendResult({
              seed: telemetrySeed,
              sessionId: settledSessionId,
              commandId: envelope.commandId,
              status: outcome.status,
              ackStatus: outcome.ackStatus,
              reasonCode: outcome.reasonCode,
            });
          }
        }
      }
      // 生产构建 renderer 日志关闭，ack 摘要写入有界调试缓冲供 e2e/现场 probe。
      recordV4CommandAck({
        type,
        status: ack.status,
        ...(ack.reasonCode ? { reasonCode: ack.reasonCode } : {}),
        revisionAtDecision: ack.revisionAtDecision,
        at: Date.now(),
      });
      if (shouldResyncForStaleAuthority(ack)) {
        // epoch/entity authority 已变化时只清 optimistic overlay 仍会继续拿旧
        // target 发命令；统一 same-sub recovery 后才能基于同代 rowId/entityId 再裁决。
        lease?.store?.recoverFromStaleAuthority();
      }
      // rejected/stale/failed 时若不 settle，optimistic overlay 会永久残留。
      if (
        lease?.store &&
        type !== "createSession" &&
        ack.status !== "accepted" &&
        ack.status !== "duplicate"
      ) {
        lease.store.settleCommand(envelope.commandId);
      }
      return ack;
    },
    [
      captureAcceptedModelSelection,
      newTaskComposerScope,
      baseWorkspaceServices.projectService,
      conversationTelemetry,
      lease,
      projectDirectoryRef,
      provider,
      sendCommand,
      remoteAvailable,
      rootSessionId,
      selectionSideChat,
      sessionId,
      workspaceIdentity,
      workspaceKey,
      workspacePath,
    ],
  );

  // 配置面 CAS 命令的 stale 重试。模型→思考深度→模式连续操作时，前一条命令的
  // revision bump 可能尚未回流到本地投影，直接用本地 revision 会被 CAS 判 stale。
  // stale ack 带 revisionAtDecision（CLI 当前 revision），用它重试即可收敛（有界 3 次）。
  // m5：目标 = effective session（已绑定会话或草稿预热会话）；投影必须与目标
  // 同源（snapshot.sessionId 校验），防止预热切换瞬间用错 revision。
  const dispatchConfigCas = useCallback<DispatchConfigCasFn>(
    async (
      type: CommandType,
      payload: Record<string, unknown>,
      casOptions?: { initialBaseRevision?: number; targetSessionId?: string },
    ): Promise<CommandAck | null> => {
      const targetSessionId =
        casOptions?.targetSessionId ?? sessionId ?? prewarmSessionIdRef.current;
      const current = snapshotRef.current;
      if (!targetSessionId) {
        recordV4CommandAck({
          type: `ui:${type}`,
          status: "skipped",
          reasonCode: "no-session",
          at: Date.now(),
        });
        return null;
      }
      // draft 预热会话已经创建、snapshot 尚未投影时，旧逻辑直接跳过
      // 配置 CAS；首发随后沿用 runtime 的 build 缺省。CAS 本身支持 stale revision
      // 回包重试，因此无 snapshot 时从 0 起步也能确定收敛，不能把“未投影”当成功。
      let baseRevision =
        casOptions?.initialBaseRevision ??
        (current?.sessionId === targetSessionId ? current.revision : 0);
      let lastAck: CommandAck | null = null;
      try {
        for (let attempt = 0; attempt < 3; attempt++) {
          const ack = await dispatchCommand(type, payload, targetSessionId, baseRevision);
          lastAck = ack;
          if (ack.status === "stale") {
            baseRevision = ack.revisionAtDecision;
            continue;
          }
          if (ack.status !== "accepted" && ack.status !== "noop") {
            logger.warn(`[v4-pane] ${type} 被拒绝: ${ack.status} ${ack.reasonCode ?? ""}`);
          }
          return ack;
        }
        logger.warn(`[v4-pane] ${type} 连续 stale，放弃重试`);
        return lastAck;
      } catch (error) {
        if (isProviderNotReadyError(error)) {
          // provider readiness 竞态被配置 CAS 吞成 null 后，首发会改写成
          // missing-ack，草稿页无法恢复成模型配置引导。确定性启动门禁必须原样上抛。
          throw error;
        }
        // 生产 renderer 日志关闭，异常也进 ack 调试缓冲，避免静默丢失。
        recordV4CommandAck({
          type: `ui:${type}`,
          status: "dispatch-error",
          reasonCode: String(error),
          at: Date.now(),
        });
        logger.warn(`[v4-pane] ${type} 失败: ${String(error)}`);
        return null;
      }
    },
    [dispatchCommand, prewarmSessionIdRef, sessionId, snapshotRef],
  );

  return useStableObject({
    configCommandBarrier,
    dispatchCommand,
    dispatchConfigCas,
  });
}
