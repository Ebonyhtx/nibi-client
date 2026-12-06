// @vitest-environment jsdom

import { readFileSync } from "node:fs";
import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  WebRemoteControlDialog,
  isSameWebRemoteControlTarget,
  isReusableWebRemoteControlSession,
  getWebRemoteControlStatusTagLabel,
} from "@/web-remote-control/index.js";

vi.mock("@/components/ui/button.js", () => ({
  Button: ({ children, ...props }: { children?: ReactNode; [key: string]: unknown }) =>
    createElement("button", props, children),
}));

vi.mock("@/components/ui/dialog.js", () => ({
  Dialog: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  DialogContent: ({
    children,
    className,
    showCloseButton: _showCloseButton,
    ...props
  }: {
    children?: ReactNode;
    className?: string;
    showCloseButton?: boolean;
    [key: string]: unknown;
  }) => createElement("section", { className, ...props }, children),
  DialogDescription: ({ children }: { children?: ReactNode }) => createElement("p", null, children),
  DialogHeader: ({ children, className }: { children?: ReactNode; className?: string }) =>
    createElement("header", { className }, children),
  DialogTitle: ({ children }: { children?: ReactNode }) => createElement("h2", null, children),
}));

const feedbackMocks = vi.hoisted(() => ({
  error: vi.fn(),
  info: vi.fn(),
  warn: vi.fn(),
  toast: vi.fn(),
  requestLoginEntry: vi.fn(),
  setUser: vi.fn(),
  user: null as { id: string; username: string; displayName: string } | null,
  refreshToken: vi.fn(async () => {}),
  logout: vi.fn(async () => {}),
  getActiveProvider: vi.fn(async () => "nibi" as string | null),
}));

vi.mock("@/components/ui/toast.js", () => ({ toast: feedbackMocks.toast }));

vi.mock("@/BotsDialog.js", () => ({
  BotsDialog: () => createElement("div", { "data-testid": "bots-dialog" }),
}));

const platformMock = vi.hoisted(() => ({
  getWebRemoteControlStatus: vi.fn(async () => ({ status: "idle" })),
  startWebRemoteControl: vi.fn(async () => ({ status: "running" })),
  stopWebRemoteControl: vi.fn(async () => {}),
  notifyWebRemoteControlAuthStateChanged: vi.fn(),
}));

vi.mock("@/hooks/usePlatform.js", () => ({
  usePlatform: () => platformMock,
}));

vi.mock("@/hooks/useServices.js", () => ({
  useOptionalServices: () => ({
    oauthService: {
      refreshToken: feedbackMocks.refreshToken,
      logout: feedbackMocks.logout,
      getActiveProvider: feedbackMocks.getActiveProvider,
    },
  }),
  useServices: () => ({
    oauthService: {
      refreshToken: feedbackMocks.refreshToken,
      logout: feedbackMocks.logout,
      getActiveProvider: feedbackMocks.getActiveProvider,
    },
  }),
}));

vi.mock("@/hooks/useOAuth.js", () => ({
  useOAuth: () => ({ activeProvider: null, loadingProviders: false, refreshProviders: vi.fn() }),
}));

vi.mock("@/store/StoreProvider.js", () => ({
  useNibiStore: (
    selector: (state: {
      theme: string;
      user: typeof feedbackMocks.user;
      setUser: typeof feedbackMocks.setUser;
      requestLoginEntry: typeof feedbackMocks.requestLoginEntry;
    }) => unknown,
  ) =>
    selector({
      theme: "nibi-dark",
      user: feedbackMocks.user,
      setUser: feedbackMocks.setUser,
      requestLoginEntry: feedbackMocks.requestLoginEntry,
    }),
}));

const intlMock = vi.hoisted(() => ({
  intl: {
    formatMessage: ({ id }: { id: string }) => id,
  },
}));

vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => intlMock,
}));

vi.mock("@/logger.js", () => ({
  logger: {
    error: feedbackMocks.error,
    info: feedbackMocks.info,
    warn: feedbackMocks.warn,
  },
}));

function readWebRemoteControlDialogSource() {
  // Bugfix: WebRemoteControlDialog 经过 React.memo 包装后，组件 toString() 只会返回 [object Object]。
  // 源码结构守卫需要读取真实文件，才能继续校验复用顺序和确认弹窗保护没有被性能优化绕开。
  return readFileSync("packages/ui/src/web-remote-control/WebRemoteControlDialog.tsx", "utf8");
}

describe("WebRemoteControlDialog layout", () => {
  afterEach(() => {
    cleanup();
    // mockClear 只清调用记录、不清实现：某个用例用 mockResolvedValue 覆盖默认 idle 后，
    // 会污染后续用例。这里重置实现并恢复文件级默认值。
    platformMock.getWebRemoteControlStatus.mockReset();
    platformMock.getWebRemoteControlStatus.mockImplementation(async () => ({ status: "idle" }));
    platformMock.startWebRemoteControl.mockClear();
    platformMock.stopWebRemoteControl.mockClear();
    platformMock.notifyWebRemoteControlAuthStateChanged.mockClear();
    feedbackMocks.error.mockClear();
    feedbackMocks.info.mockClear();
    feedbackMocks.warn.mockClear();
    feedbackMocks.toast.mockClear();
    feedbackMocks.requestLoginEntry.mockClear();
    feedbackMocks.setUser.mockClear();
    feedbackMocks.user = null;
    feedbackMocks.refreshToken.mockReset();
    feedbackMocks.refreshToken.mockImplementation(async () => {});
    feedbackMocks.logout.mockReset();
    feedbackMocks.logout.mockImplementation(async () => {});
    feedbackMocks.getActiveProvider.mockReset();
    feedbackMocks.getActiveProvider.mockImplementation(async () => "nibi");
  });

  it("auth-required 显示登录入口，无二维码、生成中、复制链接或错误toast", async () => {
    // 对话框打开后可能重新同步一次状态（effect 重跑/StrictMode）；只给 Once 时第二次拿到
    // undefined，慢机器上会把已经渲染好的 auth-required 状态覆盖回 idle。
    platformMock.getWebRemoteControlStatus.mockResolvedValue({ status: "auth-required" });
    const onOpenChange = vi.fn();
    const view = render(
      createElement(WebRemoteControlDialog, {
        open: true,
        onOpenChange,
        workspacePath: "/tmp/project",
      }),
    );
    const login = await view.findByRole("button", { name: "webRemoteControl.authRequired.login" });
    expect(view.container.textContent).toContain("webRemoteControl.authRequired.title");
    expect(view.container.textContent).toContain("webRemoteControl.authRequired.description");
    expect(view.container.textContent).not.toContain("webRemoteControl.generating");
    expect(view.queryByTestId("web-remote-control-copy-link-row")).toBeNull();
    expect(view.queryByRole("img")).toBeNull();
    expect(platformMock.startWebRemoteControl).not.toHaveBeenCalled();
    expect(feedbackMocks.toast).not.toHaveBeenCalled();
    fireEvent.click(login);
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(feedbackMocks.requestLoginEntry).toHaveBeenCalledOnce();
  });

  it("左下角仍处于已登录态时，auth-required 会先续期并自动恢复启动远控", async () => {
    feedbackMocks.user = { id: "user-1", username: "admin", displayName: "NIBI Admin" };
    platformMock.getWebRemoteControlStatus.mockResolvedValue({ status: "auth-required" });
    platformMock.startWebRemoteControl.mockResolvedValueOnce({
      status: "running",
      sessionId: "sid-refreshed",
      workspacePath: "/tmp/project",
      qrUrl: "https://nibi.example/remote?sid=sid-refreshed",
    });

    const view = render(
      createElement(WebRemoteControlDialog, {
        open: true,
        onOpenChange: vi.fn(),
        workspacePath: "/tmp/project",
      }),
    );

    await waitFor(() => expect(feedbackMocks.refreshToken).toHaveBeenCalledWith("nibi"));
    await waitFor(() =>
      expect(platformMock.notifyWebRemoteControlAuthStateChanged).toHaveBeenCalledWith({
        state: "signed-in",
      }),
    );
    await waitFor(() => expect(platformMock.startWebRemoteControl).toHaveBeenCalledOnce());
    expect(view.queryByRole("button", { name: "webRemoteControl.authRequired.login" })).toBeNull();
  });

  it("左下角已登录但 refresh_token 已失效时，同步清理假登录态保持两端一致", async () => {
    feedbackMocks.user = { id: "user-1", username: "admin", displayName: "NIBI Admin" };
    feedbackMocks.refreshToken.mockRejectedValueOnce(new Error("invalid_grant"));
    platformMock.getWebRemoteControlStatus.mockResolvedValue({ status: "auth-required" });

    const view = render(
      createElement(WebRemoteControlDialog, {
        open: true,
        onOpenChange: vi.fn(),
        workspacePath: "/tmp/project",
      }),
    );

    await view.findByRole("button", { name: "webRemoteControl.authRequired.login" });
    expect(feedbackMocks.logout).toHaveBeenCalledWith("nibi");
    expect(feedbackMocks.setUser).toHaveBeenCalledWith(null);
    expect(platformMock.startWebRemoteControl).not.toHaveBeenCalled();
  });
  it("启动因缺少JWT失败时读取main的auth-required状态，不展示失败toast", async () => {
    platformMock.getWebRemoteControlStatus
      .mockResolvedValueOnce({ status: "idle" })
      .mockResolvedValueOnce({ status: "auth-required" });
    platformMock.startWebRemoteControl.mockRejectedValueOnce(new Error("auth-required"));
    const view = render(
      createElement(WebRemoteControlDialog, {
        open: true,
        onOpenChange: vi.fn(),
        workspacePath: "/tmp/project",
      }),
    );
    await view.findByRole("button", { name: "webRemoteControl.authRequired.login" });
    expect(feedbackMocks.toast).not.toHaveBeenCalled();
  });
  it("treats native start cancellation as idle without failure UI", async () => {
    platformMock.startWebRemoteControl.mockResolvedValueOnce({ status: "cancelled" });

    const view = render(
      createElement(WebRemoteControlDialog, {
        open: true,
        onOpenChange: vi.fn(),
        workspacePath: "/tmp/project",
      }),
    );

    await waitFor(() => expect(platformMock.startWebRemoteControl).toHaveBeenCalledOnce());
    expect(view.container.textContent).toContain("webRemoteControl.statusDetail.idle");
    expect(feedbackMocks.toast).not.toHaveBeenCalled();
    expect(feedbackMocks.error).not.toHaveBeenCalled();
  });

  it("仅在 workspace 与 remoteSessionId 都匹配时复用远控状态", () => {
    expect(
      isSameWebRemoteControlTarget(
        {
          status: "running",
          sessionId: "sid-1",
          workspacePath: "/tmp/workspace-a",
        },
        "/tmp/workspace-b",
      ),
    ).toBe(false);

    expect(
      isSameWebRemoteControlTarget(
        {
          status: "running",
          sessionId: "sid-1",
          workspacePath: "/tmp/workspace-a",
          remoteSessionId: "remote-a",
        },
        "/tmp/workspace-a",
        undefined,
        "remote-b",
      ),
    ).toBe(false);

    expect(
      isSameWebRemoteControlTarget(
        {
          status: "running",
          sessionId: "sid-1",
          workspacePath: "/tmp/workspace-a",
          workspaceIdentity: "ssh://host/repo",
          remoteSessionId: "remote-a",
        },
        "/tmp/any-local-path",
        "ssh://host/repo",
        "remote-a",
      ),
    ).toBe(true);
  });

  it("复用已有 window 级远控会话时不要求 workspace 匹配", () => {
    expect(
      isReusableWebRemoteControlSession({
        status: "active",
        sessionId: "sid-1",
        mobileConnected: true,
        workspacePath: "/tmp/workspace-a",
      }),
    ).toBe(true);

    expect(
      isReusableWebRemoteControlSession({
        status: "idle",
      }),
    ).toBe(false);

    expect(
      isReusableWebRemoteControlSession({
        status: "error",
        sessionId: "sid-1",
        mobileConnected: true,
        workspacePath: "/tmp/workspace-a",
      }),
    ).toBe(false);

    expect(
      isReusableWebRemoteControlSession({
        status: "running",
        sessionId: "sid-1",
        mobileConnected: false,
        workspacePath: "/tmp/workspace-a",
      }),
    ).toBe(false);
  });

  it("打开弹层时先复用已连接手机的 window 会话再考虑重新 start", () => {
    const source = readWebRemoteControlDialogSource();
    const reuseIndex = source.indexOf("isReusableWebRemoteControlSession(currentStatus)");
    const startIndex = source.indexOf("platform.startWebRemoteControl");
    const pollReuseIndex = source.indexOf("isReusableWebRemoteControlSession(nextStatus)");

    expect(reuseIndex).toBeGreaterThan(-1);
    expect(startIndex).toBeGreaterThan(-1);
    expect(reuseIndex).toBeLessThan(startIndex);
    expect(pollReuseIndex).toBeGreaterThan(-1);
  });

  it("renders phone QR and bot channel entry cards in the remote control dialog", () => {
    const html = renderToStaticMarkup(
      createElement(WebRemoteControlDialog, {
        open: true,
        onOpenChange: vi.fn(),
        workspacePath: "/tmp/project",
      }),
    );

    expect(html).toContain('data-testid="web-remote-control-main-grid"');
    expect(html).toContain("webRemoteControl.mobileQr.title");
    expect(html).toContain("webRemoteControl.botChannel.title");
    expect(html).toContain("webRemoteControl.botChannel.weixin.title");
    expect(html).toContain("webRemoteControl.botChannel.feishu.title");
    expect(html).toContain("webRemoteControl.botChannel.lark.title");
    expect(html).toContain("webRemoteControl.botChannel.telegram.title");
    expect(html).toContain("login.oauth.regionTag.bigmodel");
    expect(html).toContain("login.oauth.regionTag.zai");
    expect(html).toContain('data-testid="web-remote-control-open-bots"');
    expect(html).toContain("webRemoteControl.botChannel.manageBots");

    const larkIndex = html.indexOf("webRemoteControl.botChannel.lark.title");
    const larkTagIndex = html.indexOf("login.oauth.regionTag.zai");
    const telegramIndex = html.indexOf("webRemoteControl.botChannel.telegram.title");
    const openBotsIndex = html.indexOf('data-testid="web-remote-control-open-bots"');
    expect(larkTagIndex).toBeGreaterThan(larkIndex);
    expect(larkTagIndex).toBeLessThan(telegramIndex);
    expect(telegramIndex).toBeGreaterThan(larkIndex);
    expect(openBotsIndex).toBeGreaterThan(telegramIndex);
  });

  it("merges status and copy link inside the Scan from phone card", () => {
    const html = renderToStaticMarkup(
      createElement(WebRemoteControlDialog, {
        open: true,
        onOpenChange: vi.fn(),
        workspacePath: "/tmp/project",
      }),
    );

    const scanCardIndex = html.indexOf('data-testid="web-remote-control-scan-card"');
    const connectionCardIndex = html.indexOf('data-testid="web-remote-control-connection-card"');
    const copyLinkIndex = html.indexOf('data-testid="web-remote-control-copy-link-row"');
    const botChannelIndex = html.indexOf("webRemoteControl.botChannel.title");

    expect(scanCardIndex).toBeGreaterThan(-1);
    expect(connectionCardIndex).toBeGreaterThan(scanCardIndex);
    expect(copyLinkIndex).toBeGreaterThan(connectionCardIndex);
    expect(copyLinkIndex).toBeLessThan(botChannelIndex);
    expect(html).toContain('data-testid="web-remote-control-connection-card"');
    expect(html).toContain('data-testid="web-remote-control-copy-link-row"');
    expect(html).toContain("webRemoteControl.statusDetail.idle");
    expect(html).toContain("webRemoteControl.copyLink.description");
  });

  it("V2弹窗只保留复制链接，移除刷新二维码入口", () => {
    const html = renderToStaticMarkup(
      createElement(WebRemoteControlDialog, {
        open: true,
        onOpenChange: vi.fn(),
        workspacePath: "/tmp/project",
      }),
    );
    expect(html).toContain("webRemoteControl.copyLink</button>");
    expect(html).not.toContain("webRemoteControl.refreshQr");
  });

  it("uses the paired mobile device name for the status tag instead of session id", () => {
    expect(
      getWebRemoteControlStatusTagLabel(
        {
          status: "active",
          sessionId: "sid-12345678",
          mobileConnected: true,
          mobileDeviceInfo: {
            platform: "web",
            version: "1.7.0",
            name: "mobile-browser",
            browserPlatform: "iPhone",
            updatedAt: 1,
          },
        },
        ({ id }: { id: string }) => id,
      ),
    ).toBe("iPhone");
  });
});
