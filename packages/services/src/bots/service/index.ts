import { createBotsAdminAndGroupOps } from "./adminAndGroupOps.js";
import { createAttachmentsAndRemoteOps } from "./attachmentsAndRemote.js";
import { createAuthorizedContextAndStatusOps } from "./authorizedContextAndStatus.js";
import { createConfigAndDraftOps } from "./configAndDraftOptions.js";
import { createConfigCommandHandlersOps } from "./configCommandHandlers.js";
import { createContextPersistenceOps, type ContextPersistenceOps } from "./contextPersistence.js";
import { createElicitationActionsOps } from "./elicitationActions.js";
import { createElicitationFormattersOps } from "./elicitationFormatters.js";
import { createGroupSubmissionFlowOps } from "./groupSubmissionFlow.js";
import {
  formatAttachmentSize,
  isSessionExpiredError,
  sanitizeAttachmentFilename,
} from "./helpers.js";
import { createBotsInboundAndShutdownOps } from "./inboundAndShutdown.js";
import { createMessageHandlerOps } from "./messageHandler.js";
import { createModelCommandHandlersOps } from "./modelCommandHandlers.js";
import { createOutboundDeliveryOps } from "./outboundDelivery.js";
import { createProviderCallbacksOps } from "./providerCallbacks.js";
import {
  attachQueueCardSync,
  createChannelRuntimes,
  createInitialBotsRuntimeState,
} from "./runtimeBootstrap.js";
import { createSelectionStateOps } from "./selectionState.js";
import { createSessionCommandHandlersOps } from "./sessionCommandHandlers.js";
import { createStatusAndHelpFormattingOps } from "./statusAndHelpFormatting.js";
import { createSyncAndActivationOps } from "./syncAndActivation.js";
import { createTaskQueriesAndAutomationOps } from "./taskQueriesAndAutomation.js";
import { createTaskStreamWatcherOps } from "./taskStreamWatcher.js";
import { createTopicControlFlowOps } from "./topicControlFlow.js";
import type {
  BotsRuntimeState,
  BotsServiceDeps,
  BotsServiceInstance,
  BotsServiceRuntimeHelpers,
} from "./types.js";
import { createWorkspaceAndTaskLookupOps } from "./workspaceAndTaskLookup.js";

export const botsServiceHelpers = {
  formatAttachmentSize,
  isSessionExpiredError,
  sanitizeAttachmentFilename,
};

export type { BotsServiceDeps, BotsServiceInstance, BotsServiceRuntimeHelpers };

export function createBotsServiceInstance(
  deps: BotsServiceDeps,
  runtimeHelpers: BotsServiceRuntimeHelpers,
): BotsServiceInstance {
  let contextPersistenceRef!: ContextPersistenceOps;
  const state: BotsRuntimeState = createInitialBotsRuntimeState(deps, (bot, deliveryError) =>
    contextPersistenceRef.onDeliveryResult(bot, deliveryError),
  );

  const selectionState = createSelectionStateOps(state);
  const outbound = createOutboundDeliveryOps(state, {
    getActorContextKey: selectionState.getActorContextKey,
    onDeliveryResult: (bot, deliveryError) =>
      contextPersistenceRef.onDeliveryResult(bot, deliveryError),
    readMessageLocale: () => attachmentsRemote.readMessageLocale(),
  });
  const attachmentsRemote = createAttachmentsAndRemoteOps(state, {
    administratorReply: (actor, bot, reason, reply) =>
      contextPersistenceRef.administratorReply(actor, bot, reason, reply),
  });

  const workspaceLookup = createWorkspaceAndTaskLookupOps(state, {
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    writeBotConfig: (next) => contextPersistenceRef.writeBotConfig(next),
    getActorContextKey: selectionState.getActorContextKey,
    resolvePendingSelectionOption: selectionState.resolvePendingSelectionOption,
    listActiveTaskConfigOptions: (ctx, taskId) =>
      configDraft.listActiveTaskConfigOptions(ctx, taskId),
    broadcastTaskListChange: outbound.broadcastTaskListChange,
  });

  const configDraft = createConfigAndDraftOps(state, {
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    resolveModelSelectionServiceForContext:
      attachmentsRemote.resolveModelSelectionServiceForContext,
    isRemoteWorkspaceConnected: attachmentsRemote.isRemoteWorkspaceConnected,
    writeContext: (ctx, updateAuth, expectedTaskId) =>
      contextPersistenceRef.writeContext(ctx, updateAuth, expectedTaskId),
    readContextActiveTaskMeta: workspaceLookup.readContextActiveTaskMeta,
    resolveProviderModeIdFromConfigOptions: runtimeHelpers.resolveProviderModeIdFromConfigOptions,
  });

  const contextPersistence = createContextPersistenceOps(state, {
    normalizeWorkspaceRef: workspaceLookup.normalizeWorkspaceRef,
    upgradeLegacyContext: workspaceLookup.upgradeLegacyContext,
    listWorkspaceRefs: workspaceLookup.listWorkspaceRefs,
    bindProject: workspaceLookup.bindProject,
    buildActiveTaskDraftOptions: configDraft.buildActiveTaskDraftOptions,
    buildInitializedDraftOptions: configDraft.buildInitializedDraftOptions,
    reconcilePrivateSynchronization: (botId) =>
      syncActivation.reconcilePrivateSynchronization(botId),
    stopGroupSynchronization: (ctx) => syncActivation.stopGroupSynchronization(ctx),
    cancelTopicInputs: (actor) => topicControl.cancelTopicInputs(actor),
  });
  contextPersistenceRef = contextPersistence;

  attachQueueCardSync(state, {
    readQueueCardScope: contextPersistence.readQueueCardScope,
    serializeStateWrite: contextPersistence.serializeStateWrite,
    readMessageLocale: attachmentsRemote.readMessageLocale,
  });

  const statusHelp = createStatusAndHelpFormattingOps(state, {
    listWorkspaceRefs: workspaceLookup.listWorkspaceRefs,
    isRemoteWorkspaceConnected: attachmentsRemote.isRemoteWorkspaceConnected,
    formatStatusModelLabel: configDraft.formatStatusModelLabel,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    listActiveTaskConfigOptions: configDraft.listActiveTaskConfigOptions,
    ensureDraftOptions: configDraft.ensureDraftOptions,
    readModelSelectionView: configDraft.readModelSelectionView,
    readConfigSelectCurrentValue: configDraft.readConfigSelectCurrentValue,
  });

  const authorizedStatus = createAuthorizedContextAndStatusOps(state, {
    markCurrentSelection: configDraft.markCurrentSelection,
    getActorContextKey: selectionState.getActorContextKey,
    clearPendingSelection: selectionState.clearPendingSelection,
    readMessageLocale: attachmentsRemote.readMessageLocale,
    submitPendingElicitation: (auth, actor, pending, action, content) =>
      elicitationActions.submitPendingElicitation(auth, actor, pending, action, content),
    reconnectRemoteWorkspaceForBot: attachmentsRemote.reconnectRemoteWorkspaceForBot,
    administratorReply: contextPersistence.administratorReply,
    buildInitializedDraftOptions: configDraft.buildInitializedDraftOptions,
    writeContext: contextPersistence.writeContext,
    reconcilePrivateSynchronization: (botId) =>
      syncActivation.reconcilePrivateSynchronization(botId),
    isRemoteWorkspaceConnected: attachmentsRemote.isRemoteWorkspaceConnected,
    readContext: contextPersistence.readContext,
    normalizeBotWorkspaceConfig: workspaceLookup.normalizeBotWorkspaceConfig,
    blockDisconnectedRemoteWorkspace: attachmentsRemote.blockDisconnectedRemoteWorkspace,
    sendTyping: outbound.sendTyping,
    writeBotConfig: contextPersistence.writeBotConfig,
    createStatusReply: statusHelp.createStatusReply,
    buildHelpText: statusHelp.buildHelpText,
  });

  const syncActivation = createSyncAndActivationOps(state, {
    onDeliveryResult: contextPersistence.onDeliveryResult,
    setRuntimeStatus: contextPersistence.setRuntimeStatus,
    serializeStateWrite: contextPersistence.serializeStateWrite,
    readContext: contextPersistence.readContext,
    writeContext: contextPersistence.writeContext,
    administratorReply: contextPersistence.administratorReply,
    readMessageLocale: attachmentsRemote.readMessageLocale,
    isRemoteWorkspaceConnected: attachmentsRemote.isRemoteWorkspaceConnected,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    watchTaskStream: (bot, actor, ctx, user) =>
      taskStreamWatcher.watchTaskStream(bot, actor, ctx, user),
    buildActiveTaskDraftOptions: configDraft.buildActiveTaskDraftOptions,
    cancelGroupTopicInputs: (actor) => topicControl.cancelGroupTopicInputs(actor),
    clearPrivatePendingSelectionsForBot: selectionState.clearPrivatePendingSelectionsForBot,
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    buildHelpText: statusHelp.buildHelpText,
  });

  const elicitationFormatters = createElicitationFormattersOps(state, {
    getActorContextKey: selectionState.getActorContextKey,
    broadcastTaskListChange: outbound.broadcastTaskListChange,
    createSelectionReply: authorizedStatus.createSelectionReply,
  });

  const elicitationActions = createElicitationActionsOps(state, {
    formatters: elicitationFormatters,
    writeContext: contextPersistence.writeContext,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    broadcastTaskListChange: outbound.broadcastTaskListChange,
    startTyping: outbound.startTyping,
    stopTyping: outbound.stopTyping,
    resolvePendingSelectionOption: selectionState.resolvePendingSelectionOption,
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    readMessageLocale: attachmentsRemote.readMessageLocale,
    getActorContextKey: selectionState.getActorContextKey,
    shouldUseTransientInteractionCard: outbound.shouldUseTransientInteractionCard,
    upsertTransientInteractionCard: outbound.upsertTransientInteractionCard,
    sendOutbound: outbound.sendOutbound,
  });

  const taskStreamWatcher = createTaskStreamWatcherOps(state, {
    taskStreamKey: syncActivation.taskStreamKey,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    readMessageLocale: attachmentsRemote.readMessageLocale,
    onDeliveryResult: contextPersistence.onDeliveryResult,
    setRuntimeStatus: contextPersistence.setRuntimeStatus,
    sendOutbound: outbound.sendOutbound,
    writeContext: contextPersistence.writeContext,
    broadcastTaskStreamEvent: outbound.broadcastTaskStreamEvent,
    broadcastTaskListChange: outbound.broadcastTaskListChange,
    updateLiveStatusProgress: outbound.updateLiveStatusProgress,
    updateGroupInputReaction: (bot, ctx, messageId, inputState) =>
      groupSubmission.updateGroupInputReaction(bot, ctx, messageId, inputState),
    startTyping: outbound.startTyping,
    stopTyping: outbound.stopTyping,
    createSelectionReply: authorizedStatus.createSelectionReply,
    shouldUseTransientInteractionCard: outbound.shouldUseTransientInteractionCard,
    upsertTransientInteractionCard: outbound.upsertTransientInteractionCard,
    finalizeTransientInteractionCard: outbound.finalizeTransientInteractionCard,
    administratorReply: contextPersistence.administratorReply,
    handleElicitationRequest: elicitationActions.handleElicitationRequest,
    clearPendingElicitationForRequest: elicitationActions.clearPendingElicitationForRequest,
    clearPendingElicitationSelection: elicitationFormatters.clearPendingElicitationSelection,
    createCompletedElicitationOutbound: elicitationFormatters.createCompletedElicitationOutbound,
    readTerminalTaskMeta: workspaceLookup.readTerminalTaskMeta,
    createAssistantReplyBlocks: elicitationFormatters.createAssistantReplyBlocks,
    getActorContextKey: selectionState.getActorContextKey,
  });

  const groupSubmission = createGroupSubmissionFlowOps(state, {
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    writeContext: contextPersistence.writeContext,
    watchTaskStream: taskStreamWatcher.watchTaskStream,
    serializeStateWrite: contextPersistence.serializeStateWrite,
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    administratorReply: contextPersistence.administratorReply,
    taskStreamKey: syncActivation.taskStreamKey,
    startTyping: outbound.startTyping,
    stopTyping: outbound.stopTyping,
    readMessageLocale: attachmentsRemote.readMessageLocale,
    broadcastTaskListChange: outbound.broadcastTaskListChange,
    sendOutbound: outbound.sendOutbound,
  });

  const topicControl = createTopicControlFlowOps(state, {
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    serializeStateWrite: contextPersistence.serializeStateWrite,
    updateGroupInputReaction: groupSubmission.updateGroupInputReaction,
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    prepareBotMessageContent: attachmentsRemote.prepareBotMessageContent,
    administratorErrorReply: contextPersistence.administratorErrorReply,
    handleMessage: (message, topicBatch, isCurrent) =>
      messageHandler.handleMessage(message, topicBatch, isCurrent),
  });

  const providerCallbacks = createProviderCallbacksOps(state, {
    readMessageLocale: attachmentsRemote.readMessageLocale,
    writeContext: contextPersistence.writeContext,
    cancelGroupTopicInputs: topicControl.cancelGroupTopicInputs,
    markInboundDelivery: outbound.markInboundDelivery,
    releaseInboundDelivery: outbound.releaseInboundDelivery,
    handleReconnect: authorizedStatus.handleReconnect,
    sendOutbound: outbound.sendOutbound,
    administratorErrorReply: contextPersistence.administratorErrorReply,
    stopInboundTyping: outbound.stopInboundTyping,
    getActorContextKey: selectionState.getActorContextKey,
    upsertTransientInteractionCard: outbound.upsertTransientInteractionCard,
    finalizeTransientInteractionCard: outbound.finalizeTransientInteractionCard,
  });

  const runtimes = createChannelRuntimes(state, {
    contextPersistence,
    processProviderCallback: providerCallbacks.processProviderCallback,
  });

  const taskQueries = createTaskQueriesAndAutomationOps(state, {
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    createStatusReply: statusHelp.createStatusReply,
    listContextTaskSelectionEntries: workspaceLookup.listContextTaskSelectionEntries,
    getActorContextKey: selectionState.getActorContextKey,
    createSelectionReply: authorizedStatus.createSelectionReply,
    resolvePendingTaskSelectionEntry: workspaceLookup.resolvePendingTaskSelectionEntry,
    isRemoteWorkspaceConnected: attachmentsRemote.isRemoteWorkspaceConnected,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    clearPendingElicitationSelection: elicitationFormatters.clearPendingElicitationSelection,
    writeContext: contextPersistence.writeContext,
    stopTyping: outbound.stopTyping,
    reconcilePrivateSynchronization: syncActivation.reconcilePrivateSynchronization,
    watchTaskStream: taskStreamWatcher.watchTaskStream,
  });

  const messageHandler = createMessageHandlerOps(state, {
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    prepareGroupTopicHistory: groupSubmission.prepareGroupTopicHistory,
    administratorReply: contextPersistence.administratorReply,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    writeDraftContext: syncActivation.writeDraftContext,
    handlePendingElicitationText: elicitationActions.handlePendingElicitationText,
    getContextTaskBlockReason: taskQueries.getContextTaskBlockReason,
    prepareBotMessageContent: attachmentsRemote.prepareBotMessageContent,
    buildInitializedDraftOptions: configDraft.buildInitializedDraftOptions,
    readModelSelectionView: configDraft.readModelSelectionView,
    applyDraftConfigOptions: configDraft.applyDraftConfigOptions,
    writeContext: contextPersistence.writeContext,
    broadcastTaskListChange: outbound.broadcastTaskListChange,
    sendOutbound: outbound.sendOutbound,
    submitGroupMessage: groupSubmission.submitGroupMessage,
    watchTaskStream: taskStreamWatcher.watchTaskStream,
    sendPromptInBackground: groupSubmission.sendPromptInBackground,
    deriveSessionTitle: runtimeHelpers.deriveSessionTitle,
  });

  const modelHandlers = createModelCommandHandlersOps({
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    getContextTaskBlockReason: taskQueries.getContextTaskBlockReason,
    resolveDraftOptionsForDisplay: configDraft.resolveDraftOptionsForDisplay,
    listModelProviderOptionsForActiveTask: configDraft.listModelProviderOptionsForActiveTask,
    readCurrentModelProviderId: configDraft.readCurrentModelProviderId,
    formatStatusModelLabel: configDraft.formatStatusModelLabel,
    createSelectionReply: authorizedStatus.createSelectionReply,
    requireActiveTask: workspaceLookup.requireActiveTask,
    readCurrentActiveTaskModel: configDraft.readCurrentActiveTaskModel,
    resolvePendingSelectionOption: selectionState.resolvePendingSelectionOption,
    readModelProviderSelectionModels: configDraft.readModelProviderSelectionModels,
    listModelOptionsForProviderFromActiveTask:
      configDraft.listModelOptionsForProviderFromActiveTask,
    ensureDraftOptions: configDraft.ensureDraftOptions,
    listAllModelOptionsForActiveTask: configDraft.listAllModelOptionsForActiveTask,
    readModelSelectionView: configDraft.readModelSelectionView,
    writeDraftOptions: configDraft.writeDraftOptions,
    createStatusReply: statusHelp.createStatusReply,
    resolveCustomModelRuntimeModelId: configDraft.resolveCustomModelRuntimeModelId,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    broadcastTaskConfigSync: workspaceLookup.broadcastTaskConfigSync,
    readContextActiveTaskMeta: workspaceLookup.readContextActiveTaskMeta,
  });

  const configHandlers = createConfigCommandHandlersOps(state, {
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    getContextTaskBlockReason: taskQueries.getContextTaskBlockReason,
    normalizeBotWorkspaceConfig: workspaceLookup.normalizeBotWorkspaceConfig,
    createCurrentWorkspaceRef: workspaceLookup.createCurrentWorkspaceRef,
    getActorContextKey: selectionState.getActorContextKey,
    createSelectionReply: authorizedStatus.createSelectionReply,
    resolvePendingWorkspaceSelectionEntry: workspaceLookup.resolvePendingWorkspaceSelectionEntry,
    bindProject: workspaceLookup.bindProject,
    writeDraftContext: syncActivation.writeDraftContext,
    buildInitializedDraftOptions: configDraft.buildInitializedDraftOptions,
    createStatusReply: statusHelp.createStatusReply,
    ensureDraftOptions: configDraft.ensureDraftOptions,
    listDraftConfigOptions: configDraft.listDraftConfigOptions,
    findSelectConfigOption: configDraft.findSelectConfigOption,
    readConfigSelectLabelForValue: configDraft.readConfigSelectLabelForValue,
    listConfigSelectOptions: configDraft.listConfigSelectOptions,
    getConfigCommandMissingMessageId: configDraft.getConfigCommandMissingMessageId,
    requireActiveTask: workspaceLookup.requireActiveTask,
    listProviderConfigOptionsForActiveTask: configDraft.listProviderConfigOptionsForActiveTask,
    readCurrentActiveTaskMode: configDraft.readCurrentActiveTaskMode,
    readConfigSelectCurrentValue: configDraft.readConfigSelectCurrentValue,
    readConfigSelectCurrentLabel: configDraft.readConfigSelectCurrentLabel,
    readModelSelectionView: configDraft.readModelSelectionView,
    resolvePendingSelectionOption: selectionState.resolvePendingSelectionOption,
    writeDraftOptions: configDraft.writeDraftOptions,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    broadcastTaskConfigSync: workspaceLookup.broadcastTaskConfigSync,
    readContextActiveTaskMeta: workspaceLookup.readContextActiveTaskMeta,
    formatReplyGranularityLabel: configDraft.formatReplyGranularityLabel,
    saveBot: (params) => adminGroupOps.saveBot(params),
  });

  const sessionHandlers = createSessionCommandHandlersOps(state, {
    configHandlers,
    modelHandlers,
    cancelGroupInput: groupSubmission.cancelGroupInput,
    handleGroupActivation: syncActivation.handleGroupActivation,
    handleGroupHistory: syncActivation.handleGroupHistory,
    handleSelectionCancel: authorizedStatus.handleSelectionCancel,
    handleBind: authorizedStatus.handleBind,
    handleHelp: authorizedStatus.handleHelp,
    handleStatus: authorizedStatus.handleStatus,
    handleReconnect: authorizedStatus.handleReconnect,
    handleTaskList: taskQueries.handleTaskList,
    handleMessage: messageHandler.handleMessage,
    withAuthorizedContext: authorizedStatus.withAuthorizedContext,
    getContextTaskBlockReason: taskQueries.getContextTaskBlockReason,
    writeDraftContext: syncActivation.writeDraftContext,
    buildActiveTaskDraftOptions: configDraft.buildActiveTaskDraftOptions,
    createStatusReply: statusHelp.createStatusReply,
    resolveTaskSelectionEntry: taskQueries.resolveTaskSelectionEntry,
    writeContext: contextPersistence.writeContext,
    stopGroupSynchronization: syncActivation.stopGroupSynchronization,
    restoreGroupSynchronization: syncActivation.restoreGroupSynchronization,
    getActorContextKey: selectionState.getActorContextKey,
    cancelTopicInputs: topicControl.cancelTopicInputs,
    serializeStateWrite: contextPersistence.serializeStateWrite,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    stopTopicRun: topicControl.stopTopicRun,
    stopTyping: outbound.stopTyping,
    broadcastTaskListChange: outbound.broadcastTaskListChange,
    startTyping: outbound.startTyping,
    handlePendingElicitationValue: elicitationActions.handlePendingElicitationValue,
    submitPendingElicitation: elicitationActions.submitPendingElicitation,
    buildBotElicitationContent: elicitationFormatters.buildBotElicitationContent,
    readMessageLocale: attachmentsRemote.readMessageLocale,
  });

  const adminGroupOps = createBotsAdminAndGroupOps(state, {
    listWorkspaceRefs: workspaceLookup.listWorkspaceRefs,
    listUserConfigOptions: configDraft.listUserConfigOptions,
    writeBotConfig: contextPersistence.writeBotConfig,
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    getGroupDeliverySender: outbound.getGroupDeliverySender,
    sendOutbound: outbound.sendOutbound,
    handleInboundMessage: (message) => inboundShutdown.handleInboundMessage(message),
    handleGroupActivation: syncActivation.handleGroupActivation,
    serializeStateWrite: contextPersistence.serializeStateWrite,
    setRuntimeStatus: contextPersistence.setRuntimeStatus,
    reconcilePrivateSynchronization: syncActivation.reconcilePrivateSynchronization,
    watchAutomationRun: taskQueries.watchAutomationRun,
    telegramRuntime: runtimes.telegramRuntime,
    weixinRuntime: runtimes.weixinRuntime,
    feishuRuntime: runtimes.feishuRuntime,
  });

  const inboundShutdown = createBotsInboundAndShutdownOps(state, {
    resolveNibiTaskServiceForContext: attachmentsRemote.resolveNibiTaskServiceForContext,
    serializeStateWrite: contextPersistence.serializeStateWrite,
    capturePrivateContextToken: syncActivation.capturePrivateContextToken,
    handleStructuredElicitationResponse: elicitationActions.handleStructuredElicitationResponse,
    resolvePendingSelectionCommand: selectionState.resolvePendingSelectionCommand,
    clearPendingSelection: selectionState.clearPendingSelection,
    handleWeixinFirstActivation: syncActivation.handleWeixinFirstActivation,
    dispatchBotCommand: sessionHandlers.dispatchBotCommand,
    admitAutoReplyTurn: topicControl.admitAutoReplyTurn,
    receiveTopicMessage: topicControl.receiveTopicMessage,
    enqueueInboundProcessing: outbound.enqueueInboundProcessing,
    processProviderCallback: providerCallbacks.processProviderCallback,
    stopTyping: outbound.stopTyping,
    reconcilePrivateSynchronization: syncActivation.reconcilePrivateSynchronization,
    restoreGroupSynchronization: syncActivation.restoreGroupSynchronization,
    ensureBotStorageMigrated: contextPersistence.ensureBotStorageMigrated,
    telegramRuntime: runtimes.telegramRuntime,
    weixinRuntime: runtimes.weixinRuntime,
    feishuRuntime: runtimes.feishuRuntime,
  });

  const service: BotsServiceInstance = {
    ...adminGroupOps,
    handleInboundMessage: inboundShutdown.handleInboundMessage,
    handleProviderCallback: inboundShutdown.handleProviderCallback,
    handleProviderCallbackResponse: inboundShutdown.handleProviderCallbackResponse,
    getStorageIssues: inboundShutdown.getStorageIssues,
    recoverStorage: inboundShutdown.recoverStorage,
    disposeAll: inboundShutdown.disposeAll,
    disposeAllAndWait: inboundShutdown.disposeAllAndWait,
  };

  state.service = service;
  inboundShutdown.startBackgroundTasks();
  return service;
}
