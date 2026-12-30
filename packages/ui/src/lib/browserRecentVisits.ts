import { useSyncExternalStore } from "react";
import { readNibiStorage, removeNibiStorage, writeNibiStorage } from "@/lib/nibiStorage.js";

/** 最近访问只保存在本机 NIBI 命名空间，不进入版本控制、不跨设备同步。 */
export const BROWSER_RECENT_VISITS_STORAGE_KEY = "nibi:browser-recent-visits-v1";
export const BROWSER_RECENT_VISITS_LIMIT = 20;

export interface BrowserRecentVisit {
  url: string;
  title?: string;
  faviconUrl?: string;
  visitedAt: number;
  /** 访问发生时的 workspace 标识；无法确定时为 "unscoped"。 */
  workspaceKey: string;
  /** 最近访问卡片缩略图（JPEG data URL）；只走异步缓存，不写入历史元数据。 */
  previewDataUrl?: string;
}

const EMPTY_VISITS: readonly BrowserRecentVisit[] = [];
const listeners = new Set<() => void>();

let cachedRaw: string | null = null;
let cachedVisits: BrowserRecentVisit[] = [];
let cacheReady = false;

function isHttpUrl(url: string): boolean {
  try {
    const parsed = new URL(url);
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}

function readOptionalText(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() ? value : undefined;
}

function normalizeStoredVisit(value: unknown): BrowserRecentVisit | null {
  if (!value || typeof value !== "object") return null;
  const record = value as Record<string, unknown>;
  if (typeof record.url !== "string" || !isHttpUrl(record.url)) return null;
  if (typeof record.workspaceKey !== "string") return null;
  const visitedAt =
    typeof record.visitedAt === "number" && Number.isFinite(record.visitedAt)
      ? record.visitedAt
      : 0;
  const title = readOptionalText(record.title);
  const faviconUrl = readOptionalText(record.faviconUrl);
  return {
    url: record.url,
    visitedAt,
    workspaceKey: record.workspaceKey,
    ...(title === undefined ? {} : { title }),
    ...(faviconUrl === undefined ? {} : { faviconUrl }),
  };
}

function parseVisits(raw: string | null): BrowserRecentVisit[] {
  if (!raw) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const seen = new Set<string>();
  const visits: BrowserRecentVisit[] = [];
  for (const candidate of parsed) {
    const visit = normalizeStoredVisit(candidate);
    if (!visit || seen.has(visit.url)) continue;
    seen.add(visit.url);
    visits.push(visit);
    if (visits.length >= BROWSER_RECENT_VISITS_LIMIT) break;
  }
  return visits;
}

function serializeVisits(visits: readonly BrowserRecentVisit[]): string {
  return JSON.stringify(visits.map(({ previewDataUrl: _preview, ...metadata }) => metadata));
}

function getSnapshot(): readonly BrowserRecentVisit[] {
  const raw = readNibiStorage(BROWSER_RECENT_VISITS_STORAGE_KEY);
  // localStorage 是不可变字符串来源；只有内容变化才重建快照，满足 useSyncExternalStore
  // 对同一份数据必须返回同一引用的要求。
  if (!cacheReady || raw !== cachedRaw) {
    const previous = cachedVisits;
    const parsed = parseVisits(raw);
    if (cacheReady) {
      // storage 只携带元数据；其他窗口改标题不能清掉同一访问版本的本地缩略图。
      for (const visit of parsed) {
        const old = previous.find(
          (item) =>
            item.url === visit.url &&
            item.workspaceKey === visit.workspaceKey &&
            item.visitedAt === visit.visitedAt,
        );
        if (old?.previewDataUrl) visit.previewDataUrl = old.previewDataUrl;
      }
    }
    cachedRaw = raw;
    cachedVisits = parsed;
    cacheReady = true;
  }
  return cachedVisits;
}

function getServerSnapshot(): readonly BrowserRecentVisit[] {
  return EMPTY_VISITS;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function commit(next: BrowserRecentVisit[]): void {
  const limited = next.slice(0, BROWSER_RECENT_VISITS_LIMIT);
  const serialized = serializeVisits(limited);
  cachedVisits = limited;
  cachedRaw = serialized;
  cacheReady = true;
  writeNibiStorage(BROWSER_RECENT_VISITS_STORAGE_KEY, serialized);
  schedulePersistPreviews();
  for (const listener of listeners) listener();
}

/** 最近访问的唯一读取入口；UI 通过 useSyncExternalStore 跟随写入更新。 */
export function useBrowserRecentVisits(): readonly BrowserRecentVisit[] {
  return useSyncExternalStore(subscribe, getSnapshot, getServerSnapshot);
}

/** 供非 React 逻辑读取当前快照（如页面就绪后采集缩略图）。 */
export function readBrowserRecentVisits(): readonly BrowserRecentVisit[] {
  return getSnapshot();
}

/**
 * 记录一次访问。只接受 http/https；同 URL 去重并移到最前。
 *
 * title/favicon 可能随后续页面事件分批到达：缺省字段沿用既有条目，避免标题或图标被清空。
 */
export function recordBrowserRecentVisit(input: {
  url: string;
  workspaceKey: string;
  title?: string | null;
  faviconUrl?: string | null;
  visitedAt?: number;
}): void {
  const url = input.url.trim();
  if (!isHttpUrl(url)) return;

  const visits = getSnapshot();
  const existing = visits.find((visit) => visit.url === url);
  const title = readOptionalText(input.title) ?? existing?.title;
  const faviconUrl = readOptionalText(input.faviconUrl) ?? existing?.faviconUrl;
  const visitedAt = input.visitedAt ?? Date.now();
  // 同一访问版本的标题/图标补齐保留缩略图；重新导航产生新 visitedAt，旧截图不能复用。
  const sameVisit = existing?.visitedAt === visitedAt;
  const entry: BrowserRecentVisit = {
    url,
    workspaceKey: existing?.workspaceKey || input.workspaceKey,
    visitedAt,
    ...(title === undefined ? {} : { title }),
    ...(faviconUrl === undefined ? {} : { faviconUrl }),
    ...(sameVisit && existing?.previewDataUrl ? { previewDataUrl: existing.previewDataUrl } : {}),
  };
  commit([entry, ...visits.filter((visit) => visit.url !== url)]);
}

export function removeBrowserRecentVisit(url: string): void {
  const visits = getSnapshot();
  if (!visits.some((visit) => visit.url === url)) return;
  commit(visits.filter((visit) => visit.url !== url));
}

export function clearBrowserRecentVisits(): void {
  removeNibiStorage(BROWSER_RECENT_VISITS_STORAGE_KEY);
  cachedRaw = null;
  cachedVisits = [];
  cacheReady = true;
  schedulePersistPreviews();
  for (const listener of listeners) listener();
}

/** 设置页“清理浏览器数据”后的联动：只有“全部站点数据”成功才清历史，清缓存不动。 */
export function clearBrowserRecentVisitsAfterDataClear(
  mode: "cache" | "all",
  success: boolean,
): void {
  if (mode === "all" && success) clearBrowserRecentVisits();
}

const PREVIEW_LIMIT = 100;
const MAX_PREVIEW_LENGTH = 48 * 1024;
const PREVIEW_DB_NAME = "nibi-browser-visit-previews";

interface CachedPreviewRow {
  key: string;
  workspaceKey: string;
  url: string;
  visitedAt: number;
  data: string;
}

function isPreviewData(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.startsWith("data:image/jpeg;base64,") &&
    value.length <= MAX_PREVIEW_LENGTH
  );
}

function previewRowKey(workspaceKey: string, url: string, visitedAt: number): string {
  return JSON.stringify([workspaceKey, url, visitedAt]);
}

export function updateBrowserVisitPreview(
  workspaceKey: string,
  url: string,
  visitedAt: number,
  data: string,
): void {
  if (!workspaceKey || !url || !isPreviewData(data)) return;
  const visits = getSnapshot();
  const visit = visits.find(
    (item) =>
      item.url === url && item.workspaceKey === workspaceKey && item.visitedAt === visitedAt,
  );
  // 截图属于发起时的访问，删除/重新访问后迟到的结果不能复活旧页面。
  if (!visit || visit.previewDataUrl === data) return;
  commit(visits.map((item) => (item === visit ? { ...item, previewDataUrl: data } : item)));
}

let previewDatabasePromise: Promise<IDBDatabase> | undefined;

function openPreviewDatabase(): Promise<IDBDatabase> {
  return (previewDatabasePromise ??= new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(PREVIEW_DB_NAME, 1);
    request.onupgradeneeded = () =>
      request.result.createObjectStore("previews", { keyPath: "key" });
    request.onsuccess = () => {
      request.result.onversionchange = () => request.result.close();
      resolve(request.result);
    };
    request.onerror = () => {
      previewDatabasePromise = undefined;
      reject(request.error);
    };
  }));
}

let previewPersistQueued = false;

function schedulePersistPreviews(): void {
  if (typeof indexedDB === "undefined" || previewPersistQueued) return;
  previewPersistQueued = true;
  queueMicrotask(() => {
    previewPersistQueued = false;
    void persistPreviewCache().catch(() => {
      /* 缓存失败不阻断导航；历史元数据已落 localStorage。 */
    });
  });
}

async function persistPreviewCache(): Promise<void> {
  if (typeof indexedDB === "undefined") return;
  const database = await openPreviewDatabase();
  const next = getSnapshot()
    .filter((visit) => isPreviewData(visit.previewDataUrl))
    .slice(0, PREVIEW_LIMIT)
    .map((visit) => ({
      key: previewRowKey(visit.workspaceKey, visit.url, visit.visitedAt),
      workspaceKey: visit.workspaceKey,
      url: visit.url,
      visitedAt: visit.visitedAt,
      data: visit.previewDataUrl!,
    }));
  await new Promise<void>((resolve, reject) => {
    const transaction = database.transaction("previews", "readwrite");
    const store = transaction.objectStore("previews");
    const request = store.getAll();
    request.onerror = () => {
      try {
        transaction.abort();
      } catch {
        /* transaction already finished */
      }
    };
    request.onsuccess = () => {
      try {
        const previous = request.result as CachedPreviewRow[];
        const nextKeys = new Set(next.map((row) => row.key));
        for (const row of previous) {
          if (!nextKeys.has(row.key)) store.delete(row.key);
        }
        for (const row of next) store.put(row);
      } catch {
        transaction.abort();
      }
    };
    transaction.oncomplete = () => resolve();
    transaction.onerror = () => reject(transaction.error);
    transaction.onabort = () =>
      reject(transaction.error ?? new Error("Preview transaction aborted"));
  });
}

async function initializePreviewCache(): Promise<void> {
  if (typeof indexedDB === "undefined") return;
  try {
    const database = await openPreviewDatabase();
    const rows = await new Promise<CachedPreviewRow[]>((resolve, reject) => {
      const request = database.transaction("previews").objectStore("previews").getAll();
      request.onsuccess = () => resolve(request.result as CachedPreviewRow[]);
      request.onerror = () => reject(request.error);
    });
    const visits = getSnapshot();
    let changed = false;
    const merged = visits.map((visit) => {
      if (visit.previewDataUrl) return visit;
      const row = rows.find(
        (item) =>
          item.workspaceKey === visit.workspaceKey &&
          item.url === visit.url &&
          item.visitedAt === visit.visitedAt,
      );
      if (row && isPreviewData(row.data)) {
        changed = true;
        return { ...visit, previewDataUrl: row.data };
      }
      return visit;
    });
    if (changed) {
      cachedVisits = merged;
      cachedRaw = serializeVisits(merged);
      cacheReady = true;
      for (const listener of listeners) listener();
    }
    schedulePersistPreviews();
  } catch {
    /* 无存储权限时继续使用图标。 */
  }
}

void initializePreviewCache();
