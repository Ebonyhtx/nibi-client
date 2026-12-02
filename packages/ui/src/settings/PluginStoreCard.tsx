import {
  Crown,
  Download,
  Loader2,
  MoreHorizontal,
  Power,
  ShieldAlert,
  TriangleAlert,
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button.js";
import { Switch } from "@/components/ui/switch.js";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu.js";
import { ControlHintTooltip } from "@/ControlHintTooltip.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { PluginStoreAvatar } from "@/settings/PluginStoreAvatar.js";
import {
  canUpdatePluginItem,
  isItemBusy,
  isUiPluginItem,
  resolveItemDescription,
  resolveItemDisplayName,
  type StorePluginItem,
} from "@/settings/pluginStoreListing.js";
import { runUserAction } from "@/lib/userActionTelemetry.js";

/** 商店条目的通用动作集：列表卡片、详情页共用同一套回调与进行中态判定。 */
export interface PluginStoreActions {
  onOpenDetail: (pluginId: string) => void;
  onOpenUi?: (item: StorePluginItem) => void;
  /** 安装或恢复（restorable 内置插件走 restoreBuiltin，其余走 install）。 */
  onInstall: (item: StorePluginItem) => void;
  onUninstall: (pluginId: string) => void;
  onSetEnabled?: (pluginId: string, enabled: boolean) => void;
  /** 工作区目录插件的信任入口（待信任插件的开关被锁定，只能先信任）。 */
  onTrustWorkspacePlugin?: (pluginId: string) => void;
  /** 删除当前 Workspace scope 的显式配置，使其回退到 User。 */
  onResetConfig?: (pluginId: string) => void;
  onUpdate: (pluginId: string) => void;
  activeOperations: ReadonlyArray<{ id: string }>;
  togglingPluginId: string | null;
}

/**
 * 工作区目录插件未被本机用户信任（目录插件默认不加载）。
 * 这类插件由发现层强制停用：开关锁定为关，启用菜单与打开 UI 都不提供，只能先「信任」。
 */
export function isWorkspaceTrustPending(
  item: Pick<StorePluginItem, "info"> | null | undefined,
): boolean {
  return item?.info?.workspaceTrust?.state === "pending";
}

/**
 * 付费套餐提示：目录条目声明 `listing.requiresPaidPlan` 时，在标题右侧展示渐变徽标。
 * 表达的是「需要付费套餐才好用」这个使用条件，不是「插件是收费商品」——不做安装门禁。
 * 商店卡片与详情页标题共用同一渐变徽标。
 * 徽标使用短文案，完整条件由 Tooltip 和 aria-label 表达；缺字段时整个标记不渲染。
 * hover 提示走 ControlHintTooltip（Root Provider 的 delayDuration=0，即时弹出），
 * 不用原生 title——后者有约 1s 系统延迟。
 */
export function PluginStorePaidPlanBadge({
  item,
}: {
  item: Pick<StorePluginItem, "id" | "listing" | "paid">;
}) {
  const { intl } = useNibiIntl();
  // 收费商品（paid）与上游的「需要付费套餐才好用」（requiresPaidPlan）是两件事：
  // 前者由宿主门禁强制，文案必须说「会员专享」；后者只是使用条件提示。
  if (item.paid) {
    const label = intl.formatMessage({ id: "settings.plugins.store.membersOnly" });
    return (
      <span
        data-testid="plugin-store-members-only-badge"
        data-plugin-id={item.id}
        className="inline-flex shrink-0 items-center gap-1 rounded-full bg-[var(--color-plugin-paid-plan-badge)] px-1.5 py-0.5 text-ui-sm leading-none whitespace-nowrap text-[var(--color-plugin-paid-plan-badge-foreground)]"
        aria-label={label}
      >
        <Crown className="size-3" aria-hidden="true" />
        {label}
      </span>
    );
  }
  if (!item.listing?.requiresPaidPlan) return null;
  const label = intl.formatMessage({ id: "settings.plugins.store.requiresPaidPlan" });
  const badgeLabel = intl.formatMessage({ id: "settings.plugins.store.paidPlanBadge" });
  return (
    <ControlHintTooltip title={label}>
      <span
        data-testid="plugin-store-paid-plan-badge"
        data-plugin-id={item.id}
        className="inline-flex shrink-0 items-center gap-1 rounded-full bg-[var(--color-plugin-paid-plan-badge)] px-1.5 py-0.5 text-ui-sm leading-none whitespace-nowrap text-[var(--color-plugin-paid-plan-badge-foreground)]"
        aria-label={label}
      >
        <Crown className="size-3" aria-hidden="true" />
        {badgeLabel}
      </span>
    </ControlHintTooltip>
  );
}

/**
 * 已安装付费件被门禁停用时，卡片必须明说「已停用」——否则用户只看到会员 Banner 异常，
 * 却不知道这个插件为什么点了没反应。仅在已安装、收费、且运行时明确 enabled=false 时出现；
 * 手动停用的普通插件不显示（那不是异常，只是用户选择）。
 */
export function PluginStoreDisabledBadge({ item }: { item: StorePluginItem }) {
  const { intl } = useNibiIntl();
  if (!item.installed || !item.paid || !item.info || item.info.enabled) return null;
  const label = intl.formatMessage({ id: "settings.plugins.store.disabled" });
  const hint = intl.formatMessage({ id: "settings.plugins.store.disabledHint" });
  return (
    <ControlHintTooltip title={hint}>
      <span
        data-testid="plugin-store-disabled-badge"
        data-plugin-id={item.id}
        className="inline-flex shrink-0 items-center gap-1 rounded-full bg-warning/14 px-1.5 py-0.5 text-ui-sm leading-none whitespace-nowrap text-warning"
        aria-label={label}
      >
        <Power className="size-3" aria-hidden="true" />
        {label}
      </span>
    </ControlHintTooltip>
  );
}

/**
 * 工作区目录插件「待信任」胶囊：声明摘要还没有被本机信任，插件被强制停用。
 * hover 提示说明信任后新会话生效。
 */
export function PluginStoreTrustPendingBadge({
  item,
}: {
  item: Pick<StorePluginItem, "id" | "info">;
}) {
  const { intl } = useNibiIntl();
  if (!isWorkspaceTrustPending(item)) return null;
  const label = intl.formatMessage({ id: "settings.plugins.workspaceTrust.pending" });
  const hint = intl.formatMessage({ id: "settings.plugins.workspaceTrust.pendingHint" });
  return (
    <ControlHintTooltip title={hint}>
      <span
        data-testid="plugin-settings-trust-pending"
        data-plugin-id={item.id}
        className="inline-flex shrink-0 items-center gap-1 rounded-full bg-warning/14 px-1.5 py-0.5 text-ui-sm leading-none whitespace-nowrap text-warning"
        aria-label={label}
      >
        <ShieldAlert className="size-3" aria-hidden="true" />
        {label}
      </span>
    </ControlHintTooltip>
  );
}

/** 待信任插件的「信任」胶囊：提交设置页看到的声明摘要，信任后新会话生效。 */
export function PluginStoreTrustButton({
  item,
  actions,
  size = "sm",
}: {
  item: Pick<StorePluginItem, "id" | "info">;
  actions: Pick<PluginStoreActions, "onTrustWorkspacePlugin" | "activeOperations">;
  size?: "sm" | "default" | "lg";
}) {
  const { intl } = useNibiIntl();
  if (!isWorkspaceTrustPending(item) || !actions.onTrustWorkspacePlugin) return null;
  const busy = actions.activeOperations.some(
    (operation) => operation.id === `plugin:workspace-trust:${item.id}`,
  );
  return (
    <Button
      type="button"
      data-testid="plugin-settings-trust"
      data-plugin-id={item.id}
      variant="secondary"
      size={size}
      className="rounded-full"
      disabled={busy}
      onClick={(event) => {
        event.stopPropagation();
        actions.onTrustWorkspacePlugin?.(item.id);
      }}
    >
      {busy ? <Loader2 className="size-3.5 animate-spin" aria-hidden="true" /> : null}
      {intl.formatMessage({ id: "settings.plugins.workspaceTrust.trust" })}
    </Button>
  );
}

/** 详情页与管理视图的插件级启停开关；紧凑商店卡片只保留「…」菜单。 */
export function PluginStoreEnabledSwitch({
  item,
  actions,
}: {
  item: StorePluginItem;
  actions: PluginStoreActions;
}) {
  const { intl } = useNibiIntl();
  if (!item.info || !actions.onSetEnabled) return null;
  const enabled = item.info.enabled;
  return (
    <Switch
      data-testid="plugin-store-enabled-switch"
      data-plugin-id={item.id}
      checked={enabled}
      // 待信任插件锁定为关：必须先信任（新会话才生效），不允许直接启用。
      disabled={
        isWorkspaceTrustPending(item) || actions.togglingPluginId === item.id
      }
      aria-label={
        enabled
          ? intl.formatMessage({ id: "settings.plugins.store.menu.disable" })
          : intl.formatMessage({ id: "settings.plugins.store.menu.enable" })
      }
      onClick={(event) => event.stopPropagation()}
      onCheckedChange={(checked) => actions.onSetEnabled?.(item.id, checked)}
    />
  );
}

/** 已安装条目的「…」菜单：启用/禁用、更新（有更新时）、卸载。卡片与详情页共用。 */
export function PluginStoreItemMenu({
  item,
  actions,
  triggerClassName,
  triggerVariant = "ghost",
  triggerSize = "icon-md",
}: {
  item: StorePluginItem;
  actions: PluginStoreActions;
  triggerClassName?: string;
  triggerVariant?: "ghost" | "outline";
  triggerSize?: "icon-md" | "icon-lg";
}) {
  const { intl } = useNibiIntl();
  const enabled = item.info?.enabled ?? false;
  const busy = isItemBusy(item, actions);
  // 待信任插件的启用菜单不提供：开关已锁定，先「信任」再谈启停。
  const canToggleEnabled = Boolean(
    item.info && actions.onSetEnabled && !isWorkspaceTrustPending(item),
  );
  // 分隔线不应跟随 item.installed 无条件渲染；启停/更新/恢复配置都不出现时，
  // 菜单只剩「卸载」一项，上方却留下一条孤立横线。分隔线只在卸载前确有其他操作项时才有意义。
  const hasActionsBeforeUninstall = canToggleEnabled;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        {/**
         * 原实现重复声明 data-testid，导致 TSX 编译报错 TS17001，
         * 仅保留一个测试 id 即可。
         */}
        <Button
          type="button"
          data-testid="plugin-store-item-menu"
          data-plugin-id={item.id}
          variant={triggerVariant}
          size={triggerSize}
          className={triggerClassName}
          aria-label={intl.formatMessage({ id: "settings.plugins.store.menu.label" })}
          onClick={(event) => event.stopPropagation()}
        >
          {busy ? (
            <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          ) : (
            <MoreHorizontal className="size-4" aria-hidden="true" />
          )}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" onClick={(event) => event.stopPropagation()}>
        {canToggleEnabled ? (
          <DropdownMenuItem
            data-testid="plugin-store-menu-enabled"
            data-plugin-id={item.id}
            disabled={busy}
            onSelect={() => actions.onSetEnabled?.(item.id, !enabled)}
          >
            <Power className="size-4" aria-hidden="true" />
            {enabled
              ? intl.formatMessage({ id: "settings.plugins.store.menu.disable" })
              : intl.formatMessage({ id: "settings.plugins.store.menu.enable" })}
          </DropdownMenuItem>
        ) : null}
        {item.installed ? (
          <>
            {hasActionsBeforeUninstall ? <DropdownMenuSeparator /> : null}
            <DropdownMenuItem
              data-testid="plugin-store-menu-uninstall"
              data-plugin-id={item.id}
              variant="destructive"
              disabled={busy}
              onSelect={() => actions.onUninstall(item.id)}
            >
              <Trash2 className="size-4" aria-hidden="true" />
              {intl.formatMessage({ id: "settings.plugins.detail.uninstall" })}
            </DropdownMenuItem>
          </>
        ) : null}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** 安装/恢复胶囊按钮（未安装条目的卡片与详情页主按钮共用）。 */
export function PluginStoreInstallButton({
  item,
  actions,
  size = "sm",
}: {
  item: StorePluginItem;
  actions: PluginStoreActions;
  size?: "sm" | "default" | "lg";
}) {
  const { intl } = useNibiIntl();
  const installing =
    actions.activeOperations.some(
      (operation) => operation.id === `plugin:install:${item.name}@${item.marketplace}`,
    ) || actions.activeOperations.some((operation) => operation.id === `plugin:restore:${item.id}`);
  return (
    <Button
      type="button"
      data-testid="plugin-store-install"
      data-plugin-id={item.id}
      variant="secondary"
      size={size}
      className="rounded-full"
      disabled={installing}
      onClick={(event) => {
        event.stopPropagation();
        runUserAction({
          input: { featureId: "extension.plugin", action: "install", trigger: "button" },
          operation: () => actions.onInstall(item),
          completed: { resultSource: "optimistic_projection" },
          failureStage: "plugin_install",
        });
      }}
    >
      {installing ? <Loader2 className="size-3.5 animate-spin" aria-hidden="true" /> : null}
      {installing
        ? intl.formatMessage({ id: "settings.plugins.marketplace.installing" })
        : intl.formatMessage({ id: "settings.plugins.store.install" })}
    </Button>
  );
}

/** 已安装条目的「可更新」角标：列表/卡片标题行直接标出哪个插件有更新，与详情页入口共用判定。 */
export function PluginStoreUpdateBadge({
  item,
}: {
  item: Pick<StorePluginItem, "id" | "installedMeta" | "orphaned"> | null | undefined;
}) {
  const { intl } = useNibiIntl();
  if (!canUpdatePluginItem(item)) return null;
  const label = intl.formatMessage({ id: "settings.plugins.list.updateAvailable" });
  return (
    <span
      data-testid="plugin-store-update-badge"
      data-plugin-id={item?.id}
      className="inline-flex shrink-0 items-center gap-1 rounded-full bg-success/14 px-1.5 py-0.5 text-ui-sm leading-none whitespace-nowrap text-success dark:bg-success/18"
      aria-label={label}
    >
      <Download className="size-3" aria-hidden="true" />
      {label}
    </span>
  );
}

/** 行内「更新」胶囊：已安装且可更新的条目原地触发更新，不必进详情页。 */
export function PluginStoreUpdateButton({
  item,
  actions,
  size = "sm",
}: {
  item: StorePluginItem | null | undefined;
  actions: PluginStoreActions;
  size?: "sm" | "default" | "lg";
}) {
  const { intl } = useNibiIntl();
  if (!item || !canUpdatePluginItem(item)) return null;
  const updating = actions.activeOperations.some(
    (operation) => operation.id === `plugin:update:${item.id}`,
  );
  return (
    <Button
      type="button"
      data-testid="plugin-store-card-update"
      data-plugin-id={item.id}
      variant="secondary"
      size={size}
      className="rounded-full"
      // 与安装按钮一致按插件判定：A 安装中时 B 仍可提交更新，后端按提交顺序串行执行。
      disabled={isItemBusy(item, actions)}
      onClick={(event) => {
        event.stopPropagation();
        actions.onUpdate(item.id);
      }}
    >
      {updating ? (
        <Loader2 className="size-3.5 animate-spin" aria-hidden="true" />
      ) : (
        <Download className="size-3.5" aria-hidden="true" />
      )}
      {intl.formatMessage({ id: "settings.plugins.detail.update" })}
    </Button>
  );
}

/** 已安装分组头部「全部更新（N）」：仅在存在可更新插件时出现，口径与行内更新按钮一致。 */
export function PluginUpdateAllButton({
  items,
  actions,
  pending,
  onUpdateAll,
}: {
  items: readonly StorePluginItem[];
  actions: PluginStoreActions;
  pending: boolean;
  onUpdateAll: (pluginIds: string[]) => void;
}) {
  const { intl } = useNibiIntl();
  const pluginIds = items.filter(canUpdatePluginItem).map((item) => item.id);
  if (pluginIds.length === 0) return null;
  const updating =
    pending ||
    actions.activeOperations.some((operation) => operation.id.startsWith("plugin:update:"));
  return (
    <Button
      type="button"
      data-testid="plugin-settings-update-all"
      variant="outline"
      disabled={updating}
      onClick={() => onUpdateAll(pluginIds)}
    >
      {updating ? (
        <Loader2 className="size-3.5 animate-spin" aria-hidden="true" />
      ) : (
        <Download className="size-3.5" aria-hidden="true" />
      )}
      {intl.formatMessage(
        { id: "settings.plugins.updateAll" },
        { count: String(pluginIds.length) },
      )}
    </Button>
  );
}

/**
 * 商店卡片（双列网格单元）：40px 头像 + 显示名 + 单行截断描述；
 * 尾部动作：已安装 → 「…」菜单，未安装 → 「安装」胶囊。点击主体进入详情页。
 */
export function PluginStoreCard({
  item,
  actions,
  locale,
}: {
  item: StorePluginItem;
  actions: PluginStoreActions;
  locale: string;
}) {
  const { intl } = useNibiIntl();
  const displayName = resolveItemDisplayName(item, locale);
  const description = resolveItemDescription(item, locale);
  // 卡片整行统一进入详情；打开 UI 只走会话右侧市场提供的「打开」按钮。
  const open = () => actions.onOpenDetail(item.id);
  return (
    <div
      role="button"
      tabIndex={0}
      data-testid="plugin-store-card"
      data-plugin-id={item.id}
      className="group/card flex min-w-0 cursor-pointer items-center gap-3 rounded-xl border border-card-border/85 bg-card px-3.5 py-3 shadow-[var(--nibi-shadow-card)] transition-[background-color,border-color,box-shadow,translate] duration-150 ease-out hover:-translate-y-0.5 hover:border-border-hover hover:bg-card hover:shadow-[var(--nibi-shadow-card-hover)] motion-reduce:hover:translate-y-0 focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2"
      onClick={open}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) return;
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          open();
        }
      }}
    >
      <PluginStoreAvatar item={item} className="size-10" fallbackName={displayName} />
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="min-w-0 truncate font-display text-ui-base font-semibold leading-[1.4] text-foreground">
            {displayName}
          </span>
          <PluginStorePaidPlanBadge item={item} />
          <PluginStoreDisabledBadge item={item} />
          <PluginStoreTrustPendingBadge item={item} />
        </div>
        {item.orphaned ? (
          <div
            data-testid="plugin-store-source-degraded"
            data-plugin-id={item.id}
            className="mt-0.5 flex items-center gap-1 truncate text-ui-sm text-warning"
          >
            <TriangleAlert className="size-3 shrink-0" aria-hidden="true" />
            <span className="truncate">
              {intl.formatMessage({ id: "settings.plugins.store.sourceMissing" })}
            </span>
          </div>
        ) : null}
        {description ? (
          <div className="mt-0.5 line-clamp-2 text-ui-sm leading-5 text-foreground-subtle">
            {description}
          </div>
        ) : null}
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {item.installed ? (
          <>
            {/* 待信任插件：唯一入口是「信任」；打开 UI/更新/启停菜单全部让位。 */}
            <PluginStoreTrustButton item={item} actions={actions} />
            {!isWorkspaceTrustPending(item) ? (
              <>
                <PluginStoreOpenUiButton item={item} actions={actions} />
                <PluginStoreUpdateButton item={item} actions={actions} />
                {/* Bugfix：旧版误写 suppression 后可能只剩安装记录、没有运行时 info；
                    此时仍须保留卸载菜单，让用户能清理安装记录与脏 suppression。 */}
                <PluginStoreItemMenu item={item} actions={actions} />
              </>
            ) : null}
          </>
        ) : (
          <PluginStoreInstallButton item={item} actions={actions} />
        )}
      </div>
    </div>
  );
}

export function PluginStoreOpenUiButton({
  item,
  actions,
}: {
  item: StorePluginItem;
  actions: PluginStoreActions;
}) {
  const { intl } = useNibiIntl();
  // 待信任插件不提供「打开 UI」：插件还没被允许加载，面板入口先隐藏。
  if (
    !item.installed ||
    !isUiPluginItem(item) ||
    !actions.onOpenUi ||
    isWorkspaceTrustPending(item)
  )
    return null;
  return (
    <Button
      type="button"
      size="sm"
      variant="secondary"
      data-testid="plugin-store-open-ui"
      data-plugin-id={item.id}
      disabled={isItemBusy(item, actions)}
      onClick={(event) => {
        event.stopPropagation();
        actions.onOpenUi?.(item);
      }}
    >
      {intl.formatMessage({
        id:
          (item.info?.enabled ?? item.installedMeta?.enabled)
            ? "settings.plugins.store.ui.open"
            : "settings.plugins.store.menu.enable",
      })}
    </Button>
  );
}
