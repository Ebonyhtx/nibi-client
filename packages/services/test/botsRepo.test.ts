import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { BOTS_CONFIG_FILE, BOTS_STATE_FILE } from "../src/bots/config.js";
import { BotsRepo } from "../src/bots/repo.js";
import { setDataBaseDir } from "../src/paths.js";

describe("BotsRepo", () => {
  let tempDir: string | null = null;

  beforeEach(() => {
    tempDir = mkdtempSync(join(tmpdir(), "nibi-bots-repo-"));
    setDataBaseDir(tempDir);
  });

  afterEach(() => {
    setDataBaseDir(null);
    if (tempDir) {
      rmSync(tempDir, { recursive: true, force: true });
      tempDir = null;
    }
  });

  it("reads legacy bot-state.json but writes bot-state.v3.json", async () => {
    const dataDir = join(tempDir!, ".nibi", "v2");
    mkdirSync(dataDir, { recursive: true });
    writeFileSync(
      join(dataDir, "bot-state.json"),
      `${JSON.stringify({
        version: 2,
        bots: {
          "feishu-1": {
            botId: "feishu-1",
            workspacePath: "/tmp/workspace",
            mode: "draft",
            activeTaskId: null,
            draftOptions: {
              provider: "nibi-agent",
              model: "custom:old-provider:deepseek-v4-flash",
            },
            updatedAt: 1,
          },
        },
      })}\n`,
    );

    const repo = new BotsRepo();

    await expect(repo.readState()).resolves.toMatchObject({
      bots: {
        "feishu-1": {
          draftOptions: {
            modelSelection: {
              providerId: "old-provider",
              modelId: "deepseek-v4-flash",
            },
          },
        },
      },
    });

    await repo.writeState({ version: 3, bots: {} });

    expect(existsSync(join(dataDir, "bot-state.json"))).toBe(true);
    expect(existsSync(join(dataDir, "bot-state.v3.json"))).toBe(true);
    expect(JSON.parse(readFileSync(join(dataDir, "bot-state.json"), "utf-8"))).toMatchObject({
      bots: {
        "feishu-1": {
          draftOptions: {
            model: "custom:old-provider:deepseek-v4-flash",
          },
        },
      },
    });
  });

  it("reports corrupt config with its filename and fingerprint, then recovers after backup", async () => {
    const dataDir = join(tempDir!, ".nibi", "v2");
    mkdirSync(dataDir, { recursive: true });
    const corrupt = '{"version":3,"bots":[';
    writeFileSync(join(dataDir, BOTS_CONFIG_FILE), corrupt);
    const repo = new BotsRepo();

    await expect(repo.readConfig()).rejects.toThrow(
      `Invalid Bot data file "${BOTS_CONFIG_FILE}". Back up and restore it in Bot settings.`,
    );
    const issues = await repo.getStorageIssues();
    expect(issues).toEqual([
      {
        kind: "config",
        filename: BOTS_CONFIG_FILE,
        fingerprint: createHash("sha256").update(corrupt).digest("hex"),
      },
    ]);

    await repo.recoverStorage(issues);

    expect(
      readdirSync(dataDir).some((name) => name.startsWith(`${BOTS_CONFIG_FILE}.corrupt-`)),
    ).toBe(true);
    await expect(repo.readConfig()).resolves.toEqual({ version: 3, bots: [] });
    await expect(repo.getStorageIssues()).resolves.toEqual([]);
  });

  it("rejects recovery when the corrupt file changed after confirmation", async () => {
    const dataDir = join(tempDir!, ".nibi", "v2");
    mkdirSync(dataDir, { recursive: true });
    writeFileSync(join(dataDir, BOTS_STATE_FILE), "{broken");
    const repo = new BotsRepo();
    const [issue] = await repo.getStorageIssues();
    writeFileSync(join(dataDir, BOTS_STATE_FILE), "{broken-again");

    await expect(repo.recoverStorage([issue!])).rejects.toThrow(
      "Bot data changed. Reload Bot settings before restoring.",
    );
    expect(readFileSync(join(dataDir, BOTS_STATE_FILE), "utf-8")).toBe("{broken-again");
  });

  it("rejects invalid recovery requests", async () => {
    const repo = new BotsRepo();
    await expect(repo.recoverStorage([])).rejects.toThrow("Invalid Bot recovery request.");
  });
});
