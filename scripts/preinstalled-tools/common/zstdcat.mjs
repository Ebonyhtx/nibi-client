/**
 * zstd 管道助手：把 .tar.zst 流式解压到 stdout，供 bsdtar 从 stdin 解包。
 * （Node 24 自带 zlib zstd；bsdtar 3.5.2 不认 zst，两者接力即可解 python-build-standalone
 * 的 full 构建，只取许可文本，不整包展开。）
 */
import { createReadStream } from "node:fs";
import { createZstdDecompress } from "node:zlib";
import { pipeline } from "node:stream/promises";

const [, , input] = process.argv;
if (!input) {
  console.error("用法: node zstdcat.mjs <file.tar.zst>");
  process.exit(2);
}
await pipeline(createReadStream(input), createZstdDecompress(), process.stdout);
