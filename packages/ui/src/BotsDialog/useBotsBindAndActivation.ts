import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";
import type { BotConfig, BotState, BotsConfigFile } from "@nibi/shared";
import { isFeishuBotProvider } from "@nibi/shared";
import { toast } from "@/components/ui/toast.js";
import type { useServices } from "@/hooks/useServices.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import { logger } from "@/logger.js";
import {
  BIND_CODE_TTL_MS,
  type BindCodeState,
  type FeishuRegistrationState,
  type WeixinRegistrationState,
} from "./shared.js";

interface UseBotsBindAndActivationParams {
  open: boolean;
  creatingBot: boolean;
  selectedBot: BotConfig | null;
  selectedBotState: BotState | null;
  botsService: ReturnType<typeof useServices>["botsService"];
  intl: ReturnType<typeof useNibiIntl>["intl"];
  setConfig: Dispatch<SetStateAction<BotsConfigFile>>;
  setBotStates: Dispatch<SetStateAction<BotState[]>>;
  feishuRegistration: FeishuRegistrationState | null;
  feishuRegistrationLoading: boolean;
  weixinRegistration: WeixinRegistrationState | null;
  weixinRegistrationLoading: boolean;
  handleStartFeishuRegistration: () => Promise<void>;
  handleStartWeixinRegistration: () => Promise<void>;
}

export function useBotsBindAndActivation({
  open,
  creatingBot,
  selectedBot,
  selectedBotState,
  botsService,
  intl,
  setConfig,
  setBotStates,
  feishuRegistration,
  feishuRegistrationLoading,
  weixinRegistration,
  weixinRegistrationLoading,
  handleStartFeishuRegistration,
  handleStartWeixinRegistration,
}: UseBotsBindAndActivationParams) {
  const [bindCode, setBindCode] = useState<BindCodeState | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const autoQrStartedBotIdsRef = useRef(new Set<string>());
  const autoBindCreatingBotIdsRef = useRef(new Set<string>());

  const bindRemainingMs = bindCode ? Math.max(0, bindCode.expiresAt - nowMs) : 0;
  const bindExpired = Boolean(bindCode && bindRemainingMs <= 0);
  const bindCountdownProgress = bindCode
    ? Math.max(0, Math.min(100, (bindRemainingMs / bindCode.ttlMs) * 100))
    : 0;

  useEffect(() => {
    if (!open || !bindCode) return undefined;
    setNowMs(Date.now());
    // Bugfix: 绑定码缩短到 30 秒后用较细节奏驱动倒计时进度条，文字仍按秒展示。
    const timer = window.setInterval(() => setNowMs(Date.now()), 250);
    return () => window.clearInterval(timer);
  }, [bindCode, open]);

  useEffect(() => {
    if (!open || !bindCode || bindExpired) return undefined;
    let cancelled = false;

    const pollBindResult = async () => {
      try {
        const nextConfig = await botsService.getConfig();
        if (cancelled) return;
        setConfig(nextConfig);
        const targetBot = nextConfig.bots.find((bot) => bot.id === bindCode.botId);
        if (targetBot?.providerUserId) {
          setBindCode(null);
        }
      } catch (error) {
        logger.warn(
          "[BotsDialog] 轮询 Bot 绑定结果失败",
          error instanceof Error ? error.message : String(error),
        );
      }
    };

    void pollBindResult();
    const timer = window.setInterval(() => {
      void pollBindResult();
    }, 2000);

    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [bindCode, bindExpired, botsService, open, setConfig]);

  useEffect(() => {
    if (!bindCode || bindCode.botId !== selectedBot?.id || !selectedBot.providerUserId) {
      return;
    }
    // Bugfix: /bind 是服务层异步回写；即使轮询被打断，只要有 providerUserId 就立即收起旧码。
    setBindCode(null);
  }, [bindCode, selectedBot?.id, selectedBot?.providerUserId]);

  useEffect(() => {
    if (
      !open ||
      selectedBot?.provider !== "weixin" ||
      !selectedBot.credentialRef ||
      selectedBotState?.weixinActivatedAt
    ) {
      return undefined;
    }
    let cancelled = false;
    const pollActivationState = async () => {
      try {
        const nextBotStates = await botsService.getBotStates();
        if (!cancelled) {
          setBotStates(nextBotStates);
        }
      } catch (error) {
        logger.warn(
          "[BotsDialog] 轮询微信 Bot 激活状态失败",
          error instanceof Error ? error.message : String(error),
        );
      }
    };
    const timer = window.setInterval(() => {
      void pollActivationState();
    }, 2000);
    void pollActivationState();
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [
    botsService,
    open,
    selectedBot?.credentialRef,
    selectedBot?.id,
    selectedBot?.provider,
    selectedBotState?.weixinActivatedAt,
    setBotStates,
  ]);

  const createBindCodeForBot = useCallback(
    async (bot: BotConfig) => {
      const createdAt = Date.now();
      const result = await botsService.createBindCode({
        botId: bot.id,
        ttlMs: BIND_CODE_TTL_MS,
        allowedWorkspaces: bot.allowedWorkspaces,
      });
      setNowMs(createdAt);
      setBindCode({
        botId: bot.id,
        code: result.code,
        createdAt,
        expiresAt: result.expiresAt,
        ttlMs: Math.max(1, result.expiresAt - createdAt),
      });
    },
    [botsService],
  );

  useEffect(() => {
    if (!open || creatingBot || !selectedBot) {
      return;
    }

    if (isFeishuBotProvider(selectedBot.provider)) {
      if (!selectedBot.credentialRef) {
        if (feishuRegistrationLoading || feishuRegistration?.botId === selectedBot.id) {
          return;
        }
        const autoKey = `${selectedBot.id}:feishu-registration`;
        if (autoQrStartedBotIdsRef.current.has(autoKey)) {
          return;
        }
        autoQrStartedBotIdsRef.current.add(autoKey);
        void handleStartFeishuRegistration();
        return;
      }

      if (!selectedBot.providerUserId) {
        if (bindCode?.botId === selectedBot.id && !bindExpired) return;
        if (autoBindCreatingBotIdsRef.current.has(selectedBot.id)) return;
        autoBindCreatingBotIdsRef.current.add(selectedBot.id);
        void createBindCodeForBot(selectedBot).finally(() => {
          autoBindCreatingBotIdsRef.current.delete(selectedBot.id);
        });
      }
      return;
    }

    if (selectedBot.provider === "telegram") {
      if (!selectedBot.credentialRef || selectedBot.providerUserId) return;
      if (bindCode?.botId === selectedBot.id && !bindExpired) return;
      if (autoBindCreatingBotIdsRef.current.has(selectedBot.id)) return;
      autoBindCreatingBotIdsRef.current.add(selectedBot.id);
      void createBindCodeForBot(selectedBot).finally(() => {
        autoBindCreatingBotIdsRef.current.delete(selectedBot.id);
      });
      return;
    }

    if (selectedBot.provider !== "weixin") return;
    if (selectedBot.credentialRef || weixinRegistrationLoading) return;
    if (weixinRegistration?.botId === selectedBot.id) return;

    const autoKey = `${selectedBot.id}:weixin-registration`;
    if (autoQrStartedBotIdsRef.current.has(autoKey)) return;
    autoQrStartedBotIdsRef.current.add(autoKey);
    void handleStartWeixinRegistration();
  }, [
    bindCode,
    bindExpired,
    createBindCodeForBot,
    creatingBot,
    feishuRegistration,
    feishuRegistrationLoading,
    handleStartFeishuRegistration,
    handleStartWeixinRegistration,
    open,
    selectedBot,
    weixinRegistration,
    weixinRegistrationLoading,
  ]);

  const handleCreateBindCode = async () => {
    if (!selectedBot) return;
    await createBindCodeForBot(selectedBot);
  };

  const copyBindCommand = async () => {
    if (!bindCode || bindExpired) return;
    const command = `/bind ${bindCode.code}`;
    await navigator.clipboard?.writeText(command).catch((error: unknown) => {
      logger.warn(
        "[BotsDialog] 复制绑定命令失败",
        error instanceof Error ? error.message : String(error),
      );
    });
    toast(intl.formatMessage({ id: "bots.bindCommandCopied" }));
  };

  const clearBindTracking = useCallback((botId: string) => {
    autoQrStartedBotIdsRef.current.delete(`${botId}:feishu-registration`);
    autoQrStartedBotIdsRef.current.delete(`${botId}:weixin-registration`);
    autoBindCreatingBotIdsRef.current.delete(botId);
    setBindCode(null);
  }, []);

  const resetBindTracking = useCallback(() => {
    autoQrStartedBotIdsRef.current.clear();
    autoBindCreatingBotIdsRef.current.clear();
    setBindCode(null);
  }, []);

  return {
    bindCode,
    bindExpired,
    bindRemainingMs,
    bindCountdownProgress,
    handleCreateBindCode,
    copyBindCommand,
    clearBindTracking,
    resetBindTracking,
  };
}
