import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { NibiIntlProvider } from "@/i18n/IntlProvider.js";
import { DEFAULT_CODE_PREVIEW_SETTINGS } from "@/lib/codePreviewSettings.js";
import { PreviewPaneContent, resolveFileLinkFocusedRanges } from "@/previewPaneContent.js";

vi.mock("@pierre/diffs/react", () => ({
  File: ({
    className,
    file,
    lineAnnotations,
    renderAnnotation,
    selectedLines,
    options,
  }: {
    className?: string;
    file?: { contents?: string };
    lineAnnotations?: unknown[];
    renderAnnotation?: (annotation: unknown) => unknown;
    selectedLines?: { start: number; end: number } | null;
    options?: { unsafeCSS?: string };
  }) =>
    createElement(
      "diffs-container",
      {
        class: className,
        "data-code": file?.contents,
        "data-selected-lines": selectedLines ? `${selectedLines.start}-${selectedLines.end}` : "",
        "data-unsafe-css": options?.unsafeCSS ?? "",
      },
      lineAnnotations?.map((annotation, index) =>
        createElement("div", { key: index }, renderAnnotation?.(annotation)),
      ),
    ),
  MultiFileDiff: () => createElement("diffs-multi-file"),
  PatchDiff: () => createElement("diffs-patch"),
}));

function renderFileContent(overrides: Record<string, unknown> = {}): string {
  return renderToStaticMarkup(
    createElement(
      NibiIntlProvider,
      { initialLocale: "en-US" },
      createElement(PreviewPaneContent, {
        source: {
          type: "file",
          title: "response.json",
          path: "/workspace/response.json",
        },
        filePreview: {
          path: "/workspace/response.json",
          content: "line 75\n我是中文\nline 77",
          offset: 0,
          bytesRead: 28,
          totalBytes: 28,
          truncated: false,
          isBinary: false,
        },
        fileTooLarge: false,
        loadingInitial: false,
        loadingImagePreview: false,
        imagePreview: null,
        loadingPdfPreview: false,
        pdfViewerSource: null,
        pdfViewerLabels: {
          loading: "Loading",
          loadError: "Load error",
          noData: "No data",
          previousPage: "Previous",
          nextPage: "Next",
          pageInput: "Page",
          zoomIn: "Zoom in",
          zoomOut: "Zoom out",
        },
        loadingOfficePreview: false,
        officePreview: null,
        officePreviewKind: null,
        loadingPptxPreview: false,
        pptxPreviewData: null,
        pptxReferenceSource: null,
        pptxViewerLabels: {
          loading: "Loading",
          loadError: "Load error",
          noSlides: "No slides",
          previousPage: "Previous",
          nextPage: "Next",
          pageInput: "Page",
          zoomIn: "Zoom in",
          zoomOut: "Zoom out",
          thumbnails: "Thumbnails",
          thumbnail: (pageNumber) => `Slide ${pageNumber}`,
          selectElement: "Select element",
          exitElementSelection: "Exit selection",
          aiEdit: "AI Edit",
          commentPlaceholder: "Add a comment",
          cancelAiEdit: "Cancel",
          addToConversation: "Add to conversation",
        },
        error: null,
        codePreviewSettings: DEFAULT_CODE_PREVIEW_SETTINGS,
        codeTheme: "github-light",
        resolvedTheme: "light",
        theme: "light",
        workspacePath: "/workspace",
        markdownViewMode: "code",
        svgViewMode: "code",
        wrapLongLines: false,
        codeComments: [],
        codeCommentLabels: {
          addComment: "Add comment",
          addCommentTooltip: "Add comment",
          commentPlaceholder: "Comment",
          submitComment: "Submit",
          cancelComment: "Cancel",
          deleteComment: "Delete",
          commentLine: "Line {line}",
          commentRange: "Lines {startLine}-{endLine}",
        },
        ...overrides,
      }),
    ),
  );
}

describe("PreviewPaneContent text files", () => {
  it("renders UTF-8 text as one continuous document", () => {
    const html = renderFileContent();

    expect(html.match(/<diffs-container/g)).toHaveLength(1);
    expect(html).toContain("line 75");
    expect(html).toContain("我是中文");
    expect(html).toContain("line 77");
  });

  it("shows a localized limit message instead of truncated text", () => {
    const html = renderFileContent({
      filePreview: null,
      fileTooLarge: true,
    });

    expect(html).toContain(
      "This file exceeds the 512 KB preview limit. Open it in another editor to view the full contents.",
    );
    expect(html).not.toContain("<diffs-container");
  });

  it("keeps PPTX preview available when element-reference identity is unavailable", () => {
    const html = renderFileContent({
      source: {
        type: "pptx",
        title: "deck.pptx",
        path: "/workspace/deck.pptx",
      },
      filePreview: null,
      pptxPreviewData: new ArrayBuffer(1),
      pptxReferenceSource: null,
    });

    expect(html).toContain("Loading");
  });

  it("renders a valid code-review range as a read-only inline comment and source code", () => {
    const html = renderFileContent({
      source: {
        type: "code-review",
        title: "README.md",
        path: "/workspace/README.md",
        review: {
          requestId: "review-1",
          title: "Heading problem",
          body: "Use a more specific heading.",
          priority: 1,
          startLine: 2,
          endLine: 3,
        },
      },
      filePreview: {
        path: "/workspace/README.md",
        content: "# Heading\ntext\nmore text",
        offset: 0,
        bytesRead: 24,
        totalBytes: 24,
        truncated: false,
        isBinary: false,
      },
      markdownViewMode: "preview",
    });

    expect(html).toContain("<diffs-container");
    expect(html).toContain("Use a more specific heading.");
    expect(html).toContain("Lines 2-3");
    expect(html).toContain('data-selected-lines="2-3"');
    expect(html).not.toContain("Delete");
  });

  it("renders a code review without line numbers at the top without fabricating a range", () => {
    const html = renderFileContent({
      source: {
        type: "code-review",
        title: "response.json",
        path: "/workspace/response.json",
        review: {
          requestId: "review-no-range",
          title: "File review",
          body: "Review the whole file.",
        },
      },
    });

    expect(html).toContain("Review the whole file.");
    expect(html).not.toContain("Line 1");
    expect(html).toContain('data-selected-lines=""');
  });

  it("keeps an out-of-range review visible at the top and reports the invalid target", () => {
    const html = renderFileContent({
      source: {
        type: "code-review",
        title: "response.json",
        path: "/workspace/response.json",
        review: {
          requestId: "review-out-of-range",
          title: "Missing line",
          body: "This target moved.",
          startLine: 99,
          endLine: 100,
        },
      },
    });

    expect(html).toContain("This target moved.");
    expect(html).toContain("The target line does not exist");
    expect(html).toContain('data-selected-lines=""');
  });
});

describe("PreviewPaneContent file link line focus", () => {
  const FORTY_LINES = Array.from({ length: 40 }, (_line, index) => `line ${index + 1}`).join("\n");

  it("highlights the first range via selectedLines and the rest via unsafeCSS", () => {
    const html = renderFileContent({
      source: {
        type: "file",
        title: "app.ts",
        path: "/workspace/app.ts",
        lineRanges: [
          { startLine: 5, endLine: 7 },
          { startLine: 20, endLine: 22 },
        ],
        focusRequestId: "focus-1",
      },
      filePreview: {
        path: "/workspace/app.ts",
        content: FORTY_LINES,
        offset: 0,
        bytesRead: FORTY_LINES.length,
        totalBytes: FORTY_LINES.length,
        truncated: false,
        isBinary: false,
      },
    });

    // 首段走原生选中样式；第二段经 unsafeCSS 注入（renderToStaticMarkup 会把属性里的引号转义）。
    expect(html).toContain('data-selected-lines="5-7"');
    expect(html).toContain("data-unsafe-css=");
    expect(html).toMatch(/\[data-line=&quot;20&quot;\]/);
    expect(html).toMatch(/\[data-line=&quot;22&quot;\]/);
  });

  it("truncates ranges to the actual file line count and drops fully invalid segments", () => {
    const html = renderFileContent({
      source: {
        type: "file",
        title: "app.ts",
        path: "/workspace/app.ts",
        // 第 2 段整体越界丢弃；第 1 段结束行截到文件最后一行（40）。
        lineRanges: [
          { startLine: 35, endLine: 90 },
          { startLine: 41, endLine: 60 },
        ],
        focusRequestId: "focus-2",
      },
      filePreview: {
        path: "/workspace/app.ts",
        content: FORTY_LINES,
        offset: 0,
        bytesRead: FORTY_LINES.length,
        totalBytes: FORTY_LINES.length,
        truncated: false,
        isBinary: false,
      },
    });

    expect(html).toContain('data-selected-lines="35-40"');
    expect(html).not.toMatch(/\[data-line=&quot;41&quot;\]/);
  });

  it("keeps highlight ranges without a scroll request when the request was already applied", () => {
    const html = renderFileContent({
      source: {
        type: "file",
        title: "app.ts",
        path: "/workspace/app.ts",
        lineRanges: [{ startLine: 5, endLine: 6 }],
        focusRequestId: "focus-3",
      },
      appliedFocusRequestId: "focus-3",
      filePreview: {
        path: "/workspace/app.ts",
        content: FORTY_LINES,
        offset: 0,
        bytesRead: FORTY_LINES.length,
        totalBytes: FORTY_LINES.length,
        truncated: false,
        isBinary: false,
      },
    });

    // 已执行过的请求不再触发定位（static markup 里 effects 不跑，这里断言高亮链路仍在）。
    expect(html).toContain('data-selected-lines="5-6"');
  });

  it("keeps all-invalid ranges without highlight and without errors", () => {
    const html = renderFileContent({
      source: {
        type: "file",
        title: "app.ts",
        path: "/workspace/app.ts",
        lineRanges: [{ startLine: 999, endLine: 1200 }],
        focusRequestId: "focus-4",
      },
      filePreview: {
        path: "/workspace/app.ts",
        content: FORTY_LINES,
        offset: 0,
        bytesRead: FORTY_LINES.length,
        totalBytes: FORTY_LINES.length,
        truncated: false,
        isBinary: false,
      },
    });

    expect(html).toContain('data-selected-lines=""');
    expect(html).toContain("line 1");
  });

  it("does not execute file link focus in markdown preview mode", () => {
    const html = renderFileContent({
      source: {
        type: "file",
        title: "README.md",
        path: "/workspace/README.md",
        lineRanges: [{ startLine: 2, endLine: 3 }],
        focusRequestId: "focus-5",
      },
      markdownViewMode: "preview",
      filePreview: {
        path: "/workspace/README.md",
        content: "# Heading\ntext",
        offset: 0,
        bytesRead: 14,
        totalBytes: 14,
        truncated: false,
        isBinary: false,
      },
    });

    // Markdown/SVG 预览模式保持未执行；code 模式才交给 CodeContent。
    expect(html).not.toContain("<diffs-container");
    expect(html).toContain("data-markdown-preview");
    expect(html).toContain("Heading");
  });
});

describe("resolveFileLinkFocusedRanges", () => {
  it("truncates the end line to the last real line, not counting a trailing newline", () => {
    // 150 行内容 + 末尾换行：split 出 151 个元素，最后一个是空串，不应当作第 151 行。
    const content = `${Array.from({ length: 150 }, () => "x").join("\n")}\n`;
    expect(resolveFileLinkFocusedRanges([{ startLine: 140, endLine: 999 }], content)).toEqual([
      { startLine: 140, endLine: 150 },
    ]);
  });

  it("drops segments whose start line is beyond the file and keeps ordered valid ones", () => {
    const content = "a\nb\nc";
    expect(
      resolveFileLinkFocusedRanges(
        [
          { startLine: 2, endLine: 9 },
          { startLine: 4, endLine: 8 },
        ],
        content,
      ),
    ).toEqual([{ startLine: 2, endLine: 3 }]);
  });

  it("returns null when nothing survives and for missing input", () => {
    expect(resolveFileLinkFocusedRanges(undefined, "a")).toBeNull();
    expect(resolveFileLinkFocusedRanges([], "a")).toBeNull();
    expect(resolveFileLinkFocusedRanges([{ startLine: 9, endLine: 10 }], "a\nb")).toBeNull();
  });

  it("does not swap a reversed range; validation already normalized it upstream", () => {
    // 起始行 35 在 40 行文件内、结束行 30 小于起始行：resolve 只按行数截断，不交换。
    const content = Array.from({ length: 40 }, (_line, index) => `line ${index + 1}`).join("\n");
    expect(resolveFileLinkFocusedRanges([{ startLine: 35, endLine: 30 }], content)).toEqual([
      { startLine: 35, endLine: 30 },
    ]);
  });

  it("renders the open-file action when an oversized file exceeds the 512 KB preview cap", () => {
    const html = renderFileContent({
      source: {
        type: "file",
        title: "large.log",
        path: "/workspace/large.log",
      },
      filePreview: null,
      fileTooLarge: true,
      largeFileOpenAction: createElement("button", { type: "button" }, "Open large file"),
    });

    expect(html).toContain("512 KB");
    expect(html).toContain("Open large file");
  });
});
