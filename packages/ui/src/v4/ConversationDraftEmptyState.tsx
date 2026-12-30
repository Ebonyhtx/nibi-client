/**
 * 草稿态空态问候：时间问候语 + Nibi Logo。
 * 自旧版 ChatView/ChatViewEmptyState.tsx 恢复（该组件随旧 ChatView 删除，
 * i18n key `chat.empty.greeting.*` 一直保留）；边界时刻自动换档逻辑保真。
 * 手机远控复用同一组件，但继续保留 20px 紧凑标题；桌面草稿首页才按标题自身宽度适配。
 */
import { type CSSProperties, useEffect, useLayoutEffect, useRef, useState } from "react";
import { cn } from "@/components/lib/utils.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { useIsOfficeMode } from "@/hooks/useInterfaceMode.js";
import { logger } from "@/logger.js";
import nibiLoopLightUrl from "@/assets/nibi/nibi-loop-light.webp";
import nibiLoopDarkUrl from "@/assets/nibi/nibi-loop-dark.webp";

// 3072x2304 的精灵图偶尔会在路由切换的第一帧只绘出一半；仅在空态挂载且只针对当前主题
// 按需提前 decode，避免冷启动或已有会话下预解码两张 ~28MB 位图浪费内存。
const decodedSpriteUrlSet = new Set<string>();
const spriteDecodePromises = new Map<string, Promise<void>>();

function resolveCurrentSpriteUrl(): string {
  if (typeof document !== "undefined" && document.documentElement.classList.contains("dark")) {
    return nibiLoopDarkUrl;
  }
  return nibiLoopLightUrl;
}

function decodeSpriteUrl(url: string): Promise<void> {
  if (decodedSpriteUrlSet.has(url) || typeof Image === "undefined") {
    decodedSpriteUrlSet.add(url);
    return Promise.resolve();
  }
  const existing = spriteDecodePromises.get(url);
  if (existing) {
    return existing;
  }
  const promise = (async () => {
    const image = new Image();
    image.decoding = "async";
    image.src = url;
    try {
      // 不支持 decode 的宿主直接放行，让动画按渐进帧显示。
      await image.decode?.();
    } catch {
      // 解码失败也要放行：不能把入口永久藏起来。
    } finally {
      decodedSpriteUrlSet.add(url);
      spriteDecodePromises.delete(url);
    }
  })();
  spriteDecodePromises.set(url, promise);
  return promise;
}

const GREETING_BOUNDARY_HOURS = [5, 9, 12, 14, 18, 23] as const;
const GREETING_MIN_FONT_SIZE_PX = 20;
const GREETING_MAX_FONT_SIZE_PX = 30;

export type ChatEmptyGreetingMessageId =
  | "chat.empty.greeting.morningEarly"
  | "chat.empty.greeting.morning"
  | "chat.empty.greeting.noon"
  | "chat.empty.greeting.afternoon"
  | "chat.empty.greeting.evening"
  | "chat.empty.greeting.lateNight";

export function getChatEmptyGreetingMessageId(date: Date = new Date()): ChatEmptyGreetingMessageId {
  const hour = date.getHours();

  if (hour >= 5 && hour < 9) return "chat.empty.greeting.morningEarly";
  if (hour >= 9 && hour < 12) return "chat.empty.greeting.morning";
  if (hour >= 12 && hour < 14) return "chat.empty.greeting.noon";
  if (hour >= 14 && hour < 18) return "chat.empty.greeting.afternoon";
  if (hour >= 18 && hour < 23) return "chat.empty.greeting.evening";

  return "chat.empty.greeting.lateNight";
}

export function getNextChatEmptyGreetingDelayMs(date: Date = new Date()) {
  const candidates = GREETING_BOUNDARY_HOURS.map((hour) => {
    const boundary = new Date(date);
    boundary.setHours(hour, 0, 0, 0);
    return boundary;
  });
  const tomorrowFirstBoundary = new Date(date);
  tomorrowFirstBoundary.setDate(tomorrowFirstBoundary.getDate() + 1);
  tomorrowFirstBoundary.setHours(GREETING_BOUNDARY_HOURS[0], 0, 0, 0);

  const nextBoundary =
    candidates.find((candidate) => candidate.getTime() > date.getTime()) ?? tomorrowFirstBoundary;

  return Math.max(1, nextBoundary.getTime() - date.getTime());
}

export function resolveGreetingFontSizePx({
  availableWidthPx,
  naturalTextWidthPx,
  compactForRemoteControl = false,
}: {
  availableWidthPx: number;
  naturalTextWidthPx: number;
  compactForRemoteControl?: boolean;
}) {
  if (compactForRemoteControl) {
    return GREETING_MIN_FONT_SIZE_PX;
  }
  if (
    !Number.isFinite(availableWidthPx) ||
    !Number.isFinite(naturalTextWidthPx) ||
    availableWidthPx <= 0 ||
    naturalTextWidthPx <= 0 ||
    availableWidthPx >= naturalTextWidthPx
  ) {
    return GREETING_MAX_FONT_SIZE_PX;
  }

  return Math.max(
    GREETING_MIN_FONT_SIZE_PX,
    Math.min(
      GREETING_MAX_FONT_SIZE_PX,
      Math.floor(GREETING_MAX_FONT_SIZE_PX * (availableWidthPx / naturalTextWidthPx)),
    ),
  );
}

export function ConversationDraftEmptyState({
  className,
  compactForRemoteControl = false,
}: {
  className?: string;
  compactForRemoteControl?: boolean;
}) {
  const { intl } = useNibiIntl();
  const isOfficeMode = useIsOfficeMode();
  // 解码完成前不画鸟：否则重新解码时的首帧只有上半张，看起来像「小鸟只显示一半」。
  // 仅在空态实际挂载时按当前亮/暗主题按需解码对应纹理，避免常驻两张大图（约 56MB RGBA）。
  const [spriteUrl, setSpriteUrl] = useState<string>(() => resolveCurrentSpriteUrl());
  const [logoReady, setLogoReady] = useState(() => decodedSpriteUrlSet.has(spriteUrl));
  useEffect(() => {
    if (typeof document === "undefined" || typeof MutationObserver === "undefined") {
      return;
    }
    const syncThemeSprite = () => {
      const nextUrl = resolveCurrentSpriteUrl();
      setSpriteUrl((current) => (current === nextUrl ? current : nextUrl));
    };
    syncThemeSprite();
    const observer = new MutationObserver(syncThemeSprite);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (decodedSpriteUrlSet.has(spriteUrl)) {
      setLogoReady(true);
      return;
    }
    let active = true;
    setLogoReady(false);
    void decodeSpriteUrl(spriteUrl).then(() => {
      if (active) setLogoReady(true);
    });
    return () => {
      active = false;
    };
  }, [spriteUrl]);
  const [greetingDate, setGreetingDate] = useState(() => new Date());
  const [greetingFontSizePx, setGreetingFontSizePx] = useState(GREETING_MAX_FONT_SIZE_PX);
  const greetingContainerRef = useRef<HTMLParagraphElement | null>(null);
  const greetingMeasurementRef = useRef<HTMLSpanElement | null>(null);
  const greeting = intl.formatMessage({
    id: isOfficeMode ? "chat.empty.greeting.office" : getChatEmptyGreetingMessageId(greetingDate),
  });

  useEffect(() => {
    const timeout = window.setTimeout(() => {
      setGreetingDate(new Date());
    }, getNextChatEmptyGreetingDelayMs(greetingDate));

    return () => {
      window.clearTimeout(timeout);
    };
  }, [greetingDate]);

  useLayoutEffect(() => {
    if (compactForRemoteControl) {
      setGreetingFontSizePx(GREETING_MIN_FONT_SIZE_PX);
      return;
    }
    const container = greetingContainerRef.current;
    const measurement = greetingMeasurementRef.current;
    if (!container || !measurement) {
      return;
    }

    let frameId: number | null = null;
    const measure = () => {
      frameId = null;
      const containerStyle = window.getComputedStyle(container);
      const horizontalPaddingPx =
        Number.parseFloat(containerStyle.paddingLeft) +
        Number.parseFloat(containerStyle.paddingRight);
      const availableWidthPx = Math.max(
        0,
        container.getBoundingClientRect().width - horizontalPaddingPx,
      );
      const naturalTextWidthPx = measurement.getBoundingClientRect().width;
      const nextFontSizePx = resolveGreetingFontSizePx({
        availableWidthPx,
        naturalTextWidthPx,
      });

      setGreetingFontSizePx((currentFontSizePx) => {
        if (currentFontSizePx === nextFontSizePx) {
          return currentFontSizePx;
        }
        logger.debug("[v4-draft-greeting] 标题自身可用宽度变化，更新字号", {
          availableWidthPx: Math.round(availableWidthPx),
          naturalTextWidthPx: Math.round(naturalTextWidthPx),
          previousFontSizePx: currentFontSizePx,
          nextFontSizePx,
        });
        return nextFontSizePx;
      });
    };
    const scheduleMeasure = () => {
      if (frameId !== null) {
        return;
      }
      frameId = window.requestAnimationFrame(measure);
    };

    measure();

    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", scheduleMeasure);
      return () => {
        if (frameId !== null) {
          window.cancelAnimationFrame(frameId);
        }
        window.removeEventListener("resize", scheduleMeasure);
      };
    }

    // 标题字号曾直接绑定整个视口宽度，最小窗口里文字两侧仍有大量空间却被
    // 强制缩到 20px。分别观察标题容器和 30px 原始文案，只在两者真实相撞时缩小。
    const observer = new ResizeObserver(scheduleMeasure);
    observer.observe(container);
    observer.observe(measurement);
    return () => {
      if (frameId !== null) {
        window.cancelAnimationFrame(frameId);
      }
      observer.disconnect();
    };
  }, [compactForRemoteControl, greeting]);

  return (
    <div
      className={cn(
        "relative mb-8 flex w-full max-w-2xl flex-col items-center justify-center gap-5 text-foreground sm:mb-7",
        className,
      )}
    >
      {/* 上游是"绝对定位的 Z 水印 + 文字压在上面"；NIBI 的鸟是实心角色，压字很难看，
          改成正常流：鸟在上、问候语在下。整帧映射的单元自带约 39px 底边留白，用负 margin
          抵掉它，否则鸟和问候语之间会空出一大块。 */}
      <div className="relative flex items-center justify-center">
        <span
          aria-hidden="true"
          className="pointer-events-none absolute inset-6 rounded-full bg-radial from-primary/10 via-primary/3 to-transparent blur-2xl"
        />
        <NibiEmptyStateLogo
          className={cn("relative z-10 -mb-10", logoReady ? "opacity-100" : "opacity-0")}
        />
      </div>
      <p
        ref={greetingContainerRef}
        data-v4-draft-greeting="true"
        style={
          {
            "--v4-draft-greeting-font-size": `${greetingFontSizePx}px`,
          } as CSSProperties
        }
        className={cn(
          "relative z-10 w-full px-4 text-center font-semibold tracking-[-0.02em] text-foreground",
          compactForRemoteControl
            ? "text-xl/[1.3]"
            : "text-[length:var(--v4-draft-greeting-font-size)]/[1.3]",
        )}
      >
        <span
          ref={greetingMeasurementRef}
          aria-hidden="true"
          className="pointer-events-none invisible absolute whitespace-nowrap text-3xl/[1.3]"
        >
          {greeting}
        </span>
        <span>{greeting}</span>
      </p>
    </div>
  );
}

function NibiEmptyStateLogo({ className }: { className?: string }) {
  return (
    <>
      {/* NIBI 品牌角色：沿用 NIBI 桌面原型「新建会话页」那套 108 帧循环动画
          （素材与节奏照搬，见 styles.css 的 nibi-new-conversation-loop）。 */}
      <div
        aria-hidden="true"
        className={cn(className, "nibi-new-conversation-loop")}
        data-v4-draft-logo="nibi"
      />
    </>
  );
}
