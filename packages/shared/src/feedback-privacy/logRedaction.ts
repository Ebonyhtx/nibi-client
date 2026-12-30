import { isTokenCountKeyName } from "./tokenCountKey.js";

const BEGIN_PREFIX = "-----BEGIN ";
const PRIVATE_KEY_SUFFIX = "PRIVATE KEY-----";
const VALID_PEM_BODY_CHAR = /[A-Za-z0-9+/=\s\\:,.-]/;

function isValidPemLabel(label: string): boolean {
  for (let index = 0; index < label.length; index += 1) {
    const code = label.charCodeAt(index);
    const isUpper = code >= 65 && code <= 90;
    const isDigit = code >= 48 && code <= 57;
    if (!isUpper && !isDigit && code !== 32) return false;
  }
  return true;
}

function findLineEnd(text: string, from: number): number {
  const lf = text.indexOf("\n", from);
  const cr = text.indexOf("\r", from);
  if (lf < 0) return cr < 0 ? text.length : cr;
  if (cr < 0) return lf;
  return Math.min(lf, cr);
}

function hasOnlyPemBodyChars(text: string, start: number, end: number): boolean {
  for (let index = start; index < end; index += 1) {
    if (!VALID_PEM_BODY_CHAR.test(text[index]!)) return false;
  }
  return true;
}

/**
 * 删除私钥块，范围不越过缺 END 时的行尾；工单正文与日志脱敏共用。
 * 采用线性扫面，避免回溯正则风险及缺 END 时吞掉后文。
 */
export function redactPrivateKeyBlocks(text: string, placeholder: string): string {
  let cursor = 0;
  let output = "";

  while (cursor < text.length) {
    const begin = text.indexOf(BEGIN_PREFIX, cursor);
    if (begin < 0) {
      return cursor === 0 ? text : output + text.slice(cursor);
    }

    const lineEnd = findLineEnd(text, begin);
    const labelStart = begin + BEGIN_PREFIX.length;
    const suffixIndex = text.indexOf(PRIVATE_KEY_SUFFIX, labelStart);
    if (suffixIndex < 0 || suffixIndex >= lineEnd) {
      output += text.slice(cursor, begin + BEGIN_PREFIX.length);
      cursor = begin + BEGIN_PREFIX.length;
      continue;
    }

    const label = text.slice(labelStart, suffixIndex);
    if (!isValidPemLabel(label)) {
      output += text.slice(cursor, begin + BEGIN_PREFIX.length);
      cursor = begin + BEGIN_PREFIX.length;
      continue;
    }

    const headerEnd = suffixIndex + PRIVATE_KEY_SUFFIX.length;
    const endMarker = `-----END ${label}${PRIVATE_KEY_SUFFIX}`;
    const endIndex = text.indexOf(endMarker, headerEnd);
    const blockEnd =
      endIndex >= 0 && hasOnlyPemBodyChars(text, headerEnd, endIndex)
        ? endIndex + endMarker.length
        : lineEnd;

    output += text.slice(cursor, begin) + placeholder;
    cursor = blockEnd;
  }

  return cursor === 0 ? text : output;
}

/** 日志脱敏占位符；手动导出与反馈上传包共用。 */
export const LOG_REDACTED_PLACEHOLDER = "***REDACTED***";
const REDACTED_PLACEHOLDER = LOG_REDACTED_PLACEHOLDER;

const SENSITIVE_KEY_SUBSTRING_PATTERN = [
  "password",
  "passwd",
  "pwd",
  "secret",
  "token",
  "credential",
  "api(?:_|-)?key",
  "access(?:_|-)?key",
  "private(?:_|-)?key",
  "auth",
  "cookie",
  "dsn",
  "conn(?:ection)?(?:_|-)?str(?:ing)?",
  "database(?:_|-)?url",
  "db(?:_|-)?url",
].join("|");
const SENSITIVE_KEY_NAME_REGEX = new RegExp(`(?:${SENSITIVE_KEY_SUBSTRING_PATTERN})`, "i");

const NON_SENSITIVE_KEY_NAME_ALLOWLIST_REGEX = new RegExp(
  "^(?:public_key|keywords?|tokenizer|build_snapshot|author(?:s|ity|ed)?)$".replaceAll(
    "_",
    "(?:_|-)?",
  ),
  "i",
);

function isSensitiveKeyName(keyName: string): boolean {
  if (isTokenCountKeyName(keyName) || NON_SENSITIVE_KEY_NAME_ALLOWLIST_REGEX.test(keyName)) {
    return false;
  }
  return SENSITIVE_KEY_NAME_REGEX.test(keyName);
}

const JSON_STYLE_SENSITIVE_VALUE_REGEX =
  /(["'])([A-Za-z0-9_.-]+)\1(\s*:\s*)("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|[[{]|[^,\r\n}\]]+)/g;
const ASSIGNMENT_STYLE_SENSITIVE_VALUE_REGEX =
  /((?:^|\n)[ \t]*)([A-Za-z0-9_.-]+)([ \t]*=[ \t]*)([^\r\n#]+)/g;
const HEADER_STYLE_SENSITIVE_VALUE_REGEX =
  /((?:^|\n)[ \t]*)([A-Za-z0-9-]+)([ \t]*:[ \t]*)([^\r\n]+)/g;
const BEARER_TOKEN_REGEX = /(Bearer\s+)([^\s"']+)/g;
const QUERY_TOKEN_REGEX =
  /([?&](?:key|api(?:_|-)?key|access(?:_|-)?token|refresh(?:_|-)?token|token|password|passwd|pwd|secret|client(?:_|-)?secret|auth(?:_|-)?token|session(?:_|-)?token|auth|(?:x-amz-|x-goog-)?signature|x-amz-(?:credential|security-token)|x-goog-credential|sig)=)([^&#\s]+)/gi;
const CONNECTION_STRING_CREDENTIALS_REGEX =
  /\b([a-z][a-z0-9+.-]*:\/\/)([^:/\s]*):([^/\s]+)@(?=[^@/\s])/gi;
const MAX_JSON_REDACTION_DEPTH = 256;
const JSON_DEPTH_EXCEEDED = Symbol("json-redaction-depth-exceeded");
const JSON_DEPTH_EXCEEDED_LINE = JSON.stringify({
  exportRedaction: `line replaced: JSON nested deeper than ${MAX_JSON_REDACTION_DEPTH} levels`,
});

function redactValue(rawValue: string, quoteBareValue = false): string {
  const leadingSpaces = rawValue.match(/^\s*/)?.[0] ?? "";
  const trailingSpaces = rawValue.match(/\s*$/)?.[0] ?? "";
  const core = rawValue.trim();
  const quote =
    core.startsWith('"') && core.endsWith('"')
      ? '"'
      : core.startsWith("'") && core.endsWith("'")
        ? "'"
        : quoteBareValue
          ? '"'
          : "";
  const redacted = quote ? `${quote}${REDACTED_PLACEHOLDER}${quote}` : REDACTED_PLACEHOLDER;
  return `${leadingSpaces}${redacted}${trailingSpaces}`;
}

function redactHeaderValue(rawValue: string): string {
  const trimmed = rawValue.trim();
  if (/^bearer\s+/i.test(trimmed)) {
    return trimmed.replace(/^bearer\s+.+$/i, `Bearer ${REDACTED_PLACEHOLDER}`);
  }
  return REDACTED_PLACEHOLDER;
}

function redactConnectionStringCredentials(rawContent: string): string {
  return rawContent.replace(
    CONNECTION_STRING_CREDENTIALS_REGEX,
    (_match, scheme: string) => `${scheme}${REDACTED_PLACEHOLDER}:${REDACTED_PLACEHOLDER}@`,
  );
}

function findBracketedValueEnd(content: string, start: number): number {
  let depth = 0;
  let stringQuote = "";
  for (let index = start; index < content.length; index += 1) {
    const char = content[index];
    if (char === "\n" || char === "\r") return -1;
    if (stringQuote) {
      if (char === "\\") index += 1;
      else if (char === stringQuote) stringQuote = "";
      continue;
    }
    if (char === '"' || char === "'") stringQuote = char;
    else if (char === "{" || char === "[") depth += 1;
    else if (char === "}" || char === "]") {
      depth -= 1;
      if (depth === 0) return index + 1;
    }
  }
  return -1;
}

function redactJsonStyleValues(content: string): string {
  const pattern = JSON_STYLE_SENSITIVE_VALUE_REGEX;
  pattern.lastIndex = 0;
  let output = "";
  let cursor = 0;
  for (let match = pattern.exec(content); match; match = pattern.exec(content)) {
    const [whole, quote = '"', keyName = "", , rawValue = ""] = match;
    if (!isSensitiveKeyName(keyName)) continue;
    const valueStart = match.index + whole.length - rawValue.length;
    let valueEnd = valueStart + rawValue.length;
    let replacement: string;
    if (rawValue === "{" || rawValue === "[") {
      const bracketEnd = findBracketedValueEnd(content, valueStart);
      if (bracketEnd === -1) {
        const lineBreak = content.slice(valueStart).search(/[\r\n]/);
        const lineEnd = lineBreak === -1 ? content.length : valueStart + lineBreak;
        if (content.slice(valueStart + 1, lineEnd).trim() === "") continue;
        valueEnd = lineEnd;
      } else {
        valueEnd = bracketEnd;
      }
      replacement = `${quote}${REDACTED_PLACEHOLDER}${quote}`;
    } else {
      replacement = redactValue(rawValue, quote === '"');
    }
    output += content.slice(cursor, valueStart) + replacement;
    cursor = valueEnd;
    pattern.lastIndex = valueEnd;
  }
  pattern.lastIndex = 0;
  return output + content.slice(cursor);
}

function sanitizeSensitiveLogContent(rawContent: string): string {
  return redactJsonStyleValues(redactConnectionStringCredentials(rawContent))
    .replace(
      ASSIGNMENT_STYLE_SENSITIVE_VALUE_REGEX,
      (match, prefix: string, keyName: string, separator: string, rawValue: string) =>
        isSensitiveKeyName(keyName)
          ? `${prefix}${keyName}${separator}${redactValue(rawValue)}`
          : match,
    )
    .replace(
      HEADER_STYLE_SENSITIVE_VALUE_REGEX,
      (match, prefix: string, headerName: string, separator: string, rawValue: string) =>
        isSensitiveKeyName(headerName)
          ? `${prefix}${headerName}${separator}${redactHeaderValue(rawValue)}`
          : match,
    )
    .replace(BEARER_TOKEN_REGEX, `$1${REDACTED_PLACEHOLDER}`)
    .replace(QUERY_TOKEN_REGEX, `$1${REDACTED_PLACEHOLDER}`);
}

type TextRule = (text: string) => string;

interface JsonRedactionState {
  changed: boolean;
  textRule: TextRule;
}

type JsonRedactionResult =
  | { kind: "invalid" }
  | { kind: "unchanged" }
  | { kind: "changed"; text: string };

const RAW_JSON = JSON as unknown as {
  rawJSON?: (text: string) => unknown;
  isRawJSON?: (value: unknown) => boolean;
};

function isRawJsonNumber(value: unknown): boolean {
  return RAW_JSON.isRawJSON?.(value) === true;
}

function parseJsonPreservingNumbers(text: string): unknown {
  const rawJSON = RAW_JSON.rawJSON;
  if (!rawJSON) return JSON.parse(text) as unknown;
  return JSON.parse(text, (_key, value: unknown, context?: { source?: string }) =>
    typeof value === "number" && context?.source !== undefined && String(value) !== context.source
      ? rawJSON(context.source)
      : value,
  ) as unknown;
}

function redactJsonText(text: string, depth: number, textRule: TextRule): JsonRedactionResult {
  const parsed = parseJsonLine(text);
  if (parsed === undefined) return { kind: "invalid" };
  const probe: JsonRedactionState = { changed: false, textRule };
  redactJsonValue(parsed.value, false, probe, depth);
  if (!probe.changed) return { kind: "unchanged" };
  const state: JsonRedactionState = { changed: false, textRule };
  const redacted = redactJsonValue(parseJsonPreservingNumbers(text), false, state, depth);
  return { kind: "changed", text: JSON.stringify(redacted) };
}

function redactJsonStringValue(value: string, state: JsonRedactionState, depth: number): string {
  const trimmed = value.trim();
  if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
    const nested = redactJsonText(trimmed, depth + 1, state.textRule);
    if (nested.kind === "unchanged") return value;
    if (nested.kind === "changed") {
      state.changed = true;
      return nested.text;
    }
  }
  const sanitized = state.textRule(value);
  if (sanitized !== value) state.changed = true;
  return sanitized;
}

function redactJsonObjectKey(
  key: string,
  source: object,
  result: Record<string, unknown>,
  nextSuffix: Map<string, number>,
  state: JsonRedactionState,
  sensitive: boolean,
): string {
  let sanitized: string;
  if (sensitive) {
    sanitized = REDACTED_PLACEHOLDER;
  } else {
    if (!/[^\w.$-]/.test(key)) return key;
    sanitized = state.textRule(key);
    if (sanitized === key) return key;
  }
  state.changed = true;
  let index = nextSuffix.get(sanitized) ?? 1;
  let candidate = index === 1 ? sanitized : `${sanitized} (${index})`;
  while (Object.hasOwn(result, candidate) || Object.hasOwn(source, candidate)) {
    index += 1;
    candidate = `${sanitized} (${index})`;
  }
  nextSuffix.set(sanitized, index + 1);
  return candidate;
}

function redactJsonValue(
  value: unknown,
  sensitive: boolean,
  state: JsonRedactionState,
  depth = 0,
): unknown {
  if (depth > MAX_JSON_REDACTION_DEPTH) throw JSON_DEPTH_EXCEEDED;
  if (typeof value === "string") {
    if (sensitive) {
      state.changed = true;
      return REDACTED_PLACEHOLDER;
    }
    return redactJsonStringValue(value, state, depth);
  }
  const isNumber = typeof value === "number" || isRawJsonNumber(value);
  if (isNumber && sensitive) {
    state.changed = true;
    return REDACTED_PLACEHOLDER;
  }
  if (isNumber) return value;
  if (Array.isArray(value)) {
    return value.map((item) => redactJsonValue(item, sensitive, state, depth + 1));
  }
  if (value !== null && typeof value === "object") {
    const result = Object.create(null) as Record<string, unknown>;
    const nextSuffix = new Map<string, number>();
    for (const [key, item] of Object.entries(value)) {
      const outputKey = redactJsonObjectKey(key, value, result, nextSuffix, state, sensitive);
      result[outputKey] = redactJsonValue(
        item,
        sensitive || isSensitiveKeyName(key),
        state,
        depth + 1,
      );
    }
    return result;
  }
  return value;
}

function parseJsonLine(line: string): { value: unknown } | undefined {
  try {
    return { value: JSON.parse(line) as unknown };
  } catch {
    return undefined;
  }
}

function sanitizeSensitiveJsonLine(line: string, textRule: TextRule): string | undefined {
  const trimmed = line.trim();
  if (!/^[[{"]/.test(trimmed)) return undefined;
  let result: JsonRedactionResult;
  try {
    result = redactJsonText(trimmed, 0, textRule);
  } catch (error) {
    if (error === JSON_DEPTH_EXCEEDED) return JSON_DEPTH_EXCEEDED_LINE;
    throw error;
  }
  if (result.kind === "invalid") return undefined;
  if (result.kind === "unchanged") return line;
  const leading = line.match(/^\s*/)?.[0] ?? "";
  const trailing = line.match(/\s*$/)?.[0] ?? "";
  return `${leading}${result.text}${trailing}`;
}

function sanitizeLogLines(chunk: string, textRule: TextRule): string {
  return redactPrivateKeyBlocks(chunk, REDACTED_PLACEHOLDER).replace(
    /[^\r\n]+/g,
    (line) => sanitizeSensitiveJsonLine(line, textRule) ?? textRule(line),
  );
}

/** 手动导出（帮助 → 导出日志）的逐块脱敏入口；chunk 须由完整行组成。 */
export function sanitizeSensitiveLogChunk(chunk: string): string {
  return sanitizeLogLines(chunk, sanitizeSensitiveLogContent);
}

const INLINE_ASSIGNMENT_REGEX =
  /(?<![\w.-])([A-Za-z][\w.-]*)([ \t]*=[ \t]*)((?:"(?:[^"\\\r\n]|\\.)*"|'[^'\r\n]*')(?=[\s,;&)}\]]|$)|\\"(?:[^"\\\r\n]|\\[^"])*\\"|[^\s,;&"'\\]+)/g;
const USER_PATH_REGEX =
  /(?<![\w.-])(?:\/(?:Users|home)\/|[a-z]:\\{1,2}Users\\{1,2})[^\s"'<>]*[^\s"'<>\\]/gi;

function sanitizeDiagnosticTextValue(text: string): string {
  return sanitizeSensitiveLogContent(text).replace(
    INLINE_ASSIGNMENT_REGEX,
    (match, keyName: string, separator: string, rawValue: string) =>
      isSensitiveKeyName(keyName) ? `${keyName}${separator}${redactValue(rawValue)}` : match,
  );
}

/** 反馈上传包里 app 日志、CLI 日志与 CLI 配置投影的脱敏，与手动导出共用同一套规则。 */
export function redactDiagnosticLogText(text: string): string {
  return sanitizeLogLines(text, sanitizeDiagnosticTextValue).replace(
    USER_PATH_REGEX,
    "[USER_PATH]",
  );
}
