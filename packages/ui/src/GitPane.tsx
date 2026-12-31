/* eslint-disable max-lines -- GitPane 当前集中承载来源切换、diff 懒加载、展开状态和文件变更查找联动；后续拆分需按 Git 面板功能边界单独推进。 */
import { V4PaneConversationProvider, useV4Conversation } from "@/v4/V4ConversationContext.js";
import { shouldResyncForStaleAuthority } from "@/v4/staleAuthorityRecovery.js";
import { useConversationProjection } from "@/v4/useConversationProjection.js";
import type { SessionLease } from "@/v4/sessionDataLayer.js";
import type { PaneWorkspaceScope } from "@/v4/paneLayoutStore.js";
import { formatConversationFilePatch } from "@/messageChangeSummaryPreview.js";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { GitChangeSourceId, GitDiffResult } from "@nibi/shared";
import { TID_GIT_PANE } from "@nibi/shared/test-ids";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import { FileTextIcon, RefreshCw } from "lucide-react";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select.js";
import {
  type GitPaneDataset,
  type GitPaneFileChange,
  type GitPaneRepositoryState,
} from "@/hooks/useGitRepository.js";
import { toWorkspaceRelativePath } from "@/lib/taskChangeSummary.js";
import { useServices } from "@/hooks/useServices.js";
import { useFileContextActions } from "@/hooks/useFileContextActions.js";
import { useWorkspaceOpenInEditorTarget } from "@/hooks/useWorkspaceOpenInEditorTarget.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { joinFilePath, isAbsoluteFilePath } from "@/lib/path.js";
import {
  getDiffCacheKey,
  getErrorMessage,
  getGitPaneDiffFindContent,
  getSourceMessageId,
} from "@/GitPane/helpers.js";
import { GitPaneChangeCard } from "@/GitPaneChangeCard.js";
import { getFileChangeFindState } from "@/GitPane/fileChangeFindSearch.js";
import { logger } from "@/logger.js";
import { useNibiStore } from "@/store/StoreProvider.js";
import { resolveTheme } from "@/useTheme.js";
import { getWorkspaceFileRelativePath } from "@/workspace-file-tree/model.js";

interface GitDiffLoadState {
  loading: boolean;
  diff: GitDiffResult | null;
}

const GIT_PANE_CHANGE_ROW_ESTIMATE_PX = 32;
const GIT_PANE_CHANGE_ROW_OVERSCAN = 14;

export interface GitTurnReviewSource {
  type: "agent-turn-review";
  title: string;
  sessionId: string;
  messageId: string;
  items: { path: string; patch: string; additions: number; deletions: number }[];
}

export function GitPane({
  reviewSource,
  workspacePath,
  gitState,
  isDesktop,
  selectedSourceId,
  fileChangeFindActiveIndex,
  fileChangeFindNavigationRequestId,
  fileChangeFindQuery,
  onFileChangeFindMatchCountChange,
  onSelectSource,
  onClose: _onClose,
  onRefresh,
  onRevealFileInTree,
  workspaceIdentity,
  workspaceRemoteSessionId,
}: {
  reviewSource?: GitTurnReviewSource;
  workspacePath: string;
  workspaceIdentity?: string;
  workspaceRemoteSessionId?: string;
  gitState: GitPaneRepositoryState;
  isDesktop?: boolean;
  selectedSourceId: GitChangeSourceId;
  fileChangeFindActiveIndex: number;
  fileChangeFindNavigationRequestId: number;
  fileChangeFindQuery: string;
  onFileChangeFindMatchCountChange: (count: number) => void;
  onSelectSource: (sourceId: GitChangeSourceId) => void;
  onClose: () => void;
  onRefresh: () => void;
  onRevealFileInTree?: (path: string) => void;
}) {
  const { gitService } = useServices();
  const { intl } = useNibiIntl();
  const theme = useNibiStore((state) => state.theme);
  const codePreviewSettings = useNibiStore((state) => state.codePreviewSettings);
  const workspaceOpenTarget = useWorkspaceOpenInEditorTarget({
    workspacePath,
    workspaceIdentity,
    workspaceRemoteSessionId,
  });
  const fileActions = useFileContextActions({
    canOpenLocalFileManager: Boolean(isDesktop),
    isRemoteWorkspace:
      Boolean(workspaceRemoteSessionId || workspaceIdentity?.trim()) ||
      workspaceOpenTarget.isRemoteWorkspace,
    remoteTarget: workspaceOpenTarget.remoteTarget,
    workspaceIdentity,
  });
  const resolvedTheme = resolveTheme(theme);
  const [expandedPath, setExpandedPath] = useState<string | null>(null);
  const [diffStateByKey, setDiffStateByKey] = useState<Record<string, GitDiffLoadState>>({});
  const diffGenerationRef = useRef(0);
  const pendingDiffKeysRef = useRef(new Set<string>());
  const changeListScrollRef = useRef<HTMLDivElement | null>(null);

  const reviewDataset = useMemo<GitPaneDataset | null>(
    () =>
      reviewSource
        ? {
            id: "last-turn",
            readonly: true,
            sections: [
              {
                id: "last-turn",
                changes: reviewSource.items.map((item) => ({
                  path: item.path,
                  repoRelativePath: toWorkspaceRelativePath(workspacePath, item.path),
                  workspaceRelativePath: toWorkspaceRelativePath(workspacePath, item.path),
                  kind: "modified",
                  section: "last-turn",
                  added: item.additions,
                  removed: item.deletions,
                  isStaged: false,
                  isUntracked: false,
                  isConflicted: false,
                  diff: {
                    path: item.path,
                    availability: item.patch ? "patch" : "unavailable",
                    patch: item.patch || null,
                    beforeContent: null,
                    afterContent: null,
                    summary: null,
                  },
                })),
              },
            ],
          }
        : null,
    [reviewSource, workspacePath],
  );
  const defaultSourceOption = gitState.sourceOptions[0]!;
  const currentSourceOption =
    gitState.sourceOptions.find((option) => option.id === selectedSourceId) ?? defaultSourceOption;
  const currentDataset =
    (currentSourceOption.id === "last-turn" ? reviewDataset : null) ??
    gitState.datasets[currentSourceOption.id] ??
    gitState.datasets.unstaged;
  const currentChanges = useMemo(
    () => currentDataset.sections.flatMap((section) => section.changes),
    [currentDataset],
  );
  const normalizedFileChangeFindQuery = fileChangeFindQuery.trim();

  const emptyStateCopy = useMemo(() => {
    if (gitState.loading) {
      return {
        title: intl.formatMessage({ id: "common.loading" }),
        description: intl.formatMessage({ id: "git.loading.description" }),
      };
    }

    if (gitState.error) {
      return {
        title: intl.formatMessage({ id: "git.error.title" }),
        description: intl.formatMessage(
          { id: "git.error.description" },
          { message: gitState.error },
        ),
      };
    }

    if (currentSourceOption.id === "last-turn") {
      return {
        title: intl.formatMessage({ id: "git.empty.lastTurnTitle" }),
        description: intl.formatMessage({
          id: "git.empty.lastTurnDescription",
        }),
      };
    }

    if (!gitState.summary.isGitAvailable) {
      return {
        title: intl.formatMessage({ id: "git.empty.gitUnavailableTitle" }),
        description: intl.formatMessage({
          id: "git.empty.gitUnavailableDescription",
        }),
      };
    }

    if (!gitState.summary.isRepository) {
      return {
        title: intl.formatMessage({ id: "git.empty.notRepositoryTitle" }),
        description: intl.formatMessage({
          id: "git.empty.notRepositoryDescription",
        }),
      };
    }

    return {
      title: intl.formatMessage({ id: "git.empty.title" }),
      description: intl.formatMessage({ id: "git.empty.description" }),
    };
  }, [
    currentSourceOption.id,
    gitState.error,
    gitState.loading,
    gitState.summary.isGitAvailable,
    gitState.summary.isRepository,
    intl,
  ]);

  useEffect(() => {
    diffGenerationRef.current += 1;
    pendingDiffKeysRef.current.clear();
    setDiffStateByKey({});
  }, [gitState.revision, workspacePath]);

  useEffect(() => {
    if (!expandedPath) {
      return;
    }

    if (!currentChanges.some((change) => change.path === expandedPath)) {
      setExpandedPath(null);
    }
  }, [currentChanges, expandedPath]);

  const loadDiffForChange = useCallback(
    (change: GitPaneFileChange, sourceId: GitChangeSourceId) => {
      if (sourceId === "last-turn" || change.diff) {
        return;
      }

      const cacheKey = getDiffCacheKey(sourceId, change.path);
      if (pendingDiffKeysRef.current.has(cacheKey) || diffStateByKey[cacheKey]?.diff) {
        return;
      }

      pendingDiffKeysRef.current.add(cacheKey);
      setDiffStateByKey((current) => ({
        ...current,
        [cacheKey]: {
          loading: true,
          diff: current[cacheKey]?.diff ?? null,
        },
      }));

      const generation = diffGenerationRef.current;
      void gitService
        .getDiff({
          workspacePath,
          path: change.path,
          sourceId,
        })
        .then((diff) => {
          if (diffGenerationRef.current !== generation) {
            return;
          }

          // 大文件 diff 卡顿问题需要先确认“卡在拉取还是卡在渲染”。
          // 这里记录每次展开拿到的 diff 规模，便于从日志快速定位是否命中 fallback 条件。
          // 文件变更查找会批量预加载 diff；这类逐文件规模日志只适合开发排查。
          // 走 debug 可避免生产桌面日志被搜索行为刷大，同时保留定位大 diff 卡顿的线索。
          logger.debug("[GitPane] diff 已加载", {
            workspacePath,
            sourceId,
            path: change.path,
            availability: diff.availability,
            beforeChars: diff.beforeContent?.length ?? 0,
            afterChars: diff.afterContent?.length ?? 0,
          });

          setDiffStateByKey((current) => ({
            ...current,
            [cacheKey]: {
              loading: false,
              diff,
            },
          }));
        })
        .catch((error: unknown) => {
          if (diffGenerationRef.current !== generation) {
            return;
          }

          const message = getErrorMessage(error);
          logger.warn("[GitPane] 读取文件 diff 失败", {
            workspacePath,
            sourceId,
            path: change.path,
            error: message,
          });
          setDiffStateByKey((current) => ({
            ...current,
            [cacheKey]: {
              loading: false,
              diff: {
                path: change.path,
                availability: "unavailable",
                patch: null,
                beforeContent: null,
                afterContent: null,
                summary: message,
              },
            },
          }));
        })
        .finally(() => {
          pendingDiffKeysRef.current.delete(cacheKey);
        });
    },
    [diffStateByKey, gitService, workspacePath],
  );

  useEffect(() => {
    if (!expandedPath) {
      return;
    }

    const expandedChange = currentChanges.find((change) => change.path === expandedPath);
    if (!expandedChange) {
      return;
    }

    loadDiffForChange(expandedChange, currentDataset.id);
  }, [currentChanges, currentDataset.id, expandedPath, loadDiffForChange]);

  const [snapshotAutoExpandTick, setSnapshotAutoExpandTick] = useState(() =>
    typeof window !== "undefined" &&
    (window as Window & { __NIBI_ACTIVE_SNAPSHOT_SCENE__?: string | null })
      .__NIBI_ACTIVE_SNAPSHOT_SCENE__ === "inspector-git-graph"
      ? 1
      : 0,
  );
  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }
    const onSnapshotScene = (event: Event) => {
      const detail = (event as CustomEvent<{ scene?: string }>).detail;
      if (detail?.scene === "inspector-git-graph") {
        setSnapshotAutoExpandTick((tick) => tick + 1);
      }
    };
    window.addEventListener("nibi:snapshot-scene", onSnapshotScene);
    return () => window.removeEventListener("nibi:snapshot-scene", onSnapshotScene);
  }, []);
  useEffect(() => {
    if (snapshotAutoExpandTick === 0 || currentChanges.length === 0 || expandedPath !== null) {
      return;
    }
    const preferred =
      currentChanges.find((change) =>
        change.workspaceRelativePath.replace(/\\/g, "/").endsWith("src/main.rs"),
      ) ?? currentChanges[0];
    if (!preferred) {
      return;
    }
    setExpandedPath(preferred.path);
    loadDiffForChange(preferred, currentDataset.id);
  }, [currentChanges, currentDataset.id, expandedPath, loadDiffForChange, snapshotAutoExpandTick]);

  const fileChangeFindTargets = useMemo(
    () =>
      currentChanges.map((change) => {
        const diffState =
          change.diff ??
          diffStateByKey[getDiffCacheKey(currentDataset.id, change.path)]?.diff ??
          null;
        return {
          path: change.path,
          content: getGitPaneDiffFindContent(diffState),
        };
      }),
    [currentChanges, currentDataset.id, diffStateByKey],
  );
  const fileChangeFindState = useMemo(
    () =>
      getFileChangeFindState(fileChangeFindTargets, fileChangeFindQuery, fileChangeFindActiveIndex),
    [fileChangeFindActiveIndex, fileChangeFindQuery, fileChangeFindTargets],
  );
  const activeFileChangeFindMatch = fileChangeFindState.activeMatch;
  const changeRowVirtualizer = useVirtualizer({
    count: currentChanges.length,
    getItemKey: (index) => {
      const change = currentChanges[index];
      return change ? `${currentDataset.id}:${change.path}` : `${currentDataset.id}:${index}`;
    },
    getScrollElement: () => changeListScrollRef.current,
    estimateSize: () => GIT_PANE_CHANGE_ROW_ESTIMATE_PX,
    overscan: GIT_PANE_CHANGE_ROW_OVERSCAN,
  });
  const virtualChangeRows = changeRowVirtualizer.getVirtualItems();

  useEffect(() => {
    onFileChangeFindMatchCountChange(fileChangeFindState.total);
  }, [fileChangeFindState.total, onFileChangeFindMatchCountChange]);

  useEffect(() => {
    // Review 面板打开时会把数百个未跟踪文件同步挂载，CDP trace 里 click
    // 事件因此出现 600ms+ long task。这里只挂载可视行；展开 diff 后高度变化时重测，
    // 避免后续虚拟行继续沿用折叠态高度。
    changeRowVirtualizer.measure();
  }, [changeRowVirtualizer, currentDataset.id, expandedPath]);

  useEffect(() => {
    if (!normalizedFileChangeFindQuery) {
      return;
    }

    // 文件变更查找需要命中折叠文件里的内容。
    // diff 默认是展开时懒加载的，所以查找时先把当前来源的 diff 补齐，再用同一套 patch 数据计算全局命中。
    for (const change of currentChanges) {
      loadDiffForChange(change, currentDataset.id);
    }
  }, [currentChanges, currentDataset.id, loadDiffForChange, normalizedFileChangeFindQuery]);

  useEffect(() => {
    if (!activeFileChangeFindMatch) {
      return;
    }

    const activeChange = currentChanges.find(
      (change) => change.path === activeFileChangeFindMatch.path,
    );
    if (!activeChange) {
      return;
    }

    if (expandedPath !== activeFileChangeFindMatch.path) {
      // 当前命中可能位于折叠文件内。
      // 先展开目标文件，再由文本高亮 hook 在真实 DOM 渲染后滚动到命中行。
      setExpandedPath(activeFileChangeFindMatch.path);
    }
    loadDiffForChange(activeChange, currentDataset.id);
  }, [
    activeFileChangeFindMatch,
    currentChanges,
    currentDataset.id,
    expandedPath,
    fileChangeFindNavigationRequestId,
    loadDiffForChange,
  ]);

  useEffect(() => {
    if (!activeFileChangeFindMatch) {
      return;
    }

    const activeMatchIndex = currentChanges.findIndex(
      (change) => change.path === activeFileChangeFindMatch.path,
    );
    if (activeMatchIndex < 0) {
      return;
    }

    changeRowVirtualizer.scrollToIndex(activeMatchIndex, { align: "center" });
  }, [
    activeFileChangeFindMatch,
    changeRowVirtualizer,
    currentChanges,
    fileChangeFindNavigationRequestId,
  ]);

  const handleSelectSource = (nextSourceId: string) => {
    logger.info(`[GitPane] 切换来源 workspace=${workspacePath} source=${nextSourceId}`);
    onSelectSource(nextSourceId as GitChangeSourceId);
    setExpandedPath(null);
  };

  const handleExpandChange = (change: GitPaneFileChange, nextOpen: boolean) => {
    logger.info(
      `[GitPane] 切换文件展开 workspace=${workspacePath} source=${currentSourceOption.id} path=${change.path} expanded=${nextOpen}`,
    );
    setExpandedPath(nextOpen ? change.path : null);
    if (nextOpen) {
      loadDiffForChange(change, currentDataset.id);
    }
  };

  const resolveChangePath = useCallback(
    (change: GitPaneFileChange) =>
      isAbsoluteFilePath(change.path) ? change.path : joinFilePath(workspacePath, change.path),
    [workspacePath],
  );

  const handleCopyAbsolutePath = useCallback(
    (change: GitPaneFileChange) => {
      void fileActions.copyAbsolutePath({ path: resolveChangePath(change) });
    },
    [fileActions, resolveChangePath],
  );
  const handleCopyRelativePath = useCallback(
    (change: GitPaneFileChange) => {
      void fileActions.copyRelativePath({
        path: resolveChangePath(change),
        relativePath: getWorkspaceFileRelativePath(workspacePath, resolveChangePath(change)),
      });
    },
    [fileActions, resolveChangePath, workspacePath],
  );

  const handleRevealChangeInFileManager = useCallback(
    (change: GitPaneFileChange) => {
      void fileActions.revealInFileManager({
        path: resolveChangePath(change),
        deleted: change.kind === "deleted",
        kind: "file",
      });
    },
    [fileActions, resolveChangePath],
  );

  const handleRevealChangeInFileTree = useCallback(
    (change: GitPaneFileChange) => {
      onRevealFileInTree?.(resolveChangePath(change));
    },
    [onRevealFileInTree, resolveChangePath],
  );

  const contextMenuLabels = useMemo(
    () => ({
      copyAbsolutePath: intl.formatMessage({ id: "fileActions.copyAbsolutePath" }),
      copyRelativePath: intl.formatMessage({ id: "fileActions.copyRelativePath" }),
      revealInFileManager: intl.formatMessage({ id: "git.changeContext.revealInFileManager" }),
      revealInFileTree: intl.formatMessage({ id: "git.changeContext.revealInFileTree" }),
    }),
    [intl],
  );

  return (
    <section
      data-testid={TID_GIT_PANE}
      data-review-source={currentSourceOption.id === "last-turn" ? "agent-turn" : "repository"}
      className="flex h-full min-h-0 flex-col bg-background"
    >
      <div className="flex items-center justify-between gap-3 border-b border-border/60 bg-surface/45 px-3 py-2.5">
        <Select value={currentSourceOption.id} onValueChange={handleSelectSource}>
          <SelectTrigger className="max-w-full" size="lg">
            <SelectValue />
          </SelectTrigger>
          <SelectContent align="start">
            {gitState.sourceOptions.map((option) => (
              <SelectItem key={option.id} value={option.id} disabled={option.disabled}>
                {intl.formatMessage({ id: getSourceMessageId(option.id) })}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="ghost"
            size="lg"
            disabled={gitState.loading}
            onClick={onRefresh}
          >
            <RefreshCw className={cn("size-3.5", gitState.loading && "animate-spin")} />
            {intl.formatMessage({ id: "git.action.refresh" })}
          </Button>
        </div>
      </div>

      <div className="min-h-0 flex-1">
        {currentChanges.length > 0 ? (
          <div ref={changeListScrollRef} className="h-full min-h-0 w-full overflow-auto">
            <div
              className="relative w-full min-w-0"
              style={{ height: `${changeRowVirtualizer.getTotalSize()}px` }}
            >
              {virtualChangeRows.map((virtualRow) => {
                const change = currentChanges[virtualRow.index];
                if (!change) {
                  return null;
                }

                const isExpanded = expandedPath === change.path;
                const diffCacheKey = getDiffCacheKey(currentDataset.id, change.path);
                const cachedDiffState = diffStateByKey[diffCacheKey];
                const diffState = change.diff ?? cachedDiffState?.diff ?? null;
                const isDiffLoading =
                  isExpanded && !change.diff && (!cachedDiffState || cachedDiffState.loading);

                return (
                  <div
                    key={virtualRow.key}
                    ref={changeRowVirtualizer.measureElement}
                    className="absolute left-0 w-full min-w-0"
                    data-git-pane-change-virtual-row
                    data-index={virtualRow.index}
                    // transform 定位会让行内 sticky 文件名失效，展开大 diff 后标题不再置顶。
                    // 改用 top 偏移保留虚拟滚动布局，同时让 sticky 继续以滚动容器为参照。
                    style={{ top: `${virtualRow.start}px` }}
                  >
                    <GitPaneChangeCard
                      change={change}
                      contextMenuLabels={contextMenuLabels}
                      diffState={diffState}
                      isDiffLoading={isDiffLoading}
                      isExpanded={isExpanded}
                      canRevealInFileManager={fileActions.canRevealInFileManager({
                        path: resolveChangePath(change),
                        deleted: change.kind === "deleted",
                      })}
                      codePreviewSettings={codePreviewSettings}
                      resolvedTheme={resolvedTheme}
                      onCopyAbsolutePath={handleCopyAbsolutePath}
                      onCopyRelativePath={handleCopyRelativePath}
                      onOpenChange={handleExpandChange}
                      onRevealInFileManager={handleRevealChangeInFileManager}
                      onRevealInFileTree={
                        onRevealFileInTree ? handleRevealChangeInFileTree : undefined
                      }
                    />
                  </div>
                );
              })}
            </div>
          </div>
        ) : (
          <div className="flex h-full flex-col items-center justify-center px-6 text-center">
            <div className="flex size-12 items-center justify-center rounded-2xl border border-border/65 bg-card shadow-[var(--nibi-shadow-card)]">
              <FileTextIcon className="size-6 text-foreground-subtlest" />
            </div>
            <p className="mt-3 text-ui-base font-medium text-foreground">{emptyStateCopy.title}</p>
            <p className="mt-1 text-ui-base text-foreground-subtle">{emptyStateCopy.description}</p>
          </div>
        )}
      </div>
    </section>
  );
}

type GitSessionReviewProps = Parameters<typeof GitPane>[0] & {
  sessionId: string | null;
  conversationScope: PaneWorkspaceScope;
};

/**
 * Side pane 的 Git 审阅宿主：Last turn 直接读 V4 conversation 投影的
 * `latestFileChanges`，不依赖已停用的旧 per-turn store。
 */
export function GitSessionReviewPane(props: GitSessionReviewProps) {
  if (!props.sessionId) return <GitPane {...props} />;
  return (
    <V4PaneConversationProvider scope={props.conversationScope} sessionId={props.sessionId}>
      <SessionReviewContent
        key={JSON.stringify([props.conversationScope, props.sessionId])}
        {...props}
        sessionId={props.sessionId}
      />
    </V4PaneConversationProvider>
  );
}

function SessionReviewContent({
  sessionId,
  conversationScope: _scope,
  ...props
}: GitSessionReviewProps & { sessionId: string }) {
  const { layer, fileChanges } = useV4Conversation();
  const [lease, setLease] = useState<SessionLease | null>(null);
  const [refreshVersion, setRefreshVersion] = useState(0);
  useEffect(() => {
    const next = layer.acquire(sessionId);
    setLease(next);
    return () => next.release();
  }, [layer, sessionId]);
  const state = useConversationProjection(lease);
  const snapshot = state.snapshot;
  const header = snapshot?.latestFileChanges;
  const snapshotRef = useRef(snapshot);
  snapshotRef.current = snapshot;
  const selected = props.selectedSourceId === "last-turn";
  const rowId = header?.rowId;
  const entityId = header?.entityId;
  const key = JSON.stringify([
    sessionId,
    snapshot?.logEpoch,
    rowId,
    entityId,
    header?.state,
    header?.fileChanges,
    refreshVersion,
  ]);
  const [loaded, setLoaded] = useState<{
    key: string;
    source?: GitTurnReviewSource;
    error?: string;
    staleRevision?: number;
  } | null>(null);
  // 摘要不变时 revision 仍可能推进；只有失败查询跟随新版本重试，成功 patch 继续复用。
  const retryRevision =
    loaded?.key === key && loaded.staleRevision !== undefined ? snapshot?.revision : undefined;
  useEffect(() => {
    const current = snapshotRef.current;
    if (!selected || !current || rowId === undefined || !entityId || state.status !== "live")
      return;
    if (
      loaded?.key === key &&
      (loaded.staleRevision === undefined || loaded.staleRevision === current.revision)
    )
      return;
    let disposed = false;
    void fileChanges({
      sessionId,
      target: { rowId, entityId },
      baseRevision: current.revision,
      baseLogEpoch: current.logEpoch,
    }).then(
      (result) => {
        if (disposed) return;
        setLoaded({
          key,
          source: {
            type: "agent-turn-review",
            title: "",
            sessionId,
            messageId: entityId,
            items: result.items.map((item) => ({
              path: item.path,
              patch: formatConversationFilePatch(item.path, item.patches),
              additions: item.additions,
              deletions: item.deletions,
            })),
          },
        });
      },
      (error: unknown) => {
        if (disposed) return;
        const stale = shouldResyncForStaleAuthority(error);
        logger.warn("[GitPane] 读取轮次变更失败", { sessionId, rowId, error });
        setLoaded({
          key,
          error: getErrorMessage(error),
          ...(stale ? { staleRevision: current.revision } : {}),
        });
        if (stale) lease?.store.recoverFromStaleAuthority();
      },
    );
    return () => {
      disposed = true;
    };
  }, [
    entityId,
    fileChanges,
    key,
    lease,
    loaded,
    retryRevision,
    rowId,
    selected,
    sessionId,
    state.status,
  ]);
  const settled = loaded?.key === key;
  const source = settled ? loaded.source : undefined;
  return (
    <GitPane
      {...props}
      reviewSource={source}
      gitState={
        selected
          ? {
              ...props.gitState,
              loading:
                state.status !== "error" &&
                (state.status !== "live" || Boolean(header && !settled)),
              error: state.lastError
                ? getErrorMessage(state.lastError)
                : settled
                  ? (loaded.error ?? null)
                  : null,
            }
          : props.gitState
      }
      onRefresh={() => {
        setRefreshVersion((value) => value + 1);
        props.onRefresh();
      }}
    />
  );
}
