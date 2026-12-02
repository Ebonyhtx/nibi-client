/**
 * 预装工具制作管线 —— 确定性 tar.gz 归档层（NIBI 版）。
 *
 * 对齐上游 archive.mjs 的职责（「安全相对链接、固定顺序/权限/时间、流式 tar.gz 与摘要」）：
 * - 条目按相对路径排序（与仓库 scripts/deterministic-tar-archive.mjs 同一 localeCompare("en") 口径）；
 * - 固定元数据：mtime=0、uid/gid=0、root/root、目录 0o755、按执行位归一 0o644/0o755；
 * - ustar 格式 + 超长路径走 PAX 扩展头（TeX Live 的深路径会超 ustar 的 155+100 上限）；
 * - 流式写出（LibreOffice 树 ~1.6GB，不能整包进内存），写出同时计算最终 .tar.gz 的 sha256；
 * - gzip 头固定 mtime=0（Node zlib 流默认写 MTIME=0，构建自检确认）。
 */
import { createHash } from "node:crypto";
import { createWriteStream } from "node:fs";
import { lstat, readdir, readlink } from "node:fs/promises";
import { join } from "node:path";
import { Transform } from "node:stream";
import { createGzip } from "node:zlib";

function writeTarOctal(buffer, offset, length, value) {
  const text = Math.trunc(value)
    .toString(8)
    .padStart(length - 1, "0");
  buffer.write(text.slice(-(length - 1)), offset, length - 1, "ascii");
  buffer[offset + length - 1] = 0;
}

/** ustar 100+155 路径拆分；拆不开交给 PAX。 */
export function splitUstarPath(normalizedPath) {
  if (Buffer.byteLength(normalizedPath) <= 100) return { name: normalizedPath, prefix: "" };
  const parts = normalizedPath.split("/");
  for (let index = 1; index < parts.length; index += 1) {
    const prefix = parts.slice(0, index).join("/");
    const name = parts.slice(index).join("/");
    if (Buffer.byteLength(prefix) <= 155 && Buffer.byteLength(name) <= 100) {
      return { name, prefix };
    }
  }
  return null;
}

function buildUstarHeader(entry) {
  const header = Buffer.alloc(512, 0);
  const { name, prefix } = splitUstarPath(entry.relativePath);
  const mode = entry.type === "file" ? entry.mode : entry.type === "directory" ? 0o755 : 0o777;
  const size = entry.type === "file" ? entry.size : 0;
  const typeFlag = entry.type === "directory" ? "5" : entry.type === "symlink" ? "2" : "0";

  header.write(name, 0, 100, "utf8");
  writeTarOctal(header, 100, 8, mode);
  writeTarOctal(header, 108, 8, 0); // uid
  writeTarOctal(header, 116, 8, 0); // gid
  writeTarOctal(header, 124, 12, size);
  writeTarOctal(header, 136, 12, 0); // mtime
  header.fill(0x20, 148, 156); // checksum 占位
  header.write(typeFlag, 156, 1, "ascii");
  if (entry.type === "symlink") header.write(entry.linkName, 157, 100, "utf8");
  header.write("ustar", 257, 5, "ascii");
  header[262] = 0; // version "00"
  header.write("00", 263, 2, "ascii");
  header.write("root", 265, 32, "ascii");
  header.write("root", 297, 32, "ascii");
  header.write(prefix, 345, 155, "utf8");

  let checksum = 0;
  for (const byte of header) checksum += byte;
  const checksumText = checksum.toString(8).padStart(6, "0");
  header.write(checksumText.slice(-6), 148, 6, "ascii");
  header[154] = 0;
  header[155] = 0x20;
  return header;
}

/** PAX records："N path=value\n"，N 含自身长度（含 N 的位数，需要收敛迭代）。 */
function buildPaxRecords(records) {
  let out = "";
  for (const [key, value] of Object.entries(records)) {
    const payload = Buffer.byteLength(`${key}=${value}\n`, "utf8");
    let length = payload + 2; // 至少 "N " 两位
    let record = null;
    for (let attempt = 0; attempt < 10; attempt += 1) {
      const digits = String(length).length;
      const next = digits + 1 + payload;
      if (next === length) {
        record = `${length} ${key}=${value}\n`;
        break;
      }
      length = next;
    }
    if (record === null) throw new Error("PAX record 长度未收敛");
    out += record;
  }
  return Buffer.from(out, "utf8");
}

/** PAX 扩展头（typeflag 'x'）：512 头 + records 体（补零到 512 倍数）。 */
function buildPaxEntry(records, headerName) {
  const body = buildPaxRecords(records);
  const paddedBody = Buffer.alloc(Math.ceil(body.length / 512) * 512, 0);
  body.copy(paddedBody, 0);
  const header = Buffer.alloc(512, 0);
  header.write(headerName.slice(-100), 0, 100, "utf8");
  writeTarOctal(header, 100, 8, 0o644);
  writeTarOctal(header, 108, 8, 0);
  writeTarOctal(header, 116, 8, 0);
  writeTarOctal(header, 124, 12, body.length);
  writeTarOctal(header, 136, 12, 0);
  header.fill(0x20, 148, 156);
  header.write("x", 156, 1, "ascii");
  header.write("ustar", 257, 5, "ascii");
  header[262] = 0;
  header.write("00", 263, 2, "ascii");
  header.write("root", 265, 32, "ascii");
  header.write("root", 297, 32, "ascii");
  let checksum = 0;
  for (const byte of header) checksum += byte;
  const checksumText = checksum.toString(8).padStart(6, "0");
  header.write(checksumText.slice(-6), 148, 6, "ascii");
  header[154] = 0;
  header[155] = 0x20;
  return [header, paddedBody];
}

async function* walkTree(rootPath) {
  // 与仓库确定性归档同口径的排序：localeCompare("en")。目录先于其子条目由排序自然保证
  // （目录名 "a/" 前缀小于 "a/x"）；这里对每个目录的 children 排序即可。
  const stack = [{ absolute: rootPath, relative: "" }];
  while (stack.length) {
    const current = stack.pop();
    const stat = await lstat(current.absolute);
    if (stat.isDirectory()) {
      if (current.relative)
        yield { type: "directory", relativePath: current.relative + "/", size: 0 };
      const children = (await readdir(current.absolute))
        .slice()
        .sort((a, b) => a.localeCompare(b, "en"));
      for (let index = children.length - 1; index >= 0; index -= 1) {
        const child = children[index];
        stack.push({
          absolute: join(current.absolute, child),
          relative: current.relative ? `${current.relative}/${child}` : child,
        });
      }
      continue;
    }
    if (stat.isSymbolicLink()) {
      yield {
        type: "symlink",
        relativePath: current.relative,
        linkName: (await readlink(current.absolute)).replace(/\\/gu, "/"),
        size: 0,
      };
      continue;
    }
    if (!stat.isFile()) throw new Error(`不支持的归档条目: ${current.absolute}`);
    yield {
      type: "file",
      relativePath: current.relative,
      size: stat.size,
      mode: stat.mode & 0o111 ? 0o755 : 0o644,
      absolutePath: current.absolute,
    };
  }
}

/**
 * 把 staging 树打成确定性 tar.gz（流式）。
 * 返回 { sizeBytes, sha256, entryCount }。
 */
export async function packTarGz({ sourcePath, outputPath, log = () => {} }) {
  const hash = createHash("sha256");
  let bytesWritten = 0;
  let entryCount = 0;
  const output = createWriteStream(outputPath, { flags: "wx" });
  const counting = new Transform({
    transform(chunk, _encoding, callback) {
      bytesWritten += chunk.length;
      hash.update(chunk);
      callback(null, chunk);
    },
  });
  const gzip = createGzip({ level: 9 });
  let lastLogBytes = 0;

  // 手写背压写入 gzip；错误经任一流冒泡，收尾由 output close 事件统一判定。
  const failure = new Promise((_resolve, reject) => {
    gzip.on("error", reject);
    counting.on("error", reject);
    output.on("error", reject);
  });
  gzip.pipe(counting);
  counting.pipe(output);
  failure.catch(() => undefined); // 防止未处理 rejection 在 await 之前抢占。

  const write = async (chunk) => {
    if (!gzip.write(chunk)) {
      await new Promise((resolve) => gzip.once("drain", resolve));
    }
  };
  const writeFileChunk = async (sourceStream) => {
    for await (const chunk of sourceStream) {
      if (bytesWritten - lastLogBytes > 200 * 1024 * 1024) {
        log.info(`  归档已写出 ${(bytesWritten / 1024 / 1024).toFixed(0)} MB`);
        lastLogBytes = bytesWritten;
      }
      if (!gzip.write(chunk)) {
        await new Promise((resolve) => gzip.once("drain", resolve));
      }
    }
  };

  for await (const entry of walkTree(sourcePath)) {
    entryCount += 1;
    const normalized = entry.relativePath.replace(/\\/gu, "/");
    if (normalized.includes("\0")) throw new Error(`归档路径含 NUL: ${normalized}`);
    const needsPax = splitUstarPath(normalized) === null;
    if (needsPax) {
      // PAX 扩展头放完整路径；头部自身名字按 GNU 惯例带 PaxHeader 前缀（不歧义即可）。
      const [paxHeader, paxBody] = buildPaxEntry(
        { path: normalized },
        `./PaxHeader/${normalized.slice(-80)}`,
      );
      await write(paxHeader);
      await write(paxBody);
    }
    await write(buildUstarHeader({ ...entry, relativePath: normalized }));
    if (entry.type === "file") {
      const { createReadStream } = await import("node:fs");
      await writeFileChunk(createReadStream(entry.absolutePath, { highWaterMark: 1 << 20 }));
      const padding = (512 - (entry.size % 512)) % 512;
      if (padding > 0) await write(Buffer.alloc(padding, 0));
    }
  }
  await write(Buffer.alloc(1024, 0)); // 结尾两块零
  gzip.end();
  await Promise.race([failure, new Promise((resolve) => output.on("close", resolve))]);
  return { sizeBytes: bytesWritten, sha256: hash.digest("hex"), entryCount };
}
