import type { NibiAutomationScheduleRule } from "@nibi/shared";

const CRON_FIELD_RANGES: ReadonlyArray<readonly [number, number]> = [
  [0, 59], // minute
  [0, 23], // hour
  [1, 31], // day of month
  [1, 12], // month
  [0, 7], // day of week (0 or 7 = Sunday)
];

const MONTH_ALIASES: Record<string, number> = {
  jan: 1,
  feb: 2,
  mar: 3,
  apr: 4,
  may: 5,
  jun: 6,
  jul: 7,
  aug: 8,
  sep: 9,
  oct: 10,
  nov: 11,
  dec: 12,
};

const DOW_ALIASES: Record<string, number> = {
  sun: 0,
  mon: 1,
  tue: 2,
  wed: 3,
  thu: 4,
  fri: 5,
  sat: 6,
};

const CRON_PRESETS = new Set([
  "@yearly",
  "@annually",
  "@monthly",
  "@weekly",
  "@daily",
  "@midnight",
  "@hourly",
]);

function parseCronAtom(token: string, min: number, max: number, aliases?: Record<string, number>): number | null {
  const lower = token.toLowerCase();
  if (aliases && Object.prototype.hasOwnProperty.call(aliases, lower)) {
    return aliases[lower]!;
  }
  if (!/^\d+$/.test(token)) return null;
  const num = Number(token);
  if (!Number.isInteger(num) || num < min || num > max) return null;
  return num;
}

function isValidCronField(field: string, min: number, max: number, aliases?: Record<string, number>): boolean {
  if (!field) return false;
  for (const part of field.split(",")) {
    if (!part) return false;
    const stepParts = part.split("/");
    if (stepParts.length > 2) return false;
    const [base, stepStr] = stepParts;
    if (!base) return false;
    if (stepStr !== undefined) {
      if (!/^\d+$/.test(stepStr)) return false;
      const step = Number(stepStr);
      if (!Number.isInteger(step) || step < 1) return false;
    }
    if (base === "*" || base === "?") continue;
    const rangeParts = base.split("-");
    if (rangeParts.length === 1) {
      if (parseCronAtom(rangeParts[0]!, min, max, aliases) === null) return false;
    } else if (rangeParts.length === 2) {
      const start = parseCronAtom(rangeParts[0]!, min, max, aliases);
      const end = parseCronAtom(rangeParts[1]!, min, max, aliases);
      if (start === null || end === null || start > end) return false;
    } else {
      return false;
    }
  }
  return true;
}

/** 校验 cron 表达式是否合法（5 段标准格式或 6 段含秒格式，零外部依赖，纯浏览器安全）。 */
export function isValidCronExpr(cronExpr: string): boolean {
  const trimmed = cronExpr.trim();
  if (!trimmed) return false;
  if (CRON_PRESETS.has(trimmed.toLowerCase())) return true;
  const parts = trimmed.split(/\s+/);
  const ranges: ReadonlyArray<readonly [number, number]> =
    parts.length === 5
      ? CRON_FIELD_RANGES
      : parts.length === 6
        ? [[0, 59], ...CRON_FIELD_RANGES]
        : [];
  if (ranges.length === 0) return false;
  const offset = parts.length === 6 ? 1 : 0;
  for (let i = 0; i < parts.length; i += 1) {
    const [min, max] = ranges[i]!;
    const aliases =
      i === 3 + offset ? MONTH_ALIASES : i === 4 + offset ? DOW_ALIASES : undefined;
    if (!isValidCronField(parts[i]!, min, max, aliases)) return false;
  }
  return true;
}

/** 非法自定义调度规则；规则必须先通过领域校验才能写入内部任务库。 */
export class InvalidAutomationScheduleRuleError extends Error {
  constructor(message: string) {
    super(`非法的定时任务调度规则：${message}`);
    this.name = "InvalidAutomationScheduleRuleError";
  }
}

const MAX_MONTHLY_AUTOMATION_SCHEDULE_INTERVAL = 1_200;
const AUTOMATION_SCHEDULE_RULE_UNITS = new Set([
  "minute",
  "hourly",
  "daily",
  "weekly",
  "monthly",
  "yearly",
]);

function hasOnlyIntegersInRange(values: number[] | undefined, min: number, max: number): boolean {
  return Boolean(
    values?.length &&
    values.every((value) => Number.isInteger(value) && value >= min && value <= max),
  );
}

export function assertValidAutomationScheduleRule(rule: NibiAutomationScheduleRule): void {
  if (!AUTOMATION_SCHEDULE_RULE_UNITS.has(rule.unit)) {
    throw new InvalidAutomationScheduleRuleError("unit 不受支持");
  }
  if (!Number.isInteger(rule.interval) || rule.interval < 1) {
    throw new InvalidAutomationScheduleRuleError("interval 必须是正整数");
  }
  if (rule.unit === "monthly" && rule.interval > MAX_MONTHLY_AUTOMATION_SCHEDULE_INTERVAL) {
    throw new InvalidAutomationScheduleRuleError(
      `monthly interval 不能超过 ${MAX_MONTHLY_AUTOMATION_SCHEDULE_INTERVAL}`,
    );
  }
  if (!Number.isInteger(rule.hour) || rule.hour < 0 || rule.hour > 23) {
    throw new InvalidAutomationScheduleRuleError("hour 必须是 0-23 的整数");
  }
  if (!Number.isInteger(rule.minute) || rule.minute < 0 || rule.minute > 59) {
    throw new InvalidAutomationScheduleRuleError("minute 必须是 0-59 的整数");
  }
  if (
    rule.monthlyMode !== undefined &&
    rule.monthlyMode !== "date" &&
    rule.monthlyMode !== "weekday"
  ) {
    throw new InvalidAutomationScheduleRuleError("monthlyMode 不受支持");
  }
  if (rule.weekdays && !hasOnlyIntegersInRange(rule.weekdays, 0, 6)) {
    throw new InvalidAutomationScheduleRuleError("weekdays 必须是 0-6 的非空整数数组");
  }
  if (rule.unit === "weekly" && !hasOnlyIntegersInRange(rule.weekdays, 0, 6)) {
    throw new InvalidAutomationScheduleRuleError("weekly 规则必须包含有效的 weekdays");
  }
  if (rule.unit === "monthly") {
    if (rule.monthlyMode === "weekday" && !hasOnlyIntegersInRange(rule.weekdays, 0, 6)) {
      throw new InvalidAutomationScheduleRuleError("monthly weekday 规则必须包含有效的 weekdays");
    }
    if (rule.monthlyMode !== "weekday" && !hasOnlyIntegersInRange(rule.monthDays, 1, 31)) {
      throw new InvalidAutomationScheduleRuleError("monthly date 规则必须包含有效的 monthDays");
    }
  }
  if (rule.months && !hasOnlyIntegersInRange(rule.months, 1, 12)) {
    throw new InvalidAutomationScheduleRuleError("months 必须是 1-12 的非空整数数组");
  }
  if (rule.monthDays && !hasOnlyIntegersInRange(rule.monthDays, 1, 31)) {
    throw new InvalidAutomationScheduleRuleError("monthDays 必须是 1-31 的非空整数数组");
  }
}
