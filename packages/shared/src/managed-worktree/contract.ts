// 受管 worktree 共享契约：纯浏览器类型定义。
export interface ManagedWorktreePathParts {
  managedRoot: string;
  bucket: string;
  /** worktree 目录名（= 源仓库 basename）。 */
  name: string;
  /** <managedRoot>/<bucket>/<name> */
  worktreeRoot: string;
  /** 输入路径相对 worktreeRoot 的部分；输入就是根目录时为空串。 */
  relativePath: string;
}

export interface WorkspaceHookTrustIdentityFs {
  readFile(path: string): Promise<string>;
  realpath(path: string): Promise<string>;
  /** 返回 null 表示路径不存在。 */
  stat(path: string): Promise<{ isFile: boolean; isDirectory: boolean } | null>;
}

export interface ResolveWorkspaceHookTrustIdentityInput {
  workspacePath: string;
  workspaceIdentity?: string;
  /** 数据根目录（NIBI_DATA_BASE_DIR 优先，否则 homedir）；受管根目录 = <dataBaseDir>/.nibi/worktrees。 */
  dataBaseDir: string;
}
