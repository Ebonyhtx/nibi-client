import type { AppSettings, DatabaseMigrationFacts } from "@nibi/shared";
import { mkdir } from "node:fs/promises";
import { dirname } from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";
// 与既有 Repo 一致：避免构建器把 node:sqlite 改写成不存在的 npm sqlite 包。
const { DatabaseSync } = createRequire(import.meta.url)(
  "node:sqlite",
) as typeof import("node:sqlite");
import { TaskIndexRepo } from "#src/session/taskIndexRepo.js";
import { createServiceLogger } from "#src/logger/serviceLogger.js";
import {
  checkTasksIndexIntegrity,
  isNativeTasksStorageCorruption,
} from "#src/project-storage/startup-integrity.js";
import { AutomationRepo } from "#src/session/automationRepo.js";
import {
  runTasksDatabaseMigrations,
  inspectTasksMigrationKind,
} from "#src/session/tasksDatabase/migrations.js";
import {
  markTasksStorageMigrated,
  markTasksStoragePrepared,
} from "#src/session/tasksDatabase/prepared.js";

export type TasksStoragePhase =
  | "checking"
  | "waiting_for_lock"
  | "migrating"
  | "maintaining"
  | "committing"
  | "ready";
const LOCK_WAIT_MS = 60 * 60_000;
const log = createServiceLogger("tasks-storage-startup");
type StorageProgress = (phase: TasksStoragePhase, migration?: DatabaseMigrationFacts) => void;
type ProjectMigrationSettings = Pick<
  AppSettings,
  "lastWorkspaceSession" | "recentProjects" | "sourceServers" | "connectionProfiles"
>;

function waitForTasksStorageLock(db: InstanceType<typeof DatabaseSync>, onWaiting: () => void) {
  const deadline = Date.now() + LOCK_WAIT_MS;
  return async (operation: string | (() => void)) => {
    // 预检前后可分别遇锁；确认迁移后的等待需要重新发布可见状态。
    let waiting = false;
    for (;;) {
      try {
        if (typeof operation === "string") db.exec(operation);
        else operation();
        return;
      } catch (error) {
        const code = (error as { errcode?: number }).errcode;
        if (typeof code !== "number" || (code & 0xff) !== 5) throw error;
        if (Date.now() >= deadline)
          throw Object.assign(new Error("Task storage lock wait expired", { cause: error }), {
            kind: "lock_timeout",
          });
        if (!waiting) {
          waiting = true;
          onWaiting();
        }
        await new Promise<void>((resolve) => setTimeout(resolve, 100));
      }
    }
  };
}

export async function verifyTasksIndexStorageIntegrity(
  path: string,
  report: StorageProgress,
  { waitForLock = true }: { waitForLock?: boolean } = {},
): Promise<boolean> {
  report("checking");
  // 证据只授权核验已有主库。即使主库此时消失，也不允许 SQLite 隐式新建空库。
  const uri = pathToFileURL(path);
  uri.searchParams.set("mode", "rw");
  const db = new DatabaseSync(uri.href);
  let repaired: string[];
  let closeFailure: unknown;
  try {
    db.exec("PRAGMA busy_timeout = 25; PRAGMA trusted_schema = OFF");
    if (waitForLock) {
      const acquire = waitForTasksStorageLock(db, () => report("waiting_for_lock"));
      await acquire("BEGIN IMMEDIATE");
      report("checking");
    } else {
      // 选中迁移凭据校验持有设置锁，不在锁内排队等待其他数据库写者。
      db.exec("BEGIN IMMEDIATE");
    }
    // SQLite 获取写事务时先处理 WAL；不自行删 sidecar，也不备份或替换主库。
    repaired = checkTasksIndexIntegrity(db);
    db.exec("COMMIT");
  } finally {
    // 关闭未提交事务会回滚 REINDEX；close 失败不覆盖首次校验错误。
    try {
      db.close();
    } catch (error) {
      closeFailure = error;
    }
  }
  if (closeFailure) throw closeFailure;
  if (repaired.length)
    log.info("Rebuilt verified task storage secondary indexes", { indexes: repaired });
  return repaired.length > 0;
}

/**
 * 由 Host Worker 调用，SQL 和迁移后修复与旧 Repo 共用，只有获取写锁异步等待。
 *
 * `integrity` 是 Worker 在开库前收集到的证据：`wal` 表示主库旁有 WAL 帧，先核验并
 * 有限重建已知二级索引；`unchecked` 时若迁移阶段撞上 SQLite 原生损坏错误，也先核验一次再重试。
 */
export async function prepareTasksIndexStorage(
  path: string,
  onProgress: StorageProgress,
  settings?: ProjectMigrationSettings,
  options?: {
    /**
     * CLI 会话库路径（`session` 表）。只有调用方能在本机确定它时才传；缺省时启动
     * 自愈只清理 CLI 对账已确认 orphan 的占位行。传 null/undefined 不会读用户库。
     */
    agentSessionDbPath?: string | null;
    /** 开库前的损坏证据：缺省不预先核验（见函数说明）。 */
    integrity?: "unchecked" | "wal" | "checked";
  },
): Promise<void> {
  const integrity = options?.integrity ?? "unchecked";
  if (integrity === "wal") await verifyTasksIndexStorageIntegrity(path, onProgress);
  let migration: DatabaseMigrationFacts | undefined;
  let maintenanceStarted = false;
  const report: StorageProgress = (phase, facts) => {
    if (phase === "maintaining") maintenanceStarted = true;
    // 回调拿到的是当时事实，不共享后续执行会继续递增的内部对象。
    if (facts) migration = { ...facts };
    onProgress(phase, facts ? { ...facts } : undefined);
  };
  try {
    await prepareTasksIndex(path, report, settings, options);
  } catch (error) {
    // 原生损坏错误也是证据。进入维护后可能已有写入，不能只看迁移账本便重放启动。
    if (
      integrity !== "unchecked" ||
      maintenanceStarted ||
      migration?.executedCount ||
      !isNativeTasksStorageCorruption(error)
    )
      throw error;
    if (!(await verifyTasksIndexStorageIntegrity(path, (phase) => report(phase, migration))))
      throw error;
    await prepareTasksIndex(path, report, settings, options);
  }
}

async function prepareTasksIndex(
  path: string,
  report: StorageProgress,
  settings?: ProjectMigrationSettings,
  options?: { agentSessionDbPath?: string | null },
): Promise<void> {
  report("checking");
  await mkdir(dirname(path), { recursive: true });
  const db = new DatabaseSync(path);
  let failure: unknown;
  let dbCloseError: unknown;
  let migration: DatabaseMigrationFacts | undefined;
  try {
    db.exec("PRAGMA busy_timeout = 25");
    db.exec("PRAGMA foreign_keys = ON");
    const acquire = waitForTasksStorageLock(db, () => report("waiting_for_lock", migration));
    await acquire("PRAGMA journal_mode = WAL");
    db.exec("PRAGMA synchronous = NORMAL");
    await acquire(() => {
      migration = { kind: inspectTasksMigrationKind(db), executedCount: 0, committedCount: 0 };
    });
    report("checking", migration);
    await acquire("BEGIN IMMEDIATE");
    await runTasksDatabaseMigrations(db, { transactionOpen: true, migration, onProgress: report });
    // COMMIT 已成功，先发布事实；后续 close 失败不能把已提交误报为未提交。
    report("maintaining", migration);
  } catch (error) {
    failure = error;
    // 失败事实随原异常交给 Worker，不倒退发布 checking/migrating，也不覆盖首因。
    if (migration && error && typeof error === "object") {
      try {
        Object.assign(error, { startupMigration: { ...migration } });
      } catch {
        /* 不可扩展异常仍保留原错误。 */
      }
    }
  } finally {
    try {
      db.close();
    } catch (error) {
      dbCloseError = error;
    }
  }
  if (failure) throw failure;
  if (dbCloseError) throw dbCloseError;
  markTasksStorageMigrated(path);
  const repos = [
    // 启动入口才开启占位行自愈：tasks-index 是全局共享库，惰性副仓库/测试实例不得清理。
    new TaskIndexRepo(
      settings,
      undefined,
      path,
      LOCK_WAIT_MS,
      true,
      options?.agentSessionDbPath ?? null,
    ),
    new AutomationRepo(path, LOCK_WAIT_MS),
  ];
  let preparationFailure: unknown;
  let closeFailure: unknown;
  try {
    // 这些是原本就在初始化时执行的修复，不创建新的迁移或改变已有事务边界。
    for (const repo of repos) await repo.ensureReady();
  } catch (error) {
    preparationFailure = error;
  } finally {
    for (const repo of repos) {
      try {
        repo.close({ throwOnError: true });
      } catch (error) {
        closeFailure ??= error;
      }
    }
  }
  if (preparationFailure) throw preparationFailure;
  if (closeFailure) throw closeFailure;
  markTasksStoragePrepared(path);
  report("ready", migration);
}
