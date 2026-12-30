import { describe, expect, it } from "vitest";
import {
  parseMarkdownFileLinkTarget,
  resolveMarkdownFileLink,
} from "../src/lib/markdownFileLink.js";
import { buildFileLinkLineFocus } from "../src/lib/codeViewer.js";
import { stripBalancedAssistantPathQuotes } from "../src/lib/assistantPathQuotes.js";

describe("parseMarkdownFileLinkTarget", () => {
  it("去除 rehype 产生的相对路径智能引号保护层", () => {
    expect(stripBalancedAssistantPathQuotes("./‘docs/说明.md’")).toBe("./docs/说明.md");
    expect(stripBalancedAssistantPathQuotes("/‘docs/说明.md’")).toBe("/docs/说明.md");
    expect(stripBalancedAssistantPathQuotes("/“./docs/说明.md”")).toBe("./docs/说明.md");
    expect(stripBalancedAssistantPathQuotes("%E2%80%9C./docs/说明%2520文档.md%E2%80%9D")).toBe(
      "./docs/说明%2520文档.md",
    );
  });
  it("extracts trailing line and column from absolute file paths", () => {
    expect(
      parseMarkdownFileLinkTarget(
        "/Users/dev/project/src/components/FeedbackSurvey/useFeedbackSurvey.tsx:30:4",
      ),
    ).toEqual({
      path: "/Users/dev/project/src/components/FeedbackSurvey/useFeedbackSurvey.tsx",
      lineNumber: 30,
      columnNumber: 4,
      lineRanges: [{ startLine: 30, endLine: 30 }],
    });
  });

  it("keeps plain file paths unchanged when no line suffix exists", () => {
    expect(parseMarkdownFileLinkTarget("./src/app.ts")).toEqual({
      path: "./src/app.ts",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("extracts GitHub-style hash line ranges used by Wiki Sources", () => {
    expect(parseMarkdownFileLinkTarget("src/main.ts#L12-L80")).toEqual({
      path: "src/main.ts",
      lineNumber: 12,
      columnNumber: null,
      lineRanges: [{ startLine: 12, endLine: 80 }],
    });
  });

  it.each([
    ["中文双引号", "“./src/report.pdf:12:3”"],
    ["中文单引号", "‘./src/report.pdf#L12-L80’"],
    ["ASCII 单引号", "'./src/report.pdf'"],
  ])("支持 %s 包裹的本地链接目标", (_label, href) => {
    expect(parseMarkdownFileLinkTarget(href)).toMatchObject({
      path: "./src/report.pdf",
    });
  });

  it("decodes uri-encoded path text while preserving line suffixes", () => {
    expect(
      parseMarkdownFileLinkTarget(
        "/Users/dev/NibiProject/323/Auto%20Snake/src/game/engine.ts:42",
      ),
    ).toEqual({
      path: "/Users/dev/NibiProject/323/Auto Snake/src/game/engine.ts",
      lineNumber: 42,
      columnNumber: null,
      lineRanges: [{ startLine: 42, endLine: 42 }],
    });
  });

  it("只解码一次字面 percent-escape 文件名", () => {
    expect(parseMarkdownFileLinkTarget("./report%2520final.md")).toEqual({
      path: "./report%20final.md",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
    expect(parseMarkdownFileLinkTarget("./report%2520final.md:12")).toEqual({
      path: "./report%20final.md",
      lineNumber: 12,
      columnNumber: null,
      lineRanges: [{ startLine: 12, endLine: 12 }],
    });
    expect(parseMarkdownFileLinkTarget("%E2%80%9C./report%2520final.md%E2%80%9D")).toEqual({
      path: "./report%20final.md",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("converts file URL targets to local file paths", () => {
    expect(
      parseMarkdownFileLinkTarget(
        "file:///Users/dev/NibiProject/todolist/src/app/gomoku/components/GameControls.tsx:18",
      ),
    ).toEqual({
      path: "/Users/dev/NibiProject/todolist/src/app/gomoku/components/GameControls.tsx",
      lineNumber: 18,
      columnNumber: null,
      lineRanges: [{ startLine: 18, endLine: 18 }],
    });
  });

  it("file URL 只解码一次字面 percent-escape 文件名", () => {
    expect(parseMarkdownFileLinkTarget("file:///workspace/report%2520final.md")).toEqual({
      path: "/workspace/report%20final.md",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("converts Windows file URL targets to drive-letter paths", () => {
    expect(parseMarkdownFileLinkTarget("file:///C:/Users/dev/project/src/app.ts:12:3")).toEqual({
      path: "C:/Users/dev/project/src/app.ts",
      lineNumber: 12,
      columnNumber: 3,
      lineRanges: [{ startLine: 12, endLine: 12 }],
    });
  });
});

describe("parseMarkdownFileLinkTarget 行号区间矩阵", () => {
  // 矩阵对齐 docs/ui/preview-pane.md「带行号的文件链接」：单行/区间/多段各写法与 Windows 盘符边界。
  it.each([
    ["单行冒号写法", "a.ts:42", [{ startLine: 42, endLine: 42 }]],
    ["hash 单行", "a.ts#L80", [{ startLine: 80, endLine: 80 }]],
    [
      "冒号区间",
      "a.ts:30-35",
      [{ startLine: 30, endLine: 35 }],
    ],
    [
      "hash 区间带第二个 L",
      "a.ts#L30-L35",
      [{ startLine: 30, endLine: 35 }],
    ],
    [
      "hash 区间省略第二个 L",
      "a.ts#L30-35",
      [{ startLine: 30, endLine: 35 }],
    ],
    [
      "hash 大区间",
      "a.ts#L60-L140",
      [{ startLine: 60, endLine: 140 }],
    ],
    [
      "冒号区间到行尾附近",
      "a.ts:140-999",
      [{ startLine: 140, endLine: 999 }],
    ],
    [
      "多段单行",
      "a.ts:30,40",
      [
        { startLine: 30, endLine: 30 },
        { startLine: 40, endLine: 40 },
      ],
    ],
    [
      "多段区间",
      "a.ts:30-35,40-42",
      [
        { startLine: 30, endLine: 35 },
        { startLine: 40, endLine: 42 },
      ],
    ],
  ])("%s：%s", (_label, href, expectedRanges) => {
    const parsed = parseMarkdownFileLinkTarget(href);
    expect(parsed.path).toBe("a.ts");
    expect(parsed.lineRanges).toEqual(expectedRanges);
    expect(parsed.lineNumber).toBe(expectedRanges[0]?.startLine ?? null);
    expect(parsed.columnNumber).toBeNull();
  });

  it("列号写法（:100:5）优先于区间解析，行号段是单行", () => {
    expect(parseMarkdownFileLinkTarget("a.ts:100:5")).toEqual({
      path: "a.ts",
      lineNumber: 100,
      columnNumber: 5,
      lineRanges: [{ startLine: 100, endLine: 100 }],
    });
  });

  it("结束行小于起始行时按原样保留，不交换（校验在预览侧做）", () => {
    expect(parseMarkdownFileLinkTarget("a.ts:35-30").lineRanges).toEqual([
      { startLine: 35, endLine: 30 },
    ]);
  });

  it("全越界区间（:9999-10000）在解析层同样原样保留", () => {
    expect(parseMarkdownFileLinkTarget("a.ts:9999-10000").lineRanges).toEqual([
      { startLine: 9999, endLine: 10000 },
    ]);
  });

  it("无行号链接保持空区间", () => {
    expect(parseMarkdownFileLinkTarget("a.ts").lineRanges).toEqual([]);
    expect(parseMarkdownFileLinkTarget("a.ts").lineNumber).toBeNull();
  });

  it("Windows 盘符路径不命中行号后缀", () => {
    expect(parseMarkdownFileLinkTarget("C:/a.ts")).toEqual({
      path: "C:/a.ts",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
    expect(parseMarkdownFileLinkTarget("C:/a.ts:30-35")).toEqual({
      path: "C:/a.ts",
      lineNumber: 30,
      columnNumber: null,
      lineRanges: [{ startLine: 30, endLine: 35 }],
    });
  });

  it("含冒号的普通文件名不会被拆出行号", () => {
    expect(parseMarkdownFileLinkTarget("./报告：终稿 v2.md").lineRanges).toEqual([]);
  });
});

describe("buildFileLinkLineFocus", () => {
  it("丢弃起始行小于 1 的段并把逆序区间按单行起始行规整", () => {
    expect(buildFileLinkLineFocus([{ startLine: 0, endLine: 5 }])).toEqual({});
    const focus = buildFileLinkLineFocus([
      { startLine: 35, endLine: 30 },
      { startLine: 30, endLine: 35 },
    ]);
    expect(focus.lineRanges).toEqual([
      { startLine: 35, endLine: 35 },
      { startLine: 30, endLine: 35 },
    ]);
    // 每次点击生成新的请求 id；同一输入不再返回同一对象。
    expect(focus.focusRequestId).toBeTruthy();
    expect(buildFileLinkLineFocus([{ startLine: 30, endLine: 35 }]).focusRequestId).not.toEqual(
      focus.focusRequestId,
    );
  });

  it("无有效段时不带定位字段，普通打开不触发定位", () => {
    expect(buildFileLinkLineFocus(null)).toEqual({});
    expect(buildFileLinkLineFocus([])).toEqual({});
    expect(buildFileLinkLineFocus([{ startLine: Number.NaN, endLine: 3 }])).toEqual({});
  });
});

describe("resolveMarkdownFileLink", () => {
  it("resolves workspace-relative file links against the workspace root", () => {
    expect(resolveMarkdownFileLink("/workspace", "./src/app.ts:12")).toEqual({
      path: "/workspace/src/app.ts",
      lineNumber: 12,
      columnNumber: null,
      lineRanges: [{ startLine: 12, endLine: 12 }],
    });
  });

  it("解析智能引号包裹的 Markdown 文件链接", () => {
    expect(resolveMarkdownFileLink("/workspace", "“docs/report.pdf”")).toEqual({
      path: "/workspace/docs/report.pdf",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
    expect(resolveMarkdownFileLink("/workspace", "./‘docs/report.pdf’")).toEqual({
      path: "/workspace/docs/report.pdf",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("resolves Home-relative links against the injected Host Home", () => {
    expect(
      resolveMarkdownFileLink("/workspace", "~/Desktop/report.pdf:12", {
        homePath: "/Users/demo",
      }),
    ).toEqual({
      path: "/Users/demo/Desktop/report.pdf",
      lineNumber: 12,
      columnNumber: null,
      lineRanges: [{ startLine: 12, endLine: 12 }],
    });
    expect(
      resolveMarkdownFileLink("C:\\workspace", String.raw`~\Desktop\deck.pptx`, {
        homePath: String.raw`C:\Users\demo`,
      }),
    ).toEqual({
      path: String.raw`C:\Users\demo\Desktop\deck.pptx`,
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("fails closed for Home-relative links when Host Home is unavailable", () => {
    expect(resolveMarkdownFileLink("/workspace", "~/Desktop/report.pdf")).toBeNull();
    expect(
      resolveMarkdownFileLink("/workspace", "~other/Desktop/report.pdf", {
        homePath: "/Users/demo",
      }),
    ).toBeNull();
  });

  it("resolves bare workspace-relative file links against the workspace root", () => {
    expect(resolveMarkdownFileLink("/workspace", "src/app/page.tsx")).toEqual({
      path: "/workspace/src/app/page.tsx",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("rejects nested relative traversal that escapes the workspace root", () => {
    expect(resolveMarkdownFileLink("/workspace", "foo/../../private.pdf")).toBeNull();
    expect(resolveMarkdownFileLink("/workspace", "/foo/../../private.pdf")).toBeNull();
    expect(resolveMarkdownFileLink("/workspace", "foo/%2E%2E/%2E%2E/private.pdf")).toBeNull();
    expect(resolveMarkdownFileLink("C:\\workspace", "dir\\..\\..\\private.pdf")).toBeNull();
  });

  it("normalizes contained relative traversal before returning the file path", () => {
    expect(resolveMarkdownFileLink("/workspace", "./a/../report.pdf")).toEqual({
      path: "/workspace/report.pdf",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
    expect(resolveMarkdownFileLink("C:\\workspace", "dir\\draft\\..\\report.pdf")).toEqual({
      path: "C:\\workspace\\dir\\report.pdf",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("resolves Wiki Sources hash line ranges against the workspace root", () => {
    expect(resolveMarkdownFileLink("/workspace", "src/main.ts#L12-L80")).toEqual({
      path: "/workspace/src/main.ts",
      lineNumber: 12,
      columnNumber: null,
      lineRanges: [{ startLine: 12, endLine: 80 }],
    });
  });

  it("keeps unix absolute file links absolute instead of prefixing the workspace path", () => {
    expect(
      resolveMarkdownFileLink(
        "/workspace",
        "/Users/dev/project/src/components/FeedbackSurvey/useFeedbackSurvey.tsx:30",
      ),
    ).toEqual({
      path: "/Users/dev/project/src/components/FeedbackSurvey/useFeedbackSurvey.tsx",
      lineNumber: 30,
      columnNumber: null,
      lineRanges: [{ startLine: 30, endLine: 30 }],
    });
  });

  it("keeps absolute links inside a non-standard workspace root absolute", () => {
    expect(resolveMarkdownFileLink("/workspace", "/workspace/report.pdf")).toEqual({
      path: "/workspace/report.pdf",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("supports windows absolute paths with drive letters", () => {
    expect(
      resolveMarkdownFileLink(
        "/workspace",
        "C:/Users/dev/project/src/components/FeedbackSurvey/useFeedbackSurvey.tsx:30",
      ),
    ).toEqual({
      path: "C:/Users/dev/project/src/components/FeedbackSurvey/useFeedbackSurvey.tsx",
      lineNumber: 30,
      columnNumber: null,
      lineRanges: [{ startLine: 30, endLine: 30 }],
    });
  });

  it("restores the harden-safe Windows drive path used by Markdown rendering", () => {
    expect(
      resolveMarkdownFileLink("C:\\workspace", "/C:/Users/demo/project/report.md:12:3"),
    ).toEqual({
      path: "C:/Users/demo/project/report.md",
      lineNumber: 12,
      columnNumber: 3,
      lineRanges: [{ startLine: 12, endLine: 12 }],
    });
  });

  it("restores the harden-safe Windows drive path in a UNC workspace", () => {
    expect(
      resolveMarkdownFileLink("\\\\server\\share\\repo", "/C:/Users/demo/project/report.md"),
    ).toEqual({
      path: "C:/Users/demo/project/report.md",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("does not reinterpret a Unix /C:/ path as a Windows drive path", () => {
    expect(resolveMarkdownFileLink("/workspace", "/C:/Users/demo/project/report.md")).toBeNull();
  });

  it("resolves uri-encoded workspace-relative file links", () => {
    expect(resolveMarkdownFileLink("/workspace", "./src/Auto%20Snake/engine.ts:12")).toEqual({
      path: "/workspace/src/Auto Snake/engine.ts",
      lineNumber: 12,
      columnNumber: null,
      lineRanges: [{ startLine: 12, endLine: 12 }],
    });
  });

  it("resolves workspace-relative range links against the workspace root", () => {
    expect(resolveMarkdownFileLink("/workspace", "./src/main.ts:30-35,40-42")).toEqual({
      path: "/workspace/src/main.ts",
      lineNumber: 30,
      columnNumber: null,
      lineRanges: [
        { startLine: 30, endLine: 35 },
        { startLine: 40, endLine: 42 },
      ],
    });
  });

  it("resolves file URL links as absolute local file links", () => {
    expect(
      resolveMarkdownFileLink(
        "/workspace",
        "file:///Users/dev/NibiProject/todolist/src/app/gomoku/components/GameControls.tsx",
      ),
    ).toEqual({
      path: "/Users/dev/NibiProject/todolist/src/app/gomoku/components/GameControls.tsx",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("resolves normalized root-relative markdown links against the workspace root", () => {
    expect(resolveMarkdownFileLink("/workspace", "/flappy.html")).toEqual({
      path: "/workspace/flappy.html",
      lineNumber: null,
      columnNumber: null,
      lineRanges: [],
    });
  });

  it("ignores non-file markdown links", () => {
    expect(resolveMarkdownFileLink("/workspace", "https://example.com/docs")).toBeNull();
  });
});
