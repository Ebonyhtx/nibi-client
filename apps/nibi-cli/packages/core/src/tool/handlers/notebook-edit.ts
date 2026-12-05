// ============================================================
// NotebookEdit Tool Handler
// ============================================================
// 与 Rust 内核 `kernel/crates/tools/src/notebook_edit.rs` 是同一套语义：必须先 Read 过，读后被改过
// 就拒绝；替换、插入、删除一个单元格，写回 `JSON.stringify(notebook, null, 1)` 并保留原编码与换行。

import { createHash } from "node:crypto";
import type {
  ReadFileStateEntry,
  ReadFileStateMap,
  ToolExecutionContext,
  ToolHandler,
  ToolHandlerFailure,
  ToolInputValidationResult,
  ToolEntry,
} from "../types.js";
import {
  CoreErrorType,
  NotebookEditInputJsonSchema,
  NotebookEditInputSchema,
  NotebookEditOutputJsonSchema,
  NotebookEditOutputSchema,
  NOTEBOOK_EDIT_PROVIDER_DESCRIPTION,
  NotebookEditErrorCode,
  createCoreError,
  isFileSystemPortError,
  type FileSystemReadTextResult,
  type NotebookEditInput,
  type NotebookEditOutput,
  type TraceContext,
} from "@nibi/contracts";
import { createStructuredPatch } from "../diff.js";
import {
  findCellIndex,
  indexFromCellId,
  isNotebookPath,
  NOTEBOOK_BAD_JSON_MESSAGE,
  notebookCells,
  notebookHasCellIds,
  parseNotebook,
  serializeNotebook,
  type NotebookRawCell,
} from "../notebook.js";
import { resolveWorkspacePath } from "../path-policy.js";
import {
  createReadFileStateKey,
  findEditableReadFileState,
  normalizeReadFileStateMtimeMs,
} from "../read-file-state.js";
import { createReadFileStateMetadataFromEntry } from "../read-file-state-metadata.js";
import { hasReadStateChanged } from "./edit.js";
import {
  attachToolExecutionTelemetry,
  elapsedMsSince,
  fileByteCount,
  workspaceKind,
} from "./tool-perf.js";

/** 能处理的最大 notebook（100MB）。 */
const MAX_NOTEBOOK_BYTES = 104_857_600;
const NOT_READ_MESSAGE = "File has not been read yet. Read it first before writing to it.";
const STALE_MESSAGE =
  "File has been modified since read, either by the user or by a linter. Read it again before attempting to write it.";
const NOTEBOOK_ONLY_MESSAGE =
  "File must be a Jupyter notebook (.ipynb file). For editing other file types, use the Edit tool.";
const INSERT_TYPE_REQUIRED_MESSAGE = "Cell type is required when using edit_mode=insert.";
const NOTEBOOK_MISSING_MESSAGE = "Notebook file does not exist.";
const NEED_CELL_ID_MESSAGE = "Cell ID must be specified when not inserting a new cell.";
const TOO_LARGE_MESSAGE =
  "Edit rejected: the updated notebook would exceed the maximum size this tool can read (100MB). The file was left unchanged.";

function failure(errorCode: number, message: string): ToolHandlerFailure {
  return { result: false, errorCode, message };
}

function editModeOf(input: Pick<NotebookEditInput, "edit_mode">): NonNullable<NotebookEditInput["edit_mode"]> {
  return input.edit_mode ?? "replace";
}

/** 不碰文件系统就能判定的入参错误，赶在 Hook 与权限确认之前退回。 */
function validateNotebookEditInput(input: unknown): ToolInputValidationResult {
  const parsed = NotebookEditInputSchema.safeParse(input);
  if (!parsed.success) return { result: true };
  const editMode = editModeOf(parsed.data);
  if (!isNotebookPath(parsed.data.notebook_path)) {
    return failure(NotebookEditErrorCode.NOT_NOTEBOOK, NOTEBOOK_ONLY_MESSAGE);
  }
  if (editMode === "insert" && parsed.data.cell_type === undefined) {
    return failure(NotebookEditErrorCode.INSERT_TYPE_REQUIRED, INSERT_TYPE_REQUIRED_MESSAGE);
  }
  if (editMode !== "insert" && parsed.data.cell_id === undefined) {
    return failure(NotebookEditErrorCode.CELL_ID_REQUIRED, NEED_CELL_ID_MESSAGE);
  }
  return { result: true };
}

export const notebookEditHandler: ToolHandler = async (input, context) => {
  const { notebook_path, cell_id, new_source, cell_type, edit_mode } = NotebookEditInputSchema.parse(
    input,
  ) as NotebookEditInput;
  const fileSystemPort = context.fileSystemPort;
  if (!fileSystemPort) {
    throw createCoreError(
      CoreErrorType.ConfigurationError,
      "FileSystemPort is not configured for NotebookEdit tool",
      {
        context: {
          toolCallId: context.toolCallId,
          toolName: "NotebookEdit",
        },
        recoverable: false,
      },
    );
  }
  if (!notebook_path) {
    // 空路径由共享 path-policy 抛出普通异常，绕过工具自己的 code + message 失败契约。
    return failure(NotebookEditErrorCode.INVALID_PATH, "Tool path must not be empty");
  }

  const filePath = resolveWorkspacePath({
    inputPath: notebook_path,
    operation: "write",
    workingDirectory: context.workingDirectory,
    workspaceRoot: context.workspaceRoot,
  });
  const editMode = editModeOf({ edit_mode });
  if (!isNotebookPath(filePath)) {
    return failure(NotebookEditErrorCode.NOT_NOTEBOOK, NOTEBOOK_ONLY_MESSAGE);
  }
  if (editMode === "insert" && cell_type === undefined) {
    return failure(NotebookEditErrorCode.INSERT_TYPE_REQUIRED, INSERT_TYPE_REQUIRED_MESSAGE);
  }
  if (editMode !== "insert" && cell_id === undefined) {
    return failure(NotebookEditErrorCode.CELL_ID_REQUIRED, NEED_CELL_ID_MESSAGE);
  }

  const readFileState = context.readFileState;
  const lastRead = findEditableReadFileState(readFileState, filePath);
  if (readFileState && (!lastRead || lastRead.isPartialView)) {
    return failure(NotebookEditErrorCode.FILE_NOT_READ, NOT_READ_MESSAGE);
  }

  const readStartedAt = Date.now();
  let read: FileSystemReadTextResult;
  try {
    read = await fileSystemPort.readTextFile(
      { path: filePath, trace: createNotebookEditTrace(context) },
      { signal: context.abortSignal },
    );
  } catch (error) {
    if (isFileSystemPortError(error) && error.code === "not_found") {
      return failure(NotebookEditErrorCode.FILE_NOT_EXIST, NOTEBOOK_MISSING_MESSAGE);
    }
    throw error;
  }
  const fsReadMs = elapsedMsSince(readStartedAt);

  if (lastRead && hasReadStateChanged(lastRead, read)) {
    return failure(NotebookEditErrorCode.STALE_FILE, STALE_MESSAGE);
  }

  const parsed = parseNotebook(read.content);
  if (!parsed.ok) {
    return failure(
      NotebookEditErrorCode.INVALID_NOTEBOOK,
      parsed.message === NOTEBOOK_BAD_JSON_MESSAGE
        ? "Notebook file is not valid JSON (it may be truncated, corrupted, or still being written)"
        : parsed.message,
    );
  }
  const cells = parsed.cells;

  // 目标单元格必须在 notebook 里：先按 ID 找，找不到再按 `cell-N` 解析。
  // 校验与修改共用同一次读取，所以 replace 的下标一定落在现有单元格上。
  let index = 0;
  if (cell_id !== undefined) {
    const cellFailure = validateCellTarget(cells, cell_id);
    if (cellFailure) return cellFailure;
    index = findCellIndex(cells, cell_id) ?? 0;
    if (editMode === "insert") index += 1;
  }

  // nbformat ≥ 4.5 才有单元格 ID；更早的版本结果里是 null。
  const newCellId = notebookHasCellIds(parsed.notebook)
    ? editMode === "insert"
      ? allocateCellId(context.toolCallId, cells)
      : (cell_id ?? null)
    : null;

  switch (editMode) {
    case "delete":
      cells.splice(index, 1);
      break;
    case "insert": {
      const kind = cell_type === "markdown" ? "markdown" : "code";
      const cell: NotebookRawCell = { cell_type: kind };
      if (newCellId !== null) cell.id = newCellId;
      cell.source = new_source;
      cell.metadata = {};
      if (kind === "code") {
        cell.execution_count = null;
        cell.outputs = [];
      }
      cells.splice(index, 0, cell);
      break;
    }
    default: {
      const cell = cells[index] as NotebookRawCell | undefined;
      if (cell === undefined) {
        return failure(NotebookEditErrorCode.INDEX_OUT_OF_RANGE, indexMissingMessage(index));
      }
      cell.source = new_source;
      if (cell.cell_type === "code") {
        cell.execution_count = null;
        cell.outputs = [];
      }
      if (cell_type !== undefined && cell.cell_type !== cell_type) {
        cell.cell_type = cell_type;
      }
    }
  }

  const updated = serializeNotebook(parsed.notebook);
  if (fileByteCount(updated) > MAX_NOTEBOOK_BYTES) {
    return failure(NotebookEditErrorCode.TOO_LARGE, TOO_LARGE_MESSAGE);
  }

  const writeStartedAt = Date.now();
  const writeResult = await fileSystemPort.writeTextFile(
    {
      path: filePath,
      content: updated,
      encoding: read.encoding,
      lineEndings: read.lineEndings ?? detectLineEndings(read.content),
      createParents: false,
      atomic: true,
      expectedRevision: read.revision,
      trace: createNotebookEditTrace(context),
    },
    { signal: context.abortSignal },
  );
  const fsWriteMs = elapsedMsSince(writeStartedAt);

  const readFileStateEntry = updateReadFileStateAfterNotebookEdit(
    readFileState,
    filePath,
    JSON.stringify(notebookCells(parsed.notebook)),
    writeResult.revision,
  );
  if (readFileStateEntry && context.recordReadFileStateMetadata) {
    const metadata = createReadFileStateMetadataFromEntry({
      completedAt: readFileStateEntry.readAt,
      entry: readFileStateEntry,
      toolName: "NotebookEdit",
    });
    if (metadata) context.recordReadFileStateMetadata(metadata);
  }

  const structuredPatch = createStructuredPatch({
    filePath: notebook_path,
    oldContent: read.content,
    newContent: updated,
  });

  return attachToolExecutionTelemetry(
    {
      notebookPath: notebook_path,
      editMode,
      cellId: newCellId,
      newSource: editMode === "delete" ? "" : new_source,
      structuredPatch,
    } satisfies NotebookEditOutput,
    {
      detail: {
        kind: "patch",
        filesystem: {
          readMs: fsReadMs,
          writeMs: fsWriteMs,
          fileCount: 1,
          totalBytes: fileByteCount(updated),
          maxFileBytes: fileByteCount(updated),
          workspaceKind: workspaceKind(context),
        },
        patch: {
          matchMs: 0,
          hunkCount: structuredPatch.length,
          matchAttempts: 1,
        },
      },
    },
  );
};

function validateCellTarget(
  cells: readonly NotebookRawCell[],
  cellId: string,
): ToolHandlerFailure | undefined {
  if (cells.some((cell) => cell.id === cellId)) return undefined;
  const index = indexFromCellId(cellId);
  if (index === undefined) {
    return failure(
      NotebookEditErrorCode.CELL_NOT_FOUND,
      `Cell with ID "${cellId}" not found in notebook.`,
    );
  }
  if (index >= cells.length) {
    return failure(NotebookEditErrorCode.INDEX_OUT_OF_RANGE, indexMissingMessage(index));
  }
  return undefined;
}

function indexMissingMessage(index: number): string {
  return `Cell with index ${index} does not exist in notebook.`;
}

/**
 * 新单元格的 ID（8 位十六进制）：由这次调用的 ID 决定，重放时不变；撞上 notebook 里已有的
 * ID 时换一个派生位，nbformat 要求同一份 notebook 内 ID 唯一。
 */
function allocateCellId(toolCallId: string, cells: readonly NotebookRawCell[]): string {
  const existing = new Set(
    cells.map((cell) => cell.id).filter((id): id is string => typeof id === "string"),
  );
  for (let attempt = 0; ; attempt += 1) {
    const id = createHash("sha256")
      .update(`${toolCallId}:${attempt}`)
      .digest("hex")
      .slice(0, 8);
    if (!existing.has(id)) return id;
  }
}

function updateReadFileStateAfterNotebookEdit(
  readFileState: ReadFileStateMap | undefined,
  filePath: string,
  content: string,
  revision: FileSystemReadTextResult["revision"] | undefined,
): ReadFileStateEntry | undefined {
  if (!readFileState) return undefined;
  const entry: ReadFileStateEntry = {
    path: filePath,
    content,
    offset: 1,
    limit: undefined,
    isPartialView: false,
    readAt: new Date(),
    sourceTool: "NotebookEdit",
    revisionId: revision?.id,
    mtimeMs: normalizeReadFileStateMtimeMs(revision?.mtimeMs),
    sizeBytes: revision?.sizeBytes ?? fileByteCount(content),
  };
  readFileState.set(createReadFileStateKey(filePath, 1, undefined), entry);
  return entry;
}

function createNotebookEditTrace(context: ToolExecutionContext): TraceContext {
  return {
    traceId: context.traceId,
    spanId: context.spanId,
    parentSpanId: context.parentSpanId,
    sessionId: context.sessionId,
    turnId: context.turnId,
  } as unknown as TraceContext;
}

function detectLineEndings(content: string): "LF" | "CRLF" {
  let crlfCount = 0;
  let lfCount = 0;
  for (let index = 0; index < content.length; index += 1) {
    if (content[index] !== "\n") continue;
    if (index > 0 && content[index - 1] === "\r") {
      crlfCount += 1;
    } else {
      lfCount += 1;
    }
  }
  return crlfCount > lfCount ? "CRLF" : "LF";
}

function formatNotebookEditModelContent(output: unknown): string {
  const parsed = NotebookEditOutputSchema.safeParse(output);
  if (!parsed.success) return "";
  const { editMode, cellId, newSource } = parsed.data;
  const shown = cellId ?? "undefined";
  switch (editMode) {
    case "insert":
      return `Inserted cell ${shown} with ${newSource}`;
    case "delete":
      return `Deleted cell ${shown}`;
    default:
      return `Updated cell ${shown} with ${newSource}`;
  }
}

export const notebookEditToolEntry: ToolEntry = {
  capability: "Replace, insert or delete a single cell in a Jupyter notebook",
  metadata: {
    name: "NotebookEdit",
    description: NOTEBOOK_EDIT_PROVIDER_DESCRIPTION,
    readOnly: false,
    destructive: false,
    concurrentSafe: false,
    timeoutMs: 30000,
    maxOutputBytes: 1_000_000,
    sideEffectScope: "workspace",
    riskLevel: "medium",
    needsApproval: true,
    // 与 Rust 一致：延迟加载，经 ToolSearch 按 searchHint 找到后再调用。
    shouldDefer: true,
    searchHint: "edit Jupyter notebook cells (.ipynb)",
  },
  handler: notebookEditHandler,
  validateInput: validateNotebookEditInput,
  formatModelContent: formatNotebookEditModelContent,
  inputSchema: NotebookEditInputJsonSchema,
  outputSchema: NotebookEditOutputJsonSchema,
  runtimeInputSchema: NotebookEditInputSchema,
  runtimeOutputSchema: NotebookEditOutputSchema,
  permission: {
    permission: "edit",
    reason: "NotebookEdit modifies a notebook file through the file-system adapter",
    riskLevel: "medium",
    sideEffectScope: "workspace",
    needsApproval: true,
    patternSources: ["path"],
    alwaysAllowPatternSources: ["path"],
    denyPriority: "beforeAsk",
  },
  resultBudget: {
    maxInlineBytes: 1_000_000,
    maxModelBytes: 100_000,
    strategy: "truncate",
    preview: {
      maxBytes: 100_000,
      direction: "head",
    },
  },
  timeout: {
    defaultMs: 30000,
    maxMs: 30000,
    allowCallOverride: false,
  },
  cancellation: {
    supported: true,
    cleanup: "bestEffort",
    userVisibleMessage: "NotebookEdit was cancelled before the file operation completed",
  },
  trace: {
    required: true,
    propagateToAdapters: true,
    recordInput: "summary",
    recordOutput: "summary",
  },
};
