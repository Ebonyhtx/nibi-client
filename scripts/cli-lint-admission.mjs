import { posix } from "node:path";

/** 当前各包都是直接 oxlint；未知脚本必须显式接入，不能被枚举器悄悄漏过。 */
export function parseLintCommand(command) {
  if (!/^oxlint(?: [\w./*-]+)*$/u.test(command) || /(?:--format| -f)(?: |$)/u.test(command))
    throw new Error(`不支持的 CLI lint 命令：${command}`);
  return command.split(" ").slice(1);
}

/**
 * 解析 oxlint JSON 输出：容忍前置 BOM 或包管理器提示行，从首个 `{` 开始截取报告对象。
 */
export function parseOxlintJsonReport(stdout) {
  const normalized = String(stdout ?? "").replace(/^\uFEFF/u, "");
  for (
    let jsonStart = normalized.indexOf("{");
    jsonStart >= 0;
    jsonStart = normalized.indexOf("{", jsonStart + 1)
  ) {
    try {
      return JSON.parse(normalized.slice(jsonStart));
    } catch {
      // 继续尝试后续的 `{`，跳过前置 pnpm warning 等附带的 `{...}` 片段
    }
  }
  throw new Error("oxlint stdout 不包含 JSON 报告对象");
}

export function classifyLintDiagnostics(diagnostics, { relativeDirectory, pristine }) {
  const accepted = [],
    errors = [],
    warnings = [];
  for (const diagnostic of diagnostics) {
    const path = posix.normalize(
      posix.join(relativeDirectory, diagnostic.filename.replaceAll("\\", "/")),
    );
    if (diagnostic.severity !== "error") warnings.push(diagnostic);
    else if (diagnostic.code === "eslint(max-lines)" && pristine.has(path))
      accepted.push(diagnostic);
    else errors.push(diagnostic);
  }
  return { accepted, errors, warnings };
}
