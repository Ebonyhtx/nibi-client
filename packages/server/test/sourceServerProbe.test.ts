import { Readable, Writable } from "node:stream";
import { describe, expect, it, vi } from "vitest";
import { Emitter } from "@nibi/rpc";
import type { IRemoteBackend, StdioStream } from "@nibi/server/remote/backend.js";
import {
  probeSourceServer,
  SourceServerProbeEnvironmentError,
} from "@nibi/server/source-server/sourceServerProbe.js";

function createStdioStream(stdout: string, stderr: string, exitCode: number): StdioStream {
  const close = new Emitter<number>();
  const stream: StdioStream = {
    stdin: new Writable({
      write(_chunk, _encoding, callback) {
        callback();
      },
    }),
    stdout: Readable.from(stdout.length > 0 ? [stdout] : []),
    stderr: Readable.from(stderr.length > 0 ? [stderr] : []),
    onClose: close.event,
  };
  setTimeout(() => close.fire(exitCode), 0);
  return stream;
}

function createProbeOutput(sections: Record<string, string>): string {
  return Object.entries(sections)
    .map(([name, value]) => `__NIBI_PROBE_${name}__\n${value}\n`)
    .join("");
}

function createBackend(
  result: { stdout: string; stderr: string; exitCode: number },
  diagnoseExecFailure?: () => Promise<void>,
): IRemoteBackend {
  return {
    exec: vi.fn(async () => createStdioStream(result.stdout, result.stderr, result.exitCode)),
    ...(diagnoseExecFailure ? { diagnoseExecFailure } : {}),
  } as unknown as IRemoteBackend;
}

const BASE_SECTIONS = {
  PLATFORM: "Linux",
  ARCH: "x86_64",
  ROOT: "/home/user/.nibi/server",
  KERNEL: "Linux",
  LIBC: "",
  INSTALLED: "0",
  VERSION: "",
  STATUS: "",
  END: "",
};

describe("probeSourceServer", () => {
  it("detects an unsupported Windows native shell with the public error code", async () => {
    const backend = createBackend({
      stdout: createProbeOutput({
        ...BASE_SECTIONS,
        PLATFORM: "Windows_NT",
        KERNEL: "",
      }),
      stderr: "",
      exitCode: 0,
    });

    await expect(probeSourceServer(backend, {}, {})).rejects.toMatchObject({
      code: "remote-platform-unsupported",
    });
  });

  it("runs diagnoseExecFailure before reporting a generic nonzero probe failure", async () => {
    const diagnoseExecFailure = vi.fn(async () => {
      throw Object.assign(new Error("unsupported"), { code: "remote-platform-unsupported" });
    });
    const backend = createBackend(
      { stdout: "", stderr: "系统找不到指定的路径。", exitCode: 255 },
      diagnoseExecFailure,
    );

    await expect(probeSourceServer(backend, {}, {})).rejects.toMatchObject({
      code: "remote-platform-unsupported",
    });
    expect(diagnoseExecFailure).toHaveBeenCalledTimes(1);
  });

  it("keeps a generic probe environment error when diagnose does not reject", async () => {
    const backend = createBackend(
      { stdout: "", stderr: "permission denied", exitCode: 1 },
      vi.fn(async () => undefined),
    );

    const error = await probeSourceServer(backend, {}, {}).catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(SourceServerProbeEnvironmentError);
    expect((error as Error).message).toBe("permission denied");
  });

  it("rejects incomplete probe output instead of treating missing fields as defaults", async () => {
    const backend = createBackend({
      stdout: createProbeOutput({ ...BASE_SECTIONS, ARCH: "" }),
      stderr: "",
      exitCode: 0,
    });

    await expect(probeSourceServer(backend, {}, {})).rejects.toThrow(
      /incomplete or invalid output: ARCH/,
    );
  });

  it("returns a supported Linux probe result", async () => {
    const backend = createBackend({
      stdout: createProbeOutput(BASE_SECTIONS),
      stderr: "",
      exitCode: 0,
    });

    await expect(probeSourceServer(backend, {}, {})).resolves.toMatchObject({
      platform: "linux",
      arch: "x64",
      installed: false,
      installPath: "/home/user/.nibi/server",
    });
  });
});
