import { expect, it } from "vitest";
import { exampleNewTabLauncher } from "@/new-tab-launcher/contract.example.js";
import { resolveWebUrl } from "@/new-tab-launcher/useFileSearch.js";

it("只把显式网址、本机地址和允许的裸域名解析为浏览器地址", () => {
  expect(resolveWebUrl("https://example.com/a?b=1")).toBe("https://example.com/a?b=1");
  expect(resolveWebUrl("localhost:3000")).toBe("http://localhost:3000/");
  expect(resolveWebUrl("example.com")).toBe("https://example.com/");
  expect(resolveWebUrl("example.com", false)).toBeNull();
  expect(resolveWebUrl("C:\\workspace\\file.ts")).toBeNull();
  expect(resolveWebUrl("two words")).toBeNull();
  expect(resolveWebUrl("https://user:pass@example.com")).toBeNull();
  expect(resolveWebUrl("")).toBeNull();
});

it("壳层示例仅过滤空工具 id 并保留打开回调", () => {
  const props = {
    tools: [
      {
        id: "files",
        label: "Files",
        description: "",
        icon: (() => null) as never,
        onOpen: () => {},
      },
      { id: "", label: "Empty", description: "", icon: (() => null) as never, onOpen: () => {} },
    ],
    workspacePath: "/workspace",
    workspaceKey: "/workspace",
    supportsBrowser: false,
    onOpenBrowserUrl: () => {},
    onOpenFile: () => {},
  };
  const result = exampleNewTabLauncher(props);
  expect(result.tools.map((tool) => tool.id)).toEqual(["files"]);
  expect(result.onOpenFile).toBe(props.onOpenFile);
});
