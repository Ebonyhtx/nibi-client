// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Component, createElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AppErrorBoundary } from "@/ErrorBoundary.js";
import { logger } from "@/logger.js";

/** 渲染即抛错的子组件：模拟根级 React 子树崩溃。 */
class Bomb extends Component {
  override render(): ReactNode {
    throw new Error("boom");
  }
}

afterEach(() => {
  cleanup();
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

describe("AppErrorBoundary 崩溃重启按钮", () => {
  it("注入 onRestart 的宿主显示「重启应用」按钮", () => {
    const onRestart = vi.fn(async () => undefined);

    render(
      createElement(AppErrorBoundary, { onRestart }, createElement(Bomb)),
    );

    const button = screen.getByTestId("app-error-restart");
    expect(button).toBeTruthy();
    expect(button.textContent).toMatch(/重启应用|Restart app/);
  });

  it("未注入 onRestart 的宿主（web/手机）不显示重启按钮，保留重试/刷新", () => {
    render(createElement(AppErrorBoundary, {}, createElement(Bomb)));

    expect(screen.queryByTestId("app-error-restart")).toBeNull();
    expect(screen.getByRole("button", { name: /重试|Try again/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /刷新应用|Reload app/ })).toBeTruthy();
  });

  it("点击重启按钮恰好调用一次注入的 onRestart", () => {
    const onRestart = vi.fn(async () => undefined);

    render(
      createElement(AppErrorBoundary, { onRestart }, createElement(Bomb)),
    );

    fireEvent.click(screen.getByTestId("app-error-restart"));

    expect(onRestart).toHaveBeenCalledTimes(1);
  });

  it("onRestart 失败时 catch 记日志，不向 React 抛未处理异常", async () => {
    const errorSpy = vi.spyOn(logger, "error").mockImplementation(() => {});
    const onRestart = vi.fn(async () => {
      throw new Error("relaunch channel broken");
    });

    render(
      createElement(AppErrorBoundary, { onRestart }, createElement(Bomb)),
    );

    fireEvent.click(screen.getByTestId("app-error-restart"));
    await Promise.resolve();

    expect(onRestart).toHaveBeenCalledTimes(1);
    expect(errorSpy).toHaveBeenCalledWith(
      "[AppErrorBoundary] restart failed:",
      expect.any(Error),
    );
  });
});
