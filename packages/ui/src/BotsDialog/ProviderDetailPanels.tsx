import { useEffect, useState, type ReactNode } from "react";
import { CircleAlert, Clock3, Copy, KeyRound, LoaderCircle, QrCode } from "lucide-react";
import QRCode from "qrcode";
import type { BotConfig, BotServiceStatus } from "@nibi/shared";
import { PrivateDeliveryRetry } from "@/BotsDialog/PrivateDeliveryRetry.js";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import { Input } from "@/components/ui/input.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { logger } from "@/logger.js";
import {
  TELEGRAM_BOTFATHER_URL,
  formatBindCountdown,
  type BindCodeState,
  type FeishuRegistrationState,
  type WeixinRegistrationState,
} from "./shared.js";

export function DetailPanel({ children }: { children: ReactNode }) {
  return (
    <div className="rounded-xl border border-card-border/75 bg-card/80 p-3.5 shadow-[var(--nibi-shadow-card)]">
      {children}
    </div>
  );
}

export function TelegramBotFatherQrPanel({
  credentialValue,
  secretSaving,
  onCredentialValueChange,
  onSaveSecret,
}: {
  credentialValue: string;
  secretSaving: boolean;
  onCredentialValueChange: (value: string) => void;
  onSaveSecret: () => void;
}) {
  const { intl } = useNibiIntl();
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void QRCode.toDataURL(TELEGRAM_BOTFATHER_URL, {
      margin: 1,
      width: 220,
    })
      .then((dataUrl) => {
        if (!cancelled) {
          setQrDataUrl(dataUrl);
        }
      })
      .catch((error: unknown) => {
        logger.error(
          "[BotsDialog] 生成 Telegram BotFather 二维码失败",
          error instanceof Error ? error.message : String(error),
        );
      });
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <DetailPanel>
      <div className="flex flex-wrap items-start justify-center gap-4">
        {qrDataUrl ? (
          <img
            src={qrDataUrl}
            alt={intl.formatMessage({ id: "bots.telegramBotFatherQrAlt" })}
            className="size-40 shrink-0 rounded-xl border border-border bg-white p-2 shadow-xs"
          />
        ) : null}
        <div className="min-w-52 flex-1 space-y-3 text-ui-base text-foreground-subtle">
          <div>{intl.formatMessage({ id: "bots.telegramBotFatherScanHint" })}</div>
          <div className="rounded-md bg-surface px-2 py-1 font-mono text-foreground">
            @BotFather
          </div>
          <div className="flex w-full min-w-0 items-center gap-2">
            <Input
              size="lg"
              type="password"
              value={credentialValue}
              onChange={(event) => onCredentialValueChange(event.target.value)}
              placeholder={intl.formatMessage({
                id: "bots.credentialPlaceholder",
              })}
              className="min-w-0 flex-1"
              disabled={secretSaving}
            />
            <Button
              variant="outline"
              size="lg"
              onClick={onSaveSecret}
              disabled={secretSaving || !credentialValue.trim()}
            >
              {secretSaving ? (
                <LoaderCircle className="size-4 animate-spin" />
              ) : (
                <KeyRound className="size-4" />
              )}
              {intl.formatMessage({ id: "bots.saveSecret" })}
            </Button>
          </div>
        </div>
      </div>
    </DetailPanel>
  );
}

export function RuntimeErrorDetailPanel({
  provider,
  isConnected,
  runtime,
}: {
  provider: BotConfig["provider"];
  isConnected: boolean;
  runtime: NonNullable<BotServiceStatus["botRuntime"][number]>;
}) {
  const { intl } = useNibiIntl();
  const errorCode = runtime.message?.match(/\b\d{7,}\b/)?.[0];

  return (
    <DetailPanel>
      <div className="flex items-start gap-2">
        <CircleAlert className="mt-0.5 size-4 shrink-0 text-destructive" />
        <div className="min-w-0 flex-1">
          <div className="text-ui-base font-medium text-foreground">
            {intl.formatMessage({
              id: isConnected
                ? provider === "lark"
                  ? "bots.runtime.larkConnectionInterrupted"
                  : "bots.runtime.feishuConnectionInterrupted"
                : provider === "lark"
                  ? "bots.runtime.cannotConnectLark"
                  : "bots.runtime.cannotConnectFeishu",
            })}
          </div>
          <div className="mt-1 text-ui-base leading-5 text-foreground-subtle">
            {intl.formatMessage({
              id: isConnected
                ? provider === "lark"
                  ? "bots.runtime.larkConnectionRecoverySuggestion"
                  : "bots.runtime.feishuConnectionRecoverySuggestion"
                : "bots.runtime.connectionBlocksBinding",
            })}
          </div>
          <dl className="mt-3 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-ui-base leading-5">
            {errorCode ? (
              <>
                <dt className="text-foreground-subtle">
                  {intl.formatMessage({ id: "bots.runtime.errorCode" })}
                </dt>
                <dd className="min-w-0 break-all font-mono text-foreground">{errorCode}</dd>
              </>
            ) : null}
            <dt className="text-foreground-subtle">
              {intl.formatMessage({ id: "bots.runtime.errorDetail" })}
            </dt>
            <dd className="min-w-0 break-words text-foreground">
              {runtime.message ?? intl.formatMessage({ id: "bots.runtime.unknownError" })}
            </dd>
          </dl>
        </div>
      </div>
    </DetailPanel>
  );
}

export function BindCodeDetailPanel({
  bindCode,
  bindExpired,
  bindRemainingMs,
  bindCountdownProgress,
  onCreateBindCode,
  onCopyBindCommand,
}: {
  bindCode: BindCodeState;
  bindExpired: boolean;
  bindRemainingMs: number;
  bindCountdownProgress: number;
  onCreateBindCode: () => void;
  onCopyBindCommand: () => void;
}) {
  const { intl } = useNibiIntl();
  const bindCommand = `/bind ${bindCode.code}`;

  return (
    <DetailPanel>
      <div className="flex items-center justify-between gap-2">
        <div className="min-w-0">
          <div className="text-ui-base font-medium text-foreground">
            {intl.formatMessage({ id: "bots.bindCommand" })}
          </div>
          <div className="mt-1 text-ui-base leading-5 text-foreground-subtle">
            {intl.formatMessage({ id: "bots.bindCommandGuide" })}
          </div>
        </div>
        <Button variant="ghost" size="sm" onClick={onCreateBindCode}>
          <QrCode className="size-3" />
          {intl.formatMessage({ id: "bots.setup.refreshBindCode" })}
        </Button>
      </div>
      <div className="mt-3 grid grid-cols-[minmax(0,1fr)_auto] items-center gap-2 rounded-md bg-surface px-2 py-1.5">
        <span
          className={cn(
            "min-w-0 break-all font-mono text-ui-base leading-5",
            bindExpired ? "text-foreground-subtle" : "text-foreground",
          )}
        >
          {bindCommand}
        </span>
        <Button
          variant="ghost"
          size="sm"
          onClick={onCopyBindCommand}
          disabled={bindExpired}
          title={intl.formatMessage({ id: "bots.copyBindCommand" })}
        >
          <Copy className="size-4" />
          {intl.formatMessage({ id: "bots.copyBindCommand" })}
        </Button>
      </div>
      <ol className="mt-2 list-decimal space-y-1 pl-4 text-ui-base leading-5 text-foreground-subtle">
        <li>{intl.formatMessage({ id: "bots.bindCommandStep.copy" })}</li>
        <li>{intl.formatMessage({ id: "bots.bindCommandStep.openChat" })}</li>
        <li>{intl.formatMessage({ id: "bots.bindCommandStep.send" })}</li>
      </ol>
      <div className="mt-2 flex items-center gap-2 text-ui-base text-foreground-subtle">
        <Clock3 className="size-3" />
        {bindExpired
          ? intl.formatMessage({ id: "bots.bindCodeExpired" })
          : intl.formatMessage(
              { id: "bots.bindCodeExpires" },
              { time: formatBindCountdown(bindRemainingMs) },
            )}
      </div>
      <div className="mt-2 h-1 overflow-hidden rounded-full bg-surface">
        <div
          key={bindCode.code}
          className={cn(
            "h-full origin-left rounded-full transition-transform duration-300 ease-linear",
            bindExpired
              ? "bg-border"
              : bindCountdownProgress <= 10
                ? "bg-destructive"
                : bindRemainingMs <= 10_000
                  ? "bg-warning"
                  : "bg-primary",
          )}
          style={{ transform: `scaleX(${bindCountdownProgress / 100})` }}
        />
      </div>
    </DetailPanel>
  );
}

export function FeishuRegistrationDetailPanel({
  registration,
}: {
  registration: FeishuRegistrationState;
}) {
  const { intl } = useNibiIntl();

  return (
    <DetailPanel>
      <div className="flex flex-wrap items-start justify-center gap-4">
        {registration.qrDataUrl ? (
          <img
            src={registration.qrDataUrl}
            alt={intl.formatMessage({ id: "bots.feishuRegistrationQrAlt" })}
            className="size-40 shrink-0 rounded-xl border border-border bg-white p-2 shadow-xs"
          />
        ) : null}
        <div className="min-w-52 flex-1 space-y-3 text-ui-base text-foreground-subtle">
          <div>
            {intl.formatMessage({
              id: `bots.feishuRegistrationScanHint.${registration.domain}`,
            })}
          </div>
          <div className="rounded-md bg-surface px-2 py-1 font-mono text-foreground">
            {registration.userCode}
          </div>
          <div>
            {registration.status === "pending" ? (
              <span className="inline-flex items-center gap-1">
                <LoaderCircle className="size-3 animate-spin" />
                {intl.formatMessage({ id: "common.loading" })}
              </span>
            ) : (
              (registration.message ??
              intl.formatMessage({
                id: `bots.feishuRegistration.${registration.status}`,
              }))
            )}
          </div>
        </div>
      </div>
    </DetailPanel>
  );
}

export function WeixinRegistrationDetailPanel({
  registration,
}: {
  registration: WeixinRegistrationState;
}) {
  const { intl } = useNibiIntl();

  return (
    <DetailPanel>
      <div className="flex flex-wrap items-start justify-center gap-4">
        {registration.qrDataUrl ? (
          <img
            src={registration.qrDataUrl}
            alt={intl.formatMessage({ id: "bots.weixinRegistrationQrAlt" })}
            className="size-40 shrink-0 rounded-xl border border-border bg-white p-2 shadow-xs"
          />
        ) : null}
        <div className="min-w-52 flex-1 space-y-3 text-ui-base text-foreground-subtle">
          <div>{intl.formatMessage({ id: "bots.weixinRegistrationScanHint" })}</div>
          <div>
            {registration.status === "pending" || registration.status === "scanned" ? (
              <span className="inline-flex items-center gap-1">
                <LoaderCircle className="size-3 animate-spin" />
                {intl.formatMessage({
                  id: `bots.weixinRegistration.${registration.status}`,
                })}
              </span>
            ) : (
              (registration.message ??
              intl.formatMessage({
                id: `bots.weixinRegistration.${registration.status}`,
              }))
            )}
          </div>
        </div>
      </div>
    </DetailPanel>
  );
}

export function DeliveryFailureDetailPanel({
  botId,
  deliveryError,
  deliveryRetryId,
}: {
  botId: string;
  deliveryError: string;
  deliveryRetryId?: string;
}) {
  const { intl } = useNibiIntl();

  return (
    <DetailPanel>
      <div role="alert" className="min-w-0 space-y-2 text-ui-base">
        <div className="font-medium text-destructive">
          {intl.formatMessage({ id: "bots.runtime.deliveryFailed" })}
        </div>
        <div className="text-foreground-subtle">
          {intl.formatMessage({ id: "bots.runtime.deliveryFailedDescription" })}
        </div>
        <div className="whitespace-pre-wrap break-all text-foreground-subtle">{deliveryError}</div>
        {deliveryRetryId ? (
          <PrivateDeliveryRetry key={deliveryRetryId} botId={botId} deliveryId={deliveryRetryId} />
        ) : null}
      </div>
    </DetailPanel>
  );
}
