import { ALLOWED_SIDES, isNonEmptyString } from "./dual-kernel-canonical-validate.mjs";

export const CONTRACT_FIXTURE_VERSION = 1;

const BUDGET_FIELDS = [
  "resultBudget.bounded",
  "resultBudget.limit",
  "resultBudget.unit",
  "resultBudget.strategy",
  "resultBudget.direction",
];
const BUDGET_FIELD_SET = new Set(BUDGET_FIELDS);
const CONTRACT_DESCRIPTION =
  "X02 双内核工具 input schema 与结果预算快照。由 node scripts/check-dual-kernel-parity.mjs --update 生成；描述文本与 metadata.maxOutputBytes 不参与跨内核比较。";

export function stableClone(value) {
  if (Array.isArray(value)) return value.map(stableClone);
  if (value && typeof value === "object") {
    const result = {};
    for (const key of Object.keys(value).sort()) result[key] = stableClone(value[key]);
    return result;
  }
  return value;
}

/** 供 freshness 测试用：fixture 写入时经过 stableClone，比较也必须同口径。 */
export function stableStringify(value) {
  return JSON.stringify(stableClone(value));
}

function addSchemaTypes(schema, types) {
  if (!schema || typeof schema !== "object") return;
  if (typeof schema.type === "string") types.add(schema.type);
  else if (Array.isArray(schema.type)) {
    for (const type of schema.type) if (typeof type === "string") types.add(type);
  }
  for (const key of ["oneOf", "anyOf", "allOf"]) {
    if (!Array.isArray(schema[key])) continue;
    for (const member of schema[key]) addSchemaTypes(member, types);
  }
}

function schemaValue(schema, key) {
  if (schema && typeof schema === "object" && schema[key] !== undefined) return schema[key];
  for (const group of ["oneOf", "anyOf"]) {
    if (!Array.isArray(schema?.[group])) continue;
    const values = schema[group]
      .map((member) => member?.[key])
      .filter((value) => value !== undefined);
    if (values.length === 1) return values[0];
  }
  return undefined;
}

function collectSchemaEnums(schema, values) {
  if (!schema || typeof schema !== "object") return;
  if (Array.isArray(schema.enum)) {
    for (const value of schema.enum) values.set(stableStringify(value), value);
  }
  for (const group of ["oneOf", "anyOf"]) {
    if (!Array.isArray(schema[group])) continue;
    for (const member of schema[group]) collectSchemaEnums(member, values);
  }
}

function allOfMembers(schema) {
  return Array.isArray(schema?.allOf)
    ? schema.allOf.filter((member) => member && typeof member === "object")
    : [];
}

/** 把 JSON Schema 归一成表示无关的语义形状；门禁与两侧 freshness 测试共用同一口径。 */
export function normalizeToolSchema(schema) {
  if (schema === true || schema === false) return schema;
  if (!schema || typeof schema !== "object" || Array.isArray(schema)) {
    return stableClone(schema);
  }
  const types = new Set();
  addSchemaTypes(schema, types);
  const nullable = types.delete("null");
  const typeList = [...types].sort();
  const result = {};
  if (typeList.length === 1) result.type = typeList[0];
  else if (typeList.length > 1) result.type = typeList;
  if (nullable) result.nullable = true;

  let minimum = schemaValue(schema, "minimum");
  let exclusiveMinimum = schemaValue(schema, "exclusiveMinimum");
  if (typeList.length === 1 && typeList[0] === "integer") {
    const folded = [
      ...(minimum !== undefined ? [minimum] : []),
      ...(exclusiveMinimum !== undefined ? [exclusiveMinimum + 1] : []),
    ];
    if (folded.length > 0) minimum = Math.max(...folded);
    exclusiveMinimum = undefined;
  }
  if (minimum !== undefined) result.minimum = minimum;
  if (exclusiveMinimum !== undefined) result.exclusiveMinimum = exclusiveMinimum;

  let maximum = schemaValue(schema, "maximum");
  let exclusiveMaximum = schemaValue(schema, "exclusiveMaximum");
  if (typeList.length === 1 && typeList[0] === "integer") {
    const folded = [
      ...(maximum !== undefined ? [maximum] : []),
      ...(exclusiveMaximum !== undefined ? [exclusiveMaximum - 1] : []),
    ];
    if (folded.length > 0) maximum = Math.min(...folded);
    exclusiveMaximum = undefined;
  }
  if (maximum !== undefined) result.maximum = maximum;
  if (exclusiveMaximum !== undefined) result.exclusiveMaximum = exclusiveMaximum;

  for (const key of [
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
    "minProperties",
    "maxProperties",
    "pattern",
    "format",
    "const",
    "default",
  ]) {
    const value = schemaValue(schema, key);
    if (value !== undefined) result[key] = stableClone(value);
  }

  const enums = new Map();
  collectSchemaEnums(schema, enums);
  if (enums.size > 0) {
    result.enum = [...enums.keys()].sort().map((key) => enums.get(key));
  }

  const properties = {};
  const ownProperties =
    schema.properties && typeof schema.properties === "object" ? schema.properties : {};
  for (const key of Object.keys(ownProperties).sort()) {
    properties[key] = normalizeToolSchema(ownProperties[key]);
  }
  for (const member of allOfMembers(schema)) {
    if (!member.properties || typeof member.properties !== "object") continue;
    for (const key of Object.keys(member.properties).sort()) {
      if (!(key in properties)) properties[key] = normalizeToolSchema(member.properties[key]);
    }
  }
  if (Object.keys(properties).length > 0) result.properties = properties;

  const required = new Set(Array.isArray(schema.required) ? schema.required : []);
  for (const member of allOfMembers(schema)) {
    if (!Array.isArray(member.required)) continue;
    for (const key of member.required) required.add(key);
  }
  if (required.size > 0) result.required = [...required].sort();

  if (schema.items !== undefined) result.items = normalizeToolSchema(schema.items);
  if (schema.additionalProperties !== undefined) {
    const additional = schema.additionalProperties;
    result.additionalProperties =
      additional === true ||
      (additional && typeof additional === "object" && Object.keys(additional).length === 0)
        ? true
        : additional === false
          ? false
          : normalizeToolSchema(additional);
  }
  return result;
}

/** 结构化 JSON diff：只报路径与两侧值，供 allowlist 精确匹配。 */
export function diffToolSchemas(nodeSchema, rustSchema, pointer = "") {
  if (stableStringify(nodeSchema) === stableStringify(rustSchema)) return [];
  const nodeObject = nodeSchema && typeof nodeSchema === "object" && !Array.isArray(nodeSchema);
  const rustObject = rustSchema && typeof rustSchema === "object" && !Array.isArray(rustSchema);
  if (nodeObject && rustObject) {
    const keys = new Set([...Object.keys(nodeSchema), ...Object.keys(rustSchema)]);
    return [...keys]
      .sort()
      .flatMap((key) => diffToolSchemas(nodeSchema[key], rustSchema[key], `${pointer}/${key}`));
  }
  return [{ pointer: pointer || "/", node: nodeSchema, rust: rustSchema }];
}

export function nodeResultBudgetFacts(entry) {
  const budget = entry?.resultBudget ?? null;
  const charLimit = Number.isFinite(entry?.maxModelChars) ? entry.maxModelChars : null;
  const byteLimit =
    budget && budget.strategy !== "inline" && Number.isFinite(budget.maxModelBytes)
      ? budget.maxModelBytes
      : null;
  const limit = charLimit ?? byteLimit;
  return {
    bounded: limit !== null,
    limit,
    unit: charLimit !== null ? "chars" : limit !== null ? "bytes" : null,
    strategy: limit !== null ? (budget?.strategy ?? null) : null,
    direction: limit !== null ? (budget?.preview?.direction ?? "head") : null,
  };
}

export function rustResultBudgetFacts(entry) {
  const limit = Number.isFinite(entry?.maxResultSizeChars) ? entry.maxResultSizeChars : null;
  return {
    bounded: limit !== null,
    limit,
    unit: limit !== null ? "chars" : null,
    strategy: limit !== null ? "artifact" : null,
    direction: limit !== null ? "head" : null,
  };
}

export function projectNodeContractTool(entry) {
  return {
    inputSchema: normalizeToolSchema(entry.inputSchema),
    resultBudget: entry.resultBudget ? stableClone(entry.resultBudget) : null,
    maxModelChars: Number.isFinite(entry.maxModelChars) ? entry.maxModelChars : null,
  };
}

export function projectRustContractTool(entry) {
  return {
    inputSchema: normalizeToolSchema(entry.inputSchema),
    maxResultSizeChars: Number.isFinite(entry.maxResultSizeChars) ? entry.maxResultSizeChars : null,
  };
}

function indexContractTools(tools, label, errors) {
  const byName = new Map();
  for (const tool of Array.isArray(tools) ? tools : []) {
    if (!tool || typeof tool !== "object" || !isNonEmptyString(tool.name)) {
      errors.push(`${label} 契约里有缺少 name 的条目`);
      continue;
    }
    if (byName.has(tool.name)) errors.push(`${label} 契约里 ${tool.name} 重复`);
    byName.set(tool.name, tool);
  }
  return byName;
}

/** 由两侧活契约 + canonical side 生成入库快照。 */
export function buildToolContractDocument({ nodeTools, rustTools, canonical, allowlist = [] }) {
  const errors = [];
  const nodeByName = indexContractTools(nodeTools, "Node", errors);
  const rustByName = indexContractTools(rustTools, "Rust", errors);
  const tools = {};
  const specs = Array.isArray(canonical?.tools) ? canonical.tools : [];
  for (const spec of [...specs].sort((left, right) => left.name.localeCompare(right.name))) {
    const nodeTool = nodeByName.get(spec.name);
    const rustTool = rustByName.get(spec.name);
    const wantsNode = spec.side === "both" || spec.side === "node";
    const wantsRust = spec.side === "both" || spec.side === "rust";
    if (wantsNode && !nodeTool) errors.push(`canonical 要求 Node 注册 ${spec.name}，但导出里没有`);
    if (wantsRust && !rustTool) errors.push(`canonical 要求 Rust 注册 ${spec.name}，但导出里没有`);
    if (!wantsNode && nodeTool) {
      errors.push(`canonical 标记 ${spec.name} 为 Rust 单侧，但 Node 导出里有它`);
    }
    if (!wantsRust && rustTool) {
      errors.push(`canonical 标记 ${spec.name} 为 Node 单侧，但 Rust 导出里有它`);
    }
    const record = { side: spec.side };
    if (wantsNode && nodeTool) record.node = projectNodeContractTool(nodeTool);
    if (wantsRust && rustTool) record.rust = projectRustContractTool(rustTool);
    tools[spec.name] = record;
  }
  return {
    document: {
      version: CONTRACT_FIXTURE_VERSION,
      description: CONTRACT_DESCRIPTION,
      generatedBy: "node scripts/check-dual-kernel-parity.mjs --update",
      tools,
      allowlist: stableClone(allowlist),
    },
    errors,
  };
}

function isPlainObject(value) {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

export function validateContractAllowlist(allowlist, { today = new Date() } = {}) {
  const errors = [];
  if (!Array.isArray(allowlist)) return ["allowlist 必须是数组（没有例外也显式写空数组）"];
  const todayIso = today.toISOString().slice(0, 10);
  const seen = new Set();
  for (const [index, entry] of allowlist.entries()) {
    const where = `allowlist[${index}]`;
    if (!isPlainObject(entry)) {
      errors.push(`${where} 必须是对象`);
      continue;
    }
    if (!isNonEmptyString(entry.tool)) {
      errors.push(`${where}.tool 必须是非空字符串（全局例外写 "*"）`);
    }
    if (!BUDGET_FIELD_SET.has(entry.field) && entry.field !== "inputSchema") {
      errors.push(
        `${where}.field 必须是 inputSchema / ${BUDGET_FIELDS.join(" / ")}（当前 ${JSON.stringify(entry.field)}）`,
      );
    }
    if (entry.field === "inputSchema") {
      if (!isNonEmptyString(entry.pointer)) {
        errors.push(`${where}.pointer 必须是非空字符串（精确路径、"*" 或 "/prefix/*"）`);
      } else if (
        entry.pointer !== "*" &&
        !entry.pointer.startsWith("/") &&
        !entry.pointer.endsWith("/*")
      ) {
        errors.push(`${where}.pointer 必须以 "/" 开头，或写 "*"（当前 ${entry.pointer}）`);
      }
    } else if (entry.pointer !== undefined) {
      errors.push(`${where} 是结果预算例外，不应写 pointer`);
    }
    if (!isNonEmptyString(entry.reason)) {
      errors.push(`${where}.reason 必须是非空字符串（写清为什么允许差异）`);
    }
    if (!isNonEmptyString(entry.reviewAfter) || !/^\d{4}-\d{2}-\d{2}$/.test(entry.reviewAfter)) {
      errors.push(`${where}.reviewAfter 必须是 YYYY-MM-DD（到期复核日期）`);
    } else if (entry.reviewAfter < todayIso) {
      errors.push(`${where}.reviewAfter ${entry.reviewAfter} 已过期（今天 ${todayIso}），必须复核`);
    }
    const key = `${entry.tool}\u0000${entry.field}\u0000${entry.pointer ?? ""}`;
    if (seen.has(key)) errors.push(`${where} 与前面的 allowlist 条目重复`);
    seen.add(key);
  }
  return errors;
}

function validateContractDocumentStructure(document) {
  const errors = [];
  if (!isPlainObject(document)) return ["tool contract fixture 必须是 JSON 对象"];
  if (document.version !== CONTRACT_FIXTURE_VERSION) {
    errors.push(`version 必须是 ${CONTRACT_FIXTURE_VERSION}`);
  }
  if (!isNonEmptyString(document.description)) errors.push("description 必须是非空字符串");
  if (!isNonEmptyString(document.generatedBy)) errors.push("generatedBy 必须是非空字符串");
  if (!isPlainObject(document.tools) || Object.keys(document.tools).length === 0) {
    errors.push("tools 必须是非空对象");
    return errors;
  }
  for (const [name, record] of Object.entries(document.tools)) {
    if (!isPlainObject(record)) {
      errors.push(`tools.${name} 必须是对象`);
      continue;
    }
    if (!ALLOWED_SIDES.has(record.side)) {
      errors.push(`tools.${name}.side 必须是 both / node / rust`);
      continue;
    }
    if ((record.side === "both" || record.side === "node") && !isPlainObject(record.node)) {
      errors.push(`tools.${name} 缺 node 契约`);
    }
    if ((record.side === "both" || record.side === "rust") && !isPlainObject(record.rust)) {
      errors.push(`tools.${name} 缺 rust 契约`);
    }
    if (record.side === "rust" && record.node !== undefined) {
      errors.push(`tools.${name} 是 Rust 单侧，不应有 node 契约`);
    }
    if (record.side === "node" && record.rust !== undefined) {
      errors.push(`tools.${name} 是 Node 单侧，不应有 rust 契约`);
    }
    if (record.node !== undefined) {
      if (!isPlainObject(record.node.inputSchema)) {
        errors.push(`tools.${name}.node.inputSchema 必须是对象`);
      }
      if (record.node.resultBudget !== null && !isPlainObject(record.node.resultBudget)) {
        errors.push(`tools.${name}.node.resultBudget 必须是对象或 null`);
      }
      if (record.node.maxModelChars !== null && !Number.isInteger(record.node.maxModelChars)) {
        errors.push(`tools.${name}.node.maxModelChars 必须是整数或 null`);
      }
    }
    if (record.rust !== undefined) {
      if (!isPlainObject(record.rust.inputSchema)) {
        errors.push(`tools.${name}.rust.inputSchema 必须是对象`);
      }
      if (
        record.rust.maxResultSizeChars !== null &&
        !Number.isInteger(record.rust.maxResultSizeChars)
      ) {
        errors.push(`tools.${name}.rust.maxResultSizeChars 必须是整数或 null`);
      }
    }
  }
  errors.push(...validateContractAllowlist(document.allowlist));
  return errors;
}

function formatDifference(difference) {
  const pointer = difference.pointer ? ` ${difference.pointer}` : "";
  // 单侧缺 key 时 JSON.stringify(undefined) 返回 undefined，不能直接读 length。
  const render = (value) => {
    const text = JSON.stringify(value);
    return text === undefined ? "undefined" : text;
  };
  const node = render(difference.node);
  const rust = render(difference.rust);
  const cut = (value) => (value.length > 160 ? `${value.slice(0, 157)}...` : value);
  return `${difference.tool} ${difference.field}${pointer}: node=${cut(node)} rust=${cut(rust)}（未在 allowlist 登记）`;
}

function pointerMatches(pattern, pointer) {
  if (pattern === "*") return true;
  if (pattern.endsWith("/*")) {
    const prefix = pattern.slice(0, -2);
    return pointer === prefix || pointer.startsWith(`${prefix}/`);
  }
  return pattern === pointer;
}

function allowlistMatches(entry, difference) {
  if (entry.tool !== "*" && entry.tool !== difference.tool) return false;
  if (entry.field !== difference.field) return false;
  if (difference.field === "inputSchema") {
    return pointerMatches(entry.pointer, difference.pointer);
  }
  return true;
}

/**
 * 跨内核对拍：fixture 的 Node/Rust 两侧逐工具比较，差异必须命中显式 allowlist。
 * 返回 {ok, errors, differences, allowlisted, allowlistEntries}。
 */
export function compareToolContracts(document, { today: _today = new Date() } = {}) {
  const structural = validateContractDocumentStructure(document);
  if (structural.length > 0) {
    return {
      ok: false,
      errors: structural,
      differences: [],
      allowlisted: 0,
      allowlistEntries: Array.isArray(document?.allowlist) ? document.allowlist.length : 0,
    };
  }
  const differences = [];
  for (const [name, record] of Object.entries(document.tools).sort(([left], [right]) =>
    left.localeCompare(right),
  )) {
    if (!record.node || !record.rust) continue;
    for (const difference of diffToolSchemas(record.node.inputSchema, record.rust.inputSchema)) {
      differences.push({ tool: name, field: "inputSchema", ...difference });
    }
    const nodeFacts = nodeResultBudgetFacts(record.node);
    const rustFacts = rustResultBudgetFacts(record.rust);
    if (nodeFacts.bounded !== rustFacts.bounded) {
      // bounded 是根差异；limit/unit/strategy/direction 都是从它派生出来的，不再重复报。
      differences.push({
        tool: name,
        field: "resultBudget.bounded",
        node: nodeFacts.bounded,
        rust: rustFacts.bounded,
      });
      continue;
    }
    for (const field of ["limit", "unit", "strategy", "direction"]) {
      if (nodeFacts[field] !== rustFacts[field]) {
        differences.push({
          tool: name,
          field: `resultBudget.${field}`,
          node: nodeFacts[field],
          rust: rustFacts[field],
        });
      }
    }
  }

  const errors = [];
  const used = new Set();
  let allowlisted = 0;
  for (const difference of differences) {
    const matches = document.allowlist
      .map((entry, index) => ({ entry, index }))
      .filter(({ entry }) => allowlistMatches(entry, difference));
    if (matches.length === 0) {
      errors.push(formatDifference(difference));
      continue;
    }
    allowlisted += 1;
    for (const { index } of matches) used.add(index);
  }
  for (const [index, entry] of document.allowlist.entries()) {
    if (!used.has(index)) {
      errors.push(
        `allowlist[${index}] ${entry.tool} ${entry.field}${entry.pointer ? ` ${entry.pointer}` : ""} 未命中任何差异（陈旧登记，删掉或修准）`,
      );
    }
  }
  return {
    ok: errors.length === 0,
    errors,
    differences,
    allowlisted,
    allowlistEntries: document.allowlist.length,
  };
}

export function contractSnapshotDrift(fixture, live) {
  const errors = [];
  const names = new Set([...Object.keys(fixture.tools ?? {}), ...Object.keys(live.tools ?? {})]);
  for (const name of [...names].sort()) {
    const left = fixture.tools?.[name];
    const right = live.tools?.[name];
    if (!left || !right) {
      errors.push(`${name}: fixture ${left ? "有" : "没有"}，活契约 ${right ? "有" : "没有"}`);
      continue;
    }
    if (stableStringify(left) !== stableStringify(right)) {
      errors.push(`${name}: fixture 与活契约不一致（先确认差异是否该走 allowlist，再 --update）`);
    }
  }
  return errors;
}

function firstComparableTool(document) {
  return Object.entries(document.tools).find(([, record]) => record.node && record.rust)?.[0];
}

/** 变异自测：不依赖 cargo/tsx，证明未登记差异、过期/陈旧 allowlist 都会让门禁变红。 */
export function runContractSelftest(document, { today = new Date() } = {}) {
  const results = [];
  const check = (label, mutate, expectPattern) => {
    const copy = structuredClone(document);
    mutate(copy);
    const comparison = compareToolContracts(copy, { today });
    const caught =
      !comparison.ok &&
      comparison.errors.some((message) =>
        typeof expectPattern === "string"
          ? message.includes(expectPattern)
          : expectPattern.test(message),
      );
    results.push({ label, caught, errors: comparison.errors });
  };

  const baseline = compareToolContracts(document, { today });
  results.push({ label: "baseline fixture 通过", caught: baseline.ok, errors: baseline.errors });

  const schemaTool = firstComparableTool(document);
  check(
    "未登记 schema 差异变红",
    (copy) => {
      if (!schemaTool) return;
      const record = copy.tools[schemaTool];
      record.rust.inputSchema.properties = {
        ...record.rust.inputSchema.properties,
        __x02_selftest: { type: "string" },
      };
    },
    "inputSchema",
  );

  // 选一个「两侧 bounded 相同、且 maxModelChars/resultBudget 数值已经一致」的工具：
  // 它没有逐工具的 limit 例外，改大 maxModelBytes 后必须出现未登记的 limit 差异。
  const allowlistedLimitTools = new Set(
    document.allowlist
      .filter((entry) => entry.field === "resultBudget.limit")
      .map((entry) => entry.tool),
  );
  const budgetTool = Object.entries(document.tools).find(
    ([name, record]) =>
      record.node &&
      record.rust &&
      !allowlistedLimitTools.has(name) &&
      nodeResultBudgetFacts(record.node).bounded === rustResultBudgetFacts(record.rust).bounded,
  )?.[0];
  check(
    "未登记结果预算差异变红",
    (copy) => {
      if (!budgetTool) return;
      const node = copy.tools[budgetTool].node;
      node.resultBudget = {
        ...(node.resultBudget ?? { strategy: "truncate" }),
        strategy: "truncate",
        maxModelBytes: 123_456_789,
        maxInlineBytes: 123_456_789,
      };
      node.maxModelChars = null;
    },
    "resultBudget.limit",
  );

  check(
    "过期 allowlist 变红",
    (copy) => {
      if (!copy.allowlist[0]) {
        copy.allowlist.push({
          tool: "*",
          field: "resultBudget.unit",
          reason: "selftest",
          reviewAfter: "2099-01-01",
        });
      }
      copy.allowlist[0].reviewAfter = "2000-01-01";
    },
    "已过期",
  );

  check(
    "空理由的 allowlist 变红",
    (copy) => {
      if (!copy.allowlist[0]) {
        copy.allowlist.push({
          tool: "*",
          field: "resultBudget.unit",
          reason: "selftest",
          reviewAfter: "2099-01-01",
        });
      }
      copy.allowlist[0].reason = "";
    },
    "reason",
  );

  check(
    "陈旧 allowlist 变红",
    (copy) => {
      // 用一个不可能命中任何工具的名字：全局 "*" 条目现在会合法命中 limit/unit 差异，
      // 不能再拿它当“陈旧”样本。
      copy.allowlist.push({
        tool: "__x02_selftest_stale_tool__",
        field: "resultBudget.limit",
        reason: "selftest 未命中",
        reviewAfter: "2099-01-01",
      });
    },
    "陈旧登记",
  );

  const usedEntryIndex = document.allowlist.findIndex((entry) =>
    compareToolContracts(document, { today }).differences.some((difference) =>
      allowlistMatches(entry, difference),
    ),
  );
  if (usedEntryIndex >= 0) {
    check(
      "删除已命中的 allowlist 后差异变红",
      (copy) => {
        copy.allowlist.splice(usedEntryIndex, 1);
      },
      "未在 allowlist 登记",
    );
  }

  if (schemaTool) {
    const copy = structuredClone(document);
    const record = copy.tools[schemaTool];
    record.rust.inputSchema.properties = {
      ...record.rust.inputSchema.properties,
      __x02_selftest: { type: "string" },
    };
    copy.allowlist.push({
      tool: schemaTool,
      field: "inputSchema",
      pointer: "/properties/__x02_selftest",
      reason: "selftest：登记后应恢复绿色",
      reviewAfter: "2099-01-01",
    });
    const comparison = compareToolContracts(copy, { today });
    results.push({
      label: "登记 allowlist 后新增差异恢复绿色",
      caught: comparison.ok,
      errors: comparison.errors,
    });
  }

  const failures = results.filter((result) => !result.caught);
  return { ok: failures.length === 0, results };
}
