// Bot 凭据、二维码和绑定状态机卡片主体（详情面板已拆至 ProviderDetailPanels 子组件）。
import type { ReactNode } from "react";
import { ExternalLink, LoaderCircle, QrCode, Unlink } from "lucide-react";
import type { BotConfig, BotServiceStatus } from "@nibi/shared";
import { isFeishuBotProvider } from "@nibi/shared";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { SettingsGroupCard, SettingsRow } from "@/settings/SettingsPageParts.js";
import {
  BindCodeDetailPanel,
  DeliveryFailureDetailPanel,
  DetailPanel,
  FeishuRegistrationDetailPanel,
  RuntimeErrorDetailPanel,
  TelegramBotFatherQrPanel,
  WeixinRegistrationDetailPanel,
} from "./ProviderDetailPanels.js";
import type { BindCodeState, FeishuRegistrationState, WeixinRegistrationState } from "./shared.js";

export function ProviderSettingsCard({
  bot,
  runtime,
  credentialValue,
  bindCode,
  bindExpired,
  bindRemainingMs,
  bindCountdownProgress,
  feishuRegistration,
  feishuRegistrationLoading,
  weixinRegistration,
  weixinRegistrationLoading,
  weixinActivated,
  secretSaving,
  onCredentialValueChange,
  onSaveSecret,
  onRemoveSecret,
  onOpenTelegramBotFather,
  onStartWeixinRegistration,
  onStartFeishuRegistration,
  onCreateBindCode,
  onUnbind,
  onCopyBindCommand,
}: {
  bot: BotConfig;
  runtime: BotServiceStatus["botRuntime"][number] | undefined;
  credentialValue: string;
  bindCode: BindCodeState | null;
  bindExpired: boolean;
  bindRemainingMs: number;
  bindCountdownProgress: number;
  feishuRegistration: FeishuRegistrationState | null;
  feishuRegistrationLoading: boolean;
  weixinRegistration: WeixinRegistrationState | null;
  weixinRegistrationLoading: boolean;
  weixinActivated: boolean;
  secretSaving: boolean;
  onCredentialValueChange: (value: string) => void;
  onSaveSecret: () => void;
  onRemoveSecret: () => void;
  onOpenTelegramBotFather: () => void;
  onStartWeixinRegistration: () => void;
  onStartFeishuRegistration: () => void;
  onCreateBindCode: () => void;
  onUnbind: () => void;
  onCopyBindCommand: () => void;
}) {
  const { intl } = useNibiIntl();
  if (bot.provider === "webhook") {
    return null;
  }
  const hasSecret = Boolean(bot.credentialRef);
  const isFeishuLike = isFeishuBotProvider(bot.provider);
  const isWeixin = bot.provider === "weixin";
  const isConnected = isWeixin ? hasSecret : Boolean(bot.providerUserId);
  const hasRuntimeError = runtime?.status === "error";
  const descriptionText =
    isFeishuLike && hasRuntimeError
      ? intl.formatMessage({
          id: isConnected
            ? "bots.runtime.boundConnectionInterruptedDescription"
            : "bots.runtime.credentialsSavedConnectionFailedDescription",
        })
      : intl.formatMessage({
          id: `bots.botTokenDescription.${bot.provider}`,
        });
  const hasActiveFeishuRegistration = feishuRegistration?.botId === bot.id;
  const hasActiveWeixinRegistration = weixinRegistration?.botId === bot.id;
  const showBindCode = bindCode?.botId === bot.id;

  let control: ReactNode = null;
  let detail: ReactNode = null;

  if (isConnected) {
    control = (
      <div className="flex items-center justify-end gap-3">
        <span className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap text-ui-base text-foreground-subtle">
          <span
            className={cn("size-2 rounded-full", hasRuntimeError ? "bg-destructive" : "bg-success")}
          />
          {intl.formatMessage({
            id: hasRuntimeError ? "bots.runtime.boundConnectionInterrupted" : "bots.connected",
          })}
        </span>
        <Button variant="outline" size="lg" onClick={isWeixin ? onRemoveSecret : onUnbind}>
          <Unlink className="size-4" />
          {intl.formatMessage({ id: "bots.unbind" })}
        </Button>
      </div>
    );
    if (isWeixin && !weixinActivated) {
      detail = (
        <DetailPanel>
          <div className="text-ui-base text-foreground-subtle">
            {intl.formatMessage({ id: "bots.weixinActivationHint" })}
          </div>
        </DetailPanel>
      );
    }
  } else if (bot.provider === "telegram" && !hasSecret) {
    control = (
      <Button variant="outline" size="lg" onClick={onOpenTelegramBotFather}>
        <ExternalLink className="size-4" />
        {intl.formatMessage({ id: "bots.openBotFather" })}
      </Button>
    );
    detail = (
      <TelegramBotFatherQrPanel
        credentialValue={credentialValue}
        secretSaving={secretSaving}
        onCredentialValueChange={onCredentialValueChange}
        onSaveSecret={onSaveSecret}
      />
    );
  } else if ((isFeishuLike && !hasSecret) || (isWeixin && !hasSecret)) {
    const loading = isWeixin ? weixinRegistrationLoading : feishuRegistrationLoading;
    control = (
      <Button
        variant="outline"
        size="lg"
        onClick={isWeixin ? onStartWeixinRegistration : onStartFeishuRegistration}
        disabled={loading}
      >
        {loading ? <LoaderCircle className="size-4 animate-spin" /> : <QrCode className="size-4" />}
        {intl.formatMessage({ id: "bots.scanQrCode" })}
      </Button>
    );
  } else {
    control = (
      <div className="flex w-full flex-wrap justify-end gap-2">
        {!showBindCode && !hasRuntimeError ? (
          <Button variant="outline" size="lg" onClick={onCreateBindCode}>
            {intl.formatMessage({ id: "bots.bind" })}
          </Button>
        ) : null}
        <Button variant="outline" size="lg" onClick={onRemoveSecret}>
          {intl.formatMessage({ id: "bots.removeSecret" })}
        </Button>
      </div>
    );
  }

  if (isFeishuLike && hasRuntimeError) {
    detail = (
      <RuntimeErrorDetailPanel
        provider={bot.provider}
        isConnected={isConnected}
        runtime={runtime}
      />
    );
  } else if (showBindCode) {
    detail = (
      <BindCodeDetailPanel
        bindCode={bindCode}
        bindExpired={bindExpired}
        bindRemainingMs={bindRemainingMs}
        bindCountdownProgress={bindCountdownProgress}
        onCreateBindCode={onCreateBindCode}
        onCopyBindCommand={onCopyBindCommand}
      />
    );
  } else if (hasActiveFeishuRegistration) {
    detail = <FeishuRegistrationDetailPanel registration={feishuRegistration} />;
  } else if (hasActiveWeixinRegistration) {
    detail = <WeixinRegistrationDetailPanel registration={weixinRegistration} />;
  }

  return (
    <SettingsGroupCard>
      <SettingsRow
        label={intl.formatMessage({ id: "bots.botToken" })}
        description={descriptionText}
        control={control}
        detail={
          bot.enabled && runtime?.deliveryError ? (
            <>
              <DeliveryFailureDetailPanel
                botId={bot.id}
                deliveryError={runtime.deliveryError}
                deliveryRetryId={runtime.deliveryRetryId}
              />
              {detail}
            </>
          ) : (
            detail
          )
        }
      />
    </SettingsGroupCard>
  );
}
