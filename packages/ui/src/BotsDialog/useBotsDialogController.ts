import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import type {
  BotConfig,
  BotProvider,
  BotServiceStatus,
  BotState,
  BotWorkspaceRef,
  BotsConfigFile,
} from "@nibi/shared";
import { resolveBotProviderEntry } from "@/botsUi.js";
import { toast } from "@/components/ui/toast.js";
import { useConfirmDialog } from "@/hooks/useConfirmDialog.js";
import { usePlatform } from "@/hooks/usePlatform.js";
import { useServices } from "@/hooks/useServices.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { isImeComposingKeyEvent } from "@/lib/imeComposition.js";
import { logger } from "@/logger.js";
import { formatBotDisplayName } from "./shared.js";
import { useBotsBindAndActivation } from "./useBotsBindAndActivation.js";
import { useBotsMutationActions } from "./useBotsMutationActions.js";
import { useBotsQrRegistration } from "./useBotsQrRegistration.js";

function createEmptyConfig(): BotsConfigFile {
  return { version: 3, bots: [] };
}

export function useBotsDialogController({
  open,
  entryProvider,
}: {
  open: boolean;
  entryProvider?: BotProvider | null;
}) {
  const { intl } = useNibiIntl();
  const platform = usePlatform();
  const confirmDialog = useConfirmDialog();
  const { botsService } = useServices();
  const [config, setConfig] = useState<BotsConfigFile>(() => createEmptyConfig());
  const [workspaceRefs, setWorkspaceRefs] = useState<BotWorkspaceRef[]>([]);
  const [status, setStatus] = useState<BotServiceStatus | null>(null);
  const [botStates, setBotStates] = useState<BotState[]>([]);
  const [selectedBotId, setSelectedBotId] = useState<string | null>(null);
  const [creatingBot, setCreatingBot] = useState(false);
  const [configLoaded, setConfigLoaded] = useState(false);
  const [creatingProvider, setCreatingProvider] = useState<BotProvider | null>(null);
  const [credentialValue, setCredentialValue] = useState("");
  const [secretSaving, setSecretSaving] = useState(false);
  const [workspaceAccessSaving, setWorkspaceAccessSaving] = useState(false);
  const [botNameDraft, setBotNameDraft] = useState<{
    botId: string;
    value: string;
  } | null>(null);
  const [renamingBotId, setRenamingBotId] = useState<string | null>(null);
  const botNameCompositionActiveRef = useRef(false);
  const handledEntryProviderRef = useRef<BotProvider | null>(null);

  const selectedBot = config.bots.find((bot) => bot.id === selectedBotId) ?? null;
  const selectedBotState = botStates.find((state) => state.botId === selectedBotId) ?? null;
  const selectedBotName =
    selectedBot && botNameDraft?.botId === selectedBot.id
      ? botNameDraft.value
      : (selectedBot?.name ?? "");
  const fallbackBotName = intl.formatMessage({
    id: "bots.newBot.fallbackName",
  });
  const selectedBotDisplayName = formatBotDisplayName(selectedBotName, fallbackBotName);
  const selectedRuntime = selectedBot
    ? status?.botRuntime.find((item) => item.botId === selectedBot.id)
    : undefined;

  const refresh = useCallback(async () => {
    try {
      const [nextConfig, nextStatus, nextWorkspaces, nextBotStates] = await Promise.all([
        botsService.getConfig(),
        botsService.getStatus(),
        botsService.listWorkspaceRefs(),
        botsService.getBotStates(),
      ]);
      setConfig(nextConfig);
      setStatus(nextStatus);
      setWorkspaceRefs(nextWorkspaces);
      setBotStates(nextBotStates);
      setConfigLoaded(true);
      setSelectedBotId((current) =>
        creatingBot ? current : (current ?? nextConfig.bots[0]?.id ?? null),
      );
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      logger.error("[BotsDialog] 加载 Bots 配置失败", message);
      toast(intl.formatMessage({ id: "bots.loadFailed" }, { error: message }));
    }
  }, [botsService, creatingBot, intl]);

  const saveBot = useCallback(
    async (bot: BotConfig, secrets?: { credentialValue?: string }) => {
      const saved = await botsService.saveBot({
        bot,
        credentialValue: secrets?.credentialValue,
      });
      setConfig((previous) => ({
        ...previous,
        bots: [...previous.bots.filter((item) => item.id !== saved.id), saved],
      }));
      setSelectedBotId(saved.id);
      setCreatingBot(false);
      setCredentialValue("");
      void refresh();
      return saved;
    },
    [botsService, refresh],
  );

  const qrRegistration = useBotsQrRegistration({
    open,
    selectedBot,
    botsService,
    intl,
    saveBot,
    setConfig,
  });
  const { resetRegistrations } = qrRegistration;

  const bindAndActivation = useBotsBindAndActivation({
    open,
    creatingBot,
    selectedBot,
    selectedBotState,
    botsService,
    intl,
    setConfig,
    setBotStates,
    feishuRegistration: qrRegistration.feishuRegistration,
    feishuRegistrationLoading: qrRegistration.feishuRegistrationLoading,
    weixinRegistration: qrRegistration.weixinRegistration,
    weixinRegistrationLoading: qrRegistration.weixinRegistrationLoading,
    handleStartFeishuRegistration: qrRegistration.handleStartFeishuRegistration,
    handleStartWeixinRegistration: qrRegistration.handleStartWeixinRegistration,
  });

  useEffect(() => {
    setCredentialValue("");
    setSecretSaving(false);
    setWorkspaceAccessSaving(false);
    resetRegistrations();
  }, [resetRegistrations, selectedBotId, selectedBot?.provider]);

  useEffect(() => {
    if (!open) return undefined;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const pollStatus = async () => {
      try {
        const nextStatus = await botsService.getStatus();
        if (!cancelled) setStatus(nextStatus);
      } catch (error) {
        logger.debug("[BotsDialog] 刷新 Bot 运行状态失败", error);
      } finally {
        // 投递在后台完成；只在弹窗可见时串行刷新，避免慢 RPC 堆积或关闭后回写。
        if (!cancelled) timer = setTimeout(() => void pollStatus(), 2000);
      }
    };
    void pollStatus();
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [botsService, open]);

  useEffect(() => {
    if (open) {
      setConfigLoaded(false);
      void refresh();
    }
  }, [open, refresh]);

  useEffect(() => {
    handledEntryProviderRef.current = null;
  }, [entryProvider, open]);

  const patchSelectedBot = useCallback(
    (patch: Partial<BotConfig>) => {
      if (!selectedBot) return;
      void saveBot({ ...selectedBot, ...patch });
    },
    [saveBot, selectedBot],
  );

  const startBotNameRename = useCallback(() => {
    if (!selectedBot) return;
    setRenamingBotId(selectedBot.id);
    setBotNameDraft({ botId: selectedBot.id, value: selectedBot.name });
  }, [selectedBot]);

  const commitBotNameDraft = useCallback(() => {
    if (!selectedBot) return;
    const nextName = selectedBotName.trim();
    setBotNameDraft(null);
    setRenamingBotId(null);
    if (nextName === selectedBot.name) return;
    void saveBot({ ...selectedBot, name: nextName });
  }, [saveBot, selectedBot, selectedBotName]);

  const handleBotNameKeyDown = useCallback(
    (event: KeyboardEvent<HTMLInputElement>) => {
      if (event.key === "Enter") {
        if (
          isImeComposingKeyEvent({
            compositionActive: botNameCompositionActiveRef.current,
            nativeEvent: event.nativeEvent,
          })
        ) {
          logger.debug("[BotsDialog] ignore bot name enter during IME", {
            botId: selectedBot?.id ?? null,
          });
          return;
        }
        event.currentTarget.blur();
        return;
      }
      if (event.key === "Escape") {
        setBotNameDraft(null);
        setRenamingBotId(null);
        event.preventDefault();
        event.stopPropagation();
      }
    },
    [selectedBot?.id],
  );

  const handleDialogEscapeKeyDown = useCallback(
    (event: Event) => {
      if (renamingBotId === null) return;
      event.preventDefault();
      setBotNameDraft(null);
      setRenamingBotId(null);
    },
    [renamingBotId],
  );

  const mutations = useBotsMutationActions({
    intl,
    platform,
    confirmDialog,
    botsService,
    selectedBot,
    workspaceRefs,
    fallbackBotName,
    creatingProvider,
    credentialValue,
    secretSaving,
    saveBot,
    refresh,
    setConfig,
    setSelectedBotId,
    setCreatingBot,
    setCreatingProvider,
    setCredentialValue,
    setSecretSaving,
    setWorkspaceAccessSaving,
    resetRegistrations,
    clearBindTracking: bindAndActivation.clearBindTracking,
  });
  const { handleAddBot } = mutations;

  useEffect(() => {
    if (!open || !entryProvider || !configLoaded) return;
    if (handledEntryProviderRef.current === entryProvider) return;

    const entry = resolveBotProviderEntry(config.bots, entryProvider);
    handledEntryProviderRef.current = entryProvider;
    setCredentialValue("");
    resetRegistrations();

    if (entry.mode === "select") {
      setCreatingBot(false);
      setCreatingProvider(null);
      setSelectedBotId(entry.botId);
      return;
    }

    setCreatingBot(true);
    setSelectedBotId(null);
    void handleAddBot(entry.provider);
  }, [config.bots, configLoaded, entryProvider, handleAddBot, open, resetRegistrations]);

  return {
    intl,
    config,
    workspaceRefs,
    status,
    selectedBotId,
    setSelectedBotId,
    creatingBot,
    setCreatingBot,
    creatingProvider,
    credentialValue,
    setCredentialValue,
    secretSaving,
    workspaceAccessSaving,
    setBotNameDraft,
    renamingBotId,
    botNameCompositionActiveRef,
    selectedBot,
    selectedBotState,
    selectedBotName,
    fallbackBotName,
    selectedBotDisplayName,
    selectedRuntime,
    ...qrRegistration,
    ...bindAndActivation,
    patchSelectedBot,
    startBotNameRename,
    commitBotNameDraft,
    handleBotNameKeyDown,
    handleDialogEscapeKeyDown,
    ...mutations,
  };
}
