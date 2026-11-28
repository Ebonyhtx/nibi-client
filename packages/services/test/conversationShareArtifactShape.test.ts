import { describe, expect, it } from "vitest";
import {
  matchShareFileArtifact,
  normalizeShareMimeType,
  shareFileExtension,
} from "../src/conversation-share/conversationShareArtifactDiscovery.js";
import type { ConversationShareCapabilities } from "../src/conversation-share/contract.js";

// 回归：选择阶段预检与发布阶段共用同一份产物判定（只此一份），发布不再把无扩展名附件
// 盲回退成 txt 上传（上游修复：预检提示“跳过”、发布却当作 txt 的分裂行为）。

const capabilities = {
  max_artifact_bytes: 1024,
  allowed_artifacts: [
    {
      type: "text",
      extensions: [".txt", ".md"],
      mime_types: ["text/plain", "text/markdown"],
    },
  ],
} as ConversationShareCapabilities;

describe("share artifact type matching (single source of truth)", () => {
  it("extracts the real extension or none at all — never a fabricated one", () => {
    expect(shareFileExtension("notes.txt")).toBe("txt");
    expect(shareFileExtension("notes.md")).toBe("md");
    expect(shareFileExtension("no-extension")).toBeUndefined();
    expect(shareFileExtension("archive.tar.gz")).toBe("gz");
    expect(shareFileExtension("dotfile")).toBeUndefined();
  });

  it("normalizes mime before matching parameters and charset suffixes", () => {
    expect(normalizeShareMimeType("text/plain; charset=utf-8")).toBe("text/plain");
    expect(normalizeShareMimeType("  TEXT/Markdown ")).toBe("text/markdown");
    expect(normalizeShareMimeType("")).toBe("application/octet-stream");
  });

  it("matches an attachment only when extension and mime both qualify", () => {
    expect(
      matchShareFileArtifact(capabilities, "/workspace/notes.md", "text/markdown; charset=utf-8"),
    ).toEqual({ artifactType: "text", extension: "md", mimeType: "text/markdown" });
  });

  it("refuses an extensionless attachment instead of masquerading it as txt", () => {
    expect(
      matchShareFileArtifact(capabilities, "/workspace/no-extension", "text/plain"),
    ).toBeUndefined();
    expect(matchShareFileArtifact(capabilities, "/workspace/blob.bin", "application/octet-stream")).toBeUndefined();
  });

  it("still matches a plain text artifact after the shared rules", () => {
    expect(
      matchShareFileArtifact(capabilities, "/workspace/clip.txt", "text/plain"),
    ).toEqual({ artifactType: "text", extension: "txt", mimeType: "text/plain" });
  });
});
