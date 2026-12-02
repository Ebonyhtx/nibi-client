import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { setDataBaseDir } from "@nibi/services/node";

export function resolveBootstrapSettingsFile(homePath: string = homedir()): string {
  return join(homePath, ".nibi", "v2", "setting.json");
}

export function extractBootstrapDataBaseDir(rawValue: unknown): string | null {
  if (!rawValue || typeof rawValue !== "object") {
    return null;
  }

  const dataBaseDir = (rawValue as { dataBaseDir?: unknown }).dataBaseDir;
  if (typeof dataBaseDir !== "string") {
    return null;
  }

  const trimmed = dataBaseDir.trim();
  return trimmed.length > 0 ? trimmed : null;
}

let cachedEarlyBootstrapSettings:
  | {
      settingsFile: string;
      rawValue: unknown;
    }
  | undefined;

export function readCachedBootstrapSettingsRaw(
  settingsFile: string = resolveBootstrapSettingsFile(),
): unknown {
  if (
    cachedEarlyBootstrapSettings &&
    cachedEarlyBootstrapSettings.settingsFile === settingsFile
  ) {
    return cachedEarlyBootstrapSettings.rawValue;
  }

  let rawValue: unknown = null;
  if (existsSync(settingsFile)) {
    try {
      rawValue = JSON.parse(readFileSync(settingsFile, "utf-8")) as unknown;
    } catch {
      rawValue = null;
    }
  }

  cachedEarlyBootstrapSettings = { settingsFile, rawValue };
  return rawValue;
}

function readBootstrapDataBaseDirFromDisk(
  settingsFile: string = resolveBootstrapSettingsFile(),
): string | null {
  return extractBootstrapDataBaseDir(readCachedBootstrapSettingsRaw(settingsFile));
}

export function applyEarlyDataBaseDirBootstrap(
  rawSettings?: unknown,
): string | null {
  const dataBaseDir =
    rawSettings === undefined
      ? readBootstrapDataBaseDirFromDisk()
      : extractBootstrapDataBaseDir(rawSettings);
  if (dataBaseDir) {
    // 启动早期就把 dataBaseDir 注入进来，避免 logger / crashReporter 先按默认 HOME 建目录，
    // 导致后续再切换到自定义目录时，日志和 crash dump 落在两套路径里。
    setDataBaseDir(dataBaseDir);
  }
  return dataBaseDir;
}
