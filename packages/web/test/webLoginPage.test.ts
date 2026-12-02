// @vitest-environment jsdom
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { NIBI_PROVIDER_ID } from "@nibi/shared";
import { WebLoginPage } from "../src/auth/WebLoginPage.js";

describe("手机远控登录页", () => {
  it.each(["zh-CN", "en-US"] as const)("%s 页头显示品牌与本地化登录标题", (lang) => {
    document.documentElement.lang = lang;
    const html = renderToStaticMarkup(createElement(WebLoginPage, { onLogin: () => {} }));
    expect(html).toContain("NIBI");
    expect(html).toContain(
      lang === "zh-CN" ? "登录后继续使用 Web 远程控制" : "Sign In To Continue",
    );
    expect(html).toContain("env(safe-area-inset-top)");
    expect(html).toContain("min-h-dvh");
  });

  it.each(["zh-CN", "en-US"] as const)("%s 只显示 NIBI 账号入口", (lang) => {
    document.documentElement.lang = lang;
    const providers: string[] = [];
    const html = renderToStaticMarkup(
      createElement(WebLoginPage, { onLogin: (provider: string) => providers.push(provider) }),
    );
    expect(html).toContain(lang === "zh-CN" ? "使用 NIBI 账号登录" : "Sign in with NIBI");
    expect(html).not.toContain("Z.ai");
    expect(html).not.toContain("BigModel");
    expect(NIBI_PROVIDER_ID).toBe("nibi");
    expect(providers).toEqual([]);
  });

  it.each(["zh-CN", "en-US"] as const)(
    "%s 主题与语言切换按钮提供完整无障碍说明和最小 44px 触控尺寸",
    (lang) => {
      document.documentElement.lang = lang;
      const html = renderToStaticMarkup(createElement(WebLoginPage, { onLogin: () => {} }));
      expect(html).toContain(
        lang === "zh-CN"
          ? "切换主题（当前：宣纸浅，下一套：海沫青）"
          : "Switch theme (current: Warm Paper, next: Mist Slate)",
      );
      expect(html).toContain("min-h-11 min-w-11");
    },
  );
});
