import { describe, expect, it } from "vitest";
import {
  filterModelSelectGroups,
  filterModelSelectItems,
} from "../src/lib/modelSelectionGroups.js";
import type { ModelSelectGroup } from "../src/ModelConfigSelect.js";

function group(overrides: Partial<ModelSelectGroup> & { key: string }): ModelSelectGroup {
  return {
    label: overrides.key,
    items: [],
    ...overrides,
  };
}

describe("filterModelSelectItems", () => {
  const items = [
    { name: "GLM-5.3", value: "a" },
    { name: "glm-4-flash", value: "b" },
    { name: "DeepSeek-V3", value: "c" },
  ];

  it("空白 query 原样返回，不复制数组", () => {
    expect(filterModelSelectItems(items, "")).toBe(items);
    expect(filterModelSelectItems(items, "   ")).toBe(items);
  });

  it("大小写不敏感子串匹配显示名", () => {
    expect(filterModelSelectItems(items, "glm").map((item) => item.value)).toEqual(["a", "b"]);
    expect(filterModelSelectItems(items, "SEEK").map((item) => item.value)).toEqual(["c"]);
  });

  it("首尾空白不影响匹配", () => {
    expect(filterModelSelectItems(items, "  glm-4  ").map((item) => item.value)).toEqual(["b"]);
  });

  it("无匹配返回空数组", () => {
    expect(filterModelSelectItems(items, "claude")).toEqual([]);
  });
});

describe("filterModelSelectGroups", () => {
  const groups: readonly ModelSelectGroup[] = [
    group({
      key: "registry-provider:zhipu",
      label: "智谱",
      labelBadge: "API",
      items: [
        { key: "1", value: "v1", name: "GLM-5.3" },
        { key: "2", value: "v2", name: "GLM-4" },
      ],
    }),
    group({
      key: "registry-provider:deepseek",
      label: "DeepSeek",
      items: [{ key: "3", value: "v3", name: "DeepSeek-V3" }],
    }),
  ];

  it("空白 query 原样返回", () => {
    expect(filterModelSelectGroups(groups, "")).toBe(groups);
    expect(filterModelSelectGroups(groups, " \t")).toBe(groups);
  });

  it("只保留命中项非空的分组，分组其余字段保持", () => {
    const filtered = filterModelSelectGroups(groups, "deepseek");
    expect(filtered).toHaveLength(1);
    expect(filtered[0]?.key).toBe("registry-provider:deepseek");
    expect(filtered[0]?.items).toEqual([{ key: "3", value: "v3", name: "DeepSeek-V3" }]);
  });

  it("分组过滤逐组独立进行", () => {
    const filtered = filterModelSelectGroups(groups, "glm-4");
    expect(filtered).toHaveLength(1);
    expect(filtered[0]?.items.map((item) => item.name)).toEqual(["GLM-4"]);
  });

  it("分组标签与徽标不参与匹配", () => {
    // "智谱" 与 "API" 都不是模型显示名的一部分。
    expect(filterModelSelectGroups(groups, "智谱")).toEqual([]);
    expect(filterModelSelectGroups(groups, "api")).toEqual([]);
  });

  it("全部分组无命中时返回空数组，由菜单渲染空态", () => {
    expect(filterModelSelectGroups(groups, "claude")).toEqual([]);
  });
});
