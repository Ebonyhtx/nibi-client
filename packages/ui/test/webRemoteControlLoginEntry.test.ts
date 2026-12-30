// @vitest-environment jsdom

import { createElement, type ReactNode } from "react";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WebRemoteControlDialog } from "@/web-remote-control/index.js";

const toast = vi.hoisted(() => vi.fn());
const platform = vi.hoisted(() => ({
  getWebRemoteControlStatus: vi.fn(async () => ({ status: "idle" })),
  startWebRemoteControl: vi.fn(async () => ({
    status: "running",
    sessionId: "sid-byo",
    workspacePath: "/project",
    relayUrl: "ws://100.64.0.10:8787/ws2",
    pairingQrUrl: "http://100.64.0.10:8787/remote/v4?sid=sid-byo&ticket=one-time",
    connectUrl: "http://100.64.0.10:8787/remote/v4?sid=sid-byo&ticket=one-time",
  })),
  stopWebRemoteControl: vi.fn(async () => {}),
}));
const intl = vi.hoisted(() => ({
  intl: { formatMessage: ({ id }: { id: string }) => id },
}));

vi.mock("@/hooks/usePlatform.js", () => ({ usePlatform: () => platform }));
vi.mock("@/i18n/IntlProvider.js", () => ({ useNibiIntl: () => intl }));
vi.mock("@/logger.js", () => ({ logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn() } }));
vi.mock("@/components/ui/button.js", () => ({
  Button: ({ children, ...props }: { children?: ReactNode; [key: string]: unknown }) =>
    createElement("button", props, children),
}));
vi.mock("@/components/ui/dialog.js", () => {
  const Wrapper = ({ children }: { children?: ReactNode }) => createElement("div", null, children);
  return {
    Dialog: Wrapper,
    DialogContent: Wrapper,
    DialogDescription: Wrapper,
    DialogHeader: Wrapper,
    DialogTitle: Wrapper,
  };
});
vi.mock("@/components/ui/toast.js", () => ({ toast }));
vi.mock("@/BotsDialog.js", () => ({ BotsDialog: () => null }));
vi.mock("@/BotsDialog/shared.js", () => ({ ProviderIcon: () => null }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
});

it("uses BYO-Relay pairing directly without rendering any central login gate", async () => {
  const view = render(
    createElement(WebRemoteControlDialog, {
      open: true,
      onOpenChange: vi.fn(),
      workspacePath: "/project",
    }),
  );

  const urlInput = (await view.findByTestId("byo-relay-url-input")) as HTMLInputElement;
  const tokenInput = (await view.findByTestId("byo-relay-token-input")) as HTMLInputElement;
  const connectButton = await view.findByTestId("byo-relay-connect-button");

  expect(view.queryByTestId("web-remote-control-login")).toBeNull();

  await waitFor(() => {
    expect(platform.startWebRemoteControl).toHaveBeenCalledTimes(1);
    expect(connectButton.hasAttribute("disabled")).toBe(false);
  });

  fireEvent.change(urlInput, { target: { value: "wss://relay.selfhosted.lan/ws2" } });
  fireEvent.change(tokenInput, { target: { value: "secret-bearer" } });
  fireEvent.click(connectButton);

  await waitFor(() =>
    expect(platform.startWebRemoteControl).toHaveBeenLastCalledWith({
      workspacePath: "/project",
      workspaceIdentity: undefined,
      remoteSessionId: undefined,
      initialTaskId: undefined,
      relayUrl: "wss://relay.selfhosted.lan/ws2",
      relayToken: "secret-bearer",
    }),
  );
  expect(toast).not.toHaveBeenCalled();
});
