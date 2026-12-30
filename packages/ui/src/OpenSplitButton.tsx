import type { EditorInfo } from "@nibi/shared";
import {
  ChevronDownIcon,
  CopyIcon,
  ExternalLinkIcon,
  FolderOpenIcon,
  PanelRightIcon,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
} from "react";
import { Button } from "@/components/ui/button.js";
import { toast } from "@/components/ui/toast.js";
import type { MessageFileLinkTarget } from "@/components/ai-elements/message.js";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu.js";
import {
  ContextMenu,
  ContextMenuTrigger,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubTrigger,
  ContextMenuSubContent,
} from "@/components/ui/context-menu.js";
import { FileSaveAsMenuItem } from "@/file-menu/index.js";
import { usePlatform } from "@/hooks/usePlatform.js";
import { useFileContextActions } from "@/hooks/useFileContextActions.js";
import { useWorkspaceOpenInEditorTarget } from "@/hooks/useWorkspaceOpenInEditorTarget.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { persistLastSelectedEditorId } from "@/lib/editorPreference.js";
import type { CodeViewerSource } from "@/lib/codeViewer.js";
import { getWorkspaceFileRelativePath } from "@/workspace-file-tree/model.js";
import { getFileManagerLabel } from "@/workspace-file-tree/helpers.js";
import { resolveWorkspaceEditorSelection } from "@/lib/workspaceEditorSelection.js";
import { logger } from "@/logger.js";

// 导出类型供共用时间线以 import type 引用（构建期擦除，不把 open-with 子树带进公开页 bundle）。
export type OpenSplitButtonTarget =
  | {
      type: "website";
      url: string;
      localPath?: string;
      workspacePath?: string;
    }
  | {
      type: "file";
      path: string;
      title: string;
      label: string;
      previewSource?: CodeViewerSource;
    };

export interface OpenSplitButtonCardAction {
  /** 与主按钮完全相同的预览动作；整卡点击不应另建导航。 */
  preview: () => void;
  /** 与主按钮 disabled 状态同源，整卡命中层不能比按钮更“可点”。 */
  canPreview: boolean;
}

interface OpenSplitButtonProps {
  target: OpenSplitButtonTarget;
  onOpenBrowserUrl?: (url: string) => void;
  onOpenFileLink?: (target: MessageFileLinkTarget) => void;
  onOpenCodeViewer?: (source: CodeViewerSource) => void;
  hideOpenWithMenu?: boolean;
  /** 预览头部的主按钮语义：优先本机默认应用，其次已安装编辑器。 */
  openDefaultOnPrimary?: boolean;
  /** 预览专属的显示选项，追加在统一文件动作之后，不复制文件操作。 */
  viewMenuItems?: ReactNode;
  stopPropagation?: boolean;
  /** 整张卡片复用按钮的操作与状态，右键和下拉不会维护两套动作。 */
  renderCard?: (button: ReactNode, action: OpenSplitButtonCardAction) => ReactElement;
}

export function OpenSplitButton({
  target,
  onOpenBrowserUrl,
  onOpenFileLink,
  onOpenCodeViewer,
  hideOpenWithMenu = false,
  openDefaultOnPrimary = false,
  viewMenuItems,
  stopPropagation = false,
  renderCard,
}: OpenSplitButtonProps) {
  const { intl } = useNibiIntl();
  const platform = usePlatform();

  const previewSource = target.type === "file" ? target.previewSource : undefined;
  const matchedOpenContext = useWorkspaceOpenInEditorTarget({
    workspacePath: previewSource?.workspacePath,
    workspaceIdentity: previewSource?.workspaceIdentity,
    workspaceRemoteSessionId: previewSource?.workspaceRemoteSessionId,
  });
  const openInEditorRemoteTarget = matchedOpenContext.remoteTarget;
  const isRemoteSource = Boolean(
    previewSource?.workspaceIdentity ||
    previewSource?.workspaceRemoteSessionId ||
    matchedOpenContext.isRemoteWorkspace,
  );
  const fileActions = useFileContextActions({
    canOpenLocalFileManager: Boolean(platform.canOpenLocalFiles),
    isRemoteWorkspace: isRemoteSource,
    remoteTarget: openInEditorRemoteTarget,
    workspaceIdentity: previewSource?.workspaceIdentity,
  });
  const filePath = target.type === "file" ? target.path : target.localPath;
  const workspacePath =
    target.type === "file" ? previewSource?.workspacePath : target.workspacePath;
  const canOpenNative = Boolean(
    platform.canOpenLocalFiles && !isRemoteSource && platform.openExternalFile,
  );
  // 只有落在本机（或 WSL）的文件产物能定位到所在目录：文件卡用自身路径，
  // file:// HTML 用 localPath；纯网址没有文件可找。
  const revealPath = target.type === "file" ? target.path : target.localPath;
  const canReveal = Boolean(revealPath && fileActions.canRevealInFileManager({ path: revealPath }));
  const fileManagerLabel = getFileManagerLabel(intl);
  const handleReveal = () => {
    // macOS / Windows 定位并选中文件；无系统定位能力时 hook 内部回退为打开所在目录。
    if (revealPath) void fileActions.revealInFileManager({ path: revealPath, kind: "file" });
  };
  const editorRequest = useRef(0);
  const primaryEditorLoadStarted = useRef(false);
  const [editors, setEditors] = useState<EditorInfo[]>([]);
  const [editorsLoaded, setEditorsLoaded] = useState(false);
  const [loadingEditors, setLoadingEditors] = useState(false);
  const sortedEditors = useMemo(
    () =>
      isRemoteSource && !openInEditorRemoteTarget
        ? []
        : resolveWorkspaceEditorSelection({
            installedEditors: editors,
            selectedEditorId: null,
            remoteTarget: openInEditorRemoteTarget,
          }).availableEditors,
    [editors, isRemoteSource, openInEditorRemoteTarget],
  );
  const canPreview = openDefaultOnPrimary
    ? Boolean(canOpenNative || sortedEditors.length)
    : target.type === "website"
      ? Boolean(onOpenBrowserUrl)
      : Boolean(onOpenFileLink || onOpenCodeViewer);
  useEffect(() => {
    primaryEditorLoadStarted.current = false;
    setEditors([]);
    setEditorsLoaded(false);
    setLoadingEditors(false);
    // 卡片虚拟行重用时旧目标的异步应用结果不能覆盖新目标。
    editorRequest.current += 1;
    return () => {
      editorRequest.current += 1;
    };
  }, [
    filePath,
    workspacePath,
    previewSource?.workspaceIdentity,
    previewSource?.workspaceRemoteSessionId,
  ]);

  const stopEventPropagation = (event: { stopPropagation: () => void }) => {
    if (stopPropagation) {
      event.stopPropagation();
    }
  };

  const loadEditors = useCallback(async () => {
    if (editorsLoaded || loadingEditors || target.type !== "file") {
      return;
    }

    const request = ++editorRequest.current;
    setLoadingEditors(true);
    try {
      const result = await platform.getInstalledEditors(target.path);
      if (request !== editorRequest.current) return;
      setEditors(result);
      setEditorsLoaded(true);
    } catch (error) {
      if (request !== editorRequest.current) return;
      logger.warn("[OpenSplitButton] 获取第三方打开方式失败", {
        path: target.path,
        error: error instanceof Error ? error.message : String(error),
      });
    } finally {
      if (request === editorRequest.current) setLoadingEditors(false);
    }
  }, [editorsLoaded, loadingEditors, platform, target, isRemoteSource, openInEditorRemoteTarget]);

  useEffect(() => {
    // 远端主按钮也需要提前获取可用编辑器；不能等用户先打开下拉才解除禁用。
    // 每个来源只自动请求一次，失败后仍可由用户打开菜单重试，避免渲染循环重试。
    if (
      openDefaultOnPrimary &&
      isRemoteSource &&
      openInEditorRemoteTarget &&
      !primaryEditorLoadStarted.current &&
      !editorsLoaded &&
      !loadingEditors
    ) {
      primaryEditorLoadStarted.current = true;
      void loadEditors();
    }
  }, [
    openDefaultOnPrimary,
    isRemoteSource,
    openInEditorRemoteTarget,
    loadEditors,
    editorsLoaded,
    loadingEditors,
  ]);

  const handlePreview = () => {
    if (openDefaultOnPrimary) {
      if (canOpenNative) handleOpenDefault();
      else if (sortedEditors[0]) handleOpenInEditor(sortedEditors[0]);
      return;
    }
    if (target.type === "website") {
      onOpenBrowserUrl?.(target.url);
      return;
    }

    if (onOpenCodeViewer) {
      onOpenCodeViewer(
        target.previewSource ?? {
          type: "file",
          title: target.title,
          path: target.path,
        },
      );
      return;
    }

    onOpenFileLink?.({
      path: target.path,
      label: target.label,
      pathKind: "file",
      workspacePath: target.previewSource?.workspacePath,
      workspaceIdentity: target.previewSource?.workspaceIdentity,
      workspaceRemoteSessionId: target.previewSource?.workspaceRemoteSessionId,
    });
  };

  const handleOpenInEditor = (editor: EditorInfo) => {
    if (target.type !== "file") {
      return;
    }

    persistLastSelectedEditorId(editor.id);
    // 返回失败和 IPC 拒绝都必须有可见反馈，不能只写日志后静默结束。
    void platform
      .openInEditor(editor.id, target.path, {
        pathKind: "file",
        remoteTarget: openInEditorRemoteTarget,
        workspaceIdentity: target.previewSource?.workspaceIdentity,
      })
      .then((result) => {
        if (!result.success) throw new Error(result.error ?? "unknown-error");
      })
      .catch((error: unknown) => {
        logger.warn("[OpenSplitButton] 第三方 App 打开文件失败", {
          editorId: editor.id,
          path: target.path,
          error: error instanceof Error ? error.message : String(error),
        });
        toast(intl.formatMessage({ id: "chat.previewCards.openFileFailed" }));
      });
  };

  const handleOpenExternal = () => {
    if (target.type !== "website" || !target.localPath || !platform.openExternalFile) {
      platform.openExternal(target.type === "website" ? target.url : target.path);
      return;
    }

    const localPath = target.localPath;
    const reportFailure = (error: unknown) => {
      logger.warn("[OpenSplitButton] 浏览器打开本地文件失败", {
        path: localPath,
        error: error instanceof Error ? error.message : String(error),
      });
      toast(intl.formatMessage({ id: "chat.previewCards.openExternalFailed" }));
    };
    void platform
      .openExternalFile(localPath)
      .then((result) => {
        if (!result.success) reportFailure(result.error ?? "unknown-error");
      })
      .catch(reportFailure);
  };

  const handleOpenDefault = () => {
    if (!filePath || !canOpenNative || !platform.openExternalFile) return;
    void platform
      .openExternalFile(filePath)
      .then((result) => {
        if (!result.success) throw new Error(result.error);
      })
      .catch((error: unknown) => {
        logger.warn("[OpenSplitButton] 默认应用打开文件失败", {
          path: filePath,
          error: String(error),
        });
        toast(intl.formatMessage({ id: "chat.previewCards.openFileFailed" }));
      });
  };

  // 新增动作只出现在右键菜单，下拉仍使用原有的应用列表布局。
  const renderContextActions = () => {
    const Item = ContextMenuItem;
    const Separator = ContextMenuSeparator;
    const Sub = ContextMenuSub;
    const SubTrigger = ContextMenuSubTrigger;
    const SubContent = ContextMenuSubContent;
    return (
      <>
        <Item disabled={!canPreview} onSelect={handlePreview}>
          <PanelRightIcon className="size-4" />
          {intl.formatMessage({
            id: "chat.previewCards.previewInSidePane",
          })}
        </Item>
        {target.type === "website" ? (
          <Item onSelect={handleOpenExternal}>
            <ExternalLinkIcon className="size-4" />
            {intl.formatMessage({ id: "common.open" })}
          </Item>
        ) : (
          <>
            {canOpenNative && platform.openExternalFile && (
              <Item onSelect={handleOpenDefault}>
                <ExternalLinkIcon className="size-4" />
                {intl.formatMessage({ id: "chat.previewCards.openDefaultApp" })}
              </Item>
            )}
            {platform.canOpenLocalFiles && (!isRemoteSource || openInEditorRemoteTarget) && (
              <Sub>
                <SubTrigger>{intl.formatMessage({ id: "chat.previewCards.openWith" })}</SubTrigger>
                <SubContent>
                  {sortedEditors.length ? (
                    sortedEditors.map((editor) => (
                      <Item key={editor.id} onSelect={() => handleOpenInEditor(editor)}>
                        <img src={editor.iconDataUrl} alt="" className="size-4 shrink-0" />
                        <span>{editor.name}</span>
                      </Item>
                    ))
                  ) : (
                    <Item disabled>
                      {intl.formatMessage({
                        id: loadingEditors ? "common.loading" : "chat.previewCards.noOpenApps",
                      })}
                    </Item>
                  )}
                </SubContent>
              </Sub>
            )}
          </>
        )}
        {target.type === "file" && (
          <FileSaveAsMenuItem
            variant="context"
            path={target.path}
            workspacePath={workspacePath}
            workspaceIdentity={previewSource?.workspaceIdentity}
            workspaceRemoteSessionId={previewSource?.workspaceRemoteSessionId}
          />
        )}
        <Separator />
        {canReveal && (
          <Item onSelect={handleReveal}>
            <FolderOpenIcon className="size-4" />
            {fileManagerLabel}
          </Item>
        )}
        {target.type === "website" && (
          <Item onSelect={() => void fileActions.copyAbsolutePath({ path: target.url })}>
            <CopyIcon className="size-4" />
            {intl.formatMessage({ id: "chat.previewCards.copyLink" })}
          </Item>
        )}
        {filePath && (
          <>
            {workspacePath && (
              <Item
                onSelect={() =>
                  void fileActions.copyRelativePath({
                    path: filePath,
                    relativePath: getWorkspaceFileRelativePath(workspacePath, filePath),
                  })
                }
              >
                <CopyIcon className="size-4" />
                {intl.formatMessage({ id: "fileActions.copyRelativePath" })}
              </Item>
            )}
            <Item onSelect={() => void fileActions.copyAbsolutePath({ path: filePath })}>
              <CopyIcon className="size-4" />
              {intl.formatMessage({ id: "fileActions.copyAbsolutePath" })}
            </Item>
          </>
        )}
      </>
    );
  };

  const button = (
    <DropdownMenu onOpenChange={(open) => open && void loadEditors()}>
      <div
        role="group"
        className="flex h-7 shrink-0 items-center overflow-hidden rounded-lg border border-border bg-input transition-colors hover:border-border-hover"
        onClick={stopEventPropagation}
        onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === " ") {
            stopEventPropagation(event);
          }
        }}
        onPointerDown={stopEventPropagation}
      >
        <Button
          type="button"
          variant="ghost"
          size="default"
          className={`h-7 rounded-none border-0 gap-1 ${hideOpenWithMenu ? "px-2" : "pr-1.5"}`}
          disabled={!canPreview}
          onClick={(event) => {
            stopEventPropagation(event);
            handlePreview();
          }}
        >
          {intl.formatMessage({ id: "common.open" })}
        </Button>
        {!hideOpenWithMenu && (
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-md"
              className="!w-5 rounded-none border-0 text-foreground-subtlest"
              aria-label={intl.formatMessage({ id: "appHeader.selectOpenApp" })}
              title={intl.formatMessage({ id: "appHeader.selectOpenApp" })}
              onClick={stopEventPropagation}
            >
              <ChevronDownIcon className="size-3.5" />
            </Button>
          </DropdownMenuTrigger>
        )}
      </div>
      {!hideOpenWithMenu && (
        <DropdownMenuContent
          align="end"
          side="top"
          className="w-64 max-w-[calc(100vw-1rem)]"
          onClick={stopEventPropagation}
        >
          <OpenSplitButtonDropdownActions
            target={target}
            sortedEditors={sortedEditors}
            loadingEditors={loadingEditors}
            handleOpenExternal={handleOpenExternal}
            handleOpenInEditor={handleOpenInEditor}
            reveal={canReveal ? { label: fileManagerLabel, onSelect: handleReveal } : undefined}
          />
          {viewMenuItems ? (
            <>
              <DropdownMenuSeparator />
              {viewMenuItems}
            </>
          ) : null}
        </DropdownMenuContent>
      )}
    </DropdownMenu>
  );
  if (!renderCard) return button;
  return (
    <ContextMenu
      onOpenChange={(open) =>
        open &&
        platform.canOpenLocalFiles &&
        (!isRemoteSource || openInEditorRemoteTarget) &&
        void loadEditors()
      }
    >
      <ContextMenuTrigger asChild>
        {renderCard(button, { preview: handlePreview, canPreview })}
      </ContextMenuTrigger>
      <ContextMenuContent>{renderContextActions()}</ContextMenuContent>
    </ContextMenu>
  );
}

// 右键菜单新增后，下拉菜单仍保留原有的平铺应用列表与路径操作顺序。
function OpenSplitButtonDropdownActions({
  target,
  sortedEditors,
  loadingEditors,
  handleOpenExternal,
  handleOpenInEditor,
  reveal,
}: {
  target:
    | { type: "website" }
    | {
        type: "file";
        path: string;
        label: string;
        previewSource?: {
          workspacePath?: string;
          workspaceIdentity?: string;
          workspaceRemoteSessionId?: string;
        };
      };
  sortedEditors: readonly EditorInfo[];
  loadingEditors: boolean;
  handleOpenExternal: () => void;
  handleOpenInEditor: (editor: EditorInfo) => void;
  reveal?: { label: string; onSelect: () => void };
}) {
  const { intl } = useNibiIntl();
  const fileActions = useFileContextActions();
  const selectedEditor = sortedEditors[0];
  const revealItem = reveal ? (
    <DropdownMenuItem onSelect={reveal.onSelect}>
      <FolderOpenIcon className="size-4" />
      {reveal.label}
    </DropdownMenuItem>
  ) : null;
  return (
    <>
      {target.type === "website" ? (
        <>
          <DropdownMenuItem onSelect={handleOpenExternal}>
            <ExternalLinkIcon className="size-4" />
            <span>
              {intl.formatMessage({
                id: "chat.previewCards.openExternal",
              })}
            </span>
          </DropdownMenuItem>
          {revealItem}
        </>
      ) : (
        <>
          {selectedEditor ? (
            sortedEditors.map((editor) => (
              <DropdownMenuItem key={editor.id} onSelect={() => handleOpenInEditor(editor)}>
                <img src={editor.iconDataUrl} alt={editor.name} className="size-4 shrink-0" />
                <span>{editor.name}</span>
              </DropdownMenuItem>
            ))
          ) : (
            <DropdownMenuItem disabled>
              {intl.formatMessage({
                id: loadingEditors ? "common.loading" : "chat.previewCards.noOpenApps",
              })}
            </DropdownMenuItem>
          )}
          <DropdownMenuSeparator />
          {revealItem}
          <FileSaveAsMenuItem
            path={target.path}
            workspacePath={target.previewSource?.workspacePath}
            workspaceIdentity={target.previewSource?.workspaceIdentity}
            workspaceRemoteSessionId={target.previewSource?.workspaceRemoteSessionId}
          />
          <DropdownMenuItem
            onSelect={() => void fileActions.copyAbsolutePath({ path: target.path })}
          >
            <CopyIcon className="size-4" />
            {intl.formatMessage({ id: "fileActions.copyAbsolutePath" })}
          </DropdownMenuItem>
          <DropdownMenuItem
            onSelect={() =>
              void fileActions.copyRelativePath({
                path: target.path,
                relativePath: target.previewSource?.workspacePath
                  ? getWorkspaceFileRelativePath(target.previewSource.workspacePath, target.path)
                  : target.label,
              })
            }
          >
            <CopyIcon className="size-4" />
            {intl.formatMessage({ id: "fileActions.copyRelativePath" })}
          </DropdownMenuItem>
        </>
      )}
    </>
  );
}
