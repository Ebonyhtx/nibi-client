import { useEffect, useRef } from "react";
import type { IPlatformService } from "@nibi/shared";
import { readRendererLaunchTimings, shouldReportLaunchToInput } from "@/lib/launchToInputReport.js";
import { setSendFunnelArmsReporter } from "@/lib/sendFunnelArmsTelemetry.js";
import { setSessionOpenArmsReporter } from "@/lib/sessionOpenArmsTelemetry.js";
import { reportUiLaunchToInput, setUiPerfArmsReporter } from "@/lib/uiPerfArmsTelemetry.js";
import { setRequestSecurityReporter } from "@/request-security-edition/index.js";
import { setMcpStorePlatform } from "@/store/mcpStore.js";
import {
  disposeConversationTelemetrySupervisors,
  reconcileConversationTelemetryWorkspaceScopes,
} from "@/v4/telemetry/ConversationTelemetryAttachment.js";

export interface UseRootTelemetryAndBridgeEffectsParams {
  platform: IPlatformService;
  isDesktop?: boolean;
  hasCompletedFullRestore: boolean;
  windowWorkspaceTabs: readonly {
    workspacePath: string;
    workspaceIdentity?: string;
    remoteSessionId?: string;
  }[];
  isStartupRenderBlocked: boolean;
  welcomeScreenOpen: boolean;
}

export function useRootTelemetryAndBridgeEffects({
  platform,
  isDesktop,
  hasCompletedFullRestore,
  windowWorkspaceTabs,
  isStartupRenderBlocked,
  welcomeScreenOpen,
}: UseRootTelemetryAndBridgeEffectsParams): void {
  useEffect(() => {
    setRequestSecurityReporter(platform);
    setMcpStorePlatform(platform);
    // 对话 UI perf 只属于 desktop-continuous；Web/mobile 即使能看到权威状态也不装 reporter。
    setUiPerfArmsReporter(isDesktop ? platform : null);
    setSessionOpenArmsReporter(isDesktop ? platform : null);
    // 发送漏斗同理：只在 Electron 桌面端上报，Web/mobile 的 reportArmsCustomEvent 是空实现。
    setSendFunnelArmsReporter(isDesktop ? platform : null);
    return () => {
      setRequestSecurityReporter(null);
      setMcpStorePlatform(null);
      setUiPerfArmsReporter(null);
      setSessionOpenArmsReporter(null);
      setSendFunnelArmsReporter(null);
    };
  }, [isDesktop, platform]);

  useEffect(() => {
    if (
      typeof import.meta === "undefined" ||
      !import.meta.env ||
      import.meta.env.VITE_NIBI_E2E_STORE_BRIDGE !== "1"
    ) {
      return;
    }
    let cancelled = false;
    let dispose: (() => void) | undefined;
    void import("@/v4/telemetry/conversationTelemetryParityE2E.js").then((module) => {
      if (cancelled) return;
      dispose = module.installConversationTelemetryParityE2EBridge({
        platform,
        isDesktop: isDesktop === true,
      });
    });
    return () => {
      cancelled = true;
      dispose?.();
    };
  }, [isDesktop, platform]);

  useEffect(
    () => () => {
      disposeConversationTelemetrySupervisors();
    },
    [],
  );

  useEffect(() => {
    if (!hasCompletedFullRestore) return;
    if (!isDesktop) return;
    // Bug 原因：active-first 的单 workspace 只是 Renderer 首屏投影，若立刻对外同步，
    // 会短暂撤销其他 workspace 的 telemetry scope。完整补齐后才能发布全量集合。
    reconcileConversationTelemetryWorkspaceScopes(
      windowWorkspaceTabs.map((tab) => ({
        workspacePath: tab.workspacePath,
        ...(tab.workspaceIdentity ? { workspaceIdentity: tab.workspaceIdentity } : {}),
        ...(tab.remoteSessionId ? { remoteSessionId: tab.remoteSessionId } : {}),
      })),
    );
  }, [hasCompletedFullRestore, isDesktop, windowWorkspaceTabs]);

  const launchReportedRef = useRef(false);
  useEffect(() => {
    if (
      !shouldReportLaunchToInput({
        isStartupRenderBlocked,
        welcomeScreenOpen,
        alreadyReported: launchReportedRef.current,
      })
    ) {
      return;
    }
    launchReportedRef.current = true;
    const timings = readRendererLaunchTimings();
    if (!timings || !timings.marks) {
      return; // 锚点缺失(非桌面/未注入 marks),整批跳过
    }
    reportUiLaunchToInput({
      marks: timings.marks,
      rendererStart: timings.rendererStart,
      reactCommit: timings.reactCommit,
      inputReady: Date.now(), // T6
      sessionId: `launch-${timings.marks.createdAt}`,
    });
  }, [isStartupRenderBlocked, welcomeScreenOpen]);
}
