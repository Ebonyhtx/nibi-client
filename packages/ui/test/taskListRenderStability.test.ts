import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { NibiTaskMeta } from "@nibi/shared";

const {
  memoTaskItemCalls,
  taskListItemContextMenuContentCalls,
  taskRenameDialogCalls,
  stableIntl,
  stableStartDraft,
  stableOpenSettingsTab,
} = vi.hoisted(() => ({
  memoTaskItemCalls: [] as Array<Record<string, unknown>>,
  taskListItemContextMenuContentCalls: [] as Array<Record<string, unknown>>,
  taskRenameDialogCalls: [] as Array<Record<string, unknown>>,
  stableIntl: {
    formatMessage: ({ id }: { id: string }) => id,
  },
  stableOpenSettingsTab: vi.fn(),
  stableStartDraft: vi.fn(),
}));

vi.mock("lucide-react", () => ({
  Settings2: (props: Record<string, unknown>) =>
    createElement("svg", { "data-icon": "settings", ...props }),
}));

vi.mock("@/components/ui/button.js", () => ({
  Button: ({ children, ...props }: { children?: ReactNode }) =>
    createElement("button", props, children),
}));

vi.mock("@/components/ui/context-menu.js", () => ({
  ContextMenu: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ContextMenuTrigger: ({ children }: { children?: ReactNode }) => children,
}));

vi.mock("@/components/ui/toast.js", () => ({
  toast: () => {},
}));

vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({ intl: stableIntl }),
}));

vi.mock("@/store/nibiSessionStore.js", () => ({
  useNibiSessionStore: (selector: (state: { startDraft: () => void }) => unknown) =>
    selector({ startDraft: stableStartDraft }),
}));

vi.mock("@/store/TabStoreProvider.js", () => ({
  useTabStore: (selector: (state: { openSettingsTab: () => void }) => unknown) =>
    selector({ openSettingsTab: stableOpenSettingsTab }),
}));

vi.mock("@/NewTaskButtonGroup.js", () => ({
  NewTaskButtonGroup: () => null,
}));

vi.mock("@/TaskRenameDialog.js", () => ({
  TaskRenameDialog: (props: Record<string, unknown>) => {
    taskRenameDialogCalls.push(props);
    return null;
  },
}));

vi.mock("@/TaskListLoadingHint.js", () => ({
  TaskListLoadingHint: () => null,
}));

vi.mock("@/TaskListItem.js", () => ({
  MemoTaskItem: (props: Record<string, unknown>) => {
    memoTaskItemCalls.push(props);
    return createElement("li", null, (props.task as NibiTaskMeta).title);
  },
  TaskListItemContextMenuContent: (props: Record<string, unknown>) => {
    taskListItemContextMenuContentCalls.push(props);
    return null;
  },
}));

function createTask(overrides: Partial<NibiTaskMeta> = {}): NibiTaskMeta {
  return {
    createdAt: 1,
    mode: "default",
    provider: "codex",
    taskId: "task-1",
    title: "Task 1",
    traceId: "trace-1",
    updatedAt: 2,
    workspacePath: "/workspace",
    ...overrides,
  };
}

function createMinimalElement(ownerDocument: Document, tagName = "div") {
  const element = {
    addEventListener: () => {},
    appendChild: (child: { parentElement?: unknown; parentNode?: unknown }) => {
      child.parentNode = element;
      child.parentElement = element;
      return child;
    },
    childNodes: [] as unknown[],
    clientHeight: 0,
    getAttribute: () => null,
    getBoundingClientRect: () => ({
      bottom: 0,
      height: 0,
      left: 0,
      right: 0,
      top: 0,
      width: 0,
    }),
    insertBefore: (child: { parentElement?: unknown; parentNode?: unknown }) => {
      child.parentNode = element;
      child.parentElement = element;
      return child;
    },
    nodeName: tagName.toUpperCase(),
    nodeType: 1,
    offsetHeight: 0,
    offsetWidth: 0,
    ownerDocument,
    parentElement: null as unknown,
    parentNode: null as unknown,
    removeAttribute: () => {},
    removeChild: (child: { parentElement?: unknown; parentNode?: unknown }) => {
      child.parentNode = null;
      child.parentElement = null;
      return child;
    },
    removeEventListener: () => {},
    scrollHeight: 0,
    scrollTop: 0,
    setAttribute: () => {},
    style: {} as Record<string, string>,
    tagName: tagName.toUpperCase(),
  };
  return element as unknown as Element;
}

function installMinimalDom() {
  const documentMock = {
    addEventListener: () => {},
    createElement: (tagName: string) =>
      createMinimalElement(documentMock as unknown as Document, tagName),
    createElementNS: (_namespace: string, tagName: string) =>
      createMinimalElement(documentMock as unknown as Document, tagName),
    createTextNode: (nodeValue: string) => ({
      nodeType: 3,
      nodeValue,
      ownerDocument: documentMock,
      parentNode: null,
    }),
    nodeType: 9,
    removeEventListener: () => {},
  } as unknown as Document & { defaultView?: unknown };
  const windowMock = {
    addEventListener: () => {},
    cancelAnimationFrame: () => {},
    document: documentMock,
    getComputedStyle: (target: { style?: Record<string, string> }) => ({
      overflowY: target?.style?.overflowY ?? "visible",
    }),
    HTMLIFrameElement: function HTMLIFrameElement() {},
    HTMLElement: function HTMLElement() {},
    Node: function Node() {},
    ResizeObserver: class ResizeObserver {
      private callback: (
        entries: Array<{ contentRect: { width: number; height: number }; target: unknown }>,
      ) => void;
      constructor(
        callback: (
          entries: Array<{ contentRect: { width: number; height: number }; target: unknown }>,
        ) => void,
      ) {
        this.callback = callback;
      }
      observe(target: { offsetHeight?: number; clientHeight?: number }) {
        const height = target?.offsetHeight || target?.clientHeight || 340;
        this.callback([{ contentRect: { width: 240, height }, target }]);
      }
      unobserve() {}
      disconnect() {}
    },
    removeEventListener: () => {},
    requestAnimationFrame: () => 1,
  };
  documentMock.defaultView = windowMock;
  Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: documentMock,
  });
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: windowMock,
  });
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    value: windowMock.ResizeObserver,
  });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", {
    configurable: true,
    value: true,
  });
  return createMinimalElement(documentMock);
}

describe("TaskList render stability", () => {
  afterEach(() => {
    memoTaskItemCalls.length = 0;
    taskListItemContextMenuContentCalls.length = 0;
    taskRenameDialogCalls.length = 0;
    stableOpenSettingsTab.mockReset();
    stableStartDraft.mockReset();
    delete (globalThis as { document?: unknown }).document;
    delete (globalThis as { window?: unknown }).window;
    delete (globalThis as { ResizeObserver?: unknown }).ResizeObserver;
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: unknown }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("does not mount the rename dialog while no row is being renamed", async () => {
    const { TaskList } = await import("@/TaskList.js");
    const root: Root = createRoot(installMinimalDom());

    act(() => {
      root.render(
        createElement(TaskList, {
          activeTaskId: null,
          isWorkspaceActive: true,
          onArchiveTask: vi.fn(async () => null),
          onRenameTask: vi.fn(async () => null),
          onSelectTask: vi.fn(),
          onSetTaskPinned: vi.fn(async () => null),
          onSetTaskUnread: vi.fn(async () => null),
          showCreateButton: false,
          showFooter: false,
          tasks: [createTask()],
          workspacePath: "/workspace",
        }),
      );
    });

    expect(taskRenameDialogCalls).toHaveLength(0);
    expect(taskListItemContextMenuContentCalls).toHaveLength(0);

    act(() => {
      root.unmount();
    });
  });

  it("shows only the one-way show-more entry while another page exists", async () => {
    const { TaskList } = await import("@/TaskList.js");
    const html = renderToStaticMarkup(
      createElement(TaskList, {
        activeTaskId: null,
        hasMore: true,
        onArchiveTask: vi.fn(async () => null),
        onRenameTask: vi.fn(async () => null),
        onSelectTask: vi.fn(),
        onSetTaskPinned: vi.fn(async () => null),
        onSetTaskUnread: vi.fn(async () => null),
        onShowMore: vi.fn(),
        showCreateButton: false,
        showFooter: false,
        tasks: [createTask()],
        workspacePath: "/workspace",
      }),
    );

    expect(html).toContain("taskList.showMore");
    expect(html).not.toContain("taskList.showLess");
    expect(html).toContain('data-task-list-show-more="true"');
    expect(html).toContain("bg-transparent");
    expect(html).toContain("text-foreground-subtle");
    expect(html).toContain("hover:text-foreground");
  });

  it("hides the show-more entry after the final page", async () => {
    const { TaskList } = await import("@/TaskList.js");
    const html = renderToStaticMarkup(
      createElement(TaskList, {
        activeTaskId: null,
        hasMore: false,
        onArchiveTask: vi.fn(async () => null),
        onRenameTask: vi.fn(async () => null),
        onSelectTask: vi.fn(),
        onSetTaskPinned: vi.fn(async () => null),
        onSetTaskUnread: vi.fn(async () => null),
        onShowMore: vi.fn(),
        showCreateButton: false,
        showFooter: false,
        tasks: [createTask()],
        workspacePath: "/workspace",
      }),
    );

    expect(html).not.toContain("taskList.showMore");
  });

  it("does not re-render unchanged memo task rows when parent rerenders with identical list props", async () => {
    const { TaskList } = await import("@/TaskList.js");
    const root: Root = createRoot(installMinimalDom());
    const tasks = [createTask()];
    const onSelectTask = vi.fn();
    const onRenameTask = vi.fn(async () => null);
    const onSetTaskPinned = vi.fn(async () => null);
    const onArchiveTask = vi.fn(async () => null);
    const onSetTaskUnread = vi.fn(async () => null);

    function Parent({ tick }: { tick: number }) {
      return createElement(
        "section",
        null,
        createElement("span", null, tick),
        createElement(TaskList, {
          activeTaskId: null,
          isWorkspaceActive: true,
          onArchiveTask,
          onRenameTask,
          onSelectTask,
          onSetTaskPinned,
          onSetTaskUnread,
          showCreateButton: false,
          showFooter: false,
          tasks,
          workspacePath: "/workspace",
        }),
      );
    }

    act(() => {
      root.render(createElement(Parent, { tick: 1 }));
    });
    act(() => {
      root.render(createElement(Parent, { tick: 2 }));
    });

    expect(memoTaskItemCalls).toHaveLength(1);

    act(() => {
      root.unmount();
    });
  });

  it("keeps unchanged row action props stable when archive confirmation state changes", async () => {
    const { TaskList } = await import("@/TaskList.js");
    const root: Root = createRoot(installMinimalDom());
    const tasks = [
      createTask(),
      createTask({
        taskId: "task-2",
        title: "Task 2",
        traceId: "trace-2",
        updatedAt: 3,
      }),
    ];
    const onSelectTask = vi.fn();
    const onRenameTask = vi.fn(async () => null);
    const onSetTaskPinned = vi.fn(async () => null);
    const onArchiveTask = vi.fn(async () => null);
    const onSetTaskUnread = vi.fn(async () => null);

    act(() => {
      root.render(
        createElement(TaskList, {
          activeTaskId: null,
          isWorkspaceActive: true,
          onArchiveTask,
          onRenameTask,
          onSelectTask,
          onSetTaskPinned,
          onSetTaskUnread,
          showCreateButton: false,
          showFooter: false,
          tasks,
          workspacePath: "/workspace",
        }),
      );
    });

    const untouchedRowInitialProps = memoTaskItemCalls.find(
      (props) => (props.task as NibiTaskMeta).taskId === "task-2",
    );
    expect(untouchedRowInitialProps).toBeDefined();

    const archiveInline = memoTaskItemCalls[0]?.onArchiveTaskInline;
    expect(archiveInline).toBeDefined();
    await act(async () => {
      await archiveInline?.({ stopPropagation: vi.fn() }, "task-1");
    });

    const untouchedRowUpdatedProps = memoTaskItemCalls
      .slice(2)
      .find((props) => (props.task as NibiTaskMeta).taskId === "task-2");
    expect(untouchedRowUpdatedProps).toBeDefined();
    expect(untouchedRowUpdatedProps?.onSelectTask).toBe(untouchedRowInitialProps?.onSelectTask);
    expect(untouchedRowUpdatedProps?.onArchiveTaskInline).toBe(
      untouchedRowInitialProps?.onArchiveTaskInline,
    );
    expect(untouchedRowUpdatedProps?.onTogglePinTask).toBe(
      untouchedRowInitialProps?.onTogglePinTask,
    );
    expect(untouchedRowUpdatedProps?.onStartRenameTask).toBe(
      untouchedRowInitialProps?.onStartRenameTask,
    );
    expect(untouchedRowUpdatedProps?.onArchiveTask).toBe(untouchedRowInitialProps?.onArchiveTask);
    expect(untouchedRowUpdatedProps?.onMarkTaskAsUnread).toBe(
      untouchedRowInitialProps?.onMarkTaskAsUnread,
    );

    act(() => {
      root.unmount();
    });
  });

  it("virtualizes lists exceeding 80 tasks when inside a vertical scroll container", async () => {
    const { TaskList } = await import("@/TaskList.js");
    const container = installMinimalDom();
    const scrollContainer = container.ownerDocument.createElement("div") as unknown as {
      appendChild: (child: unknown) => unknown;
      clientHeight: number;
      getBoundingClientRect: () => DOMRect;
      offsetHeight: number;
      offsetWidth: number;
      scrollHeight: number;
      scrollTop: number;
      style: Record<string, string>;
    };
    scrollContainer.style.overflowY = "auto";
    scrollContainer.clientHeight = 340;
    scrollContainer.offsetHeight = 340;
    scrollContainer.offsetWidth = 240;
    scrollContainer.scrollHeight = 4080;
    scrollContainer.scrollTop = 0;
    scrollContainer.getBoundingClientRect = () =>
      ({
        bottom: 340,
        height: 340,
        left: 0,
        right: 240,
        top: 0,
        width: 240,
      }) as DOMRect;
    scrollContainer.appendChild(container);

    const root: Root = createRoot(container);
    const tasks = Array.from({ length: 120 }, (_, index) =>
      createTask({
        taskId: `task-${index + 1}`,
        title: `Task ${index + 1}`,
        traceId: `trace-${index + 1}`,
        updatedAt: index + 1,
      }),
    );

    act(() => {
      root.render(
        createElement(TaskList, {
          activeTaskId: null,
          isWorkspaceActive: true,
          onArchiveTask: vi.fn(async () => null),
          onRenameTask: vi.fn(async () => null),
          onSelectTask: vi.fn(),
          onSetTaskPinned: vi.fn(async () => null),
          onSetTaskUnread: vi.fn(async () => null),
          showCreateButton: false,
          showFooter: false,
          tasks,
          workspacePath: "/workspace",
        }),
      );
    });

    expect(memoTaskItemCalls.length).toBeGreaterThan(0);
    const virtualizedCalls = memoTaskItemCalls.filter(
      (call) => typeof call.virtualIndex === "number",
    );
    expect(virtualizedCalls.length).toBeGreaterThan(0);
    expect(virtualizedCalls.length).toBeLessThan(tasks.length);
    expect(virtualizedCalls[0]?.virtualIndex).toBe(0);
    expect(typeof virtualizedCalls[0]?.virtualOffsetY).toBe("number");
    expect(typeof virtualizedCalls[0]?.virtualRef).toBe("function");

    act(() => {
      root.unmount();
    });
  });
});
