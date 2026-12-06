import { useEffect, useState, type ReactNode } from "react";
import { Blocks } from "lucide-react";
import { cn } from "@/components/lib/utils.js";
import { pluginAvatarInitial, pluginAvatarSeed, pluginAvatarTone } from "@/lib/pluginAvatar.js";
import { resolvePluginIconSource } from "@/lib/pluginIconSource.js";

type PluginIconStage = "primary" | "retry" | "failed";

/**
 * Plugin 原始图标；支持官方内置图标与 HTTPS，缺失或失败时使用调用方兜底，默认回退 Blocks。
 *
 * 加载顺序：主源 → 主源重试一次 → 兜底。
 * 兜底优先级：调用方显式 `fallbackIcon`（资源类型图标）→ `fallbackName` 的确定性字母头像
 * → 中性 Blocks。字母头像的底色只由插件 id/name 决定（见 lib/pluginAvatar），不会随刷新变色。
 * 重试有界（最多一次），失败后直接落到兜底，不打印控制台错误，也不留空白容器。
 */
export function PluginIcon({
  src,
  pluginId,
  className,
  iconClassName,
  fallbackIcon,
  fallbackName,
}: {
  src?: string;
  pluginId?: string;
  className?: string;
  iconClassName?: string;
  fallbackIcon?: ReactNode;
  /** 无图标/加载失败时用于字母头像的显示名（传了才启用字母头像）。 */
  fallbackName?: string;
}) {
  const primarySrc = resolvePluginIconSource(pluginId, src);
  const [stage, setStage] = useState<PluginIconStage>("primary");
  const [loadedSrc, setLoadedSrc] = useState<string | null>(null);

  // 换图标（切换插件/商店刷新）时重新从主源开始，不能沿用上一个地址的失败状态。
  useEffect(() => {
    setStage("primary");
    setLoadedSrc(null);
  }, [primarySrc]);

  const resolvedSrc = stage === "failed" ? undefined : primarySrc;
  const showImage = Boolean(resolvedSrc);
  const imageReady = showImage && loadedSrc === resolvedSrc;
  const showInitial = (!showImage || !imageReady) && !fallbackIcon && Boolean(fallbackName?.trim());
  const showFallbackGlyph = (!showImage || !imageReady) && !showInitial;
  const tone = showInitial
    ? pluginAvatarTone(pluginAvatarSeed({ id: pluginId, name: fallbackName }))
    : undefined;

  return (
    <span
      aria-hidden="true"
      className={cn(
        "relative flex shrink-0 select-none items-center justify-center overflow-hidden rounded-xl bg-surface",
        !imageReady && "text-foreground-subtle",
        className,
      )}
      // 字母头像用容器宽度决定字号（42cqw），任何尺寸（size-5…size-16）都不会溢出或跳变。
      style={
        tone
          ? {
              backgroundColor: tone.background,
              color: tone.foreground,
              containerType: "inline-size",
            }
          : undefined
      }
    >
      {showImage ? (
        <img
          key={stage}
          src={resolvedSrc}
          alt=""
          draggable={false}
          loading="lazy"
          decoding="async"
          className={cn(
            "size-full object-contain transition-opacity duration-150",
            imageReady ? "opacity-100" : "opacity-0",
          )}
          onLoad={() => setLoadedSrc(resolvedSrc ?? null)}
          onError={() => {
            setLoadedSrc(null);
            setStage((current) => (current === "primary" ? "retry" : "failed"));
          }}
        />
      ) : null}
      {showInitial ? (
        <span
          className={cn(
            "font-semibold leading-none",
            showImage && "pointer-events-none absolute inset-0 flex items-center justify-center",
          )}
          style={{ fontSize: "42cqw" }}
        >
          {pluginAvatarInitial(fallbackName ?? "")}
        </span>
      ) : showFallbackGlyph ? (
        fallbackIcon ? (
          fallbackIcon
        ) : (
          <Blocks
            className={cn(
              "size-4",
              showImage && "pointer-events-none absolute inset-0 m-auto",
              iconClassName,
            )}
          />
        )
      ) : null}
    </span>
  );
}
