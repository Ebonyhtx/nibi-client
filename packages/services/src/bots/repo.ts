import { createHash } from "node:crypto";
import { readFile, stat } from "node:fs/promises";
import { basename, join } from "node:path";
import { ZodError } from "zod";
import { atomicWritePrivateTextFile, backupCorruptFile, withFileLock } from "@nibi/shared/node";
import {
  botsConfigFileSchema,
  botsStateFileSchema,
  type BotsConfigFile,
  type BotsStateFile,
  type BotContextState,
} from "@nibi/shared";
import { createServiceLogger } from "../logger/serviceLogger.js";
import { getAppConfigDir } from "../paths.js";
import type { BotStorageIssue } from "./bots.js";
import {
  BOTS_CONFIG_FILE,
  BOTS_LEGACY_CONFIG_FILE,
  BOTS_LEGACY_STATE_FILE,
  BOTS_V2_STATE_FILE,
  BOTS_STATE_FILE,
  createDefaultBotsConfig,
} from "./config.js";
import { importLegacyBotConfig, importLegacyBotState } from "./storageMigration.js";

const log = createServiceLogger("bots.storage");
const storageFiles = {
  config: [BOTS_CONFIG_FILE, BOTS_LEGACY_CONFIG_FILE],
  state: [BOTS_STATE_FILE, BOTS_V2_STATE_FILE, BOTS_LEGACY_STATE_FILE],
};

class BotStorageCorruptionError extends Error {
  constructor(readonly issue: BotStorageIssue) {
    super(`Invalid Bot data file "${issue.filename}". Back up and restore it in Bot settings.`);
  }
}

function fingerprint(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function parseStorage(kind: BotStorageIssue["kind"], filename: string, value: unknown) {
  if (kind === "config") {
    return botsConfigFileSchema.parse(
      filename === BOTS_CONFIG_FILE ? value : importLegacyBotConfig(value),
    );
  }
  return botsStateFileSchema.parse(
    filename === BOTS_STATE_FILE ? value : importLegacyBotState(value),
  );
}

async function readOptionalJson<T>(
  path: string,
  parse: (value: unknown) => T,
): Promise<T | undefined> {
  let raw: Buffer;
  try {
    raw = await readFile(path);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    throw error;
  }
  try {
    return parse(JSON.parse(raw.toString("utf8")));
  } catch (error) {
    if (!(error instanceof SyntaxError) && !(error instanceof ZodError)) throw error;
    // 原因：直接透传 JSON 错误既不指出损坏文件，又可能把凭据片段带进日志和提示。
    // 只记录文件元数据和调用帧；保留原文件，不清空绑定或回退到旧版数据。
    const filename = basename(path);
    log.error(undefined, "Invalid Bot JSON file", {
      filename,
      sizeBytes: raw.byteLength,
      errorName: error instanceof Error ? error.name : "UnknownError",
      stack:
        error instanceof Error
          ? error.stack
              ?.split("\n")
              .filter((line) => /^\s+at /.test(line))
              .join("\n")
          : undefined,
    });
    throw new BotStorageCorruptionError({
      kind: storageFiles.config.includes(filename) ? "config" : "state",
      filename,
      fingerprint: fingerprint(raw),
    });
  }
}

async function writeJson(path: string, value: unknown): Promise<void> {
  await atomicWritePrivateTextFile(path, `${JSON.stringify(value, null, 2)}\n`);
}

async function readStatSignature(path: string): Promise<string | undefined> {
  try {
    const info = await stat(path, { bigint: true });
    return `${info.dev}:${info.ino}:${info.size}:${info.mtimeNs}:${info.ctimeNs}`;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    throw error;
  }
}

interface CachedJsonFile<T> {
  path: string;
  signature: string;
  value: T;
}

export class BotsRepo {
  private readonly configDir = getAppConfigDir();
  private cachedConfig: CachedJsonFile<BotsConfigFile> | undefined;
  private cachedState: CachedJsonFile<BotsStateFile> | undefined;

  async readConfig(): Promise<BotsConfigFile> {
    const path = join(this.configDir, BOTS_CONFIG_FILE);
    return withFileLock(path, async () => {
      const signature = await readStatSignature(path);
      if (
        signature &&
        this.cachedConfig?.path === path &&
        this.cachedConfig.signature === signature
      ) {
        return structuredClone(this.cachedConfig.value);
      }
      const current = await readOptionalJson(path, botsConfigFileSchema.parse);
      // 回滚兼容：v3 已存在就只认 v3；损坏时暴露错误，绝不能恢复旧 Bot 或覆盖用户新修改。
      if (current !== undefined) {
        if (signature) {
          this.cachedConfig = { path, signature, value: structuredClone(current) };
        }
        return current;
      }
      const legacy = await readOptionalJson(
        join(this.configDir, BOTS_LEGACY_CONFIG_FILE),
        (value) => botsConfigFileSchema.parse(importLegacyBotConfig(value)),
      );
      const config = legacy ?? createDefaultBotsConfig();
      await writeJson(path, config);
      this.cachedConfig = undefined;
      return config;
    });
  }

  async writeConfig(config: BotsConfigFile): Promise<BotsConfigFile> {
    const parsed = botsConfigFileSchema.parse(config);
    const path = join(this.configDir, BOTS_CONFIG_FILE);
    await withFileLock(path, async () => {
      await writeJson(path, parsed);
      const signature = await readStatSignature(path);
      this.cachedConfig = signature
        ? { path, signature, value: structuredClone(parsed) }
        : undefined;
    });
    return parsed;
  }

  async readState(): Promise<BotsStateFile> {
    const path = join(this.configDir, BOTS_STATE_FILE);
    return withFileLock(path, () => this.readStateUnlocked(path));
  }

  private async readStateUnlocked(path: string): Promise<BotsStateFile> {
    const signature = await readStatSignature(path);
    if (signature && this.cachedState?.path === path && this.cachedState.signature === signature) {
      return structuredClone(this.cachedState.value);
    }
    const current = await readOptionalJson(path, botsStateFileSchema.parse);
    if (current !== undefined) {
      if (signature) {
        this.cachedState = { path, signature, value: structuredClone(current) };
      }
      return current;
    }
    const parseLegacy = (value: unknown) => botsStateFileSchema.parse(importLegacyBotState(value));
    const v2 = await readOptionalJson(join(this.configDir, BOTS_V2_STATE_FILE), parseLegacy);
    const legacy =
      v2 === undefined
        ? await readOptionalJson(join(this.configDir, BOTS_LEGACY_STATE_FILE), parseLegacy)
        : v2;
    const state: BotsStateFile = legacy ?? { version: 3, bots: {} };
    // 在同一文件锁内固定迁移结果；后续登录/套餐变化不再重新解释旧身份。
    await writeJson(path, state);
    this.cachedState = undefined;
    return state;
  }

  async getStorageIssues(): Promise<BotStorageIssue[]> {
    const results = await Promise.allSettled([this.readConfig(), this.readState()]);
    return results.flatMap((result) => {
      if (result.status === "fulfilled") return [];
      if (result.reason instanceof BotStorageCorruptionError) return [result.reason.issue];
      // 权限、磁盘和其他 IO 错误不能当作数据损坏而提供重建入口。
      throw result.reason;
    });
  }

  async recoverStorage(issues: BotStorageIssue[]): Promise<void> {
    if (
      !Array.isArray(issues) ||
      issues.length === 0 ||
      issues.length > 2 ||
      issues.some(
        (issue) =>
          !issue ||
          (issue.kind !== "config" && issue.kind !== "state") ||
          typeof issue.filename !== "string" ||
          typeof issue.fingerprint !== "string",
      ) ||
      new Set(issues.map((issue) => issue.kind)).size !== issues.length
    ) {
      throw new Error("Invalid Bot recovery request.");
    }
    // 原因：确认框可能持有旧快照。固定锁顺序，并在锁内核对当前权威文件，不能覆盖后来保存的数据。
    await withFileLock(join(this.configDir, BOTS_CONFIG_FILE), () =>
      withFileLock(join(this.configDir, BOTS_STATE_FILE), async () => {
        for (const expected of issues) {
          const filenames = storageFiles[expected.kind];
          let actual: BotStorageIssue | undefined;
          if (!filenames) throw new Error("Invalid Bot recovery request.");
          for (const filename of filenames) {
            try {
              const value = await readOptionalJson(join(this.configDir, filename), (value) =>
                parseStorage(expected.kind, filename, value),
              );
              if (value !== undefined) break;
            } catch (error) {
              if (!(error instanceof BotStorageCorruptionError)) throw error;
              actual = error.issue;
              break;
            }
          }
          if (
            !actual ||
            actual.filename !== expected.filename ||
            actual.fingerprint !== expected.fingerprint
          ) {
            throw new Error("Bot data changed. Reload Bot settings before restoring.");
          }
        }
        // 所有原件都备份并核验成功后才重建；不删除密钥，也不回读可能过时的旧版身份。
        for (const issue of issues) {
          const backup = await backupCorruptFile(join(this.configDir, issue.filename));
          if (fingerprint(await readFile(backup)) !== issue.fingerprint) {
            throw new Error("Bot backup verification failed. Original data was kept.");
          }
        }
        for (const issue of issues) {
          await writeJson(
            join(this.configDir, storageFiles[issue.kind][0]!),
            issue.kind === "config" ? createDefaultBotsConfig() : { version: 3, bots: {} },
          );
          log.info(undefined, "Restored Bot storage after confirmed backup", {
            filename: issue.filename,
          });
        }
        this.cachedConfig = undefined;
        this.cachedState = undefined;
      }),
    );
  }

  /** 锁覆盖完整读改写，避免两个 Bot 或 provider cursor 覆盖其他 context。 */
  async updateContext(
    botId: string,
    update: (current: BotContextState | undefined) => BotContextState | undefined,
  ): Promise<BotContextState | undefined> {
    const path = join(this.configDir, BOTS_STATE_FILE);
    return withFileLock(path, async () => {
      const state = await this.readStateUnlocked(path);
      const next = update(state.bots[botId]);
      if (next) state.bots[botId] = next;
      else delete state.bots[botId];
      const parsed = botsStateFileSchema.parse(state);
      await writeJson(path, parsed);
      const signature = await readStatSignature(path);
      this.cachedState = signature
        ? { path, signature, value: structuredClone(parsed) }
        : undefined;
      return parsed.bots[botId];
    });
  }

  async writeState(state: BotsStateFile): Promise<BotsStateFile> {
    const parsed = botsStateFileSchema.parse(state);
    const path = join(this.configDir, BOTS_STATE_FILE);
    await withFileLock(path, async () => {
      await writeJson(path, parsed);
      const signature = await readStatSignature(path);
      this.cachedState = signature
        ? { path, signature, value: structuredClone(parsed) }
        : undefined;
    });
    return parsed;
  }
}
