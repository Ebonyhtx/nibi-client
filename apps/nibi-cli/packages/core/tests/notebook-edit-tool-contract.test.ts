import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { createHash } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import {
  CoreErrorType,
  NotebookEditErrorCode,
  NotebookEditOutputSchema,
  ReadOutputSchema,
  READ_MAX_FILE_SIZE_BYTES,
  createFileSystemError,
  type FileSystemLineEndings,
  type FileSystemPort,
  type FileSystemReadTextRangeResult,
  type FileSystemReadTextResult,
  type FileSystemRevision,
  type FileSystemSearchFilesResult,
  type FileSystemSearchTextResult,
  type FileSystemStatResult,
  type FileSystemWriteTextRequest,
  type PermissionRuleset,
} from "@nibi/contracts";
import { PermissionService, defaultPermissionConfig } from "../src/permission/service.js";
import { notebookCells, NOTEBOOK_INVALID_MESSAGE } from "../src/tool/notebook.js";
import { notebookEditHandler, notebookEditToolEntry } from "../src/tool/handlers/notebook-edit.js";
import { readHandler, readToolEntry } from "../src/tool/handlers/read.js";
import { createReadFileStateKey } from "../src/tool/read-file-state.js";
import type { ReadFileStateMap, ToolExecutionContext } from "../src/tool/types.js";

let tmpDir: string;

beforeEach(async () => {
  tmpDir = await mkdtemp(join(tmpdir(), "nibi-notebook-edit-contract-"));
});

afterEach(async () => {
  await rm(tmpDir, { recursive: true, force: true });
});

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

function codeCell(id: string, source = "print(1)\n", outputs: unknown[] = []): Record<string, unknown> {
  return {
    cell_type: "code",
    execution_count: 3,
    id,
    metadata: {},
    outputs,
    source: [source],
  };
}

function markdownCell(id: string, source = "# Title\n"): Record<string, unknown> {
  return { cell_type: "markdown", id, metadata: {}, source: [source] };
}

function notebook(cells: unknown[], extra: Record<string, unknown> = {}): string {
  return JSON.stringify(
    {
      cells,
      metadata: { kernelspec: { name: "python3" }, language_info: { name: "python" } },
      nbformat: 4,
      nbformat_minor: 5,
      ...extra,
    },
    null,
    1,
  );
}

function cellsOf(content: string | undefined): Array<Record<string, unknown>> {
  if (content === undefined) throw new Error("notebook content is missing");
  return (JSON.parse(content) as { cells: Array<Record<string, unknown>> }).cells;
}

describe("NotebookEdit tool contract", () => {
  it("replaces a cell source by id, clears code outputs and records fresh state", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([
      codeCell("cell-a", "print(1)\n", [{ name: "stdout", output_type: "stream", text: ["1\n"] }]),
      markdownCell("cell-b"),
    ]);
    const fs = createMemoryFileSystem({ [file]: original });
    const context = contextWith(fs, { readFileState: notebookReadState(file, original) });

    const output = await notebookEditHandler(
      { notebook_path: file, cell_id: "cell-a", new_source: "print(2)\n" },
      context,
    );

    expect(cellsOf(fs.files.get(file))).toEqual([
      {
        cell_type: "code",
        execution_count: null,
        id: "cell-a",
        metadata: {},
        outputs: [],
        source: "print(2)\n",
      },
      markdownCell("cell-b"),
    ]);
    // 与 Rust 内核一致：写回 1 空格缩进，其它顶层键原样保留。
    expect(fs.files.get(file)).toBe(
      JSON.stringify(
        {
          cells: cellsOf(fs.files.get(file)),
          metadata: { kernelspec: { name: "python3" }, language_info: { name: "python" } },
          nbformat: 4,
          nbformat_minor: 5,
        },
        null,
        1,
      ),
    );
    expect(output).toMatchObject({
      notebookPath: file,
      editMode: "replace",
      cellId: "cell-a",
      newSource: "print(2)\n",
    });
    expect(NotebookEditOutputSchema.safeParse(output).success).toBe(true);
    expect((output as { structuredPatch: unknown[] }).structuredPatch.length).toBeGreaterThan(0);
    expect(notebookEditToolEntry.formatModelContent?.(output)).toBe(
      "Updated cell cell-a with print(2)\n",
    );
    expect(fs.lastWrite).toMatchObject({
      path: file,
      content: fs.files.get(file),
      createParents: false,
      atomic: true,
      lineEndings: "LF",
    });

    const state = context.readFileState?.get(createReadFileStateKey(file, 1, undefined));
    expect(state).toMatchObject({
      path: file,
      offset: 1,
      limit: undefined,
      isPartialView: false,
      sourceTool: "NotebookEdit",
    });
    expect(JSON.parse(state?.content ?? "null")).toEqual([
      { cellType: "code", cellId: "cell-a", source: "print(2)\n", language: "python" },
      { cellType: "markdown", cellId: "cell-b", source: "# Title\n" },
    ]);
    // 写回后的状态就是最新水位：紧接着的 Read 直接回答未变。
    expect(await readHandler({ file_path: file }, context)).toEqual({
      type: "file_unchanged",
      filePath: file,
    });
  });

  it("keeps the original line endings and encoding reported by the read", async () => {
    const file = join(tmpDir, "crlf.ipynb");
    const original = notebook([markdownCell("cell-b")]).replaceAll("\n", "\r\n");
    const fs = createMemoryFileSystem({ [file]: original });

    await notebookEditHandler(
      { notebook_path: file, cell_id: "cell-b", new_source: "## Heading\n" },
      contextWith(fs, { readFileState: notebookReadState(file, original) }),
    );

    expect(fs.lastWrite?.lineEndings).toBe("CRLF");
    expect(fs.files.get(file)).toContain("\r\n");
    expect(fs.files.get(file)).not.toMatch(/[^\r]\n/u);
  });

  it("inserts a new cell after the target cell with a unique 8-character id", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([codeCell("cell-a"), markdownCell("cell-b")]);
    const fs = createMemoryFileSystem({ [file]: original });
    const context = contextWith(fs, { readFileState: notebookReadState(file, original) });

    const output = await notebookEditHandler(
      {
        notebook_path: file,
        cell_id: "cell-a",
        new_source: "x = 1\n",
        cell_type: "code",
        edit_mode: "insert",
      },
      context,
    );

    const cells = cellsOf(fs.files.get(file));
    expect(cells).toHaveLength(3);
    expect(cells[1]).toEqual({
      cell_type: "code",
      id: expect.stringMatching(/^[0-9a-f]{8}$/u),
      source: "x = 1\n",
      metadata: {},
      execution_count: null,
      outputs: [],
    });
    expect(Object.keys(cells[1]!)).toEqual([
      "cell_type",
      "id",
      "source",
      "metadata",
      "execution_count",
      "outputs",
    ]);
    expect(new Set(cells.map((cell) => cell.id)).size).toBe(3);
    expect(output).toMatchObject({ editMode: "insert", cellId: cells[1]!.id });
    expect(notebookEditToolEntry.formatModelContent?.(output)).toBe(
      `Inserted cell ${cells[1]!.id} with x = 1\n`,
    );
  });

  it("picks another id when the derived one is already used by the notebook", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const taken = createHash("sha256").update("tool_test:0").digest("hex").slice(0, 8);
    const original = notebook([markdownCell(taken)]);
    const fs = createMemoryFileSystem({ [file]: original });

    const output = await notebookEditHandler(
      {
        notebook_path: file,
        cell_id: taken,
        new_source: "late\n",
        cell_type: "markdown",
        edit_mode: "insert",
      },
      contextWith(fs, { readFileState: notebookReadState(file, original) }),
    );

    expect(output).toMatchObject({ cellId: expect.stringMatching(/^[0-9a-f]{8}$/u) });
    expect((output as { cellId: string }).cellId).not.toBe(taken);
    expect(new Set(cellsOf(fs.files.get(file)).map((cell) => cell.id)).size).toBe(2);
  });

  it("inserts a markdown cell at the beginning when cell_id is omitted", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([codeCell("cell-a")]);
    const fs = createMemoryFileSystem({ [file]: original });

    await notebookEditHandler(
      { notebook_path: file, new_source: "# Intro\n", cell_type: "markdown", edit_mode: "insert" },
      contextWith(fs, { readFileState: notebookReadState(file, original) }),
    );

    const cells = cellsOf(fs.files.get(file));
    expect(cells).toHaveLength(2);
    expect(cells[0]).toEqual({
      cell_type: "markdown",
      id: expect.stringMatching(/^[0-9a-f]{8}$/u),
      source: "# Intro\n",
      metadata: {},
    });
  });

  it("leaves notebooks older than nbformat 4.5 without cell ids", async () => {
    const file = join(tmpDir, "legacy.ipynb");
    const legacyCell = { cell_type: "markdown", metadata: {}, source: ["old\n"] };
    const original = notebook([legacyCell], { nbformat_minor: 4 });
    const fs = createMemoryFileSystem({ [file]: original });
    // 两次编辑共用一个上下文：第一次写回刷新的状态就是第二次的 read-before-edit 依据。
    const context = contextWith(fs, { readFileState: notebookReadState(file, original) });

    const replaced = await notebookEditHandler(
      { notebook_path: file, cell_id: "cell-0", new_source: "new\n" },
      context,
    );
    expect((replaced as { cellId: string | null }).cellId).toBeNull();
    expect(notebookEditToolEntry.formatModelContent?.(replaced)).toBe("Updated cell undefined with new\n");

    const inserted = await notebookEditHandler(
      {
        notebook_path: file,
        cell_id: "cell-0",
        new_source: "extra\n",
        cell_type: "markdown",
        edit_mode: "insert",
      },
      context,
    );
    expect((inserted as { cellId: string | null }).cellId).toBeNull();
    // 与 Rust 一致：新 source 写成字符串，不再保留原来的数组形态。
    expect(cellsOf(fs.files.get(file)).map((cell) => cell.source)).toEqual(["new\n", "extra\n"]);
    expect(cellsOf(fs.files.get(file)).every((cell) => !("id" in cell))).toBe(true);
  });

  it("deletes the cell addressed by its cell-N position", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([codeCell("cell-a"), markdownCell("cell-b")]);
    const fs = createMemoryFileSystem({ [file]: original });

    const output = await notebookEditHandler(
      { notebook_path: file, cell_id: "cell-1", edit_mode: "delete", new_source: "" },
      contextWith(fs, { readFileState: notebookReadState(file, original) }),
    );

    expect(cellsOf(fs.files.get(file))).toEqual([codeCell("cell-a")]);
    expect(output).toMatchObject({ editMode: "delete", cellId: "cell-1", newSource: "" });
    expect(notebookEditToolEntry.formatModelContent?.(output)).toBe("Deleted cell cell-1");
  });

  it("changes the cell type only when cell_type is given", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([markdownCell("cell-b")]);
    const fs = createMemoryFileSystem({ [file]: original });

    await notebookEditHandler(
      { notebook_path: file, cell_id: "cell-b", new_source: "x = 1\n", cell_type: "code" },
      contextWith(fs, { readFileState: notebookReadState(file, original) }),
    );
    expect(cellsOf(fs.files.get(file))).toEqual([
      { cell_type: "code", id: "cell-b", metadata: {}, source: "x = 1\n" },
    ]);
  });

  it.each([
    [
      { cell_id: "cell-2" },
      NotebookEditErrorCode.INDEX_OUT_OF_RANGE,
      "Cell with index 2 does not exist in notebook.",
    ],
    [
      { cell_id: "missing-id" },
      NotebookEditErrorCode.CELL_NOT_FOUND,
      'Cell with ID "missing-id" not found in notebook.',
    ],
    [{ cell_id: undefined }, NotebookEditErrorCode.CELL_ID_REQUIRED, "Cell ID must be specified when not inserting a new cell."],
  ])("rejects a target that is not in the notebook: %j", async (patch, errorCode, message) => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([codeCell("cell-a"), markdownCell("cell-b")]);
    const fs = createMemoryFileSystem({ [file]: original });

    const output = await notebookEditHandler(
      { notebook_path: file, new_source: "x\n", ...patch },
      contextWith(fs, { readFileState: notebookReadState(file, original) }),
    );

    expect(output).toEqual({ result: false, errorCode, message });
    expect(fs.lastWrite).toBeUndefined();
  });

  it("requires cell_type when inserting", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([codeCell("cell-a")]);
    const fs = createMemoryFileSystem({ [file]: original });

    expect(
      await notebookEditHandler(
        { notebook_path: file, new_source: "x\n", edit_mode: "insert" },
        contextWith(fs, { readFileState: notebookReadState(file, original) }),
      ),
    ).toEqual({
      result: false,
      errorCode: NotebookEditErrorCode.INSERT_TYPE_REQUIRED,
      message: "Cell type is required when using edit_mode=insert.",
    });
  });

  it("requires the notebook to be read first", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const fs = createMemoryFileSystem({ [file]: notebook([codeCell("cell-a")]) });
    const message = "File has not been read yet. Read it first before writing to it.";

    expect(
      await notebookEditHandler(
        { notebook_path: file, cell_id: "cell-a", new_source: "x\n" },
        contextWith(fs, { readFileState: new Map() }),
      ),
    ).toEqual({ result: false, errorCode: NotebookEditErrorCode.FILE_NOT_READ, message });
    expect(
      await notebookEditHandler(
        { notebook_path: file, cell_id: "cell-a", new_source: "x\n" },
        contextWith(fs, { readFileState: notebookReadState(file, notebook([]), { isPartialView: true }) }),
      ),
    ).toEqual({ result: false, errorCode: NotebookEditErrorCode.FILE_NOT_READ, message });
  });

  it("rejects a notebook that changed after the Read", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([codeCell("cell-a")]);
    const fs = createMemoryFileSystem({ [file]: original });
    fs.touch(file);

    expect(
      await notebookEditHandler(
        { notebook_path: file, cell_id: "cell-a", new_source: "x\n" },
        contextWith(fs, { readFileState: notebookReadState(file, original) }),
      ),
    ).toEqual({
      result: false,
      errorCode: NotebookEditErrorCode.STALE_FILE,
      message:
        "File has been modified since read, either by the user or by a linter. Read it again before attempting to write it.",
    });
    expect(fs.lastWrite).toBeUndefined();
  });

  it("only edits .ipynb files and reports a missing notebook", async () => {
    const text = join(tmpDir, "notes.txt");
    const missing = join(tmpDir, "missing.ipynb");
    const fs = createMemoryFileSystem({ [text]: "plain\n" });

    expect(
      await notebookEditHandler(
        { notebook_path: text, cell_id: "cell-0", new_source: "x\n" },
        contextWith(fs),
      ),
    ).toEqual({
      result: false,
      errorCode: NotebookEditErrorCode.NOT_NOTEBOOK,
      message: "File must be a Jupyter notebook (.ipynb file). For editing other file types, use the Edit tool.",
    });
    expect(
      await notebookEditHandler(
        { notebook_path: missing, cell_id: "cell-0", new_source: "x\n" },
        contextWith(fs, { readFileState: notebookReadState(missing, notebook([])) }),
      ),
    ).toEqual({
      result: false,
      errorCode: NotebookEditErrorCode.FILE_NOT_EXIST,
      message: "Notebook file does not exist.",
    });
  });

  it("rejects notebooks that are not valid JSON or not a notebook", async () => {
    const broken = join(tmpDir, "broken.ipynb");
    const notNotebook = join(tmpDir, "array.ipynb");
    const fs = createMemoryFileSystem({ [broken]: "{\"cells\": [", [notNotebook]: "[1, 2]" });

    expect(
      await notebookEditHandler(
        { notebook_path: broken, cell_id: "cell-0", new_source: "x\n" },
        contextWith(fs, { readFileState: notebookReadState(broken, "{\"cells\": [") }),
      ),
    ).toEqual({
      result: false,
      errorCode: NotebookEditErrorCode.INVALID_NOTEBOOK,
      message: "Notebook file is not valid JSON (it may be truncated, corrupted, or still being written)",
    });
    expect(
      await notebookEditHandler(
        { notebook_path: notNotebook, cell_id: "cell-0", new_source: "x\n" },
        contextWith(fs, { readFileState: notebookReadState(notNotebook, "[1, 2]") }),
      ),
    ).toEqual({
      result: false,
      errorCode: NotebookEditErrorCode.INVALID_NOTEBOOK,
      message: NOTEBOOK_INVALID_MESSAGE,
    });
  });

  it("fails static input checks before any hook or approval", () => {
    const validate = notebookEditToolEntry.validateInput!;
    expect(validate({ notebook_path: "a.txt", cell_id: "c", new_source: "x" }, {})).toMatchObject({
      result: false,
      errorCode: NotebookEditErrorCode.NOT_NOTEBOOK,
    });
    expect(validate({ notebook_path: "a.ipynb", new_source: "x", edit_mode: "insert" }, {})).toMatchObject({
      result: false,
      errorCode: NotebookEditErrorCode.INSERT_TYPE_REQUIRED,
    });
    expect(validate({ notebook_path: "a.ipynb", new_source: "x" }, {})).toMatchObject({
      result: false,
      errorCode: NotebookEditErrorCode.CELL_ID_REQUIRED,
    });
    expect(validate({ notebook_path: "a.ipynb", new_source: "x", cell_type: "code", edit_mode: "insert" }, {})).toEqual({
      result: true,
    });
    // 结构错误交给执行器的 schema 校验，这里不重复报错。
    expect(validate("not-an-object", {})).toEqual({ result: true });
  });

  it("applies Edit path rules to notebook_path", () => {
    const service = new PermissionService(defaultPermissionConfig);
    const file = join(tmpDir, "blocked", "secret.ipynb");
    const projectRules: PermissionRuleset = {
      version: 1,
      deny: [{ toolName: "Edit", ruleContent: `${tmpDir}/blocked/*` }],
    };

    const decision = service.checkPermission(
      {
        input: { notebook_path: file, cell_id: "cell-a", new_source: "redacted" },
        mode: "build",
        riskLevel: notebookEditToolEntry.metadata.riskLevel,
        toolName: "NotebookEdit",
      },
      { ...notebookEditToolEntry.metadata, permission: notebookEditToolEntry.permission },
      projectRules,
    );

    expect(decision).toMatchObject({ allowed: false, decision: "deny" });
  });
});

describe("Read notebook output", () => {
  it("renders cells with their ids, outputs and inline images", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const original = notebook([
      codeCell("cell-a", "print(1)\n", [
        { name: "stdout", output_type: "stream", text: ["1\n", "2\n"] },
        {
          output_type: "display_data",
          data: { "image/png": `${PNG.slice(0, 20)}\n${PNG.slice(20)}`, "text/plain": "<Figure>" },
          metadata: {},
        },
      ]),
      { ...markdownCell("cell-b"), source: "# Title\n" },
      { cell_type: "raw", id: "cell-c", metadata: {}, source: "raw text" },
      {
        cell_type: "code",
        execution_count: 0,
        id: "cell-d",
        metadata: {},
        outputs: [
          { output_type: "error", ename: "ZeroDivisionError", evalue: "division by zero", traceback: ["line 1"] },
        ],
        source: [],
      },
    ]);
    const fs = createMemoryFileSystem({ [file]: original });
    const context = contextWith(fs, { readFileState: new Map() });

    const output = await readHandler({ file_path: file }, context);

    expect(ReadOutputSchema.safeParse(output).success).toBe(true);
    expect(output).toEqual({
      type: "notebook",
      notebookPath: file,
      cells: [
        {
          cellType: "code",
          cellId: "cell-a",
          source: "print(1)\n",
          executionCount: 3,
          language: "python",
          outputs: [
            { type: "stream", text: "1\n2\n" },
            { type: "display_data", text: "<Figure>", image: { imageData: PNG, mediaType: "image/png" } },
          ],
        },
        { cellType: "markdown", cellId: "cell-b", source: "# Title\n" },
        { cellType: "raw", cellId: "cell-c", source: "raw text" },
        {
          cellType: "code",
          cellId: "cell-d",
          source: "",
          language: "python",
          outputs: [{ type: "error", text: "ZeroDivisionError: division by zero\nline 1" }],
        },
      ],
    });
    expect(readToolEntry.formatModelContent?.(output)).toEqual([
      {
        type: "text",
        text: [
          '<cell id="cell-a">print(1)\n</cell id="cell-a">',
          "\n1\n2\n",
          "\n<Figure>",
        ].join("\n"),
      },
      {
        type: "image",
        mediaType: "image/png",
        dataUrl: `data:image/png;base64,${PNG}`,
        source: {
          id: "read-notebook",
          kind: "inline",
          mimeType: "image/png",
          placeholder: "Notebook output",
          sizeBytes: PNG.length,
        },
      },
      {
        type: "text",
        text: [
          '<cell id="cell-b"><cell_type>markdown</cell_type># Title\n</cell id="cell-b">',
          '<cell id="cell-c"><cell_type>raw</cell_type>raw text</cell id="cell-c">',
          '<cell id="cell-d"></cell id="cell-d">',
          "\nZeroDivisionError: division by zero\nline 1",
        ].join("\n"),
      },
    ]);

    // 整份读的状态就是 NotebookEdit 的 read-before-edit 依据。
    const state = context.readFileState?.get(createReadFileStateKey(file, 1, undefined));
    expect(state).toMatchObject({ path: file, offset: 1, limit: undefined, isPartialView: false, sourceTool: "Read" });
    expect(JSON.parse(state?.content ?? "null")).toEqual(notebookCells(JSON.parse(original)));

    const edit = await notebookEditHandler(
      { notebook_path: file, cell_id: "cell-c", new_source: "edited raw" },
      context,
    );
    expect(NotebookEditOutputSchema.safeParse(edit).success).toBe(true);
  });

  it("uses cell-N ids and the notebook language for notebooks without ids", async () => {
    const file = join(tmpDir, "julia.ipynb");
    const original = notebook([{ cell_type: "code", execution_count: 7, metadata: {}, outputs: [], source: "x = 1" }], {
      metadata: { language_info: { name: "julia" } },
      nbformat_minor: 4,
    });
    const output = await readHandler({ file_path: file }, contextWith(createMemoryFileSystem({ [file]: original })));

    expect(output).toEqual({
      type: "notebook",
      notebookPath: file,
      cells: [{ cellType: "code", cellId: "cell-0", source: "x = 1", executionCount: 7, language: "julia", outputs: undefined }],
    });
    expect(output.cells[0]).not.toHaveProperty("outputs");
    // 没有图片的 notebook 只有一个文本块，模型内容直接是字符串。
    expect(readToolEntry.formatModelContent?.(output)).toBe(
      '<cell id="cell-0"><language>julia</language>x = 1</cell id="cell-0">',
    );
  });

  it("replaces oversized outputs with the jq hint", async () => {
    const file = join(tmpDir, "big.ipynb");
    const original = notebook([
      codeCell("cell-a", "print(1)\n", [
        { output_type: "stream", text: "x".repeat(6_050) },
        { output_type: "stream", text: "y".repeat(4_050) },
      ]),
      codeCell("cell-b", "print(2)\n", [{ output_type: "stream", text: "x".repeat(10_050) }]),
      codeCell("cell-c", "print(3)\n", [{ output_type: "stream", text: "ok" }]),
    ]);

    const output = (await readHandler({ file_path: file }, contextWith(createMemoryFileSystem({ [file]: original })))) as {
      cells: Array<{ outputs?: Array<{ text: string }> }>;
    };

    expect(output.cells[0]?.outputs).toEqual([
      {
        type: "stream",
        text: "Outputs are too large to include. Use Bash with: cat <notebook_path> | jq '.cells[0].outputs'",
      },
    ]);
    expect(output.cells[1]?.outputs).toEqual([
      {
        type: "stream",
        text: "Outputs are too large to include. Use Bash with: cat <notebook_path> | jq '.cells[1].outputs'",
      },
    ]);
    expect(output.cells[2]?.outputs).toEqual([{ type: "stream", text: "ok" }]);
  });

  it("answers file_unchanged while the notebook stays as it was read", async () => {
    const file = join(tmpDir, "demo.ipynb");
    const fs = createMemoryFileSystem({ [file]: notebook([codeCell("cell-a")]) });
    const context = contextWith(fs);

    expect(await readHandler({ file_path: file, offset: 5, limit: 2 }, context)).toMatchObject({ type: "notebook" });
    expect(await readHandler({ file_path: file }, context)).toEqual({ type: "file_unchanged", filePath: file });
    fs.touch(file);
    expect(await readHandler({ file_path: file }, context)).toMatchObject({ type: "notebook" });
  });

  it("rejects a notebook that is not valid JSON", async () => {
    const file = join(tmpDir, "broken.ipynb");
    const fs = createMemoryFileSystem({ [file]: "{ not json" });

    await expect(readHandler({ file_path: file }, contextWith(fs))).rejects.toMatchObject({
      type: CoreErrorType.ToolExecutionFailed,
      message: "Notebook file is not valid JSON (it may be truncated, corrupted, or still being written)",
      context: { code: "read_notebook_invalid", filePath: file },
    });
  });

  it("points at Bash with jq when the notebook exceeds the read budget", async () => {
    const file = join(tmpDir, "huge.ipynb");
    const fs = createMemoryFileSystem({
      [file]: notebook([codeCell("cell-a", `"${"x".repeat(READ_MAX_FILE_SIZE_BYTES)}"\n`)]),
    });

    await expect(readHandler({ file_path: file }, contextWith(fs))).rejects.toMatchObject({
      type: CoreErrorType.ToolExecutionFailed,
      message: expect.stringContaining("Use Bash with jq to read specific portions"),
      context: { code: "read_notebook_too_large", filePath: file },
    });
  });
});

function contextWith(
  fileSystemPort: MemoryFileSystem,
  options: {
    readFileState?: ReadFileStateMap;
    workingDirectory?: string;
    workspaceRoot?: string;
  } = {},
): ToolExecutionContext {
  return {
    toolCallId: "tool_test",
    traceId: "trace_test",
    spanId: "span_test",
    abortSignal: new AbortController().signal,
    fileSystemPort,
    readFileState: options.readFileState,
    workingDirectory: options.workingDirectory ?? tmpDir,
    workspaceRoot: options.workspaceRoot ?? tmpDir,
    sessionId: "sess_test",
    turnId: "turn_test",
  };
}

/** Read notebook 之后的状态：内容是单元格视图的 JSON，freshness 字段取自原文件。 */
function notebookReadState(
  filePath: string,
  rawNotebook: string,
  options: { isPartialView?: boolean; mtimeMs?: number } = {},
): ReadFileStateMap {
  let content = "";
  try {
    content = JSON.stringify(notebookCells(JSON.parse(rawNotebook) as Record<string, unknown>));
  } catch {
    content = "";
  }
  return new Map([
    [
      createReadFileStateKey(filePath, 1, undefined),
      {
        path: filePath,
        content,
        offset: 1,
        limit: undefined,
        isPartialView: options.isPartialView ?? false,
        readAt: new Date(),
        sourceTool: "Read" as const,
        revisionId: revisionFor(filePath, rawNotebook, options.mtimeMs ?? 1).id,
        mtimeMs: options.mtimeMs ?? 1,
        sizeBytes: Buffer.byteLength(rawNotebook, "utf8"),
      },
    ],
  ]);
}

interface MemoryFileSystem extends FileSystemPort {
  files: Map<string, string>;
  lastWrite?: FileSystemWriteTextRequest;
  mtimes: Map<string, number>;
  touch(path: string): void;
}

function createMemoryFileSystem(initial: Record<string, string>): MemoryFileSystem {
  const files = new Map(Object.entries(initial));
  const mtimes = new Map<string, number>();
  const fs: MemoryFileSystem = {
    files,
    mtimes,
    touch(path) {
      mtimes.set(path, (mtimes.get(path) ?? 1) + 1);
    },
    async stat(request): Promise<FileSystemStatResult> {
      const content = files.get(request.path);
      if (content === undefined) throw missingFile(request.path);
      const mtimeMs = mtimes.get(request.path) ?? 1;
      return {
        kind: "file",
        path: request.path,
        revision: revisionFor(request.path, content, mtimeMs),
        sizeBytes: Buffer.byteLength(content, "utf8"),
        mtimeMs,
      };
    },
    async readTextFile(request): Promise<FileSystemReadTextResult> {
      const raw = readTextOrThrow(request.path, files);
      const content = raw.replaceAll("\r\n", "\n");
      const mtimeMs = mtimes.get(request.path) ?? 1;
      return {
        bytesRead: Buffer.byteLength(raw, "utf8"),
        content,
        encoding: "utf8",
        lineEndings: raw.includes("\r\n") ? "CRLF" : "LF",
        path: request.path,
        revision: revisionFor(request.path, raw, mtimeMs),
        sizeBytes: Buffer.byteLength(raw, "utf8"),
        truncated: false,
      };
    },
    async readBinaryFile(request) {
      const raw = readTextOrThrow(request.path, files);
      const content = Buffer.from(raw, "utf8");
      return {
        bytesRead: content.byteLength,
        content,
        path: request.path,
        revision: revisionFor(request.path, raw, mtimes.get(request.path) ?? 1),
        sizeBytes: content.byteLength,
      };
    },
    async readTextFileRange(request): Promise<FileSystemReadTextRangeResult> {
      const raw = readTextOrThrow(request.path, files);
      const lines = raw.replaceAll("\r\n", "\n").split("\n");
      const startLine = Math.max(0, Math.trunc(request.offsetLine ?? 0));
      const selected =
        request.limitLines === undefined
          ? lines.slice(startLine)
          : lines.slice(startLine, startLine + Math.max(0, Math.trunc(request.limitLines)));
      return {
        bytesRead: Buffer.byteLength(raw, "utf8"),
        content: selected.join("\n"),
        encoding: "utf8",
        lineCount: selected.length,
        lineEndings: "LF",
        path: request.path,
        revision: revisionFor(request.path, raw, mtimes.get(request.path) ?? 1),
        sizeBytes: Buffer.byteLength(raw, "utf8"),
        startLine: startLine + 1,
        totalLines: lines.length,
        truncated: false,
      };
    },
    async writeTextFile(request) {
      const content = applyLineEndings(request.content, request.lineEndings);
      fs.lastWrite = request;
      files.set(request.path, content);
      fs.touch(request.path);
      return {
        bytesWritten: Buffer.byteLength(content, "utf8"),
        path: request.path,
        revision: revisionFor(request.path, content, mtimes.get(request.path) ?? 1),
      };
    },
    async removeFile(request) {
      const removed = files.delete(request.path);
      if (!removed && request.missingOk !== true) throw missingFile(request.path);
      return { path: request.path, removed };
    },
    async createDirectory(request) {
      return { path: request.path };
    },
    async listDirectory(request) {
      const prefix = `${request.path.replace(/[\\/]+$/u, "")}${sep}`;
      const entries = Array.from(files.keys())
        .filter((path) => path.startsWith(prefix))
        .map((name) => ({ kind: "file" as const, name: name.slice(prefix.length), path: name }));
      return { durationMs: 0, entries, numEntries: entries.length, path: request.path };
    },
    async searchFiles(request): Promise<FileSystemSearchFilesResult> {
      return {
        durationMs: 0,
        files: [],
        numFiles: 0,
        path: request.path,
        pattern: request.pattern,
        truncated: false,
      };
    },
    async searchText(request): Promise<FileSystemSearchTextResult> {
      return {
        durationMs: 0,
        entries: [],
        files: [],
        mode: request.outputMode ?? "files_with_matches",
        numMatches: 0,
        path: request.path,
        pattern: request.pattern,
        truncated: false,
      };
    },
  };
  return fs;
}

function readTextOrThrow(path: string, files: Map<string, string>): string {
  const content = files.get(path);
  if (content === undefined) throw missingFile(path);
  return content;
}

function missingFile(path: string): Error {
  return createFileSystemError({ code: "not_found", message: `missing: ${path}`, path });
}

function applyLineEndings(content: string, lineEndings: FileSystemLineEndings | undefined): string {
  if (lineEndings !== "CRLF") return content;
  return content.replaceAll("\r\n", "\n").split("\n").join("\r\n");
}

function revisionFor(path: string, content: string, mtimeMs = 1): FileSystemRevision {
  return {
    id: `rev:${path}:${content.length}:${Buffer.byteLength(content, "utf8")}:${mtimeMs}`,
    mtimeMs,
    sizeBytes: Buffer.byteLength(content, "utf8"),
  };
}
