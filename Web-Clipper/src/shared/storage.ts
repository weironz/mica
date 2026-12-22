import { getExtApi } from './browser.js';
import type { ClipHistoryItem, ExtensionSettings, ServerProfile } from './types.js';

const STORAGE_KEY = 'mica_clipper_settings_v1';
const MAX_HISTORY_ITEMS = 30;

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

export async function saveSettings(next: ExtensionSettings): Promise<ExtensionSettings> {
  const normalized = normalizeSettings(next);
  const api = getExtApi();
  if (api?.storage?.local) {
    await api.storage.local.set({ [STORAGE_KEY]: normalized });
  }
  return normalized;
}

export async function upsertServerProfile(profile: ServerProfile): Promise<ExtensionSettings> {
  const settings = await loadSettings();
  const idx = settings.servers.findIndex((s) => s.id === profile.id);
  const nextServers = [...settings.servers];
  if (idx >= 0) {
    nextServers[idx] = profile;
  } else {
    nextServers.push(profile);
  }
  return saveSettings({
    ...settings,
    servers: nextServers,
    activeServerId: settings.activeServerId ?? profile.id,
  });
}

export async function deleteServerProfile(serverId: string): Promise<ExtensionSettings> {
  const settings = await loadSettings();
  const nextServers = settings.servers.filter((s) => s.id !== serverId);
  const activeServerId =
    settings.activeServerId === serverId ? (nextServers[0]?.id ?? null) : settings.activeServerId;
  return saveSettings({
    ...settings,
    servers: nextServers,
    activeServerId,
  });
}

export async function updateServerDefaults(
  serverId: string,
  patch: Partial<Pick<ServerProfile, 'defaultWorkspaceId' | 'defaultFolderId' | 'defaultTags' | 'rehostImages'>>,
): Promise<ExtensionSettings> {
  const settings = await loadSettings();
  const nextServers = settings.servers.map((s) => (s.id === serverId ? { ...s, ...patch } : s));
  return saveSettings({ ...settings, servers: nextServers });
}

export async function upsertHistoryItem(item: ClipHistoryItem): Promise<ExtensionSettings> {
  const settings = await loadSettings();
  const rest = settings.history.filter((h) => h.id !== item.id);
  const nextHistory = [item, ...rest].slice(0, MAX_HISTORY_ITEMS);
  return saveSettings({ ...settings, history: nextHistory });
}
