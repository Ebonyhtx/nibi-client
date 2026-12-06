// @vitest-environment jsdom

import { createElement, type ReactNode } from "react";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NibiAuthWebviewDialog } from "@/login/NibiAuthWebviewDialog.js";

const mocks = vi.hoisted(() => ({
  openExternal: vi.fn(),
  completeOAuthFromWebview: vi.fn(),
  setAuthWebviewTicket: vi.fn(),
  warn: vi.fn(),
}));

vi.mock("@/components/ui/button.js", () => ({
  Button: ({ children, ...props }: { children?: ReactNode; [key: string]: unknown }) =>
    createElement("button", props, children),
}));

vi.mock("@/hooks/usePlatform.js", () => ({
  usePlatform: () => ({
    openExternal: mocks.openExternal,
    completeOAuthFromWebview: mocks.completeOAuthFromWebview,
    setAuthWebviewTicket: mocks.setAuthWebviewTicket,
  }),
}));

vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({
    intl: {
      formatMessage: ({ id }: { id: string }, values?: Record<string, string>) =>
        values?.detail ? `${id}:${values.detail}` : id,
    },
  }),
}));

vi.mock("@/logger.js", () => ({
  logger: {
    warn: mocks.warn,
  },
}));

function dispatchWebviewEvent(
  element: Element,
  type: string,
  detail: Record<string, unknown> = {},
): Event {
  const event = new Event(type, { cancelable: true });
  Object.assign(event, detail);
  act(() => {
    element.dispatchEvent(event);
  });
  return event;
}

describe("NibiAuthWebviewDialog", () => {
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    mocks.openExternal.mockClear();
    mocks.completeOAuthFromWebview.mockClear();
    mocks.setAuthWebviewTicket.mockClear();
    mocks.warn.mockClear();
  });

  it("主文档加载失败时展示可恢复错误页，支持重载与系统浏览器登录（不再白屏卡死）", () => {
    const view = render(
      createElement(NibiAuthWebviewDialog, {
        authorizeUrl: "https://auth.nibistudio.cn/ui/v2/login/login?authRequest=1",
        onCancel: vi.fn(),
      }),
    );

    const webview = view.getByTestId("nibi-auth-webview");
    dispatchWebviewEvent(webview, "did-fail-load", {
      isMainFrame: true,
      errorCode: -107,
      errorDescription: "ERR_SSL_PROTOCOL_ERROR",
      validatedURL: "https://auth.nibistudio.cn/ui/v2/login/login",
    });

    const alert = view.getByTestId("nibi-auth-webview-error");
    expect(alert.textContent).toContain("login.webview.loadFailedTitle");
    expect(alert.textContent).toContain("ERR_SSL_PROTOCOL_ERROR (-107)");
    expect(mocks.warn).toHaveBeenCalledOnce();

    fireEvent.click(view.getByRole("button", { name: "login.webview.openExternal" }));
    expect(mocks.openExternal).toHaveBeenCalledWith(
      "https://auth.nibistudio.cn/ui/v2/login/login?authRequest=1",
    );

    fireEvent.click(view.getByRole("button", { name: "login.webview.retry" }));
    expect(view.queryByTestId("nibi-auth-webview-error")).toBeNull();
  });

  it("ERR_ABORTED (-3) 与子资源失败不误报登录失败，加载超时后提供系统浏览器兜底入口", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const view = render(
      createElement(NibiAuthWebviewDialog, {
        authorizeUrl: "https://auth.nibistudio.cn/oauth/v2/authorize?state=abc",
        onCancel: vi.fn(),
      }),
    );

    const webview = view.getByTestId("nibi-auth-webview");
    dispatchWebviewEvent(webview, "did-fail-load", {
      isMainFrame: true,
      errorCode: -3,
      errorDescription: "ERR_ABORTED",
    });
    dispatchWebviewEvent(webview, "did-fail-load", {
      isMainFrame: false,
      errorCode: -105,
      errorDescription: "ERR_NAME_NOT_RESOLVED",
    });
    expect(view.queryByTestId("nibi-auth-webview-error")).toBeNull();

    act(() => {
      vi.advanceTimersByTime(8_000);
    });
    const slowHint = view.getByTestId("nibi-auth-webview-slow-hint");
    expect(slowHint.textContent).toContain("login.webview.slowHint");

    fireEvent.click(view.getByRole("button", { name: "login.webview.openExternal" }));
    expect(mocks.openExternal).toHaveBeenCalledWith(
      "https://auth.nibistudio.cn/oauth/v2/authorize?state=abc",
    );
  });

  it("拦截 nibi://oauth/callback 时直接回传 Main 完成登录", () => {
    const view = render(
      createElement(NibiAuthWebviewDialog, {
        authorizeUrl: "https://auth.nibistudio.cn/oauth/v2/authorize?state=abc",
        onCancel: vi.fn(),
      }),
    );

    const webview = view.getByTestId("nibi-auth-webview");
    const navEvent = dispatchWebviewEvent(webview, "will-navigate", {
      url: "nibi://oauth/callback?code=c1&state=abc",
    });
    expect(navEvent.defaultPrevented).toBe(true);
    expect(mocks.completeOAuthFromWebview).toHaveBeenCalledWith(
      "nibi://oauth/callback?code=c1&state=abc",
    );
  });
});
