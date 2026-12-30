// @vitest-environment jsdom
import { renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useProviderAvailabilityLoginEntryGuard } from "@/root/useProviderAvailabilityLoginEntryGuard.js";

describe("useProviderAvailabilityLoginEntryGuard", () => {
  it("首次 Selection 读取失败结束启动等待且不伪装成无 Provider", async () => {
    const setLoginEntryOpen = vi.fn();
    const { result } = renderHook(() =>
      useProviderAvailabilityLoginEntryGuard({
        user: null,
        isRestoringOAuthSession: false,
        settingsLoaded: true,
        providerFamilyDomain: "zai",
        modelSelectionView: null,
        modelSelectionError: new Error("registry unavailable"),
        refreshProviderState: vi.fn(async () => {}),
        readModelSelectionView: vi.fn(),
        setLoginEntryOpen,
      }),
    );

    await waitFor(() => expect(result.current.startupCheckCompleted).toBe(true));
    expect(setLoginEntryOpen).not.toHaveBeenCalled();
  });

  it("等待 Selection View 水合后再判断启动可用性", async () => {
    const setLoginEntryOpen = vi.fn();
    const refreshProviderState = vi.fn(async () => {});
    const view = {
      revision: 1,
      providers: [
        {
          providerId: "registry-provider",
          config: { kind: "api" as const },
          models: [{ modelId: "registry-model", config: {} }],
        },
      ],
    };
    const { rerender } = renderHook(
      (props: { hydrated: boolean }) =>
        useProviderAvailabilityLoginEntryGuard({
          user: null,
          isRestoringOAuthSession: false,
          settingsLoaded: true,
          providerFamilyDomain: "zai",
          modelSelectionView: props.hydrated ? view : null,
          refreshProviderState,
          readModelSelectionView: async () => view,
          setLoginEntryOpen,
        }),
      { initialProps: { hydrated: false } },
    );

    await Promise.resolve();
    expect(setLoginEntryOpen).not.toHaveBeenCalled();

    rerender({ hydrated: true });

    await waitFor(() => expect(setLoginEntryOpen).toHaveBeenCalledWith(false));
    expect(refreshProviderState).not.toHaveBeenCalled();
  });

  it("Selection View 先于应用设置返回时不按空 providerFamilyDomain 误开欢迎页", async () => {
    const setLoginEntryOpen = vi.fn();
    const view = {
      revision: 1,
      providers: [
        {
          providerId: "registry-provider",
          config: { kind: "api" as const },
          models: [{ modelId: "registry-model", config: {} }],
        },
      ],
    };
    const { result, rerender } = renderHook(
      (props: { settingsLoaded: boolean }) =>
        useProviderAvailabilityLoginEntryGuard({
          user: null,
          isRestoringOAuthSession: false,
          settingsLoaded: props.settingsLoaded,
          providerFamilyDomain: props.settingsLoaded ? "zai" : undefined,
          modelSelectionView: view,
          refreshProviderState: vi.fn(async () => {}),
          readModelSelectionView: async () => view,
          setLoginEntryOpen,
        }),
      { initialProps: { settingsLoaded: false } },
    );

    // 桌面 reload 后 Host 是热的，两次往返只差几毫秒且顺序随机。
    // 修复前首次提交后就会按空 providerFamilyDomain 判定并调用 setLoginEntryOpen(true)。
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(result.current.startupCheckCompleted).toBe(false);
    expect(setLoginEntryOpen).not.toHaveBeenCalled();

    rerender({ settingsLoaded: true });

    await waitFor(() => expect(setLoginEntryOpen).toHaveBeenCalledWith(false));
    await waitFor(() => expect(result.current.startupCheckCompleted).toBe(true));
    expect(setLoginEntryOpen).not.toHaveBeenCalledWith(true);
  });

  it("设置读取结束后仍按既有判定决定是否打开登录入口", async () => {
    const setLoginEntryOpen = vi.fn();
    const view = {
      revision: 1,
      providers: [
        {
          providerId: "registry-provider",
          config: { kind: "api" as const },
          models: [{ modelId: "registry-model", config: {} }],
        },
      ],
    };
    const { result } = renderHook(() =>
      useProviderAvailabilityLoginEntryGuard({
        user: null,
        isRestoringOAuthSession: false,
        settingsLoaded: true,
        providerFamilyDomain: undefined,
        modelSelectionView: view,
        refreshProviderState: vi.fn(async () => {}),
        readModelSelectionView: async () => view,
        setLoginEntryOpen,
      }),
    );

    await waitFor(() => expect(result.current.startupCheckCompleted).toBe(true));
    expect(setLoginEntryOpen).toHaveBeenCalledWith(true);
  });
});
