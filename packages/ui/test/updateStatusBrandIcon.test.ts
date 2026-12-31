import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");

function fileHash(path: string): string {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

describe("update dialog brand icon", () => {
  it("uses the same NIBI app icon as the desktop shell and renderer", () => {
    const publicIconHash = fileHash(resolve(repoRoot, "public/icon_512@2x.png"));
    expect(publicIconHash).toBe(
      fileHash(resolve(repoRoot, "apps/nibi-desktop-gpui/assets/icon.png")),
    );
    expect(publicIconHash).toBe(
      fileHash(resolve(repoRoot, "packages/desktop/src/renderer/public/nibi-app-icon.png")),
    );
  });
});
