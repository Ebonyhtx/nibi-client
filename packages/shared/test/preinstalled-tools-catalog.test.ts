import { describe, expect, it } from "vitest";
import {
  preinstalledToolEntryFiles,
  preinstalledToolsCatalogFileSchema,
  preinstalledToolsViewStateSchema,
} from "../src/preinstalled-tools/catalog.js";

describe("本地清单 schema（catalog.json）", () => {
  const validFile = {
    schemaVersion: 1,
    tools: [
      {
        toolId: "libreoffice",
        displayName: "LibreOffice",
        version: "25.8.2",
        installDir: "C:/Users/me/AppData/Local/NIBI/libreoffice",
        entries: [{ name: "soffice", target: "C:/Users/me/AppData/Local/NIBI/libreoffice/program/soffice.com" }],
      },
    ],
  };

  it("接受最小合法清单（args/env 缺省为空）", () => {
    const parsed = preinstalledToolsCatalogFileSchema.parse(validFile);
    expect(parsed.tools[0]!.entries[0]!.args).toEqual([]);
    expect(parsed.tools[0]!.entries[0]!.env).toEqual([]);
  });

  it("拒绝未知 schemaVersion / 空 entries / 空 toolId", () => {
    expect(
      preinstalledToolsCatalogFileSchema.safeParse({ ...validFile, schemaVersion: 2 }).success,
    ).toBe(false);
    expect(
      preinstalledToolsCatalogFileSchema.safeParse({
        schemaVersion: 1,
        tools: [{ ...validFile.tools[0], entries: [] }],
      }).success,
    ).toBe(false);
    expect(
      preinstalledToolsCatalogFileSchema.safeParse({
        schemaVersion: 1,
        tools: [{ ...validFile.tools[0], toolId: "" }],
      }).success,
    ).toBe(false);
  });

  it("env 动作闭合 set/default/unset，unset 不带值", () => {
    expect(
      preinstalledToolsCatalogFileSchema.safeParse({
        schemaVersion: 1,
        tools: [
          {
            ...validFile.tools[0],
            entries: [
              {
                name: "soffice",
                target: "soffice",
                env: [{ name: "NIBI_SOFFICE", action: "unset" }],
              },
            ],
          },
        ],
      }).success,
    ).toBe(true);
    expect(
      preinstalledToolsCatalogFileSchema.safeParse({
        schemaVersion: 1,
        tools: [
          {
            ...validFile.tools[0],
            entries: [
              { name: "soffice", target: "soffice", env: [{ name: "X", action: "install" }] },
            ],
          },
        ],
      }).success,
    ).toBe(false);
  });
});

describe("管理面视图 schema（Main → Dialog 快照）", () => {
  it("tools 可为 null（清单不可用的 fail-safe 形态）", () => {
    const parsed = preinstalledToolsViewStateSchema.parse({
      binDir: "C:/d/.nibi/preinstalled-tools/production/bin",
      catalogAvailable: false,
      tools: null,
      unmanagedEntryNames: [],
    });
    expect(parsed.tools).toBeNull();
  });
});

describe("preinstalledToolEntryFiles", () => {
  it("入口文件形态唯一：无扩展名 sh 脚本（POSIX 与 Windows Git Bash 共用）", () => {
    expect(preinstalledToolEntryFiles("soffice")).toEqual(["soffice"]);
  });
});
