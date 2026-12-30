import { useId, useMemo, useState } from "react";
import { Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button.js";
import { NibiEmptyStateArt } from "@/components/NibiEmptyStateArt.js";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select.js";
import { SettingsSearchInput } from "@/settings/SettingsSearchInput.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { DeleteAllArchivedTasksButton } from "@/DeleteAllArchivedTasksButton.js";
import {
  buildArchiveGroups,
  buildArchiveProjectOptions,
  type ArchiveGroup,
  type ArchiveSort,
} from "@/project-sidebar/archive-view.js";
import { useArchiveManagement } from "@/project-sidebar/useArchiveManagement.js";
import { remoteHostLabel } from "@/project-sidebar/RemoteHostSection.js";
import { ArchiveGroupCard } from "@/project-sidebar/ArchiveGroupCard.js";
import { ProjectDirectoryProvider } from "@/project-sidebar/ProjectDirectoryProvider.js";

export function ArchiveManagement() {
  return (
    <ProjectDirectoryProvider>
      <ArchiveManagementContent />
    </ProjectDirectoryProvider>
  );
}
function ArchiveManagementContent() {
  const { intl } = useNibiIntl();
  const msg = (id: string) => intl.formatMessage({ id: `archives.${id}` });
  const state = useArchiveManagement();
  const removeTaskState = useNibiSessionStore((s) => s.removeTaskState);
  const sortId = useId();
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<ArchiveSort>("updated");
  const [project, setProject] = useState("all");
  // 更多菜单的触发经 portal 移入筛选行；查询/确认/删除状态仍随归档页存活。
  const [moreActionsContainer, setMoreActionsContainer] = useState<HTMLElement | null>(null);
  const allGroups = useMemo(() => buildArchiveGroups(state.tree), [state.tree]);
  const projectOptions = useMemo(() => buildArchiveProjectOptions(state.tree), [state.tree]);
  const groups = useMemo(
    () => buildArchiveGroups(state.tree, { query, sort, project }),
    [state.tree, query, sort, project],
  );
  const rows = useMemo(() => groups.flatMap((g) => g.tasks), [groups]);
  // 菜单数量与空态禁用按整页归档集合计，不随搜索或项目过滤收窄；批次删除自己也以全量为准。
  const archivedCount = useMemo(
    () => state.tree.tasks.reduce((count, task) => (task.archived ? count + 1 : count), 0),
    [state.tree.tasks],
  );
  const name = (group: ArchiveGroup) => {
    const title = group.project?.name ?? msg(group.projectId ? "removedProject" : "unclassified");
    const source = state.directory.hosts.find((h) => h.id === group.hostId);
    const host = source ? remoteHostLabel(source) : undefined;
    return `${title}${group.project?.deleted ? ` · ${msg("removed")}` : ""}${host ? ` · ${host}` : ""}`;
  };
  return (
    <section data-testid="archive-management" className="min-w-0 space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="font-display text-ui-xl font-semibold leading-[1.35] tracking-[-0.015em]">{msg("title")}</h2>
        <Button
          data-testid="archive-delete-all"
          variant="ghost"
          disabled={state.busy || state.loading || Boolean(state.error) || !rows.length}
          /* 修复原因：零条归档时仍铺设淡粉红 destructive 背景像可疑警示块，空态改用中性 muted 样式。 */
          className={
            rows.length > 0
              ? "bg-destructive-surface text-destructive-surface-foreground hover:bg-destructive-surface"
              : "text-foreground-subtle"
          }
          onClick={(event) =>
            void state.run(rows, "delete", event.currentTarget.getBoundingClientRect())
          }
        >
          <Trash2 className="size-4" />
          {msg("deleteAll")}
        </Button>
      </div>
      <div
        data-testid="archive-filters"
        className="grid min-w-0 grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-[minmax(0,1fr)_auto_minmax(0,13rem)]"
      >
        <SettingsSearchInput
          data-testid="archive-search"
          placeholder={msg("search")}
          aria-label={msg("search")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onClear={() => setQuery("")}
          clearLabel={msg("clearSearch")}
          containerClassName="min-w-0 sm:col-span-2 lg:col-span-1"
          className="text-mobile-input-safe sm:text-ui-base"
        />
        {/* 静态标签放在触发框外，省去装饰图标；框内只保留选中值和公共下拉箭头。 */}
        <div className="flex min-w-0 items-center gap-2">
          <label htmlFor={sortId} className="shrink-0 text-ui-base text-foreground-subtle">
            {msg("sortLabel")}
          </label>
          <Select value={sort} onValueChange={(v) => setSort(v as ArchiveSort)}>
            <SelectTrigger
              id={sortId}
              data-testid="archive-sort"
              size="lg"
              className="h-9 min-w-0 flex-1"
              aria-label={msg("sortLabel")}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {(["updated", "created"] as const).map((value) => (
                <SelectItem key={value} value={value} data-testid={`archive-sort-${value}`}>
                  {msg(`sort.${value}`)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="flex min-w-0 items-center gap-2">
          <Select value={project} onValueChange={setProject}>
            <SelectTrigger
              data-testid="archive-project-filter"
              size="lg"
              className="h-9 min-w-0 flex-1"
              aria-label={msg("projectLabel")}
            >
              <SelectValue placeholder={msg("allProjects")} />
            </SelectTrigger>
            <SelectContent className="max-w-[var(--radix-select-trigger-width)]">
              <SelectItem value="all" data-testid="archive-project-all">
                {msg("allProjects")}
              </SelectItem>
              {projectOptions.map((group) => (
                <SelectItem
                  key={group.key}
                  value={group.key}
                  data-testid={`archive-project-option-${group.projectId ?? "unclassified"}`}
                >
                  <span className="truncate">{name(group)}</span>
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {/* 归档更多菜单触发按钮的落位：筛选行末尾，中性图标不与头部红色删除全部相邻。 */}
          <span
            ref={setMoreActionsContainer}
            className="flex shrink-0 items-center"
            data-testid="archive-more-actions"
          />
        </div>
      </div>
      {/* 结果消息在筛选行下方整行展示，不挤压选择框；空态时只渲染 portal 中的触发按钮。 */}
      <DeleteAllArchivedTasksButton
        workspaces={state.deletionWorkspaces}
        count={archivedCount}
        disabled={state.busy || Boolean(state.error) || archivedCount === 0}
        actionsContainer={moreActionsContainer}
        onDeleted={(target) =>
          removeTaskState(target.workspacePath, target.taskId, target.workspaceIdentity)
        }
        onRefresh={state.refresh}
      />
      {state.error ? (
        <div
          role="alert"
          className="flex flex-wrap items-center gap-3 text-ui-base text-destructive"
        >
          <span>{msg("loadFailed")}</span>
          <Button variant="outline" onClick={() => void state.refresh()}>
            {msg("retry")}
          </Button>
        </div>
      ) : null}
      {state.busy ? (
        <p role="status" className="text-ui-sm text-foreground-subtle">
          {msg("working")}
        </p>
      ) : null}
      {state.result ? (
        <div className="flex flex-wrap items-center gap-3">
          <p
            role={state.result.failed ? "alert" : "status"}
            className="text-ui-sm text-foreground-subtle"
          >
            {intl.formatMessage({ id: "archives.result" }, { ...state.result })}
          </p>
          {state.resumable.length > 0 ? (
            <Button
              data-testid="archive-resume-deletion"
              variant="outline"
              disabled={state.busy}
              onClick={() => state.resume()}
            >
              {msg("resumeDeletion")}
            </Button>
          ) : null}
        </div>
      ) : null}
      {state.loading ? (
        <p role="status" className="py-8 text-ui-base text-foreground-subtle">
          {msg("loading")}
        </p>
      ) : !groups.length && !state.error ? (
        <div className="flex flex-col items-center gap-4 py-8 text-center">
          <NibiEmptyStateArt variant="archive" className="size-32" />
          <p className="text-ui-base text-foreground-subtle">
            {msg(allGroups.length ? "noResults" : "empty")}
          </p>
        </div>
      ) : (
        groups.map((group) => (
          <ArchiveGroupCard
            key={group.key}
            group={group}
            name={name(group)}
            sort={sort}
            disabled={state.busy || Boolean(state.error)}
            onAction={state.run}
          />
        ))
      )}
    </section>
  );
}
