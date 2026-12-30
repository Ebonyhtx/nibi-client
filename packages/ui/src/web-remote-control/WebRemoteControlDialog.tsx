import {
  isSameWebRemoteControlTarget,
  isReusableWebRemoteControlSession,
  getStatusLabel,
  getStatusDetail,
  getStatusDotClassName,
  getWebRemoteControlStatusTagLabel,
  isSameWebRemoteControlStatus,
  getFailureDescription,
} from "@/web-remote-control/domain/presentation.js";
import { lazy, memo, Suspense, useCallback, useEffect, useMemo, useState } from "react";
import type { BotProvider, WebRemoteControlStatus } from "@nibi/shared";
import {
  Bot as BotIcon,
  ChevronRightIcon,
  CopyIcon,
  Link2,
  LoaderCircle,
  MonitorSmartphone,
  ShieldCheck,
  Smartphone,
  Unplug,
  XIcon,
} from "lucide-react";
import { ProviderIcon } from "@/BotsDialog/shared.js";

const LazyBotsDialog = lazy(() =>
  import("@/BotsDialog.js").then((module) => ({ default: module.BotsDialog })),
);
import { Button } from "@/components/ui/button.js";
import { Input } from "@/components/ui/input.js";
import { NibiWorkingIndicator } from "@/components/mobile-ui/NibiWorkingIndicator.js";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog.js";
import { toast } from "@/components/ui/toast.js";
import { usePlatform } from "@/hooks/usePlatform.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { logger } from "@/logger.js";
import { getBotProviderRegionTagLabelId } from "@/botsUi.js";

const BYO_RELAY_URL_STORAGE_KEY = "nibi:byo-relay-url";

function readSavedByoRelayUrl(): string {
  try {
    return localStorage.getItem(BYO_RELAY_URL_STORAGE_KEY) ?? "";
  } catch {
    return "";
  }
}

function saveByoRelayUrl(url: string): void {
  try {
    const trimmed = url.trim();
    if (trimmed) {
      localStorage.setItem(BYO_RELAY_URL_STORAGE_KEY, trimmed);
    } else {
      localStorage.removeItem(BYO_RELAY_URL_STORAGE_KEY);
    }
  } catch {
    // ignore storage failures
  }
}

type RemoteControlBotProvider = Extract<BotProvider, "weixin" | "feishu" | "lark" | "telegram">;

const REMOTE_CONTROL_BOT_ENTRIES: Array<{
  provider: RemoteControlBotProvider;
}> = [
  { provider: "weixin" },
  { provider: "feishu" },
  { provider: "lark" },
  { provider: "telegram" },
];

function getStatusPillClassName(status: WebRemoteControlStatus): string {
  switch (status.status) {
    case "active":
      return "border-success/25 bg-success-surface text-success-surface-foreground";
    case "error":
      return "border-destructive/25 bg-destructive-surface text-destructive-surface-foreground";
    case "idle":
      return "border-border bg-card text-foreground-subtle";
    default:
      return "border-warning/25 bg-warning-surface text-warning-surface-foreground";
  }
}

export const WebRemoteControlDialog = memo(function WebRemoteControlDialogComponent({
  open,
  onOpenChange,
  workspacePath,
  workspaceIdentity,
  remoteSessionId,
  initialTaskId,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspacePath: string;
  workspaceIdentity?: string;
  remoteSessionId?: string;
  initialTaskId?: string;
}) {
  const platform = usePlatform();
  const { intl, locale } = useNibiIntl();
  const isZh = typeof locale === "string" && locale.toLowerCase().startsWith("zh");
  const [status, setStatus] = useState<WebRemoteControlStatus>({
    status: "idle",
  });
  const [relayUrl, setRelayUrl] = useState<string>(() => readSavedByoRelayUrl());
  const [relayToken, setRelayToken] = useState<string>("");
  const [loading, setLoading] = useState(false);
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);
  const [botsDialogOpen, setBotsDialogOpen] = useState(false);
  const [botEntryProvider, setBotEntryProvider] = useState<RemoteControlBotProvider | null>(null);

  const effectiveQrUrl = status.pairingQrUrl || status.qrUrl || null;
  const effectiveConnectUrl = status.connectUrl || status.pairingQrUrl || status.qrUrl || null;

  const statusLabel = useMemo(
    () => getStatusLabel(status, intl.formatMessage),
    [intl.formatMessage, status],
  );
  const statusDetail = useMemo(
    () => getStatusDetail(status, intl.formatMessage),
    [intl.formatMessage, status],
  );
  const failureDescription = useMemo(
    () => getFailureDescription(status.failure, intl.formatMessage),
    [intl.formatMessage, status.failure],
  );
  const statusTagLabel = useMemo(
    () => getWebRemoteControlStatusTagLabel(status, intl.formatMessage),
    [intl.formatMessage, status],
  );
  const statusDotClassName = getStatusDotClassName(status);

  useEffect(() => {
    if (!open) {
      return;
    }

    let cancelled = false;

    const syncWebRemoteControlStatus = async () => {
      setLoading(true);
      try {
        const currentStatus = await platform.getWebRemoteControlStatus();
        if (cancelled) return;
        if (currentStatus.relayUrl && !relayUrl.trim()) {
          setRelayUrl(currentStatus.relayUrl);
        }
        const canReuseCurrent =
          isSameWebRemoteControlTarget(
            currentStatus,
            workspacePath,
            workspaceIdentity,
            remoteSessionId,
          ) || isReusableWebRemoteControlSession(currentStatus);

        if (canReuseCurrent || currentStatus.pairingQrUrl || currentStatus.qrUrl) {
          setStatus(currentStatus);
        } else {
          const savedRelay = readSavedByoRelayUrl().trim();
          const startResult = await platform.startWebRemoteControl({
            workspacePath,
            workspaceIdentity,
            remoteSessionId,
            initialTaskId,
            ...(savedRelay ? { relayUrl: savedRelay } : {}),
          });
          if (!cancelled) {
            const nextStatus: WebRemoteControlStatus =
              startResult.status === "cancelled" ? { status: "idle" } : startResult;
            setStatus(nextStatus);
            if (nextStatus.relayUrl && !savedRelay) {
              setRelayUrl(nextStatus.relayUrl);
            }
          }
        }
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        if (!cancelled) {
          setStatus({
            status: "idle",
            workspacePath,
            remoteSessionId,
            error: message,
          });
        }
      } finally {
        if (!cancelled) {
          setLoading(false);
        }
      }
    };

    void syncWebRemoteControlStatus();

    const disposeStatusSub = platform.onWebRemoteControlStatusChanged?.((nextStatus) => {
      if (cancelled) return;
      if (nextStatus.relayUrl && !relayUrl.trim()) {
        setRelayUrl(nextStatus.relayUrl);
      }
      setStatus((currentStatus) =>
        isSameWebRemoteControlStatus(currentStatus, nextStatus) ? currentStatus : nextStatus,
      );
    });

    const intervalId = window.setInterval(() => {
      void platform
        .getWebRemoteControlStatus()
        .then((nextStatus) => {
          if (cancelled) return;
          const shouldApply =
            isSameWebRemoteControlTarget(
              nextStatus,
              workspacePath,
              workspaceIdentity,
              remoteSessionId,
            ) ||
            isReusableWebRemoteControlSession(nextStatus) ||
            nextStatus.status === "idle" ||
            nextStatus.status === "error";
          if (!shouldApply) return;
          setStatus((currentStatus) =>
            isSameWebRemoteControlStatus(currentStatus, nextStatus) ? currentStatus : nextStatus,
          );
        })
        .catch(() => {});
    }, 1500);

    return () => {
      cancelled = true;
      disposeStatusSub?.();
      window.clearInterval(intervalId);
    };
  }, [initialTaskId, open, platform, remoteSessionId, workspaceIdentity, workspacePath]);

  const startSession = useCallback(
    async (overrideRelayUrl?: string, overrideToken?: string) => {
      const targetRelayUrl = (overrideRelayUrl ?? relayUrl).trim();
      const targetRelayToken = (overrideToken ?? relayToken).trim();
      setLoading(true);
      try {
        saveByoRelayUrl(targetRelayUrl);
        const startResult = await platform.startWebRemoteControl({
          workspacePath,
          workspaceIdentity,
          remoteSessionId,
          initialTaskId,
          ...(targetRelayUrl ? { relayUrl: targetRelayUrl } : {}),
          ...(targetRelayToken ? { relayToken: targetRelayToken } : {}),
        });
        const nextStatus: WebRemoteControlStatus =
          startResult.status === "cancelled" ? { status: "idle" } : startResult;
        setStatus(nextStatus);
        if (nextStatus.relayUrl && !targetRelayUrl) {
          setRelayUrl(nextStatus.relayUrl);
        }
        logger.info("[WebRemoteControlDialog] BYO-Relay 远控会话已启动", {
          workspacePath,
          status: nextStatus.status,
          sessionId: nextStatus.sessionId ?? "none",
        });
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        setStatus({
          status: "error",
          workspacePath,
          remoteSessionId,
          error: message,
        });
        toast(intl.formatMessage({ id: "webRemoteControl.startFailed" }, { error: message }));
        logger.error("[WebRemoteControlDialog] 启动 BYO-Relay 远控失败", {
          workspacePath,
          error: message,
        });
      } finally {
        setLoading(false);
      }
    },
    [
      initialTaskId,
      intl,
      platform,
      relayToken,
      relayUrl,
      remoteSessionId,
      workspaceIdentity,
      workspacePath,
    ],
  );

  useEffect(() => {
    if (!effectiveQrUrl) {
      setQrDataUrl(null);
      return;
    }

    let cancelled = false;
    setQrDataUrl(null);

    void import("qrcode")
      .then(({ default: QRCode }) =>
        QRCode.toDataURL(effectiveQrUrl, {
          margin: 1,
          width: 320,
        }),
      )
      .then((dataUrl: string) => {
        if (!cancelled) {
          setQrDataUrl(dataUrl);
        }
      })
      .catch((error: unknown) => {
        const message = error instanceof Error ? error.message : String(error);
        logger.error("[WebRemoteControlDialog] 生成二维码失败", message);
      });

    return () => {
      cancelled = true;
    };
  }, [effectiveQrUrl]);

  const handleCopyLink = async () => {
    if (!effectiveConnectUrl) {
      return;
    }

    try {
      await navigator.clipboard.writeText(effectiveConnectUrl);
      toast(intl.formatMessage({ id: "webRemoteControl.copyLink.copied" }));
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      toast(intl.formatMessage({ id: "webRemoteControl.copyLinkFailed" }, { error: message }));
    }
  };

  const handleStop = async () => {
    setLoading(true);
    try {
      await platform.stopWebRemoteControl();
      setStatus({ status: "idle" });
      toast(intl.formatMessage({ id: "webRemoteControl.stopSuccess" }));
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      toast(intl.formatMessage({ id: "webRemoteControl.stopFailed" }, { error: message }));
    } finally {
      setLoading(false);
    }
  };

  const handleDialogOpenChange = (nextOpen: boolean) => {
    onOpenChange(nextOpen);
  };

  const handleDismiss = () => {
    handleDialogOpenChange(false);
  };

  const handleOpenBotEntry = (provider: RemoteControlBotProvider) => {
    setBotEntryProvider(provider);
    setBotsDialogOpen(true);
  };

  const handleOpenBotsDialog = () => {
    setBotEntryProvider(null);
    setBotsDialogOpen(true);
  };

  return (
    <>
      <Dialog open={open} onOpenChange={handleDialogOpenChange}>
        <DialogContent
          showCloseButton={false}
          className="max-h-[calc(100vh-6rem)] max-w-4xl gap-0 overflow-hidden rounded-2xl p-0"
        >
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            className="absolute top-2 right-2 enabled:cursor-pointer [app-region:no-drag]"
            onClick={handleDismiss}
          >
            <XIcon />
            <span className="sr-only">Close</span>
          </Button>
          <div
            data-testid="web-remote-control-dialog-scroll"
            className="max-h-[calc(100vh-6rem)] min-h-0 overflow-y-auto p-5"
          >
            <DialogHeader className="space-y-1 pr-8">
              <div className="flex items-center gap-3">
                <div className="flex size-9 shrink-0 items-center justify-center rounded-xl border border-border bg-surface text-primary">
                  <MonitorSmartphone className="size-5" />
                </div>
                <div className="min-w-0 space-y-0.5">
                  <DialogTitle>{intl.formatMessage({ id: "webRemoteControl.title" })}</DialogTitle>
                  <DialogDescription>
                    {intl.formatMessage({ id: "webRemoteControl.description" })}
                  </DialogDescription>
                </div>
              </div>
            </DialogHeader>

            <div
              data-testid="web-remote-control-main-grid"
              className="mt-4 grid gap-4 md:grid-cols-[minmax(0,1.4fr)_minmax(300px,1fr)]"
            >
              <section
                data-testid="web-remote-control-scan-card"
                className="flex min-h-[340px] flex-col rounded-xl border border-border bg-card p-4"
              >
                <div className="mb-3 flex items-start gap-2.5">
                  <span
                    aria-hidden="true"
                    className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-surface text-primary"
                  >
                    <Smartphone className="size-4" />
                  </span>
                  <div className="min-w-0 space-y-0.5">
                    <div className="text-ui-base font-semibold text-foreground">
                      {intl.formatMessage({
                        id: "webRemoteControl.mobileQr.title",
                      })}
                    </div>
                    <p className="text-ui-sm leading-relaxed text-foreground-subtle">
                      {isZh
                        ? "通过自建 Relay（ws:// / wss:// / 局域网 / Tailscale 100.x.y.z）生成一次性 CSPRNG 配对二维码，无需官方账号登录。"
                        : "Connect via your own BYO-Relay (ws://, wss://, LAN IP, or Tailscale 100.x.y.z) with a one-time CSPRNG pairing QR code — no central account required."}
                    </p>
                  </div>
                </div>

                {/* BYO-Relay endpoint + optional bearer token form */}
                <div
                  data-testid="web-remote-control-byo-relay-form"
                  className="mb-3 space-y-2 rounded-xl border border-border/80 bg-surface/65 p-3"
                >
                  <div className="flex items-center justify-between gap-2">
                    <label
                      htmlFor="nibi-byo-relay-url"
                      className="flex items-center gap-1.5 text-ui-xs font-semibold text-foreground"
                    >
                      <Link2 className="size-3.5 text-primary" aria-hidden="true" />
                      {isZh ? "BYO-Relay 中继地址" : "BYO-Relay URL"}
                    </label>
                    <span className="inline-flex items-center gap-1 text-ui-xs text-foreground-subtle">
                      <ShieldCheck className="size-3 text-success" aria-hidden="true" />
                      {isZh ? "一次性配对票据" : "One-time CSPRNG ticket"}
                    </span>
                  </div>
                  <div className="flex flex-col gap-2 sm:flex-row">
                    <Input
                      id="nibi-byo-relay-url"
                      data-testid="byo-relay-url-input"
                      type="text"
                      value={relayUrl}
                      onChange={(e) => setRelayUrl(e.target.value)}
                      placeholder="wss://relay.example.com/ws2 · ws://100.64.0.10:8787/ws2"
                      className="h-8 flex-1 font-mono text-ui-xs"
                    />
                    <Input
                      id="nibi-byo-relay-token"
                      data-testid="byo-relay-token-input"
                      type="password"
                      value={relayToken}
                      onChange={(e) => setRelayToken(e.target.value)}
                      placeholder={isZh ? "访问令牌（可选）" : "Token (optional)"}
                      className="h-8 sm:w-36 font-mono text-ui-xs"
                    />
                    <Button
                      type="button"
                      size="sm"
                      data-testid="byo-relay-connect-button"
                      className="h-8 shrink-0 enabled:cursor-pointer"
                      disabled={loading}
                      onClick={() => void startSession()}
                    >
                      {loading ? (
                        <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
                      ) : null}
                      {status.status === "idle"
                        ? isZh
                          ? "生成二维码"
                          : "Start Pairing"
                        : isZh
                          ? "重新配对"
                          : "Reconnect"}
                    </Button>
                  </div>
                </div>

                <div
                  data-testid="web-remote-control-connection-card"
                  className="mb-3 rounded-xl border border-border/80 bg-surface/80 p-3"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2.5">
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <div className="flex min-w-0 flex-wrap items-center gap-2">
                        <div className="text-ui-sm font-semibold text-foreground">
                          {statusLabel}
                        </div>
                        <div
                          className={`inline-flex min-w-0 items-center gap-1.5 rounded-full border px-2 py-0.5 text-ui-xs font-medium ${getStatusPillClassName(status)}`}
                        >
                          <span
                            className={`size-1.5 shrink-0 rounded-full ${statusDotClassName}`}
                          />
                          <span className="truncate">{statusTagLabel}</span>
                        </div>
                      </div>
                      <div className="text-ui-xs leading-relaxed text-foreground-subtle">
                        {statusDetail}
                      </div>
                    </div>
                    {loading ? (
                      <LoaderCircle className="size-4 animate-spin text-foreground-subtle motion-reduce:animate-none" />
                    ) : (
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        className="shrink-0 gap-1.5 enabled:cursor-pointer"
                        onClick={() => void handleStop()}
                        disabled={status.status === "idle"}
                      >
                        <Unplug className="size-3.5" />
                        {intl.formatMessage({ id: "webRemoteControl.stop" })}
                      </Button>
                    )}
                  </div>
                  {failureDescription ? (
                    <div className="mt-2.5 rounded-lg border border-destructive/20 bg-destructive-surface px-3 py-2 text-ui-xs leading-relaxed text-destructive-surface-foreground">
                      <p>{failureDescription}</p>
                      {status.failure?.message && status.failure.message !== failureDescription ? (
                        <p className="mt-1 opacity-85">{status.failure.message}</p>
                      ) : null}
                    </div>
                  ) : status.error ? (
                    <p className="mt-2.5 text-ui-xs leading-relaxed text-destructive">
                      {status.error}
                    </p>
                  ) : null}
                  <div
                    data-testid="web-remote-control-copy-link-row"
                    className="mt-2.5 flex items-center justify-between gap-2.5 border-t border-border pt-2.5"
                  >
                    <div className="min-w-0 flex-1 text-ui-xs leading-relaxed text-foreground-subtle">
                      {intl.formatMessage({
                        id: "webRemoteControl.copyLink.description",
                      })}
                    </div>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="shrink-0 gap-1.5 enabled:cursor-pointer"
                      onClick={() => void handleCopyLink()}
                      disabled={!effectiveConnectUrl || loading}
                    >
                      <CopyIcon className="size-3.5" />
                      {intl.formatMessage({ id: "webRemoteControl.copyLink" })}
                    </Button>
                  </div>
                </div>

                <div className="flex min-h-0 flex-1 items-center justify-center rounded-xl border border-border bg-surface/50 px-4 py-4">
                  {qrDataUrl ? (
                    <div className="relative rounded-2xl bg-white p-3.5 shadow-[var(--nibi-shadow-card)] ring-1 ring-black/8">
                      <span
                        aria-hidden="true"
                        className="pointer-events-none absolute -top-1 -left-1 size-4 rounded-tl-md border-t-2 border-l-2 border-primary/45"
                      />
                      <span
                        aria-hidden="true"
                        className="pointer-events-none absolute -top-1 -right-1 size-4 rounded-tr-md border-t-2 border-r-2 border-primary/45"
                      />
                      <span
                        aria-hidden="true"
                        className="pointer-events-none absolute -bottom-1 -left-1 size-4 rounded-bl-md border-b-2 border-l-2 border-primary/45"
                      />
                      <span
                        aria-hidden="true"
                        className="pointer-events-none absolute -right-1 -bottom-1 size-4 rounded-br-md border-r-2 border-b-2 border-primary/45"
                      />
                      <img
                        data-testid="web-remote-control-qr-image"
                        src={qrDataUrl}
                        alt={intl.formatMessage({ id: "webRemoteControl.qrAlt" })}
                        className="size-52 max-w-full rounded-md"
                      />
                    </div>
                  ) : (
                    <div className="flex flex-col items-center gap-3 py-8 text-center text-ui-sm text-foreground-subtle">
                      <NibiWorkingIndicator
                        phase="starting"
                        label={intl.formatMessage({
                          id: "webRemoteControl.generating",
                        })}
                      />
                    </div>
                  )}
                </div>
              </section>

              <section className="flex min-h-[340px] flex-col rounded-xl border border-border bg-card p-4">
                <div className="mb-3 flex items-start gap-2.5">
                  <span
                    aria-hidden="true"
                    className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-surface text-foreground-subtle"
                  >
                    <BotIcon className="size-4" />
                  </span>
                  <div className="min-w-0 space-y-0.5">
                    <div className="text-ui-base font-semibold text-foreground">
                      {intl.formatMessage({
                        id: "webRemoteControl.botChannel.title",
                      })}
                    </div>
                    <p className="text-ui-sm leading-relaxed text-foreground-subtle">
                      {intl.formatMessage({
                        id: "webRemoteControl.botChannel.description",
                      })}
                    </p>
                  </div>
                </div>
                <div className="grid min-h-0 flex-1 gap-2.5">
                  {REMOTE_CONTROL_BOT_ENTRIES.map((entry) => {
                    const regionTagLabelId = getBotProviderRegionTagLabelId(entry.provider);

                    return (
                      <button
                        key={entry.provider}
                        type="button"
                        className="group flex min-h-0 cursor-pointer items-center gap-3 rounded-xl border border-border/70 bg-surface/60 px-3 py-2.5 text-left transition-colors hover:border-border-hover hover:bg-surface-hover focus-visible:border-input-border-focused"
                        onClick={() => handleOpenBotEntry(entry.provider)}
                      >
                        <ProviderIcon provider={entry.provider} className="size-10 shrink-0" />
                        <span className="min-w-0 flex-1 space-y-0.5">
                          <span className="flex min-w-0 items-center gap-1.5 text-ui-sm font-semibold text-foreground">
                            <span className="min-w-0 truncate">
                              {intl.formatMessage({
                                id: `webRemoteControl.botChannel.${entry.provider}.title`,
                              })}
                            </span>
                            {regionTagLabelId ? (
                              <span className="inline-flex h-5 shrink-0 items-center rounded-full border border-border bg-card px-2 text-ui-xs font-medium leading-none text-foreground-subtle">
                                {intl.formatMessage({ id: regionTagLabelId })}
                              </span>
                            ) : null}
                          </span>
                          <span className="block text-ui-xs leading-relaxed text-foreground-subtle">
                            {intl.formatMessage({
                              id: `webRemoteControl.botChannel.${entry.provider}.description`,
                            })}
                          </span>
                        </span>
                        <span className="inline-flex shrink-0 items-center gap-0.5 text-ui-xs font-medium text-foreground-subtle transition-colors group-hover:text-primary">
                          {intl.formatMessage({
                            id: "webRemoteControl.botChannel.configure",
                          })}
                          <ChevronRightIcon aria-hidden="true" className="size-3.5" />
                        </span>
                      </button>
                    );
                  })}
                </div>
                <div className="mt-3">
                  <Button
                    type="button"
                    variant="outline"
                    size="default"
                    data-testid="web-remote-control-open-bots"
                    className="h-9 w-full justify-center gap-2 rounded-lg enabled:cursor-pointer"
                    onClick={handleOpenBotsDialog}
                  >
                    <BotIcon className="size-3.5" />
                    {intl.formatMessage({
                      id: "webRemoteControl.botChannel.manageBots",
                    })}
                  </Button>
                </div>
              </section>
            </div>
          </div>
        </DialogContent>
      </Dialog>
      {botsDialogOpen ? (
        <Suspense fallback={null}>
          <LazyBotsDialog
            open={botsDialogOpen}
            onOpenChange={setBotsDialogOpen}
            entryProvider={botEntryProvider}
          />
        </Suspense>
      ) : null}
    </>
  );
});
