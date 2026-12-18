import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({
  busyFailuresRemaining: 0,
  busyError: null as NodeJS.ErrnoException | null,
}));

vi.mock("node:fs/promises", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:fs/promises")>();
  return {
    ...actual,
    mkdir: vi.fn(async (...args: Parameters<typeof actual.mkdir>) => {
      const isLockDirectoryCreate = args[1] === undefined;
      if (isLockDirectoryCreate && state.busyFailuresRemaining > 0) {
        state.busyFailuresRemaining -= 1;
        throw state.busyError ?? Object.assign(new Error("lock path busy"), { code: "EPERM" });
      }
      return actual.mkdir(...args);
    }),
  };
});

import { acquireFileLock } from "../src/node.js";

const roots: string[] = [];
const originalPlatform = Object.getOwnPropertyDescriptor(process, "platform");

function setPlatform(value: NodeJS.Platform): void {
  Object.defineProperty(process, "platform", { value, configurable: true });
}

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
  state.busyFailuresRemaining = 0;
  state.busyError = null;
  if (originalPlatform) Object.defineProperty(process, "platform", originalPlatform);
});

describe("acquireFileLock Windows busy lock directory", () => {
  it("retries when mkdir reports EPERM while the lock directory is delete-pending", async () => {
    setPlatform("win32");
    const root = mkdtempSync(join(tmpdir(), "nibi-lock-busy-"));
    roots.push(root);
    state.busyFailuresRemaining = 1;

    const release = await acquireFileLock(join(root, "credentials.json"), [1, 1], 10, 1_000);
    await release();
  });

  it("rethrows the original EPERM once maxWaitMs is exhausted", async () => {
    setPlatform("win32");
    const root = mkdtempSync(join(tmpdir(), "nibi-lock-busy-"));
    roots.push(root);
    state.busyFailuresRemaining = Number.POSITIVE_INFINITY;
    state.busyError = Object.assign(new Error("lock path busy"), { code: "EACCES" });

    await expect(
      acquireFileLock(join(root, "credentials.json"), [1, 1], 10, 20),
    ).rejects.toMatchObject({ code: "EACCES", message: "lock path busy" });
  });

  it("keeps throwing permission errors immediately on POSIX", async () => {
    setPlatform("linux");
    const root = mkdtempSync(join(tmpdir(), "nibi-lock-busy-"));
    roots.push(root);
    state.busyFailuresRemaining = 1;

    await expect(
      acquireFileLock(join(root, "credentials.json"), [1, 1], 10, 1_000),
    ).rejects.toMatchObject({
      code: "EPERM",
    });
  });
});
