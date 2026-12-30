import type { ProjectDataRepositoryContract } from "./data-contract.js";
import type { ProjectTaskRef } from "./project-refs.js";
import type { ProjectWorktreeRepositoryContract } from "./worktree-contract.js";

export type { ProjectDataRepositoryContract } from "./data-contract.js";
export type { ProjectTaskRef } from "./project-refs.js";
export type { ProjectWorktreeRepositoryContract } from "./worktree-contract.js";

export interface ProjectRoot {
  rootPath: string;
  position: number;
  isPrimary: boolean;
}

export interface VirtualProject {
  /** 所属 Host 异步探测的只读投影，不写入项目数据库或远端入口缓存；旧 Server 可省略。 */
  primaryRootStatus?: "available" | "missing" | "unavailable";
  /** 旧 Server 的只读单 root 投影，不是本机持久化项目。 */
  legacySingleRoot?: true;
  /** 旧单 root 按所属 Host 规则派生的目录匹配值；不落库，不改变原 root、项目 ID 或任务 cwd。 */
  directoryMatchPath?: string;
  id: string;
  hostId: string;
  name: string;
  nameOverridden: boolean;
  roots: ProjectRoot[];
  position: number;
  pinned: boolean;
  deleted: boolean;
  createdAt: number;
  updatedAt: number;
}

export type ProjectTask = import("@nibi/shared").NibiTaskMeta & {
  projectId: string | null;
  hostId: string;
  pinned: boolean;
  archived: boolean;
};

export interface ProjectTree {
  legacySingleRoot?: true;
  projects: VirtualProject[];
  tasks: ProjectTask[];
  /** 仅显式请求时返回删除事实；离线缺席不能替代这些引用。 */
  deletedTasks?: Array<ProjectTaskRef & { hostId: string }>;
}

export const LEGACY_SINGLE_ROOT_PROJECT_PREFIX = "legacy-single-root:";

export interface SaveProjectInput {
  id?: string;
  hostId?: string;
  name?: string;
  defaultName?: string;
  roots?: string[];
  primaryRoot?: string;
  pinned?: boolean;
  restoreProjectId?: string;
}

export interface ProjectDirectories {
  workspacePath: string;
  /** 远端装配层登记后的 attachment 身份；执行仍使用 workspacePath。 */
  workspaceIdentity?: string;
  additionalDirectories: string[];
  projectId: string | null;
}

export interface AutoArchiveInput {
  cutoff: number;
  activeTasks: readonly ProjectTaskRef[];
}

export interface ProjectRepositoryContract {
  archiveInactive(input: AutoArchiveInput): ProjectTaskRef[];
  readTree(options?: {
    includeDeleted?: boolean;
    includeDeletedTasks?: boolean;
    includeTasks?: boolean;
  }): ProjectTree;
  saveProject(input: SaveProjectInput): VirtualProject;
  deleteProject(id: string): void;
  initializeProjectRoot(id: string, path: string): VirtualProject;
  moveTask(input: { task: ProjectTaskRef; projectId: string; addMissingRoot?: boolean }): void;
  reorderProjects(ids: string[]): void;
  resolveSessionDirectories(task: ProjectTaskRef): ProjectDirectories;
  reserveCreatedTask(input: {
    task: ProjectTaskRef;
    projectId: string | null;
    additionalDirectories?: string[];
    managedWorktree?: { repoRoot: string; worktreeRoot: string };
    cwd?: string;
    worktreeRoot?: string;
    forkedFromTaskId?: string;
  }): ProjectDirectories;
}

/** 受管 worktree 服务使用的完整 Task 行端口。 */
export type ProjectTaskRepositoryContract = ProjectRepositoryContract &
  ProjectWorktreeRepositoryContract;
