import type {
  WorkspaceHeaderActionSectionProps,
  WorkspaceHeaderState,
  WorkspaceHeaderTitleSectionProps,
} from "./shared.js";

export type {
  WorkspaceHeaderActionSectionProps,
  WorkspaceHeaderReloadSessionOptions,
  WorkspaceHeaderState,
  WorkspaceHeaderTitleSectionProps,
  WorkspaceHeaderVariant,
} from "./shared.js";

/**
 * ui-workspace-header-sections 对外契约：
 * 工作区 Header 的标题/菜单状态控制器与右键菜单 UI 子组件。
 *
 * 调用方（如 `WorkspaceHeaderSections.tsx`）负责传入已解析的 `directoryTarget`，
 * 子模块自身不反向依赖 `project-sidebar`，以免与 `task-row-hover` 形成模块环。
 */
export interface UiWorkspaceHeaderSectionsContract {
  readonly titleProps: WorkspaceHeaderTitleSectionProps;
  readonly actionProps: WorkspaceHeaderActionSectionProps;
  readonly headerState: WorkspaceHeaderState;
}
