import { readFile, stat } from "node:fs/promises";
import { join } from "node:path";
import { atomicWritePrivateTextFile, withFileLock } from "@nibi/shared/node";
import {
  botsConfigFileSchema,
  botsStateFileSchema,
  type BotsConfigFile,
  type BotsStateFile,
  type BotContextState,
} from "@nibi/shared";
import { getAppConfigDir } from "../paths.js";
import {
  BOTS_CONFIG_FILE,
  BOTS_LEGACY_CONFIG_FILE,
  BOTS_LEGACY_STATE_FILE,
  BOTS_V2_STATE_FILE,
  BOTS_STATE_FILE,
  createDefaultBotsConfig,
} from "./config.js";
import { importLegacyBotConfig, importLegacyBotState } from "./storageMigration.js";

async function readOptionalJson(path: string): Promise<unknown | undefined> {
  try {
    return JSON.parse(await readFile(path, "utf8"));
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    throw error;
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
      const current = await readOptionalJson(path);
      // 回滚兼容：v3 已存在就只认 v3；损坏时暴露错误，绝不能恢复旧 Bot 或覆盖用户新修改。
      if (current !== undefined) {
        const parsed = botsConfigFileSchema.parse(current);
        if (signature) {
          this.cachedConfig = { path, signature, value: structuredClone(parsed) };
        }
        return parsed;
      }
      const legacy = await readOptionalJson(join(this.configDir, BOTS_LEGACY_CONFIG_FILE));
      const config = botsConfigFileSchema.parse(
        legacy === undefined ? createDefaultBotsConfig() : importLegacyBotConfig(legacy),
      );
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
    const current = await readOptionalJson(path);
    if (current !== undefined) {
      const parsed = botsStateFileSchema.parse(current);
      if (signature) {
        this.cachedState = { path, signature, value: structuredClone(parsed) };
      }
      return parsed;
    }
    const v2 = await readOptionalJson(join(this.configDir, BOTS_V2_STATE_FILE));
    const legacy =
      v2 === undefined ? await readOptionalJson(join(this.configDir, BOTS_LEGACY_STATE_FILE)) : v2;
    const state = botsStateFileSchema.parse(
      legacy === undefined ? { version: 3, bots: {} } : importLegacyBotState(legacy),
    );
    // 在同一文件锁内固定迁移结果；后续登录/套餐变化不再重新解释旧身份。
    await writeJson(path, state);
    this.cachedState = undefined;
    return state;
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
