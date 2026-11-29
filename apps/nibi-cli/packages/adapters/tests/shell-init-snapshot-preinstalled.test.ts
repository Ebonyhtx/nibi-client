import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  ShellInitSnapshotManager,
  gitBashPreinstalledPathExport,
  withPreinstalledBinFirst,
} from "../src/exec/shell-init-snapshot.js";

/** 桌面 Host 注入形态：哨兵=1，Agent PATH 第一项是预装入口（Windows 分号分隔）。 */
const hostEnv = {
  NIBI_PREINSTALLED_TOOLS_AVAILABLE: "1",
  PATH: "C:\\pre\\bin;C:\\Windows\\System32;C:\\Tools",
};

describe("git bash snapshot with preinstalled bin first", () => {
  it("把 Agent PATH 第一项（Git Bash 形式）提到登录 PATH 最前，其余顺序不变", () => {
    const loginPath = "/home/u/bin:/ucrt64/bin:/usr/bin";
    expect(withPreinstalledBinFirst(loginPath, hostEnv)).toBe(
      "/c/pre/bin:/home/u/bin:/ucrt64/bin:/usr/bin",
    );
  });

  it("大小写不敏感去重：登录 PATH 已含同目录时不重复", () => {
    const loginPath = "/C/PRE/bin:/usr/bin";
    expect(withPreinstalledBinFirst(loginPath, hostEnv)).toBe("/c/pre/bin:/usr/bin");
  });

  it("没有哨兵（远端 / 独立 CLI）不动登录 PATH", () => {
    const loginPath = "/home/u/bin:/usr/bin";
    expect(withPreinstalledBinFirst(loginPath, { PATH: "/c/pre/bin" })).toBe(loginPath);
    expect(withPreinstalledBinFirst("", hostEnv)).toBe("");
  });

  it("无快照退回登录 shell：命令前补一行 export 把入口放回最前", () => {
    expect(gitBashPreinstalledPathExport(hostEnv)).toBe(`export PATH='/c/pre/bin':"$PATH"`);
    expect(gitBashPreinstalledPathExport({ PATH: "/c/pre/bin" })).toBeUndefined();
  });

  it("快照 PATH 固化的是目录顺序：生成的快照文件 export PATH 以 <bin> 开头", async () => {
    const rootDir = await mkdtemp(join(tmpdir(), "nibi-shell-init-snapshot-preinstalled-"));
    // Git Bash 登录 profile 把 ~/bin、/usr/bin 放到 <bin> 之前（上游实测 <bin> 排第 9 项）。
    const execFile = vi.fn(async (_file: string, args: string[]) => {
      if (args.includes('echo "$PATH"')) {
        return { stdout: "/home/u/bin:/ucrt64/bin:/usr/bin\n", stderr: "" };
      }
      const script = args.at(-1) ?? "";
      const match = script.match(/SNAPSHOT_FILE='([^']+)'/u);
      if (!match) throw new Error("missing snapshot path");
      await mkdir(join(match[1], ".."), { recursive: true });
      await writeFile(match[1], "# snapshot\n");
      // fake 不真正跑 bash：把创建脚本 heredoc 里的 export PATH 行照抄进快照文件，
      // 模拟真实脚本 cat >> "$SNAPSHOT_FILE" 的效果。
      const exportLine = script
        .split("\n")
        .find((line) => line.startsWith("export PATH="));
      if (exportLine) await writeFile(match[1], `# snapshot\n${exportLine}\n`);
      return { stdout: "", stderr: "" };
    });
    try {
      const manager = new ShellInitSnapshotManager({ execFile });
      const snapshot = await manager.getOrCreate({
        env: { ...hostEnv, HOME: rootDir },
        rootDir,
        shellDialect: "git-bash",
        shellPath: "C:\\Program Files\\Git\\bin\\bash.exe",
      });
      expect(snapshot).toBeDefined();
      const content = await readFile(snapshot!.path, "utf8");
      const exportLine = content
        .split("\n")
        .find((line) => line.startsWith("export PATH="));
      expect(exportLine).toBeDefined();
      // <bin> 最前，System32 的 find/sort 没有越过 /usr/bin（其余顺序保持登录输出）。
      expect(exportLine).toBe(
        "export PATH='/c/pre/bin:/home/u/bin:/ucrt64/bin:/usr/bin'",
      );
    } finally {
      await rm(rootDir, { recursive: true, force: true });
    }
  });
});
