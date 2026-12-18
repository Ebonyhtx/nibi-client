import { describe, expect, it } from "vitest";
import { DATA_ROOT_RELOCATION_ERROR_CODES, getDataRootRelocationErrorCode } from "../src/index.js";

describe("getDataRootRelocationErrorCode", () => {
  it("recognizes the structured error code", () => {
    const error = Object.assign(new Error("conflict"), {
      code: DATA_ROOT_RELOCATION_ERROR_CODES.keyConflict,
    });
    expect(getDataRootRelocationErrorCode(error)).toBe(
      DATA_ROOT_RELOCATION_ERROR_CODES.keyConflict,
    );
  });

  it("recognizes the fixed code prefix when only the message survives IPC", () => {
    const error = new Error(
      `Error invoking remote method 'settings.updateDataBaseDir': Error: ${DATA_ROOT_RELOCATION_ERROR_CODES.targetNotEmpty}: target has data`,
    );
    expect(getDataRootRelocationErrorCode(error)).toBe(
      DATA_ROOT_RELOCATION_ERROR_CODES.targetNotEmpty,
    );
  });

  it("does not match relocation codes appearing later in the message", () => {
    const error = new Error(
      `Copy failed: ${DATA_ROOT_RELOCATION_ERROR_CODES.credentialVerificationFailed}`,
    );
    expect(getDataRootRelocationErrorCode(error)).toBeUndefined();
  });

  it("ignores unrelated errors", () => {
    expect(getDataRootRelocationErrorCode(new Error("boom"))).toBeUndefined();
    expect(getDataRootRelocationErrorCode(undefined)).toBeUndefined();
  });
});
