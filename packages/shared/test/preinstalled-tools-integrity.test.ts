import { generateKeyPairSync, sign as cryptoSign, createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import {
  computePreinstalledToolsCatalogChecksum,
  NIBI_PREINSTALLED_TOOLS_CATALOG_PUBLIC_KEY_PEM,
  verifyPreinstalledToolsCatalogIntegrity,
  verifyPreinstalledToolsCatalogSignature,
} from "../src/preinstalled-tools/node.js";

// 清单完整性校验端（sha256 现役 + ed25519 验签骨架）：签发端是运营面（密钥生成 / CI
// 签发流程），这里用测试内生成的密钥对证明验签函数的接线语义。
const content = '{"schemaVersion":1,"tools":[]}\n';

describe("computePreinstalledToolsCatalogChecksum / verifyPreinstalledToolsCatalogIntegrity", () => {
  it("sha256 与内容一致 → 通过；篡改内容或 sidecar → 拒绝并说明原因", () => {
    const digest = computePreinstalledToolsCatalogChecksum(content);
    expect(digest).toBe(createHash("sha256").update(content).digest("hex"));
    expect(verifyPreinstalledToolsCatalogIntegrity(content, `${digest}\n`)).toBeNull();
    expect(verifyPreinstalledToolsCatalogIntegrity(`${content}x`, digest)).toMatch(/不一致/);
    expect(verifyPreinstalledToolsCatalogIntegrity(content, `${"0".repeat(64)}`)).toMatch(/不一致/);
  });

  it("sidecar 不是合法 sha256 → 拒绝（fail-closed，不猜）", () => {
    expect(verifyPreinstalledToolsCatalogIntegrity(content, "deadbeef")).toMatch(/sha256/);
    expect(verifyPreinstalledToolsCatalogIntegrity(content, "")).toMatch(/sha256/);
  });
});

describe("verifyPreinstalledToolsCatalogSignature（骨架接线）", () => {
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  const publicKeyPem = publicKey.export({ type: "spki", format: "pem" }).toString();
  const signature = cryptoSign(null, Buffer.from(content), privateKey).toString("base64");

  it("公钥未配置（内置占位常量为空）→ unavailable，不假称通过", () => {
    expect(NIBI_PREINSTALLED_TOOLS_CATALOG_PUBLIC_KEY_PEM).toBe("");
    expect(verifyPreinstalledToolsCatalogSignature(content, signature)).toEqual({
      status: "unavailable",
      reason: "public-key-not-configured",
    });
  });

  it("注入测试公钥：签名匹配 → verified；内容被篡改 → rejected；损坏签名（宽松解码后不匹配）→ rejected", () => {
    expect(verifyPreinstalledToolsCatalogSignature(content, signature, publicKeyPem)).toEqual({
      status: "verified",
    });
    expect(verifyPreinstalledToolsCatalogSignature(`${content}x`, signature, publicKeyPem)).toEqual(
      { status: "rejected", reason: "签名与内容不匹配" },
    );
    // node:crypto 对非法 base64 宽松解码 → verify 返回 false，同样落入 rejected。
    expect(verifyPreinstalledToolsCatalogSignature(content, "not-base64!!", publicKeyPem)).toEqual({
      status: "rejected",
      reason: "签名与内容不匹配",
    });
  });
});
