import { lazy, Suspense, type ReactNode } from "react";
import { AlertDialogHost } from "@/AlertDialogHost.js";
import { ConfirmDialogHost } from "@/ConfirmDialog.js";
import { CuaPermissionObservationAttachment } from "@/cua-permission/CuaPermissionObservationAttachment.js";
import { PluginUiBackgroundHost, PluginUiFollowUpDialogHost } from "@/plugin-ui/index.js";
import { usePreinstalledToolsDialogStore } from "@/preinstalledToolsDialogStore.js";

const LazyPreinstalledToolsDialog = lazy(() =>
  import("@/PreinstalledToolsDialog.js").then((module) => ({
    default: module.PreinstalledToolsDialog,
  })),
);

export function RootShell({ children }: { children: ReactNode }) {
  const preinstalledToolsOpen = usePreinstalledToolsDialogStore((store) => store.open);
  // Web 远控在手机浏览器里不能用固定 100vh，
  // 地址栏收放会让底部输入区被裁到视口外；根节点改用动态视口高度。
  return (
    <div className="relative h-dvh">
      {children}
      <CuaPermissionObservationAttachment />
      <AlertDialogHost />
      <ConfirmDialogHost />
      {/* 预装工具管理页（帮助 → 预装工具）：入口只在桌面端（应用内帮助菜单/原生菜单），
          仅在打开时按需拉取 Dialog 模块。 */}
      {preinstalledToolsOpen ? (
        <Suspense fallback={null}>
          <LazyPreinstalledToolsDialog />
        </Suspense>
      ) : null}
      <PluginUiFollowUpDialogHost />
      <PluginUiBackgroundHost />
    </div>
  );
}
