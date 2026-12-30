/**
 * useOAuth —— OAuth 登录流程 hook
 *
 * 仅负责发起登录和 UI 状态管理。
 * OAuth 回调监听在 Root/App 常驻层，不在此 hook 中。
 */
import { useCallback, useEffect, useRef, useState } from "react";
import type { OAuthProviderId, OAuthProviderMeta } from "@nibi/shared";
import { isCredentialDecryptError, resolveSafeTelemetryHostname } from "@nibi/shared";
import { reportAppTelemetryEvent } from "@/lib/appTelemetry.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import type { LoginEntryPurpose } from "@/store/index.js";
import { useNibiStore } from "@/store/StoreProvider.js";
import { logger } from "../logger.js";
import { usePlatform } from "./usePlatform.js";
import { useServices } from "./useServices.js";

type OAuthStatus = "idle" | "waiting" | "error";

/** 用唯一 owner 标识追踪当前持票中的 useOAuth 实例，避免旧弹层卸载清空新登录流程的 ticket。 */
let activeAuthWebviewTicketOwner: symbol | null = null;

/**
 * 登录失败的进程内广播：回调/轮询失败在 Root 常驻层判定，而每个 useOAuth 实例
 * （登录页、会员弹窗等）只看得到自己 startLogin 的本地状态。Root 判定失败后调用
 * notifyOAuthLoginFailed，所有还在 waiting 的实例立即退出等待并显示错误——
 * 否则会员弹窗会在用户拒绝授权/深链丢失时永远转圈。
 */
type OAuthLoginFailureListener = (message: string | null) => void;
const oauthLoginFailureListeners = new Set<OAuthLoginFailureListener>();

export function notifyOAuthLoginFailed(message: string | null = null): void {
  // 复制一份再遍历：监听器可能在遍历期间退订（React effect 清理）。
  for (const listener of Array.from(oauthLoginFailureListeners)) listener(message);
}

function useOAuthLoginFailure(onFailure: (message: string | null) => void): void {
  useEffect(() => {
    oauthLoginFailureListeners.add(onFailure);
    return () => {
      oauthLoginFailureListeners.delete(onFailure);
    };
  }, [onFailure]);
}

export function useOAuth() {
  const { oauthService } = useServices();
  const platform = usePlatform();
  const { intl } = useNibiIntl();
  const [status, setStatus] = useState<OAuthStatus>("idle");
  const [error, setError] = useState<string | null>(null);
  // 本次登录的授权地址：浏览器无法自动打开（无默认浏览器、被安全软件拦截）时，
  // 等待态需要提供手动复制入口，否则用户只能改走 API key 登录。只在 waiting 期间持有。
  const [authorizeUrl, setAuthorizeUrl] = useState<string | null>(null);
  const [providers, setProviders] = useState<OAuthProviderMeta[]>([]);
  const [activeProvider, setActiveProvider] = useState<OAuthProviderId | null>(null);
  const [loadingProviders, setLoadingProviders] = useState(true);
  const [pendingProvider, setPendingProvider] = useState<OAuthProviderId | null>(null);
  // 本次登录是否在客户端内嵌 WebView 打开（桌面主登录页使用；会员/反馈入口仍走系统浏览器）。
  const [webviewMode, setWebviewMode] = useState(false);
  const loginAttemptRef = useRef(0);
  const ticketOwnerRef = useRef<symbol | null>(null);
  // 广播处理器需要读取"当前是否在等待"，state 在回调闭包里会过期；用 ref 镜像。
  const waitingRef = useRef(false);

  const releaseOwnedAuthWebviewTicket = useCallback(() => {
    if (ticketOwnerRef.current && activeAuthWebviewTicketOwner === ticketOwnerRef.current) {
      activeAuthWebviewTicketOwner = null;
      ticketOwnerRef.current = null;
      platform.setAuthWebviewTicket?.("");
    }
  }, [platform]);

  useEffect(() => () => releaseOwnedAuthWebviewTicket(), [releaseOwnedAuthWebviewTicket]);
  const setOAuthPollingActive = useNibiStore((state) => state.setOAuthPollingActive);

  const refreshProviders = useCallback(async () => {
    try {
      setLoadingProviders(true);
      const providerList = await oauthService.getProviders();
      setProviders(providerList);

      try {
        const active = await oauthService.getActiveProvider();
        setActiveProvider(active);
      } catch (err) {
        // 只有本地 OAuth 凭据解密失败才可恢复为未登录态；RPC/存储权限等错误需要走外层错误路径。
        if (!isCredentialDecryptError(err)) {
          throw err;
        }

        // active provider 只是登录态指针，解密失败时服务层会清理 OAuth 凭据。
        // provider 列表仍然可用，不能让用户看到“没有登录渠道”。
        logger.warn("[useOAuth] 加载 active provider 凭据失败，已按未登录处理:", err);
        setActiveProvider(null);
      }
    } catch (err) {
      logger.error("[useOAuth] 加载 provider 列表失败:", err);
      setProviders([]);
      setActiveProvider(null);
    } finally {
      setLoadingProviders(false);
    }
  }, [oauthService]);

  useEffect(() => {
    void refreshProviders();
  }, [refreshProviders]);

  const startLogin = useCallback(
    async (
      provider: OAuthProviderId,
      options: { purpose?: LoginEntryPurpose; mode?: "browser" | "webview" } = {},
    ) => {
      const loginAttempt = ++loginAttemptRef.current;
      // Web 端没有内嵌 WebView 能力；即使调用方请求 webview 也回退系统浏览器。
      const useWebview =
        options.mode === "webview" && Boolean(platform.completeOAuthFromWebview);
      try {
        waitingRef.current = true;
        setStatus("waiting");
        setError(null);
        setWebviewMode(useWebview);
        // 重试/切换渠道时先清掉旧链接，避免等待态短暂展示上一次登录的 authorize URL。
        setAuthorizeUrl(null);
        setPendingProvider(provider);

        const {
          authorizeUrl: startedAuthorizeUrl,
          state,
          provider: startedProvider,
        } = await oauthService.startOAuthWithPolling(provider);

        if (loginAttemptRef.current !== loginAttempt) {
          return;
        }

        // 先拿 10 分钟 ticket 再开 WebView；login-ui 会换 2 小时 Cookie。
        if (useWebview && platform.setAuthWebviewTicket) {
          const { ticket } = await oauthService.createNibiWebviewTicket();
          if (loginAttemptRef.current !== loginAttempt) {
            return;
          }
          const owner = Symbol("auth-webview-ticket");
          ticketOwnerRef.current = owner;
          activeAuthWebviewTicketOwner = owner;
          platform.setAuthWebviewTicket(ticket);
        }

        setAuthorizeUrl(startedAuthorizeUrl);
        platform.registerOAuthState({ state, provider: startedProvider });
        // NIBI 走授权码 + PKCE 回调，不使用后端 polling flow。
        setOAuthPollingActive(false);
        // 桌面主登录页用内嵌 WebView 打开授权页；其他入口保持系统浏览器。
        if (!useWebview) {
          platform.openExternal(startedAuthorizeUrl);
        }
        void reportAppTelemetryEvent(
          platform,
          {
            elementName: "app_login_ck",
            eventRegion: "app",
            eventType: "ck",
            eventExtraDetail: {
              // 授权 URL 含 state/凭据参数；埋点只取 hostname，浏览器仍使用上面的完整地址。
              login_url: resolveSafeTelemetryHostname(startedAuthorizeUrl),
            },
          },
          "useOAuth",
        );

        logger.info("[useOAuth] OAuth 流程已启动，等待浏览器回调", {
          provider: startedProvider,
          purpose: options.purpose ?? "app-login",
        });
      } catch (err) {
        // 旧 init 的失败可能晚于新登录成功返回，不能反向关闭新 flow 的轮询或覆盖 UI。
        if (loginAttemptRef.current !== loginAttempt) {
          return;
        }
        logger.error("[useOAuth] 启动 OAuth 失败:", err);
        waitingRef.current = false;
        setOAuthPollingActive(false);
        setAuthorizeUrl(null);
        setWebviewMode(false);
        setStatus("error");
        // OAuth 启动失败也属于登录失败，不把服务端或平台错误原文展示给用户。
        // 原文通过 i18n 渲染，避免登录页出现 provider/token 等具体失败原因。
        setError(intl.formatMessage({ id: "login.oauth.loginFailure" }));
        setPendingProvider(null);
      }
    },
    [intl, oauthService, platform, setOAuthPollingActive],
  );

  const cancel = useCallback(
    async (provider?: OAuthProviderId) => {
      loginAttemptRef.current += 1;
      waitingRef.current = false;
      releaseOwnedAuthWebviewTicket();
      await oauthService.cancelPending(provider);
      setOAuthPollingActive(false);
      setAuthorizeUrl(null);
      setWebviewMode(false);
      setStatus("idle");
      setError(null);
      setPendingProvider(null);
    },
    [oauthService, releaseOwnedAuthWebviewTicket, setOAuthPollingActive],
  );

  const reset = useCallback(() => {
    waitingRef.current = false;
    releaseOwnedAuthWebviewTicket();
    setAuthorizeUrl(null);
    setWebviewMode(false);
    setStatus("idle");
    setError(null);
    setPendingProvider(null);
  }, [releaseOwnedAuthWebviewTicket]);

  /** 由 Root/App 层的回调监听器调用，更新 UI 状态 */
  const setOAuthError = useCallback(
    (message: string) => {
      waitingRef.current = false;
      releaseOwnedAuthWebviewTicket();
      setAuthorizeUrl(null);
      setWebviewMode(false);
      setStatus("error");
      setError(message);
      setPendingProvider(null);
    },
    [releaseOwnedAuthWebviewTicket],
  );

  // 其他入口判定的登录失败（深链/state 不匹配/用户拒绝/轮询失败）广播到本实例：
  // 只有仍在 waiting 时才接管 UI，避免覆盖用户已经手动重置的状态。
  useOAuthLoginFailure(
    useCallback(
      (message: string | null) => {
        // 只接管仍在等待回调的实例；idle/error 状态不被广播覆盖。
        if (!waitingRef.current) return;
        waitingRef.current = false;
        setAuthorizeUrl(null);
        setWebviewMode(false);
        setStatus("error");
        setError(message ?? intl.formatMessage({ id: "login.oauth.loginFailure" }));
        setPendingProvider(null);
      },
      [intl],
    ),
  );

  const setOAuthSuccess = useCallback(async () => {
    releaseOwnedAuthWebviewTicket();
    setAuthorizeUrl(null);
    setWebviewMode(false);
    setStatus("idle");
    setError(null);
    setPendingProvider(null);
    await refreshProviders();
  }, [refreshProviders, releaseOwnedAuthWebviewTicket]);

  return {
    startLogin,
    cancel,
    reset,
    status,
    error,
    authorizeUrl,
    webviewMode,
    providers,
    activeProvider,
    loadingProviders,
    pendingProvider,
    refreshProviders,
    setOAuthError,
    setOAuthSuccess,
  };
}
