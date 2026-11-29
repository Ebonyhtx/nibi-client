import { describe, expect, it } from "vitest";
import {
  preinstalledToolEntryFiles,
  preinstalledToolEntryRemovalFiles,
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
        entries: [
          {
            name: "soffice",
            target: "C:/Users/me/AppData/Local/NIBI/libreoffice/program/soffice.com",
          },
        ],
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
      cdnConfigured: false,
      tools: null,
      unmanagedEntryNames: [],
    });
    expect(parsed.tools).toBeNull();
  });
});

describe("preinstalledToolEntryFiles / preinstalledToolEntryRemovalFiles", () => {
  it("script 形态：无扩展名 sh 脚本（POSIX 与 Windows Git Bash 共用）", () => {
    expect(preinstalledToolEntryFiles("soffice")).toEqual(["soffice"]);
    expect(preinstalledToolEntryFiles("soffice", "script")).toEqual(["soffice"]);
    expect(preinstalledToolEntryRemovalFiles("soffice", "linux")).toEqual(["soffice"]);
  });
  it("shim 形态：.exe shim 副本 + .shim 配置（Windows 原生入口，上游形态）", () => {
    expect(preinstalledToolEntryFiles("qpdf", "shim")).toEqual(["qpdf.shim", "qpdf.exe"]);
    // 撤入口撤全部形态的并集：混合登记（换形态）不残留旧文件。
    expect(preinstalledToolEntryRemovalFiles("qpdf", "win32")).toEqual([
      "qpdf",
      "qpdf.shim",
      "qpdf.exe",
    ]);
  });
});
