import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AlertCircleIcon, ExternalLinkIcon, Loader2Icon, RotateCwIcon, XIcon } from "lucide-react";
import { NIBI_MEMBERSHIP_WEBVIEW_PARTITION } from "@nibi/shared";
import { Button } from "@/components/ui/button.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { usePlatform } from "@/hooks/usePlatform.js";
import { logger } from "@/logger.js";

const OAUTH_CALLBACK_PREFIX = "nibi://oauth/callback";
const AUTH_WEBVIEW_SLOW_HINT_MS = 8_000;

interface WebviewLoadErrorState {
  errorCode: number;
  errorDescription: string;
}

/**
 * 客户端内嵌 OAuth WebView：桌面主登录页使用。
 *
 * 授权页仍是 auth.nibistudio.cn（Zitadel + 自建登录 UI），所以注册、登录、邮箱验证、
 * 找回密码全部沿用现有页面；这里只负责把 WebView 拦到的 nibi:// 回调交回 Main，
 * 由 Main 走与系统 deep link 相同的路由，Root 的 OAuth 监听器照常完成登录。
 *
 * partition 复用会员 WebView 的独立分区：继承既有的权限 fail-closed 策略，
 * 又不与内置浏览器共享会话；auth 与站点 Cookie 分域，不会互相顶登录。
 */
export function NibiAuthWebviewDialog({
  authorizeUrl,
  onCancel,
}: {
  authorizeUrl: string;
  onCancel: () => void;
}) {
  const platform = usePlatform();
  const { intl } = useNibiIntl();
  const webviewRef = useRef<ElectronWebviewTag | null>(null);
  const cleanupRef = useRef<(() => void) | null>(null);
  const completedRef = useRef(false);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<WebviewLoadErrorState | null>(null);
  const [attemptKey, setAttemptKey] = useState(0);
  const [slowLoadHint, setSlowLoadHint] = useState(false);

  const openInSystemBrowser = useCallback(() => {
    platform.openExternal(authorizeUrl);
  }, [authorizeUrl, platform]);

  const handleRetryLoad = useCallback(() => {
    completedRef.current = false;
    setLoadError(null);
    setSlowLoadHint(false);
    setLoading(true);
    setAttemptKey((value) => value + 1);
  }, []);

  const complete = useCallback(
    (url: string) => {
      if (completedRef.current) return;
      if (!url.startsWith(OAUTH_CALLBACK_PREFIX)) return;
      completedRef.current = true;
      setLoading(false);
      if (!platform.completeOAuthFromWebview) {
        // Web 端没有内嵌 WebView；桌面端未注入时不应静默卡住。
        return;
      }
      void Promise.resolve(platform.completeOAuthFromWebview(url))
        .then((accepted) => {
          if (accepted === false) {
            completedRef.current = false;
            setLoadError({
              errorCode: -1,
              errorDescription: "OAuth callback was not delivered",
            });
          }
        })
        .catch((error: unknown) => {
          completedRef.current = false;
          setLoadError({
            errorCode: -1,
            errorDescription: error instanceof Error ? error.message : String(error),
          });
        });
    },
    [platform],
  );

  const attachWebview = useCallback(
    (node: ElectronWebviewTag | null) => {
      cleanupRef.current?.();
      cleanupRef.current = null;
      webviewRef.current = node;
      if (!node) return;

      const handleReady = () => {
        setLoading(false);
        setSlowLoadHint(false);
      };
      const handleStart = () => {
        setLoadError(null);
        setLoading(true);
      };
      const handleNavigate = (event: ElectronWebviewNavigationEvent) => {
        if (!event.url.startsWith(OAUTH_CALLBACK_PREFIX)) return;
        event.preventDefault();
        complete(event.url);
      };
      const handleFail = (event: ElectronWebviewDidFailLoadEvent) => {
        if (event.isMainFrame === false) return;
        if (event.validatedURL?.startsWith(OAUTH_CALLBACK_PREFIX)) {
          complete(event.validatedURL);
          return;
        }
        // -3 = ERR_ABORTED：正常跳转/取消中断，不当作登录失败。
        if (event.errorCode === -3) return;
        const description = event.errorDescription?.trim() || `ERR ${event.errorCode}`;
        logger.warn("[NibiAuthWebviewDialog] auth webview failed to load", {
          errorCode: event.errorCode,
          errorDescription: description,
        });
        setLoading(false);
        setSlowLoadHint(false);
        setLoadError({
          errorCode: event.errorCode,
          errorDescription: description,
        });
      };

      node.addEventListener("dom-ready", handleReady);
      node.addEventListener("did-stop-loading", handleReady);
      node.addEventListener("did-start-loading", handleStart);
      node.addEventListener("will-navigate", handleNavigate);
      node.addEventListener("will-redirect", handleNavigate);
      node.addEventListener("did-fail-load", handleFail);
      cleanupRef.current = () => {
        node.removeEventListener("dom-ready", handleReady);
        node.removeEventListener("did-stop-loading", handleReady);
        node.removeEventListener("did-start-loading", handleStart);
        node.removeEventListener("will-navigate", handleNavigate);
        node.removeEventListener("will-redirect", handleNavigate);
        node.removeEventListener("did-fail-load", handleFail);
      };
    },
    [complete],
  );

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented) {
        event.preventDefault();
        onCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onCancel]);

  useEffect(() => {
    completedRef.current = false;
    setLoadError(null);
    setSlowLoadHint(false);
    setLoading(true);
  }, [authorizeUrl]);

  useEffect(() => {
    if (!loading || loadError) {
      setSlowLoadHint(false);
      return;
    }
    const timer = window.setTimeout(() => {
      setSlowLoadHint(true);
    }, AUTH_WEBVIEW_SLOW_HINT_MS);
    return () => window.clearTimeout(timer);
  }, [authorizeUrl, attemptKey, loadError, loading]);

  useEffect(
    () => () => {
      cleanupRef.current?.();
      cleanupRef.current = null;
    },
    [],
  );

  return createPortal(
    <div
      className="fixed inset-0 z-[100] flex items-center justify-center bg-[#12100e]/45 p-4 dark:bg-black/65 supports-[backdrop-filter]:backdrop-blur-[4px]"
      data-testid="nibi-auth-webview-dialog"
    >
      <section
        role="dialog"
        aria-modal="true"
        aria-label={intl.formatMessage({ id: "login.title" })}
        className="flex h-[min(760px,90vh)] w-full max-w-[520px] flex-col overflow-hidden rounded-2xl border border-popover-border/90 bg-popover/96 shadow-[var(--nibi-shadow-popover)] supports-[backdrop-filter]:backdrop-blur-md"
      >
        <header className="flex items-start gap-3 border-b border-border bg-header/80 px-5 py-4">
          <div className="min-w-0 flex-1">
            <h2 className="font-display text-ui-lg font-semibold leading-[1.35] tracking-[-0.01em] text-foreground">
              {intl.formatMessage({ id: "login.title" })}
            </h2>
            <p className="text-ui-sm text-foreground-subtle">
              {intl.formatMessage({ id: "login.oauth.waiting" }, { provider: "NIBI" })}
            </p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon-lg"
            aria-label={intl.formatMessage({ id: "login.oauth.cancel" })}
            onClick={onCancel}
          >
            <XIcon className="size-4" aria-hidden="true" />
          </Button>
        </header>

        <div className="relative min-h-0 flex-1 bg-background">
          {loading ? (
            <div className="absolute inset-0 z-10 flex items-center justify-center bg-background">
              <Loader2Icon
                className="size-5 animate-spin text-foreground-subtle"
                aria-hidden="true"
              />
            </div>
          ) : null}
          {loadError ? (
            <div
              role="alert"
              data-testid="nibi-auth-webview-error"
              className="absolute inset-0 z-20 flex flex-col items-center justify-center gap-4 bg-background px-6 text-center"
            >
              <div className="flex size-11 items-center justify-center rounded-full border border-border bg-card text-foreground-subtle">
                <AlertCircleIcon className="size-5" aria-hidden="true" />
              </div>
              <div className="max-w-sm space-y-1.5">
                <p className="text-ui-base font-medium text-foreground">
                  {intl.formatMessage({ id: "login.webview.loadFailedTitle" })}
                </p>
                <p className="text-ui-sm text-foreground-subtle">
                  {intl.formatMessage(
                    { id: "login.webview.loadFailedDescription" },
                    { detail: `${loadError.errorDescription} (${loadError.errorCode})` },
                  )}
                </p>
              </div>
              <div className="flex flex-wrap items-center justify-center gap-2.5">
                <Button type="button" onClick={handleRetryLoad} className="gap-1.5">
                  <RotateCwIcon className="size-3.5" aria-hidden="true" />
                  {intl.formatMessage({ id: "login.webview.retry" })}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  onClick={openInSystemBrowser}
                  className="gap-1.5"
                >
                  <ExternalLinkIcon className="size-3.5" aria-hidden="true" />
                  {intl.formatMessage({ id: "login.webview.openExternal" })}
                </Button>
              </div>
            </div>
          ) : null}
          <webview
            key={`${authorizeUrl}:${attemptKey}`}
            ref={attachWebview}
            src={authorizeUrl}
            partition={NIBI_MEMBERSHIP_WEBVIEW_PARTITION}
            allowpopups={"" as unknown as boolean}
            className="h-full w-full bg-background"
            data-testid="nibi-auth-webview"
          />
        </div>
        {loading && !loadError && slowLoadHint ? (
          <footer
            data-testid="nibi-auth-webview-slow-hint"
            className="flex items-center justify-between gap-3 border-t border-border bg-header/70 px-5 py-2.5 text-ui-xs text-foreground-subtle"
          >
            <span>{intl.formatMessage({ id: "login.webview.slowHint" })}</span>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={openInSystemBrowser}
              className="shrink-0 gap-1.5"
            >
              <ExternalLinkIcon className="size-3" aria-hidden="true" />
              {intl.formatMessage({ id: "login.webview.openExternal" })}
            </Button>
          </footer>
        ) : null}
      </section>
    </div>,
    document.body,
  );
}
