import { describe, expect, it } from "vitest";
import {
  preinstalledToolEntryFiles,
  preinstalledToolEntryRemovalFiles,
  preinstalledToolInstallOutcomeSchema,
  preinstalledToolInstallProgressSchema,
  preinstalledToolsBuiltinCatalogSchema,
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
  it("tools 可为 null（清单不可用的 fail-safe 形态）；installable 必填（可装区随包静态数据，总是给出）", () => {
    const parsed = preinstalledToolsViewStateSchema.parse({
      binDir: "C:/d/.nibi/preinstalled-tools/production/bin",
      catalogAvailable: false,
      cdnConfigured: false,
      tools: null,
      installable: [],
      unmanagedEntryNames: [],
    });
    expect(parsed.tools).toBeNull();
    expect(parsed.installable).toEqual([]);
    // 缺 installable 的旧快照形状不再合法（Main 与 preload 同步升级，无兼容窗口）。
    expect(
      preinstalledToolsViewStateSchema.safeParse({
        binDir: "C:/d/.nibi/preinstalled-tools/production/bin",
        catalogAvailable: false,
        cdnConfigured: false,
        tools: null,
        unmanagedEntryNames: [],
      }).success,
    ).toBe(false);
  });

  it("可装区条目：status/installable 比对结论与体积元数据", () => {
    const parsed = preinstalledToolsViewStateSchema.parse({
      binDir: "C:/d/.nibi/preinstalled-tools/production/bin",
      catalogAvailable: true,
      cdnConfigured: true,
      tools: [],
      installable: [
        {
          toolId: "qpdf",
          displayName: "qpdf",
          version: "12.4.2",
          resourceId: "qpdf-12.4.2-win32-x64-r1",
          status: "install",
          downloadSizeBytes: 3504653,
          installedSizeBytes: 9270487,
        },
        {
          toolId: "pandoc",
          displayName: "Pandoc",
          version: "3.13",
          resourceId: "pandoc-3.13-win32-x64-r1",
          status: "upToDate",
          downloadSizeBytes: 0,
          installedSizeBytes: 0,
        },
      ],
      unmanagedEntryNames: [],
    });
    expect(parsed.installable).toHaveLength(2);
    expect(parsed.installable[0]?.status).toBe("install");
    expect(parsed.installable[1]?.status).toBe("upToDate");
    expect(
      preinstalledToolsViewStateSchema.safeParse({
        binDir: "x",
        catalogAvailable: true,
        cdnConfigured: true,
        tools: [],
        installable: [{ toolId: "qpdf", displayName: "q", version: "1", resourceId: "r", status: "downgrade", downloadSizeBytes: 0, installedSizeBytes: 0 }],
        unmanagedEntryNames: [],
      }).success,
    ).toBe(false);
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

describe("内置 catalog / 安装事务回执 schema", () => {
  const builtinResource = {
    toolId: "qpdf",
    displayName: "qpdf",
    resourceId: "qpdf-12.4.2-win32-x64-r1",
    version: "12.4.2",
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: 9270487,
    requiredFiles: ["bin/qpdf.exe"],
    rewrite: [{ path: "overlay/pyvenv.cfg", placeholder: "/__nibi_py_install__", mode: "text" }],
    entries: [{ name: "qpdf", target: "bin/qpdf.exe", args: [], env: [] }],
    runtimeChecks: [{ entry: "qpdf", args: ["--version"], expectedOutput: "qpdf version", timeoutMs: 10000 }],
    download: {
      format: "tar.gz",
      sizeBytes: 3504653,
      sha256: "c0d390f4cce9490d060c816163ce9f50d782b1ad5e2d76423dc49548b149db1f",
      path: "preinstalled-tools/qpdf/qpdf-12.4.2-win32-x64-r1.tar.gz",
    },
  };

  it("内置 catalog：资源条目形状（与制作管线 schema.mjs 同形）", () => {
    const parsed = preinstalledToolsBuiltinCatalogSchema.parse([
      { toolId: "qpdf", displayName: "qpdf", resources: [builtinResource] },
    ]);
    expect(parsed[0]?.resources[0]?.download.path).toBe(
      "preinstalled-tools/qpdf/qpdf-12.4.2-win32-x64-r1.tar.gz",
    );
    // download.path 的相对路径约束（不允许 .. 与盘符）与共享归档 schema 一致。
    expect(
      preinstalledToolsBuiltinCatalogSchema.safeParse([
        {
          toolId: "qpdf",
          displayName: "qpdf",
          resources: [
            { ...builtinResource, download: { ...builtinResource.download, path: "../escape.tar.gz" } },
          ],
        },
      ]).success,
    ).toBe(false);
  });

  it("安装回执信封：ok/failed 两形态；失败必须带 phase；进度相位受限", () => {
    expect(
      preinstalledToolInstallOutcomeSchema.parse({
        status: "ok",
        result: {
          toolId: "qpdf",
          version: "12.4.2",
          resourceId: "r1",
          installDir: "C:/d/tools/qpdf/r1",
          entryNames: ["qpdf"],
          entryForm: "shim",
          runtimeChecks: [
            { entry: "qpdf", args: ["--version"], ok: true, exitCode: 0, timedOut: false, durationMs: 12, output: "qpdf version 12.4.2" },
          ],
        },
      }).status,
    ).toBe("ok");
    const failed = preinstalledToolInstallOutcomeSchema.parse({
      status: "failed",
      failure: { phase: "download", kind: "checksum", message: "x" },
    });
    expect(failed.status).toBe("failed");
    expect(
      preinstalledToolInstallOutcomeSchema.safeParse({
        status: "failed",
        failure: { message: "no phase" },
      }).success,
    ).toBe(false);
    expect(
      preinstalledToolInstallProgressSchema.parse({
        toolId: "qpdf",
        phase: "downloading",
        bytes: 12,
        totalBytes: 3504653,
      }).phase,
    ).toBe("downloading");
    expect(
      preinstalledToolInstallProgressSchema.safeParse({ toolId: "qpdf", phase: "flying" }).success,
    ).toBe(false);
  });
});
