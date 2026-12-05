import type { ReactNode } from "react";
import { LucideProvider } from "lucide-react";
import { AssistantCodeCommentFeatureProvider } from "@/AssistantCodeCommentFeatureProvider.js";
import { MarketingTouchProvider } from "@/components/marketing-touch/MarketingTouchProvider.js";
import { TooltipProvider } from "@/components/ui/tooltip.js";
import { DataSyncDialogProvider } from "@/data-sync/index.js";
import { PlatformProvider } from "@/hooks/usePlatform.js";
import { ServiceProvider } from "@/hooks/useServices.js";
import { ProjectDirectoryProvider } from "@/project-sidebar/index.js";
import { RemoteConnectionProgressProvider } from "@/remote-connection-flow/ui/RemoteConnectionProgress.js";
import { RequestSecurityHost } from "@/request-security-edition/index.js";
import { DiffsWorkerPoolProvider } from "@/root/DiffsWorkerPoolProvider.js";
import type { RootProps } from "@/root/types.js";
import { StoreProvider } from "@/store/StoreProvider.js";
import { TabStoreProvider } from "@/store/TabStoreProvider.js";
import { WebRemoteControlFeatureProvider } from "@/WebRemoteControlFeatureProvider.js";

const DEFAULT_LUCIDE_STROKE_WIDTH = 1.5;

export function RootProviders({ props, children }: { props: RootProps; children: ReactNode }) {
  return (
    <LucideProvider strokeWidth={DEFAULT_LUCIDE_STROKE_WIDTH}>
      {/*
       * 之前通过 lucide.tsx 包装每个图标，把默认 strokeWidth 固定成 1.5。
       * 现在移除包装文件后，如果不在根层统一注入，按钮、列表和工具栏里的 Lucide 图标会回退到 2，
       * 导致同一套 size class 下视觉显得更粗、更挤。这里改用官方 LucideProvider 保持默认值，
       * 同时保留个别图标显式传入 strokeWidth 时的覆盖能力。
       */}
      <TooltipProvider>
        {/*
         * 大会话消息动作里会出现大量 tooltip。Provider 如果跟随每个 tooltip 实例创建，
         * React 点击切换任务时会同步构造数量级相同的 Radix 上下文树；根层共享一次即可保留零延迟配置。
         */}
        <ServiceProvider
          services={props.services}
          composerClientNamespace={props.composerClientNamespace}
        >
          <PlatformProvider platform={props.platform}>
            <StoreProvider
              broadcastService={props.services.broadcastService}
              initialIsRestoringOAuthSession
            >
              <TabStoreProvider>
                <ProjectDirectoryProvider isDesktop={props.isDesktop}>
                  <DiffsWorkerPoolProvider>
                    <WebRemoteControlFeatureProvider enabled={props.webRemoteControlFeatureEnabled}>
                      <AssistantCodeCommentFeatureProvider
                        enabled={props.assistantCodeCommentCardsEnabled}
                      >
                        <RequestSecurityHost />
                        <MarketingTouchProvider desktop={props.isDesktop === true}>
                          <RemoteConnectionProgressProvider>
                            <DataSyncDialogProvider>{children}</DataSyncDialogProvider>
                          </RemoteConnectionProgressProvider>
                        </MarketingTouchProvider>
                        {/* NIBI：上游 RewardsProvider 会打开别家站点，已随「邀请好友」一起移除。 */}
                      </AssistantCodeCommentFeatureProvider>
                    </WebRemoteControlFeatureProvider>
                  </DiffsWorkerPoolProvider>
                </ProjectDirectoryProvider>
              </TabStoreProvider>
            </StoreProvider>
          </PlatformProvider>
        </ServiceProvider>
      </TooltipProvider>
    </LucideProvider>
  );
}
