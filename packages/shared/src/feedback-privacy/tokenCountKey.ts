// 计数键白名单：桌面端手动导出、反馈上传和 CLI 写盘脱敏共用这一份。
// 敏感键名按 `token` 子串匹配，模型用量的计数键也会命中；白名单必须逐个列出，不能放行任意 `*_tokens`，
// 否则 access_tokens、session_tokens、refreshTokens 这类凭据会原样留下。

const TOKEN_COUNT_KEY_PREFIX_PATTERN = [
  "prompt",
  "completion",
  "total",
  "input",
  "output",
  "reasoning",
  "max",
  "budget",
  "audio",
  "candidates",
  "thoughts",
  "accepted_prediction",
  "rejected_prediction",
  "tool_use_prompt",
  "max_output",
  "max_completion",
  "prompt_cache_(?:hit|miss)",
  "(?:un)?cached(?:_(?:read|write|content))?(?:_input)?",
  "cache_(?:read|write|creation)(?:_input)?",
  "ephemeral_\\d+[mh]_input",
].join("|");

const TOKEN_COUNT_KEY_REGEX = new RegExp(
  `^(?:token_count|(?:total_)?(?:${TOKEN_COUNT_KEY_PREFIX_PATTERN})_(?:tokens(?:_details)?|token_count))$`.replaceAll(
    "_",
    "(?:_|-)?",
  ),
  "i",
);

const CLI_TOKEN_COUNT_KEY_NAMES = new Set(
  [
    "autoCompactThresholdTokens",
    "baseTokenCount",
    "baselineMaxOutputTokens",
    "bufferTokens",
    "cacheTokens",
    "computedTotalTokens",
    "contextUsageTokenCount",
    "contextUsageTokens",
    "effectiveBudgetTokens",
    "estimatedTokenCount",
    "freeTokens",
    "incrementalTokenCount",
    "inheritedTokens",
    "inputBudgetTokens",
    "inputTokenDetails",
    "maxFileTokens",
    "maxTotalTokens",
    "modelMaxOutputTokens",
    "modelTokens",
    "noCacheTokens",
    "outputReserveTokens",
    "outputTokenDetails",
    "peakDayTokens",
    "percentTokens",
    "policyContextWindowTokens",
    "postCompactTokenCount",
    "postMicrocompactTokenCount",
    "preCompactTokenCount",
    "preMicrocompactTokenCount",
    "providerBaseTokenCount",
    "providerCacheReadTokens",
    "providerCacheWriteTokens",
    "providerContextTokens",
    "providerContextUsageTokenCount",
    "providerIncrementalTokenCount",
    "providerInputTokens",
    "providerOutputTokens",
    "providerTotalTokens",
    "requestedBudgetTokens",
    "spentTokens",
    "summaryReserveTokens",
    "textTokens",
    "thresholdTokens",
    "truePostCompactTokenCount",
    "usageCacheReadTokens",
    "usageCacheWriteTokens",
    "usageInputTokens",
    "usageOutputTokens",
    "usageReasoningTokens",
    "usageTotalTokens",
    "usedTokens",
  ].map((name) => name.toLowerCase()),
);

/** 键名是不是模型用量或预算的计数字段；是的话不算敏感键。 */
export function isTokenCountKeyName(key: string): boolean {
  return (
    TOKEN_COUNT_KEY_REGEX.test(key) ||
    CLI_TOKEN_COUNT_KEY_NAMES.has(key.replace(/[_-]/g, "").toLowerCase())
  );
}
