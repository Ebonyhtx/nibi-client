import type { FileStat } from "@nibi/shared";

/**
 * ui-file-menu-actions 对外契约：
 * 提供跨桌面/远程/Web 统一的 workspace 文件“另存为”动作与读取限制契约。
 */
export interface FileMenuCopySource {
  /** 读取文件元信息（类型、精确字节长度、mtimeMs），用于分块读取前后一致性校验。 */
  stat(params: { path: string }): Promise<Pick<FileStat, "type" | "size" | "mtimeMs">>;
  /** 按偏移与字节长度分块读取文件原始字节。 */
  readFileRange(params: { path: string; offset: number; length: number }): Promise<Uint8Array>;
}

export interface FileSaveAsMenuItemContractProps {
  /** 要导出的文件绝对或 workspace 相对路径，按所属 Host 语义解析。 */
  path: string;
  workspacePath?: string;
  workspaceIdentity?: string;
  workspaceRemoteSessionId?: string;
  variant?: "context" | "dropdown";
  disabled?: boolean;
}
