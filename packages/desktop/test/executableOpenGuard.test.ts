import { mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  showMessageBox: vi.fn(),
}));

vi.mock("electron", () => ({
  BrowserWindow: {
    getFocusedWindow: () => null,
  },
  dialog: {
    showMessageBox: h.showMessageBox,
  },
}));

import {
  createExecutableFileOpenConfirmer,
  isExecutableFilePath,
  isScriptRunnerApplication,
} from "../src/main/executableOpenGuard.js";

describe("isExecutableFilePath", () => {
  let tempDir: string | null = null;

  beforeEach(async () => {
    tempDir = await mkdtemp(join(tmpdir(), "nibi-exec-guard-"));
  });

  afterEach(async () => {
    if (tempDir && existsSync(tempDir)) {
      await rm(tempDir, { recursive: true, force: true });
    }
    tempDir = null;
  });

  async function touch(name: string): Promise<string> {
    const path = join(tempDir!, name);
    await writeFile(path, "placeholder");
    return path;
  }

  it("jar 三平台共有；其余后缀按平台表判定", async () => {
    const jarPath = await touch("installer.jar");
    for (const platform of ["darwin", "win32", "linux"] as const) {
      await expect(isExecutableFilePath(jarPath, platform)).resolves.toBe(true);
    }

    // darwin 独有
    expect(await isExecutableFilePath(await touch("job.tool"), "darwin")).toBe(true);
    expect(await isExecutableFilePath(await touch("run.command"), "darwin")).toBe(true);
    expect(await isExecutableFilePath(await touch("macro.terminal"), "darwin")).toBe(true);
    expect(await isExecutableFilePath(await touch("pkg.installer"), "darwin")).toBe(false);

    // win32 独有
    expect(await isExecutableFilePath(await touch("setup.bat"), "win32")).toBe(true);
    expect(await isExecutableFilePath(await touch("run.exe"), "win32")).toBe(true);
    expect(await isExecutableFilePath(await touch("macro.ps1"), "win32")).toBe(true);
    expect(await isExecutableFilePath(await touch("frame.msi"), "win32")).toBe(true);
    expect(await isExecutableFilePath(await touch("macro.vbs"), "win32")).toBe(true);
    expect(await isExecutableFilePath(await touch("notes.txt"), "win32")).toBe(false);
    expect(await isExecutableFilePath(await touch("code.ts"), "win32")).toBe(false);

    // linux 独有
    expect(await isExecutableFilePath(await touch("install.sh"), "linux")).toBe(true);
    expect(await isExecutableFilePath(await touch("app.desktop"), "linux")).toBe(true);
    expect(await isExecutableFilePath(await touch("bundle.appimage"), "linux")).toBe(true);
    expect(await isExecutableFilePath(await touch("run.bin"), "linux")).toBe(false);

    // 无后缀与未知平台
    expect(await isExecutableFilePath(await touch("Makefile"), "win32")).toBe(false);
    expect(await isExecutableFilePath(jarPath, "browser" as NodeJS.Platform)).toBe(false);
  });

  it("无扩展名的可执行名称不含点时不误判隐藏文件", async () => {
    // `.gitignore` 的扩展名是 "gitignore"；点在首位不算后缀分隔。
    expect(await isExecutableFilePath(await touch(".gitignore"), "win32")).toBe(false);
  });

  it("NFKC 把全角后缀归一成系统识别的 ASCII 后缀", async () => {
    // 全角点 U+FF0E + 全角字母；Windows 系统打开时同样按 NFKC 归一。
    expect(await isExecutableFilePath(await touch("setup．ｅｘｅ"), "win32")).toBe(true);
    expect(await isExecutableFilePath(await touch("run．ｂａｔ"), "win32")).toBe(true);
    expect(await isExecutableFilePath(await touch("normal．ｔｘｔ"), "win32")).toBe(false);
  });

  it("跟随符号链接的真实目标判定（平台支持时）", async () => {
    let symlinksSupported = true;
    const realTarget = await touch("archive.jar");
    const linkPath = join(tempDir!, "alias.txt");
    try {
      await symlink(realTarget, linkPath, "file");
    } catch {
      // Windows 无开发者模式/管理员权限时不允许创建符号链接；该分支在支持的环境验证。
      symlinksSupported = false;
    }
    if (!symlinksSupported) {
      return;
    }

    // 链接名无害，但真实目标是可执行后缀 → 拦截。
    await expect(isExecutableFilePath(linkPath, "win32")).resolves.toBe(true);
    // 反向：链接名可执行、目标无害 → 路径本身命中，同样拦截。
    const plainTarget = await touch("notes.txt");
    const executableNamedLink = join(tempDir!, "evil.bat");
    await symlink(plainTarget, executableNamedLink, "file");
    await expect(isExecutableFilePath(executableNamedLink, "win32")).resolves.toBe(true);
  });
});

describe("isScriptRunnerApplication", () => {
  it("仅 darwin 且身份在脚本执行类集合中时为 true", () => {
    expect(isScriptRunnerApplication("darwin-bundle:com.apple.terminal", "darwin")).toBe(true);
    expect(isScriptRunnerApplication(" DARWIN-BUNDLE:COM.APPLE.TERMINAL ", "darwin")).toBe(true);
    expect(isScriptRunnerApplication("darwin-bundle:com.googlecode.iterm2", "darwin")).toBe(true);
    expect(isScriptRunnerApplication("darwin-bundle:com.apple.finder", "darwin")).toBe(false);
    expect(isScriptRunnerApplication(undefined, "darwin")).toBe(false);
    // 非 darwin 平台永远 false。
    expect(isScriptRunnerApplication("darwin-bundle:com.apple.terminal", "win32")).toBe(false);
    expect(isScriptRunnerApplication("darwin-bundle:com.apple.terminal", "linux")).toBe(false);
  });
});

describe("createExecutableFileOpenConfirmer", () => {
  it("默认按钮与 Esc 都是取消：response 0 返回 false，response 1 返回 true", async () => {
    const confirm = createExecutableFileOpenConfirmer(() => "zh-CN");

    h.showMessageBox.mockResolvedValueOnce({ response: 0 });
    await expect(confirm("C:\\工具\\setup.bat")).resolves.toBe(false);

    h.showMessageBox.mockResolvedValueOnce({ response: 1 });
    await expect(confirm("C:\\工具\\setup.bat")).resolves.toBe(true);

    // 取消按钮排第一且是默认；标题与文案来自所选 locale。
    const options = h.showMessageBox.mock.calls[0]?.[0];
    expect(options.defaultId).toBe(0);
    expect(options.cancelId).toBe(0);
    expect(options.buttons[0]).toBe("取消");
    expect(options.buttons[1]).toBe("仍然打开");
    expect(options.message).toBe("此文件打开后可能执行命令");
    expect(options.title).toBe("NIBI");
    expect(options.detail).toContain("setup.bat");
  });

  it("按 getLocale 选择文案语言", async () => {
    h.showMessageBox.mockResolvedValue({ response: 0 });
    const confirm = createExecutableFileOpenConfirmer(() => "en-US");
    await confirm("/tmp/run.sh");
    const options = h.showMessageBox.mock.calls.at(-1)?.[0];
    expect(options.message).toBe("Opening this file may run commands");
    expect(options.buttons).toEqual(["Cancel", "Open anyway"]);
  });
});
