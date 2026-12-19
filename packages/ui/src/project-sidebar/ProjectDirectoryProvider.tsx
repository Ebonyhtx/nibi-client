import { useSourceServerDisplayNames } from "@/hooks/useSourceServerDisplayNames.js";
import { useSettings } from "@/hooks/useSettingService.js";
import { useBaseWorkspaceServices } from "@/hooks/useWorkspaceServices.js";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useOptionalPlatform } from "@/hooks/usePlatform.js";
import { countProjectTreeUnreadTasks } from "@/project-sidebar/view.js";
import { useProjectTree } from "@/project-sidebar/useProjectTree.js";
import { useProjectSidebarPreferences } from "@/project-sidebar/useProjectSidebarPreferences.js";
import { useNibiStoreWithDefault } from "@/store/StoreProvider.js";
import { useTaskGroups } from "@/project-sidebar/useTaskGroups.js";
import { selectSortedProjects } from "@/project-sidebar/view.js";
import type { ProjectTaskRef, TaskRevealRequest } from "@/project-sidebar/contract.js";
import { useOptionalTabStore } from "@/store/TabStoreProvider.js";
import { isWorkspaceTab } from "@/store/tabStore.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { matchesRevealTask } from "@/project-sidebar/task-reveal.js";

function useDirectoryState(isDesktop: boolean, hideProjectRowDeviceName: boolean) {
  const result = useProjectTree(isDesktop);
  // 手机有项目目录不代表拥有 Source 管理权限；名称注册表仅在桌面订阅，手机沿用 Host 目录标签。
  const deviceNames = useSourceServerDisplayNames(isDesktop);
  const groups = useTaskGroups(result.factTree);
  const sortedProjects = useMemo(
    () => selectSortedProjects(result.factTree),
    [result.factTree.projects],
  );
  const preferences = useProjectSidebarPreferences(
    sortedProjects,
    result.loading,
    result.availability,
  );
  const [revealRequest, setRevealRequest] = useState<TaskRevealRequest | null>(null);
  const activeWorkspaceTab = useOptionalTabStore(({ activeTabId, tabs: openTabs }) => {
    const tab = openTabs.find((item) => item.id === activeTabId);
    return tab && isWorkspaceTab(tab) ? tab : null;
  });
  const viewRef = useRef(preferences.view);
  useLayoutEffect(() => {
    viewRef.current = preferences.view;
  }, [preferences.view]);
  const isActiveRevealTarget = useCallback(
    (target: ProjectTaskRef) => {
      if (!activeWorkspaceTab) return false;
      const activeTaskId = useNibiSessionStore
        .getState()
        .getWorkspaceState(
          activeWorkspaceTab.workspacePath,
          activeWorkspaceTab.workspaceIdentity,
        ).activeTaskId;
      return Boolean(
        activeTaskId &&
        matchesRevealTask(
          {
            taskId: activeTaskId,
            workspacePath: activeWorkspaceTab.workspacePath,
            workspaceIdentity: activeWorkspaceTab.workspaceIdentity,
          },
          target,
        ),
      );
    },
    [activeWorkspaceTab],
  );
  const finishReveal = useCallback((request: TaskRevealRequest) => {
    setRevealRequest((current) => (current === request ? null : current));
  }, []);
  const revealTask = useCallback(
    (target: ProjectTaskRef, expectedGroupId?: string | null) => {
      // 分屏后台首发或被拒绝的导航不能覆盖当前会话的定位意图。
      if (!isActiveRevealTarget(target) || viewRef.current === "unread") return;
      const request = { target, view: viewRef.current, expectedGroupId };
      setRevealRequest(request);
      // 仅等待分组归属的定位需要组织失败取消；不干扰其他视图已可用的定位。
      if (request.view === "grouped" && expectedGroupId) return () => finishReveal(request);
    },
    [isActiveRevealTarget, finishReveal],
  );
  useLayoutEffect(() => {
    if (!revealRequest) return;
    // 设置页或手机详情可能卸载侧栏；取消资格仍由常驻目录 owner 判断。
    const check = () => {
      if (!isActiveRevealTarget(revealRequest.target) || viewRef.current !== revealRequest.view)
        finishReveal(revealRequest);
    };
    const unsubscribeSessions = useNibiSessionStore.subscribe(check);
    check();
    return () => {
      unsubscribeSessions();
    };
  }, [revealRequest, preferences.view, activeWorkspaceTab, isActiveRevealTarget, finishReveal]);
  const projects = useMemo(() => {
    const sorted = preferences.sort(sortedProjects);
    return [...sorted.filter((p) => p.pinned), ...sorted.filter((p) => !p.pinned)];
  }, [sortedProjects, preferences.order]);
  // Context 不受消费方 memo 保护；父级更新 children 时，等价目录不能再次广播。
  return useMemo(
    () => ({
      ...result,
      preferences,
      projects,
      groups,
      deviceNames,
      revealRequest,
      revealTask,
      finishReveal,
      // 只控制项目行文字；悬停详情仍从 deviceNames/deviceLabel 读取完整设备名。
      hideProjectRowDeviceName,
    }),
    [
      result,
      preferences,
      projects,
      groups,
      deviceNames,
      revealRequest,
      revealTask,
      finishReveal,
      hideProjectRowDeviceName,
    ],
  );
}
const Context = createContext<ReturnType<typeof useDirectoryState> | null>(null);
/** 侧栏和 composer 共享读取与偏好，避免各自订阅后出现两份项目目录。 */
export function ProjectDirectoryProvider({
  children,
  isDesktop = false,
}: {
  children: ReactNode;
  isDesktop?: boolean;
}) {
  const existing = useContext(Context);
  return existing ? children : <DirectoryOwner isDesktop={isDesktop}>{children}</DirectoryOwner>;
}
function DirectoryOwner({ children, isDesktop }: { children: ReactNode; isDesktop: boolean }) {
  const baseServices = useBaseWorkspaceServices();
  const platform = useOptionalPlatform();
  // 测试/嵌入式装配可能没有 settingService 或 PlatformProvider；
  // 此时保持默认显示设备名，不额外发 RPC。
  if (!baseServices.settingService || !platform) {
    return (
      <DirectoryOwnerContent isDesktop={isDesktop} hideProjectRowDeviceName={false}>
        {children}
      </DirectoryOwnerContent>
    );
  }
  return (
    <SettingsAwareDirectoryOwner services={baseServices} isDesktop={isDesktop}>
      {children}
    </SettingsAwareDirectoryOwner>
  );
}

function SettingsAwareDirectoryOwner({
  services,
  children,
  isDesktop,
}: {
  services: ReturnType<typeof useBaseWorkspaceServices>;
  children: ReactNode;
  isDesktop: boolean;
}) {
  // 跟随本机 Host 设置：开关在设置页更新后，同一个 settingsService 快照会立即广播到侧栏。
  const { settings } = useSettings({ services });
  return (
    <DirectoryOwnerContent
      isDesktop={isDesktop}
      hideProjectRowDeviceName={settings?.remoteProjectRowDeviceNameHidden === true}
    >
      {children}
    </DirectoryOwnerContent>
  );
}

function DirectoryOwnerContent({
  children,
  isDesktop,
  hideProjectRowDeviceName,
}: {
  children: ReactNode;
  isDesktop: boolean;
  hideProjectRowDeviceName: boolean;
}) {
  const directory = useDirectoryState(isDesktop, hideProjectRowDeviceName);
  // 任务栏/托盘角标与侧栏蓝点同源：数权威树的未读任务（过滤与 projectHasUnread 一致）。
  // 挂在 Provider owner（Root 顶层，常驻不卸载）而不是 ProjectSidebar：侧栏卸载期间
  // 后台完成的未读变化也要同步到任务栏/托盘。嵌入 pane / 测试环境无 Provider 时跳过。
  const platform = useOptionalPlatform();
  // 任务通知开关同时门控任务栏/托盘角标：关掉通知 = 连常驻提醒一起关闭
  // （同步 0 清空角标），侧栏蓝点作为应用内状态不受影响。
  const notificationEnabled = useNibiStoreWithDefault((state) => state.notificationEnabled, true);
  const unreadTaskCount = useMemo(
    () => countProjectTreeUnreadTasks(directory.tree),
    [directory.tree],
  );
  useEffect(() => {
    platform?.syncWindowUnreadCount(notificationEnabled ? unreadTaskCount : 0);
  }, [platform, notificationEnabled, unreadTaskCount]);
  return <Context.Provider value={directory}>{children}</Context.Provider>;
}
export function useProjectDirectory() {
  const directory = useContext(Context);
  if (!directory) throw new Error("project.directory-provider-required");
  return directory;
}

/** 嵌入式 pane 可无侧栏；完整 Shell 必须使用同一目录 owner。 */
export function useOptionalProjectDirectory() {
  return useContext(Context);
}
