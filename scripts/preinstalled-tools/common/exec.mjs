/**
 * 预装工具制作管线 —— 外部命令执行（NIBI 版）。
 * 对应上游 inputs.mjs 的「外部命令执行」职责：统一记录命令行、退出码与耗时。
 */
import { execFile, spawn } from "node:child_process";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

/**
 * 跑一个 .bat/.cmd 脚本（Node 不能直接 spawn .bat，须经 cmd /d /s /c）。
 * 用 windowsVerbatimArguments 手工拼命令行：cmd /s 的规则是「剥掉 /c 后整串的首尾引号」，
 * 所以整串外面再包一层引号（""a "b c" d"" → 剥壳后 a "b c" d），内部空格参数各自带引号。
 */
export function runCmdScript(scriptPath, args, options = {}) {
  const { log = () => {}, label, env, timeout } = options;
  const quote = (value) => (/[\s"]/.test(value) ? `"${value.replace(/"/gu, "")}"` : value);
  const full = [scriptPath, ...args].map(quote).join(" ");
  const quoted = `"${full}"`;
  log.info(`$ cmd /d /s /c ${quoted}`);
  const startedAt = Date.now();
  return new Promise((resolve, reject) => {
    const child = spawn("C:/Windows/System32/cmd.exe", ["/d", "/s", "/c", quoted], {
      windowsVerbatimArguments: true,
      windowsHide: true,
      env: env ?? process.env,
      timeout,
    });
    let stdout = "";
    let stderr = "";
    child.stdout?.on("data", (chunk) => {
      stdout += chunk.toString("utf8");
      for (const line of chunk.toString("utf8").split(/\r?\n/)) if (line.trim()) log.info(`  | ${line}`);
    });
    child.stderr?.on("data", (chunk) => (stderr += chunk.toString("utf8")));
    child.on("error", reject);
    child.on("close", (code) => {
      if (code === 0) {
        log.info(`  -> exit=0 (${Date.now() - startedAt}ms)${label ? ` [${label}]` : ""}`);
        resolve({ code, stdout, stderr, lastLine: "" });
        return;
      }
      const detail = (stdout + "\n" + stderr).slice(-4000);
      reject(new Error(`命令失败 (exit=${code}): cmd /d /s /c ${quoted}\n${detail}`));
    });
  });
}

/** 跑一条外部命令（数组参数，不经 shell），失败抛出带 stdout/stderr 的错误。 */
export async function runCommand(file, args, options = {}) {
  const { log = () => {}, label, ...rest } = options;
  const commandLine = `${file} ${args.map((value) => (/[\s"]/.test(value) ? JSON.stringify(value) : value)).join(" ")}`;
  log.info(`$ ${commandLine}`);
  const startedAt = Date.now();
  try {
    const result = await execFileAsync(file, args, {
      maxBuffer: 64 * 1024 * 1024,
      windowsHide: true,
      ...rest,
    });
    log.info(`  -> exit=0 (${Date.now() - startedAt}ms)${label ? ` [${label}]` : ""}`);
    return result;
  } catch (error) {
    const detail = [error.stdout, error.stderr].filter(Boolean).join("\n").slice(-4000);
    const wrapped = new Error(`命令失败 (exit=${error.code}): ${commandLine}\n${detail}`, { cause: error });
    // 保留原始 stdout/stderr，供上层（如 compileall 失败明细解析）读取。
    wrapped.stdout = error.stdout;
    wrapped.stderr = error.stderr;
    wrapped.code = error.code;
    throw wrapped;
  }
}

/** 流式跑一条外部命令（大输出场景：msiexec、install-tl），实时转发 stdout/stderr 到 log。 */
export function runCommandStreaming(file, args, options = {}) {
  const { log = () => {}, env } = options;
  const commandLine = `${file} ${args.map((value) => (/[\s"]/.test(value) ? JSON.stringify(value) : value)).join(" ")}`;
  log.info(`$ ${commandLine}`);
  return new Promise((resolve, reject) => {
    const child = spawn(file, args, { windowsHide: true, env: env ?? process.env });
    let lastLine = "";
    const pump = (stream) => {
      let buffer = "";
      stream.on("data", (chunk) => {
        buffer += chunk.toString("utf8");
        const lines = buffer.split(/\r?\n/);
        buffer = lines.pop() ?? "";
        for (const line of lines) {
          if (line.trim()) {
            lastLine = line;
            log.info(`  | ${line}`);
          }
        }
      });
      stream.on("end", () => {
        if (buffer.trim()) log.info(`  | ${buffer}`);
      });
    };
    pump(child.stdout);
    pump(child.stderr);
    child.on("error", reject);
    child.on("close", (code) => {
      if (code === 0) resolve({ code, lastLine });
      else reject(new Error(`命令失败 (exit=${code}): ${commandLine} (最后输出: ${lastLine})`));
    });
  });
}
