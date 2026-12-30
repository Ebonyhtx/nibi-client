import { useCallback, type Dispatch, type SetStateAction } from "react";
import type { BotConfig, BotProvider, BotWorkspaceRef, BotsConfigFile } from "@nibi/shared";
import {
  ALL_BOT_WORKSPACES,
  createUuid,
  DEFAULT_BOT_REPLY_GRANULARITY,
  normalizeBotReplyGranularity,
} from "@nibi/shared";
import { toast } from "@/components/ui/toast.js";
import type { useConfirmDialog } from "@/hooks/useConfirmDialog.js";
import type { usePlatform } from "@/hooks/usePlatform.js";
import type { useServices } from "@/hooks/useServices.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import { logger } from "@/logger.js";
import {
  TELEGRAM_BOTFATHER_URL,
  createDefaultCommands,
  formatBotDisplayName,
  isAllWorkspacesAllowed,
} from "./shared.js";

function createDraftBot(params: { provider: BotProvider }): BotConfig {
  // Bugfix: Bot id 只是配置实体身份，不应该带 provider 前缀。
  const id = `bot-${createUuid()}`;
  return {
    id,
    name: "",
    provider: params.provider,
    enabled: true,
    allowedWorkspaces: [ALL_BOT_WORKSPACES],
    allowedCommands: createDefaultCommands(),
    currentOptions: {},
    replyMode: normalizeBotReplyGranularity(params.provider, DEFAULT_BOT_REPLY_GRANULARITY),
  };
}

interface UseBotsMutationActionsParams {
  intl: ReturnType<typeof useNibiIntl>["intl"];
  platform: ReturnType<typeof usePlatform>;
  confirmDialog: ReturnType<typeof useConfirmDialog>;
  botsService: ReturnType<typeof useServices>["botsService"];
  selectedBot: BotConfig | null;
  workspaceRefs: BotWorkspaceRef[];
  fallbackBotName: string;
  creatingProvider: BotProvider | null;
  credentialValue: string;
  secretSaving: boolean;
  saveBot: (bot: BotConfig, secrets?: { credentialValue?: string }) => Promise<BotConfig>;
  refresh: () => Promise<void>;
  setConfig: Dispatch<SetStateAction<BotsConfigFile>>;
  setSelectedBotId: Dispatch<SetStateAction<string | null>>;
  setCreatingBot: Dispatch<SetStateAction<boolean>>;
  setCreatingProvider: Dispatch<SetStateAction<BotProvider | null>>;
  setCredentialValue: Dispatch<SetStateAction<string>>;
  setSecretSaving: Dispatch<SetStateAction<boolean>>;
  setWorkspaceAccessSaving: Dispatch<SetStateAction<boolean>>;
  resetRegistrations: () => void;
  clearBindTracking: (botId: string) => void;
}

export function useBotsMutationActions({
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
  clearBindTracking,
}: UseBotsMutationActionsParams) {
  const patchAllowedWorkspaces = useCallback(
    async (allowedWorkspaces: string[]) => {
      if (!selectedBot) return;
      setWorkspaceAccessSaving(true);
      const normalizedAllowedWorkspaces =
        allowedWorkspaces.length > 0 ? allowedWorkspaces : [ALL_BOT_WORKSPACES];
      const previousBot = selectedBot;
      const optimisticBot = {
        ...selectedBot,
        allowedWorkspaces: normalizedAllowedWorkspaces,
      };
      setConfig((previous) => ({
        ...previous,
        bots: previous.bots.map((bot) => (bot.id === optimisticBot.id ? optimisticBot : bot)),
      }));
      try {
        await saveBot(optimisticBot);
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        logger.error("[BotsDialog] 保存工作区访问范围失败", message);
        setConfig((previous) => ({
          ...previous,
          bots: previous.bots.map((bot) => (bot.id === previousBot.id ? previousBot : bot)),
        }));
        toast(intl.formatMessage({ id: "bots.saveFailed" }, { error: message }));
      } finally {
        setWorkspaceAccessSaving(false);
      }
    },
    [intl, saveBot, selectedBot, setConfig, setWorkspaceAccessSaving],
  );

  const toggleWorkspaceAccess = useCallback(
    async (workspaceId: string, checked: boolean) => {
      if (!selectedBot) return;
      const currentAllowed = isAllWorkspacesAllowed(selectedBot.allowedWorkspaces)
        ? workspaceRefs.map((workspace) => workspace.id)
        : selectedBot.allowedWorkspaces;
      const nextAllowed = checked
        ? [...new Set([...currentAllowed, workspaceId])]
        : currentAllowed.filter((id) => id !== workspaceId);
      await patchAllowedWorkspaces(nextAllowed);
    },
    [patchAllowedWorkspaces, selectedBot, workspaceRefs],
  );

  const handleBeginAddBot = () => {
    setCreatingBot(true);
    setCreatingProvider(null);
    setSelectedBotId(null);
    setCredentialValue("");
    resetRegistrations();
  };

  const handleAddBot = useCallback(
    async (provider: BotProvider) => {
      if (creatingProvider) return;
      setCreatingProvider(provider);
      const bot = createDraftBot({ provider });
      try {
        await saveBot({
          ...bot,
          name: "",
          ...(provider === "webhook" ? { webhookAuthHeaderName: "x-nibi-bot-secret" } : {}),
        });
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        logger.error("[BotsDialog] 创建 Bot 失败", message);
        toast(intl.formatMessage({ id: "bots.saveFailed" }, { error: message }));
      } finally {
        setCreatingProvider(null);
      }
    },
    [creatingProvider, intl, saveBot, setCreatingProvider],
  );

  const handleSaveSecret = async () => {
    if (!selectedBot || secretSaving) return;
    setSecretSaving(true);
    try {
      await saveBot(selectedBot, { credentialValue });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      logger.error("[BotsDialog] 保存 Bot secret 失败", message);
      toast(intl.formatMessage({ id: "bots.saveFailed" }, { error: message }));
    } finally {
      setSecretSaving(false);
    }
  };

  const handleOpenTelegramBotFather = () => {
    platform.openExternal(TELEGRAM_BOTFATHER_URL);
  };

  const handleUnbind = async () => {
    if (!selectedBot) return;
    await saveBot({
      ...selectedBot,
      providerUserId: undefined,
      displayName: undefined,
    });
    await botsService.resetBotState(selectedBot.id);
  };

  const handleRemoveSecret = async () => {
    if (!selectedBot) return;
    try {
      const saved = await botsService.removeBotSecret(selectedBot.id);
      clearBindTracking(selectedBot.id);
      setConfig((previous) => ({
        ...previous,
        bots: previous.bots.map((item) => (item.id === saved.id ? saved : item)),
      }));
      setCredentialValue("");
      void refresh();
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      logger.error("[BotsDialog] 移除 Bot secret 失败", message);
      toast(intl.formatMessage({ id: "bots.removeSecretFailed" }, { error: message }));
    }
  };

  const handleDelete = async () => {
    if (!selectedBot) return;
    const confirmed = await confirmDialog({
      confirmVariant: "destructive",
      title: intl.formatMessage(
        { id: "bots.deleteConfirmTitle" },
        { name: formatBotDisplayName(selectedBot.name, fallbackBotName) },
      ),
      description: intl.formatMessage({ id: "bots.deleteConfirmDescription" }),
      confirmLabel: intl.formatMessage({ id: "bots.delete" }),
    });
    if (!confirmed) return;

    try {
      await botsService.deleteBot(selectedBot.id);
      setSelectedBotId(null);
      void refresh();
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      logger.error("[BotsDialog] 删除 Bot 失败", message);
      toast(intl.formatMessage({ id: "bots.deleteFailed" }, { error: message }));
    }
  };

  return {
    patchAllowedWorkspaces,
    toggleWorkspaceAccess,
    handleBeginAddBot,
    handleAddBot,
    handleSaveSecret,
    handleOpenTelegramBotFather,
    handleUnbind,
    handleRemoveSecret,
    handleDelete,
  };
}
