import { create } from "zustand";

/**
 * 预装工具管理页（帮助 → 预装工具）的开关状态。
 *
 * 两个入口共用一个 store：应用内帮助菜单（WorkspaceHelpMenuButton）与原生菜单命令
 * （Main 经 OpenPreinstalledToolsDialog 事件转发，App.tsx 订阅后置 open）。
 * open 变化由挂载的 PreinstalledToolsDialog 消费；数据读取在 Dialog 内按 open 拉起。
 */
interface PreinstalledToolsDialogState {
  open: boolean;
  openDialog: () => void;
  closeDialog: () => void;
}

export const usePreinstalledToolsDialogStore = create<PreinstalledToolsDialogState>((set) => ({
  open: false,
  openDialog: () => set({ open: true }),
  closeDialog: () => set({ open: false }),
}));
