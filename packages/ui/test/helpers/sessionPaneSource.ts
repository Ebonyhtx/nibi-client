import { readdirSync } from "node:fs";
import { readSourceText } from "../readSourceText.js";

/**
 * SessionPane 的实现已拆到 `v4/session-pane/`：源码接线断言必须覆盖整组文件。
 * 只盯 SessionPane.tsx 会在代码原样搬走后误报，也会漏掉搬走后接错线的情况。
 * 每个文件前带一行路径标记，断言可以据此说明自己盯的是哪一段。
 */
export function readSessionPaneSources(): string {
  const dir = "packages/ui/src/v4/session-pane";
  const modules = readdirSync(dir)
    .filter((name) => /\.(ts|tsx)$/.test(name))
    .sort()
    .map((name) => `${dir}/${name}`);
  return ["packages/ui/src/v4/SessionPane.tsx", ...modules]
    .map((path) => `// ${path}\n${readSourceText(path)}`)
    .join("\n");
}
