import { normalizeUnknownError } from "./errors.js";

export const DATA_BASE_DIR_FORBIDDEN_WINDOWS_INSTALL_DIR_ERROR_CODE =
  "DATA_BASE_DIR_FORBIDDEN_WINDOWS_INSTALL_DIR";

export const DATA_ROOT_RELOCATION_ERROR_CODES = {
  /** 目标已有 machine/credential-v2.key 且内容与源不同。 */
  keyConflict: "DATA_ROOT_RELOCATION_KEY_CONFLICT",
  /** 目标已有数据（v2 非空或结构冲突），拒绝覆盖。 */
  targetNotEmpty: "DATA_ROOT_RELOCATION_TARGET_NOT_EMPTY",
  /** 目标路径落在源数据目录内部（会递归复制）等非法目标。 */
  invalidTarget: "DATA_ROOT_RELOCATION_INVALID_TARGET",
  /** 暂存区凭据无法解密，迁移会让目标根变成不可用凭据。 */
  credentialVerificationFailed: "DATA_ROOT_RELOCATION_CREDENTIAL_VERIFY_FAILED",
} as const;

export type DataRootRelocationErrorCode =
  (typeof DATA_ROOT_RELOCATION_ERROR_CODES)[keyof typeof DATA_ROOT_RELOCATION_ERROR_CODES];

export function getDataRootRelocationErrorCode(
  error: unknown,
): DataRootRelocationErrorCode | undefined {
  const { code, message } = normalizeUnknownError(error);
  // Electron invoke 和 Host 消息可能只保留 Error.message；只识别开头的固定错误码，不匹配路径正文。
  const prefix = message.replace(
    /^(?:Error invoking remote method '[^']+':\s*)?(?:Error:\s*)*/,
    "",
  );
  return (Object.values(DATA_ROOT_RELOCATION_ERROR_CODES) as DataRootRelocationErrorCode[]).find(
    (candidate) => code === candidate || prefix.split(/[\s:]/, 1)[0] === candidate,
  );
}

export function isDataBaseDirForbiddenWindowsInstallDirError(error: unknown): boolean {
  const normalized = normalizeUnknownError(error);
  return (
    normalized.code === DATA_BASE_DIR_FORBIDDEN_WINDOWS_INSTALL_DIR_ERROR_CODE ||
    normalized.message.includes(DATA_BASE_DIR_FORBIDDEN_WINDOWS_INSTALL_DIR_ERROR_CODE)
  );
}
