import { getExtApi } from './browser.js';
import type { ClipHistoryItem, ExtensionSettings, PageHighlight, ServerProfile } from './types.js';

const STORAGE_KEY = 'mica_clipper_settings_v1';
const HIGHLIGHTS_STORAGE_KEY = 'mica_clipper_highlights_v1';
const MAX_HISTORY_ITEMS = 30;
const MAX_HIGHLIGHT_PAGES = 50;

/**
 * Every write below reads the stored object, changes it, and writes it all back.
 * The popup, options page and service worker do that at the same time (each
 * re-hosted image updates the history), so writers take turns, across contexts:
 * without this a late write restores the server or history entry another removed.
 */
let writeQueue: Promise<unknown> = Promise.resolve();

function exclusive<T>(task: () => Promise<T>): Promise<T> {
  const locks = globalThis.navigator?.locks;
  if (locks) return locks.request('mica_clipper_storage', task) as Promise<T>;
  const run = writeQueue.then(task, task);
  writeQueue = run.catch(() => {});
  return run;
}

export function defaultSettings(): ExtensionSettings {
  return {
    servers: [],
    activeServerId: null,
    allowBrowserImageFallback: false,
    defaultIcon: '🔖',
    history: [],
  };
}

export function normalizeSettings(raw: unknown): ExtensionSettings {
  const base = defaultSettings();
  if (!raw || typeof raw !== 'object') return base;
  const obj = raw as Partial<ExtensionSettings>;
  const servers: ServerProfile[] = Array.isArray(obj.servers)
    ? obj.servers
        .filter((s): s is ServerProfile => Boolean(s && typeof s.id === 'string' && typeof s.baseUrl === 'string'))
        .map((s) => ({
          id: s.id,
          name: typeof s.name === 'string' && s.name.trim() ? s.name.trim() : s.baseUrl,
          baseUrl: s.baseUrl.replace(/\/+$/, ''),
          token: typeof s.token === 'string' ? s.token : '',
          defaultWorkspaceId: s.defaultWorkspaceId,
          defaultFolderId: s.defaultFolderId ?? null,
          defaultTags: Array.isArray(s.defaultTags) ? s.defaultTags.filter((t) => typeof t === 'string') : ['剪藏'],
          rehostImages: s.rehostImages !== false,
        }))
    : [];

  const activeServerId =
    typeof obj.activeServerId === 'string' && servers.some((s) => s.id === obj.activeServerId)
      ? obj.activeServerId
      : (servers[0]?.id ?? null);

  const history = Array.isArray(obj.history)
    ? (obj.history as ClipHistoryItem[]).slice(0, MAX_HISTORY_ITEMS)
    : [];

  return {
    servers,
    activeServerId,
    allowBrowserImageFallback: Boolean(obj.allowBrowserImageFallback),
    defaultIcon: typeof obj.defaultIcon === 'string' && obj.defaultIcon.trim() ? obj.defaultIcon.trim() : '🔖',
    history,
  };
}

export async function loadSettings(): Promise<ExtensionSettings> {
  const api = getExtApi();
  if (!api?.storage?.local) return defaultSettings();
  const data = await api.storage.local.get(STORAGE_KEY);
  return normalizeSettings(data?.[STORAGE_KEY]);
}

/** Apply `change` to the settings as stored now, never to a caller's older copy. */
export function updateSettings(
  change: (current: ExtensionSettings) => ExtensionSettings,
): Promise<ExtensionSettings> {
  return exclusive(async () => {
    const normalized = normalizeSettings(change(await loadSettings()));
    const api = getExtApi();
    if (api?.storage?.local) {
      await api.storage.local.set({ [STORAGE_KEY]: normalized });
    }
    return normalized;
  });
}

export async function upsertServerProfile(profile: ServerProfile): Promise<ExtensionSettings> {
  return updateSettings((settings) => {
    const idx = settings.servers.findIndex((s) => s.id === profile.id);
    const nextServers = [...settings.servers];
    if (idx >= 0) {
      nextServers[idx] = profile;
    } else {
      nextServers.push(profile);
    }
    return {
      ...settings,
      servers: nextServers,
      activeServerId: settings.activeServerId ?? profile.id,
    };
  });
}

export async function deleteServerProfile(serverId: string): Promise<ExtensionSettings> {
  return updateSettings((settings) => {
    const nextServers = settings.servers.filter((s) => s.id !== serverId);
    const activeServerId =
      settings.activeServerId === serverId ? (nextServers[0]?.id ?? null) : settings.activeServerId;
    return { ...settings, servers: nextServers, activeServerId };
  });
}

export async function updateServerDefaults(
  serverId: string,
  patch: Partial<Pick<ServerProfile, 'defaultWorkspaceId' | 'defaultFolderId' | 'defaultTags' | 'rehostImages'>>,
): Promise<ExtensionSettings> {
  return updateSettings((settings) => ({
    ...settings,
    servers: settings.servers.map((s) => (s.id === serverId ? { ...s, ...patch } : s)),
  }));
}

export async function upsertHistoryItem(item: ClipHistoryItem): Promise<ExtensionSettings> {
  return updateSettings((settings) => {
    const rest = settings.history.filter((h) => h.id !== item.id);
    return { ...settings, history: [item, ...rest].slice(0, MAX_HISTORY_ITEMS) };
  });
}

interface HighlightBucket {
  updatedAt: string;
  items: PageHighlight[];
}

export function normalizeHighlightUrl(rawUrl: string): string {
  try {
    const parsed = new URL(rawUrl.trim());
    parsed.hash = '';
    return parsed.toString();
  } catch {
    return rawUrl.trim();
  }
}

async function loadAllHighlights(): Promise<Record<string, HighlightBucket>> {
  const api = getExtApi();
  if (!api?.storage?.local) return {};
  const data = await api.storage.local.get(HIGHLIGHTS_STORAGE_KEY);
  const map = data?.[HIGHLIGHTS_STORAGE_KEY];
  return map && typeof map === 'object' ? (map as Record<string, HighlightBucket>) : {};
}

async function saveAllHighlights(map: Record<string, HighlightBucket>): Promise<void> {
  const api = getExtApi();
  if (!api?.storage?.local) return;
  const entries = Object.entries(map)
    .filter(([, bucket]) => bucket.items.length > 0)
    .sort((a, b) => b[1].updatedAt.localeCompare(a[1].updatedAt))
    .slice(0, MAX_HIGHLIGHT_PAGES);
  await api.storage.local.set({ [HIGHLIGHTS_STORAGE_KEY]: Object.fromEntries(entries) });
}

export async function getPageHighlights(rawUrl: string): Promise<PageHighlight[]> {
  const key = normalizeHighlightUrl(rawUrl);
  const all = await loadAllHighlights();
  return all[key]?.items ?? [];
}

export function addPageHighlight(rawUrl: string, rawText: string): Promise<PageHighlight[]> {
  return exclusive(() => addPageHighlightLocked(rawUrl, rawText));
}

async function addPageHighlightLocked(rawUrl: string, rawText: string): Promise<PageHighlight[]> {
  const text = rawText.trim();
  const key = normalizeHighlightUrl(rawUrl);
  const all = await loadAllHighlights();
  const existing = all[key]?.items ?? [];
  if (!text) return existing;

  const duplicate = existing.some((item) => item.text === text);
  if (duplicate) return existing;

  const item: PageHighlight = {
    id: `hl_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`,
    text,
    createdAt: new Date().toISOString(),
  };
  const nextItems = [...existing, item];
  all[key] = { updatedAt: item.createdAt, items: nextItems };
  await saveAllHighlights(all);
  return nextItems;
}

export function removePageHighlight(rawUrl: string, id: string): Promise<PageHighlight[]> {
  return exclusive(() => removePageHighlightLocked(rawUrl, id));
}

async function removePageHighlightLocked(rawUrl: string, id: string): Promise<PageHighlight[]> {
  const key = normalizeHighlightUrl(rawUrl);
  const all = await loadAllHighlights();
  const existing = all[key]?.items ?? [];
  const nextItems = existing.filter((item) => item.id !== id);
  if (nextItems.length === 0) {
    delete all[key];
  } else {
    all[key] = { updatedAt: new Date().toISOString(), items: nextItems };
  }
  await saveAllHighlights(all);
  return nextItems;
}

export function clearPageHighlights(rawUrl: string): Promise<void> {
  return exclusive(async () => {
    const all = await loadAllHighlights();
    delete all[normalizeHighlightUrl(rawUrl)];
    await saveAllHighlights(all);
  });
}
