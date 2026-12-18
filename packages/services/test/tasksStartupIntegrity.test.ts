import { existsSync } from "node:fs";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { expect, it } from "vitest";
import {
  checkTasksIndexIntegrity,
  hasTasksIndexWalFrames,
  isNativeTasksStorageCorruption,
} from "../src/project-storage/startup-integrity.js";
import {
  prepareTasksIndexStorage,
  verifyTasksIndexStorageIntegrity,
} from "../src/project-storage/startup.js";

async function withTempDir(run: (dir: string) => Promise<void>): Promise<void> {
  const dir = await mkdtemp(join(tmpdir(), "nibi-startup-integrity-"));
  try {
    await run(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

/** 一个写满 WAL 页结构的假 WAL：头部（魔数+格式+页大小 4096）加一帧的头与页数据。 */
function walWithOneFrame(): Buffer {
  const pageSize = 4096;
  const buffer = Buffer.alloc(32 + 24 + pageSize);
  buffer.writeUInt32BE(0x377f0682, 0);
  buffer.writeUInt32BE(3007000, 4);
  buffer.writeUInt32BE(pageSize, 8);
  return buffer;
}

it("reports whether a WAL beside the task database still has frames", async () => {
  await withTempDir(async (dir) => {
    const path = join(dir, "tasks.sqlite");
    expect(await hasTasksIndexWalFrames(path)).toBe(false);

    await writeFile(path, "main database placeholder");
    await writeFile(`${path}-wal`, Buffer.alloc(32));
    expect(await hasTasksIndexWalFrames(path)).toBe(false);

    await writeFile(`${path}-wal`, walWithOneFrame());
    expect(await hasTasksIndexWalFrames(path)).toBe(true);
  });
});

it("rejects a WAL that has no main database instead of attaching it to a fresh one", async () => {
  await withTempDir(async (dir) => {
    const path = join(dir, "tasks.sqlite");
    await writeFile(`${path}-wal`, Buffer.alloc(32));

    await expect(hasTasksIndexWalFrames(path)).rejects.toMatchObject({ kind: "open_failed" });
  });
});

it("rejects a WAL whose main database is empty", async () => {
  await withTempDir(async (dir) => {
    const path = join(dir, "tasks.sqlite");
    await writeFile(path, Buffer.alloc(0));
    await writeFile(`${path}-wal`, walWithOneFrame());

    await expect(hasTasksIndexWalFrames(path)).rejects.toMatchObject({ kind: "corrupt" });
  });
});

it("recognises native SQLite corruption codes, including through the cause chain", () => {
  expect(isNativeTasksStorageCorruption(Object.assign(new Error("bad"), { errcode: 11 }))).toBe(
    true,
  );
  expect(isNativeTasksStorageCorruption(Object.assign(new Error("bad"), { errcode: 26 }))).toBe(
    true,
  );
  expect(
    isNativeTasksStorageCorruption(
      Object.assign(new Error("wrapped"), { cause: { errcode: 11 | (1 << 8) } }),
    ),
  ).toBe(true);
  expect(isNativeTasksStorageCorruption(Object.assign(new Error("busy"), { errcode: 5 }))).toBe(
    false,
  );
  expect(isNativeTasksStorageCorruption(new Error("plain"))).toBe(false);
});

it("passes a healthy database and refuses to verify an empty one", () => {
  const db = new DatabaseSync(":memory:");
  try {
    expect(() => checkTasksIndexIntegrity(db)).toThrow(/cannot verify an empty database/);
    db.exec("CREATE TABLE tasks(id INTEGER PRIMARY KEY, value TEXT)");
    expect(checkTasksIndexIntegrity(db)).toEqual([]);
  } finally {
    db.close();
  }
});

it("verifies the existing database in place and never creates a missing one", async () => {
  await withTempDir(async (dir) => {
    const path = join(dir, "tasks.sqlite");
    const phases: string[] = [];
    await expect(
      verifyTasksIndexStorageIntegrity(path, (phase) => phases.push(phase)),
    ).rejects.toThrow();
    // 证据只授权核验已有主库：核验失败不能留下一个隐式新建的空库。
    expect(existsSync(path)).toBe(false);
    expect(phases).toContain("checking");

    await prepareTasksIndexStorage(path, () => {});
    expect(await verifyTasksIndexStorageIntegrity(path, () => {})).toBe(false);
  });
});

it("verifies a WAL-backed database before the normal preparation path", async () => {
  await withTempDir(async (dir) => {
    const path = join(dir, "tasks.sqlite");
    await prepareTasksIndexStorage(path, () => {});
    const phases: string[] = [];
    await prepareTasksIndexStorage(path, (phase) => phases.push(phase), undefined, {
      integrity: "wal",
    });
    expect(phases.at(-1)).toBe("ready");
    expect(phases.filter((phase) => phase === "checking").length).toBeGreaterThan(1);
  });
});

it("does not retry startup when the database file is not a SQLite database", async () => {
  await withTempDir(async (dir) => {
    const path = join(dir, "tasks.sqlite");
    const garbage = Buffer.from("this is not a sqlite database");
    await writeFile(path, garbage);
    await expect(prepareTasksIndexStorage(path, () => {})).rejects.toThrow();
    // 损坏不是可重建的二级索引问题：保留原件，不建空库。
    expect(await import("node:fs/promises").then((fs) => fs.readFile(path))).toEqual(garbage);
  });
});
