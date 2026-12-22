/**
 * MV3 Background Service Worker (Chromium) / Event Page (Firefox).
 * Owns PAT credentials, Mica API requests, context menus, and stage-2
 * background image rehosting so closing the popup never interrupts uploads.
 */

import { getExtApi } from '../shared/browser.js';
import { composeClippedMarkdown, ensureMdEngine } from '../shared/md-engine.js';
import { checkServerHealth, listFolders, listWorkspaces, normalizeBaseUrl } from '../shared/mica-api.js';
import {
  addPageHighlight,
  clearPageHighlights,
  getPageHighlights,
  loadSettings,
  removePageHighlight,
  updateServerDefaults,
  upsertHistoryItem,
  upsertServerProfile,
} from '../shared/storage.js';
import type {
  ClipHistoryItem,
  ClipMode,
  ErrorResponse,
  ExtractedPage,
  RuntimeMessage,
  SaveClipRequest,
  SaveClipResponse,
  ServerProfile,
} from '../shared/types.js';
import { rehostImageBatch, runClipStage1AndScheduleStage2 } from './clip-pipeline.js';

const MENU_ARTICLE = 'mica-clip-article';
const MENU_SELECTION = 'mica-clip-selection';
const MENU_HIGHLIGHT = 'mica-add-highlight';
const MENU_BOOKMARK = 'mica-clip-bookmark';

function setupContextMenus(): void {
  const api = getExtApi();
  if (!api?.contextMenus) return;
  try {
    api.contextMenus.removeAll(() => {
      api.contextMenus.create({
        id: MENU_ARTICLE,
        title: '剪藏整页文章到 Mica',
        contexts: ['page'],
      });
      api.contextMenus.create({
        id: MENU_SELECTION,
        title: '剪藏选中内容到 Mica',
        contexts: ['selection'],
      });
      api.contextMenus.create({
        id: MENU_HIGHLIGHT,
        title: '添加到 Mica 荧光笔高亮',
        contexts: ['selection'],
      });
      api.contextMenus.create({
        id: MENU_BOOKMARK,
        title: '保存网页书签到 Mica',
        contexts: ['page', 'link'],
      });
    });
  } catch {
    // Ignore duplicate menu registration during worker restarts.
  }
}

function generateAuthState(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

async function startOneClickWebAuth(
  rawBaseUrl: string,
  preferredName?: string,
): Promise<{ ok: true; tabId: number }> {
  const api = getExtApi();
  if (!api?.tabs?.create || !api?.scripting?.executeScript) {
    throw new Error('当前浏览器不支持一键网页授权');
  }
  const cleanUrl = normalizeBaseUrl(rawBaseUrl);
  const expectedOrigin = new URL(cleanUrl).origin;
  const state = generateAuthState();
  const authUrl = `${cleanUrl}/clipper/authorize?state=${encodeURIComponent(state)}&client=${encodeURIComponent('Mica Web Clipper')}`;

  const tab = await api.tabs.create({ url: authUrl });
  const tabId = tab?.id as number | undefined;
  if (typeof tabId !== 'number') {
    throw new Error('无法打开授权标签页');
  }

  const deadline = Date.now() + 5 * 60 * 1000;
  let stopped = false;

  const timer = setInterval(() => {
    if (stopped || Date.now() > deadline) {
      stopped = true;
      clearInterval(timer);
      return;
    }
    void (async () => {
      try {
        const currentTab = await api.tabs.get(tabId);
        if (!currentTab?.url) return;
        const curOrigin = new URL(currentTab.url).origin;
        if (curOrigin !== expectedOrigin) return;

        const results = await api.scripting.executeScript({
          target: { tabId },
          func: (expectedState: string) => {
            const el = document.getElementById('mica-clipper-auth-result');
            if (!el?.textContent) return null;
            try {
              const data = JSON.parse(el.textContent);
              if (data?.state !== expectedState || !data?.token) return null;
              el.remove();
              const hint = document.getElementById('done-hint');
              if (hint) {
                hint.textContent = '✓ 已自动完成 Mica Web Clipper 连接配置，现在可以关闭此页面。';
              }
              return data;
            } catch {
              return null;
            }
          },
          args: [state],
        });

        const harvested = results?.[0]?.result as
          | { state: string; baseUrl: string; token: string; email?: string; name?: string }
          | null
          | undefined;
        if (!harvested?.token) return;

        stopped = true;
        clearInterval(timer);

        const settings = await loadSettings();
        const existing = settings.servers.find((s) => normalizeBaseUrl(s.baseUrl) === cleanUrl);
        await upsertServerProfile({
          id: existing?.id ?? `srv_${Date.now().toString(36)}`,
          name: preferredName?.trim() || existing?.name || harvested.name || new URL(cleanUrl).host,
          baseUrl: cleanUrl,
          token: harvested.token,
          defaultWorkspaceId: existing?.defaultWorkspaceId,
          defaultFolderId: existing?.defaultFolderId ?? null,
          defaultTags: existing?.defaultTags ?? ['剪藏'],
          rehostImages: existing?.rehostImages ?? true,
        });
        await setActionBadge('OK', '#2e7d32');
      } catch {
        // Tab closed or navigating before auth page finishes.
        try {
          await api.tabs.get(tabId);
        } catch {
          stopped = true;
          clearInterval(timer);
        }
      }
    })();
  }, 1000);

  return { ok: true, tabId };
}

async function extractFromTab(tabId: number, mode: ClipMode): Promise<ExtractedPage> {
  const api = getExtApi();
  if (!api?.scripting?.executeScript) {
    throw new Error('当前浏览器不支持 scripting.executeScript');
  }
  await api.scripting.executeScript({
    target: { tabId },
    files: ['content.js'],
  });
  const results = await api.scripting.executeScript({
    target: { tabId },
    func: (clipMode: ClipMode) => {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const fn = (globalThis as any).__micaClipperExtract;
      if (typeof fn !== 'function') throw new Error('页面提取脚本未就绪');
      return fn(clipMode);
    },
    args: [mode],
  });
  const extracted = results?.[0]?.result as ExtractedPage | undefined;
  if (!extracted) {
    throw new Error('未能从当前页面提取内容（浏览器受限页面如 chrome:// / about: 不可注入）');
  }
  return extracted;
}

async function setActionBadge(text: string, color: string): Promise<void> {
  const api = getExtApi();
  if (!api?.action?.setBadgeText) return;
  try {
    await api.action.setBadgeBackgroundColor?.({ color });
    await api.action.setBadgeText({ text });
    setTimeout(() => {
      api.action.setBadgeText({ text: '' }).catch(() => {});
    }, 3500);
  } catch {
    // non-fatal
  }
}

async function handleContextMenuClip(tabId: number, mode: ClipMode): Promise<void> {
  const settings = await loadSettings();
  const server =
    settings.servers.find((s) => s.id === settings.activeServerId) ?? settings.servers[0];
  if (!server || !server.defaultWorkspaceId) {
    const api = getExtApi();
    api?.runtime?.openOptionsPage?.();
    return;
  }

  try {
    await setActionBadge('...', '#5c6bc0');
    const extracted = await extractFromTab(tabId, mode);
    const engine = await ensureMdEngine();
    const markdown = composeClippedMarkdown(engine, extracted, {
      mode,
      tags: server.defaultTags,
      includeMetadata: true,
    });

    const req: SaveClipRequest = {
      serverId: server.id,
      workspaceId: server.defaultWorkspaceId,
      workspaceName: server.name,
      parentFolderId: server.defaultFolderId ?? null,
      title: extracted.title,
      icon: settings.defaultIcon,
      sourceUrl: extracted.url,
      markdown,
      rehostImages: server.rehostImages && mode !== 'bookmark',
    };

    const { stage2Promise } = await runClipStage1AndScheduleStage2(
      server,
      req,
      settings.allowBrowserImageFallback,
      {
        onHistoryUpdate: async (item) => {
          await upsertHistoryItem(item);
        },
      },
    );
    await setActionBadge('OK', '#2e7d32');
    void stage2Promise.catch(() => {});
  } catch {
    await setActionBadge('ERR', '#c62828');
  }
}

async function resolveServer(serverId: string): Promise<ServerProfile> {
  const settings = await loadSettings();
  const server = settings.servers.find((s) => s.id === serverId);
  if (!server) throw new Error('未找到对应的 Mica 服务器配置');
  return server;
}

async function handleMessage(msg: RuntimeMessage): Promise<unknown> {
  switch (msg.type) {
    case 'CHECK_SERVER_HEALTH': {
      const info = await checkServerHealth(msg.payload.baseUrl, msg.payload.token);
      return { ok: true, ...info };
    }
    case 'START_WEB_AUTH': {
      return await startOneClickWebAuth(msg.payload.baseUrl, msg.payload.name);
    }
    case 'GET_PAGE_HIGHLIGHTS': {
      const highlights = await getPageHighlights(msg.payload.url);
      return { ok: true, highlights };
    }
    case 'ADD_PAGE_HIGHLIGHT': {
      const highlights = await addPageHighlight(msg.payload.url, msg.payload.text);
      return { ok: true, highlights };
    }
    case 'REMOVE_PAGE_HIGHLIGHT': {
      const highlights = await removePageHighlight(msg.payload.url, msg.payload.id);
      return { ok: true, highlights };
    }
    case 'CLEAR_PAGE_HIGHLIGHTS': {
      await clearPageHighlights(msg.payload.url);
      return { ok: true, highlights: [] };
    }
    case 'GET_WORKSPACES': {
      const server = await resolveServer(msg.payload.serverId);
      const workspaces = await listWorkspaces(server);
      return { ok: true, workspaces };
    }
    case 'GET_FOLDERS': {
      const server = await resolveServer(msg.payload.serverId);
      const folders = await listFolders(server, msg.payload.workspaceId);
      return { ok: true, folders };
    }
    case 'GET_HISTORY': {
      const settings = await loadSettings();
      return { ok: true, history: settings.history };
    }
    case 'SAVE_CLIP': {
      const settings = await loadSettings();
      const server = await resolveServer(msg.payload.serverId);
      await updateServerDefaults(server.id, {
        defaultWorkspaceId: msg.payload.workspaceId,
        defaultFolderId: msg.payload.parentFolderId,
        rehostImages: msg.payload.rehostImages,
      });

      const { historyItem, openUrl, stage2Promise } = await runClipStage1AndScheduleStage2(
        server,
        msg.payload,
        settings.allowBrowserImageFallback,
        {
          onHistoryUpdate: async (item) => {
            await upsertHistoryItem(item);
          },
        },
      );

      // Keep stage 2 running asynchronously after popup closes.
      void stage2Promise.catch(() => {});

      const resp: SaveClipResponse = {
        ok: true,
        historyId: historyItem.id,
        documentId: historyItem.documentId,
        viewId: historyItem.viewId,
        openUrl,
        totalImages: historyItem.totalImages,
      };
      return resp;
    }
    case 'RETRY_FAILED_IMAGES': {
      const settings = await loadSettings();
      const target = settings.history.find((h) => h.id === msg.payload.historyId);
      if (!target) throw new Error('未找到对应的剪藏记录');
      if (target.failedImages.length === 0) return { ok: true, item: target };
      const server = await resolveServer(target.serverId);

      let working: ClipHistoryItem = { ...target, status: 'rehosting' };
      await upsertHistoryItem(working);

      const result = await rehostImageBatch({
        server,
        workspaceId: target.workspaceId,
        documentId: target.documentId,
        blocks: target.failedImages.map((f) => ({ blockId: f.blockId, url: f.url })),
        allowBrowserFallback: settings.allowBrowserImageFallback,
      });

      working = {
        ...working,
        rehostedImages: target.rehostedImages + result.rehosted,
        failedImages: result.failed,
        status: result.failed.length > 0 ? 'partial' : 'done',
      };
      await upsertHistoryItem(working);
      return { ok: true, item: working };
    }
  }
}

function bootBackground(): void {
  const api = getExtApi();
  if (!api) return;

  api.runtime?.onInstalled?.addListener(() => {
    setupContextMenus();
  });
  api.runtime?.onStartup?.addListener?.(() => {
    setupContextMenus();
  });
  setupContextMenus();

  api.contextMenus?.onClicked?.addListener(
    (info: { menuItemId?: string; selectionText?: string; pageUrl?: string }, tab?: { id?: number; url?: string }) => {
      if (!tab?.id) return;
      if (info.menuItemId === MENU_ARTICLE) {
        void handleContextMenuClip(tab.id, 'article');
      } else if (info.menuItemId === MENU_SELECTION) {
        void handleContextMenuClip(tab.id, 'selection');
      } else if (info.menuItemId === MENU_HIGHLIGHT) {
        const text = info.selectionText?.trim();
        const pageUrl = tab.url || info.pageUrl;
        if (text && pageUrl) {
          void addPageHighlight(pageUrl, text).then((list) =>
            setActionBadge(`+${list.length}`, '#d97706'),
          );
        }
      } else if (info.menuItemId === MENU_BOOKMARK) {
        void handleContextMenuClip(tab.id, 'bookmark');
      }
    },
  );

  api.runtime?.onMessage?.addListener(
    (
      message: RuntimeMessage,
      _sender: unknown,
      sendResponse: (response: unknown) => void,
    ) => {
      if (!message || typeof message !== 'object' || !('type' in message)) return false;
      handleMessage(message)
        .then((res) => sendResponse(res))
        .catch((err) => {
          const resp: ErrorResponse = {
            ok: false,
            error: err instanceof Error ? err.message : String(err),
          };
          sendResponse(resp);
        });
      return true;
    },
  );
}

bootBackground();
