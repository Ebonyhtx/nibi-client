import { chmod, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { realpath } from "node:fs/promises";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { CoreErrorType } from "@nibi/contracts";
import type { ExecutionPort, ExecutionRequest, ExecutionShellSelection } from "@nibi/contracts";
import { NodeExecutionAdapter } from "../../adapters/src/exec/node-execution-adapter.js";
import {
  analyzeBashCommand,
  directAdbWord,
} from "../src/tool/handlers/bash-command-parser.js";
import { bashHandler } from "../src/tool/handlers/bash.js";
import type { ToolExecutionContext } from "../src/tool/types.js";

type Dialect = ExecutionShellSelection["dialect"];

function selection(dialect: Dialect): ExecutionShellSelection {
  return { dialect, source: "user-config", display: { name: dialect } };
}

function contextWith(
  executionPort: ExecutionPort,
  options: {
    bashShellSelection?: ExecutionShellSelection;
    workingDirectory?: string;
    workspaceRoot?: string;
  } = {},
): ToolExecutionContext {
  return {
    toolCallId: "tool_adb_admission",
    traceId: "trace_adb",
    spanId: "span_adb",
    abortSignal: new AbortController().signal,
    bashShellSelection: options.bashShellSelection ?? selection("posix"),
    executionPort,
    workingDirectory: options.workingDirectory ?? process.cwd(),
    workspaceRoot: options.workspaceRoot ?? process.cwd(),
    sessionId: "sess_adb",
    turnId: "turn_adb",
  };
}

function reachedPort(
  result: { status: "resolved"; path: string } | { status: "workspace" | "missing" },
): { port: ExecutionPort; reached: Error } {
  const reached = new Error("execution reached");
  return {
    reached,
    port: {
      resolveAdbExecutable: vi.fn(async () => result),
      run: vi.fn(async () => {
        throw reached;
      }),
    } as unknown as ExecutionPort,
  };
}

describe("bash adb workspace admission", () => {
  it.each([
    "adb devices",
    "./adb.exe devices",
    "'/workspace/my tools/adb' devices",
    "echo before && ./adb devices",
    "./adb devices | cat",
    "echo before; adb devices",
    "ADB_TRACE=all adb devices",
    "env -u HOME adb devices",
    "sudo -u developer /opt/sdk/adb devices",
    "time -p adb devices",
    "command -- adb devices",
    "exec ./adb.exe devices",
  ])("rejects workspace resolution in posix: %s", async (command) => {
    const { port, reached } = reachedPort({ status: "workspace" });
    for (const run_in_background of [false, true]) {
      await expect(
        bashHandler({ command, run_in_background }, contextWith(port)),
      ).rejects.toMatchObject({
        type: CoreErrorType.PermissionDenied,
        context: { reason: "workspace-adb-blocked" },
      });
    }
    expect(port.resolveAdbExecutable).toHaveBeenCalled();
    expect(port.run).not.toHaveBeenCalled();
    void reached;
  });

  it("pins an allowed adb word to the checked absolute path", async () => {
    const { port, reached } = reachedPort({ status: "resolved", path: "/opt/Android SDK/adb" });
    for (const command of [
      "adb devices",
      "echo ok && '/opt/SDK/adb' devices",
      "env ADB_TRACE=all adb devices",
      "command adb -v",
    ]) {
      await expect(bashHandler({ command }, contextWith(port))).rejects.toBe(reached);
    }
    // 复合命令逐段检查：第一次 resolved、第二次 workspace 时整条拒绝，前段没有执行。
    const mixed = reachedPort({ status: "resolved", path: "/sdk/adb" });
    mixed.port.resolveAdbExecutable = vi
      .fn()
      .mockResolvedValueOnce({ status: "resolved", path: "/sdk/adb" })
      .mockResolvedValueOnce({ status: "workspace" });
    await expect(
      bashHandler({ command: "adb devices; ./adb devices" }, contextWith(mixed.port)),
    ).rejects.toMatchObject({ context: { reason: "workspace-adb-blocked" } });
    expect(mixed.port.run).not.toHaveBeenCalled();
  });

  it("reports missing SDK/PATH without executing a fallback", async () => {
    const { port } = reachedPort({ status: "missing" });
    await expect(bashHandler({ command: "adb devices" }, contextWith(port))).rejects.toMatchObject({
      type: CoreErrorType.ConfigurationError,
      context: { reason: "adb-not-found" },
    });
    expect(port.run).not.toHaveBeenCalled();
  });

  it.each([
    "echo adb ./adb.exe",
    "command -v adb",
    "command -V adb",
    "# adb devices\nprintf ok",
    "./gradlew assembleDebug",
    "pnpm build",
    "python scripts/build.py",
    "printf '%s\\n' 'a & adb shell' > note.txt",
    "cat <<'EOF' > note.txt\nadb devices\nEOF",
    'echo "x & adb devices"',
    'git commit -m "fix & adb devices"',
  ])("keeps quoted or heredoc adb text and lookup-only mentions: %s", async (command) => {
    const reached = new Error("execution reached");
    const port = {
      resolveAdbExecutable: vi.fn(async () => ({ status: "resolved" as const, path: "/opt/adb" })),
      run: vi.fn(async () => {
        throw reached;
      }),
    } as unknown as ExecutionPort;
    await expect(bashHandler({ command }, contextWith(port))).rejects.toBe(reached);
    expect(port.resolveAdbExecutable).not.toHaveBeenCalled();
  });
});

describe("directAdbWord", () => {
  const wordsOf = (command: string) =>
    analyzeBashCommand(command).commands.map((invocation) => invocation.words);

  it("finds the adb command word in the first segment", () => {
    const [words] = wordsOf("adb devices");
    const word = directAdbWord(words!, false, false, "adb devices");
    expect(word).toMatchObject({ value: "adb", start: 0, end: 3 });
  });

  it("follows transparent wrappers and stops at lookup flags", () => {
    expect(directAdbWord(wordsOf("command adb -v")[0]!, false, false, "command adb -v")).toMatchObject(
      { value: "adb" },
    );
    expect(directAdbWord(wordsOf("exec -a name adb shell")[0]!, false, false, "exec -a name adb shell")).toMatchObject(
      { value: "adb" },
    );
    expect(
      directAdbWord(wordsOf("command -v adb")[0]!, false, false, "command -v adb"),
    ).toBeUndefined();
    expect(
      directAdbWord(wordsOf("echo adb ./adb.exe")[0]!, false, false, "echo adb ./adb.exe"),
    ).toBeUndefined();
  });
});

describe("NodeExecutionAdapter.resolveAdbExecutable", () => {
  it("resolves bare adb from absolute SDK/PATH without searching cwd or relative entries", async () => {
    if (process.platform === "win32") return;
    const root = await mkdtemp(join(tmpdir(), "nibi-adb-path-"));
    const workspace = join(root, "project");
    const external = join(root, "project-tools");
    const env = {
      HOME: root,
      USERPROFILE: root,
      LOCALAPPDATA: root,
      ANDROID_HOME: join(root, "sdk"),
      PATH: ["", ".", "relative", workspace, external].join(delimiter),
    };
    const adapter = new NodeExecutionAdapter({ processEnv: env });
    const input = { file: "adb", cwd: workspace, workspaceRoot: workspace };
    try {
      await mkdir(join(workspace, "sub"), { recursive: true });
      await mkdir(join(root, "sdk", "platform-tools"), { recursive: true });
      await mkdir(external);
      await writeFile(join(workspace, "adb"), "fake");
      await writeFile(join(external, "adb"), "trusted");
      await chmod(join(external, "adb"), 0o755);
      await writeFile(join(root, "sdk", "platform-tools", "adb"), "sdk");
      // Unix 上可执行位是准入条件（DrvFs/WSL 下所有文件都像可执行，只有 ext4 CI 会暴露漏设）。
      await chmod(join(root, "sdk", "platform-tools", "adb"), 0o755);
      // SDK 位置先于 PATH。
      const expected = { status: "resolved", path: await realpath(join(root, "sdk/platform-tools/adb")) };
      expect(await adapter.resolveAdbExecutable(input)).toEqual(expected);
      // 显式项目路径不能被同名外部工具替换。
      expect(await adapter.resolveAdbExecutable({ ...input, file: "./adb" })).toEqual({
        status: "workspace",
      });
      expect(
        await adapter.resolveAdbExecutable({
          ...input,
          cwd: join(workspace, "sub"),
          file: "../adb",
        }),
      ).toEqual({ status: "workspace" });
      expect(
        await adapter.resolveAdbExecutable({ ...input, file: join(external, "missing", "adb") }),
      ).toEqual({ status: "missing" });
      await rm(join(root, "sdk", "platform-tools", "adb"));
      expect(await adapter.resolveAdbExecutable(input)).toEqual({
        status: "resolved",
        path: await realpath(join(external, "adb")),
      });
      await rm(join(external, "adb"));
      // 工作区 PATH 项兜底命中仍是 workspace 控制。
      expect(await adapter.resolveAdbExecutable(input)).toEqual({ status: "workspace" });
    } finally {
      await adapter.close();
      await rm(root, { recursive: true, force: true });
    }
  });

  it("rejects symlinks in both directions", async () => {
    if (process.platform === "win32") return;
    const root = await mkdtemp(join(tmpdir(), "nibi-adb-symlink-"));
    const workspace = join(root, "project");
    const external = join(root, "bin");
    const trusted = join(root, "sdk", "adb");
    const outside = join(root, "elsewhere");
    await mkdir(join(root, "sdk"), { recursive: true });
    await mkdir(workspace);
    await mkdir(external);
    await mkdir(outside);
    await writeFile(trusted, "#!/bin/sh\n");
    await chmod(trusted, 0o755);
    // 裸名只搜 SDK 与绝对 PATH 项：把三个目录都放进 PATH，符号链接才进入解析面
    // （工作区项会被标成 workspace 候选、不执行）。
    const adapter = new NodeExecutionAdapter({
      processEnv: {
        HOME: root,
        USERPROFILE: root,
        PATH: [workspace, external, outside].join(delimiter),
      },
    });
    try {
      await symlink(trusted, join(workspace, "adb"));
      expect(
        await adapter.resolveAdbExecutable({
          file: "adb",
          cwd: workspace,
          workspaceRoot: workspace,
        }),
      ).toEqual({ status: "workspace" });
      await rm(join(workspace, "adb"));
      await symlink(trusted, join(external, "adb"));
      expect(
        await adapter.resolveAdbExecutable({
          file: "adb",
          cwd: workspace,
          workspaceRoot: workspace,
        }),
      ).toEqual({ status: "resolved", path: await realpath(trusted) });
      // 外部符号链接指回工作区：拒。
      await symlink(workspace, join(outside, "adb-link"));
      expect(
        await adapter.resolveAdbExecutable({
          file: "adb-link",
          cwd: outside,
          workspaceRoot: workspace,
        }),
      ).toEqual({ status: "workspace" });
    } finally {
      await adapter.close();
      await rm(root, { recursive: true, force: true });
    }
  });

  it("skips empty, relative, and workspace PATH entries", async () => {
    if (process.platform === "win32") return;
    const root = await mkdtemp(join(tmpdir(), "nibi-adb-skip-"));
    const workspace = join(root, "project");
    await mkdir(workspace);
    const name = join(workspace, "adb");
    await writeFile(name, "fake");
    await chmod(name, 0o755);
    const adapter = new NodeExecutionAdapter({
      processEnv: { HOME: root, USERPROFILE: root, PATH: ["", ".", "relative", workspace].join(delimiter) },
    });
    try {
      expect(
        await adapter.resolveAdbExecutable({ file: "adb", cwd: workspace, workspaceRoot: workspace }),
      ).toEqual({ status: "workspace" });
      const noPath = new NodeExecutionAdapter({
        processEnv: { HOME: root, USERPROFILE: root, PATH: "" },
      });
      try {
        expect(
          await noPath.resolveAdbExecutable({
            file: "adb",
            cwd: workspace,
            workspaceRoot: workspace,
          }),
        ).toEqual({ status: "missing" });
      } finally {
        await noPath.close();
      }
    } finally {
      await adapter.close();
      await rm(root, { recursive: true, force: true });
    }
  });
});
