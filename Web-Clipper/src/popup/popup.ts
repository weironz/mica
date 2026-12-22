import {
  getActiveTab,
  getExtApi,
  hasOriginPermission,
  openUrlInNewTab,
  originPatternFromUrl,
  requestOriginPermission,
  sendRuntimeMessage,
} from '../shared/browser.js';
import { composeClippedMarkdown, ensureMdEngine } from '../shared/md-engine.js';
import { loadSettings, updateSettings } from '../shared/storage.js';
import type {
  ClipMode,
  ErrorResponse,
  ExtractedPage,
  ExtensionSettings,
  FolderOption,
  PageHighlight,
  SaveClipResponse,
  ServerProfile,
  WorkspaceSummary,
} from '../shared/types.js';

const $ = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;

const serverSelect = $<HTMLSelectElement>('server-select');
const adapterBadge = $<HTMLSpanElement>('adapter-badge');
const btnHighlighter = $<HTMLButtonElement>('btn-highlighter');
const btnOptions = $<HTMLButtonElement>('btn-options');
const btnGoSetup = $<HTMLButtonElement>('btn-go-setup');
const setupCard = $<HTMLDivElement>('setup-card');
const destSection = $<HTMLElement>('destination-section');
const statusBanner = $<HTMLDivElement>('status-banner');
const warningBanner = $<HTMLDivElement>('warning-banner');
const titleInput = $<HTMLInputElement>('title-input');
const iconInput = $<HTMLInputElement>('icon-input');
const workspaceSelect = $<HTMLSelectElement>('workspace-select');
const folderTrigger = $<HTMLButtonElement>('folder-trigger');
const folderTriggerLabel = $<HTMLSpanElement>('folder-trigger-label');
const folderPopover = $<HTMLDivElement>('folder-popover');
const folderSearch = $<HTMLInputElement>('folder-search');
const folderTreeEl = $<HTMLDivElement>('folder-tree');
const tagsInput = $<HTMLInputElement>('tags-input');
const clipStats = $<HTMLSpanElement>('clip-stats');
const metaSite = $<HTMLSpanElement>('meta-site');
const metaAuthor = $<HTMLSpanElement>('meta-author');
const metaDate = $<HTMLSpanElement>('meta-date');
const metaUrl = $<HTMLSpanElement>('meta-url');
const optRehost = $<HTMLInputElement>('opt-rehost');
const optCover = $<HTMLInputElement>('opt-cover');
const coverOptRow = $<HTMLLabelElement>('cover-opt-row');
const btnCopyMd = $<HTMLButtonElement>('btn-copy-md');
const btnSave = $<HTMLButtonElement>('btn-save');
const modeSelectionBtn = $<HTMLButtonElement>('mode-selection');
const modeHighlightsBtn = $<HTMLButtonElement>('mode-highlights');
const modeButtons = Array.from(document.querySelectorAll<HTMLButtonElement>('.seg-btn'));

let settings: ExtensionSettings;
let activeTabId: number | null = null;
let currentMode: ClipMode = 'article';
let extracted: ExtractedPage | null = null;
let pageHighlights: PageHighlight[] = [];
let currentWorkspaces: WorkspaceSummary[] = [];
let currentFolders: FolderOption[] = [];
let selectedFolderId: string | null = null;
const expandedFolderIds = new Set<string>();
let wsRequestSeq = 0;
let folderRequestSeq = 0;

const SVG_CHEVRON =
  '<svg width="10" height="10" viewBox="0 0 12 12" fill="none"><path d="M4.25 2.75L7.75 6L4.25 9.25" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const SVG_FOLDER =
  '<svg width="14" height="14" viewBox="0 0 16 16" fill="none"><path d="M2 4.25C2 3.56 2.56 3 3.25 3H6.1c.36 0 .7.16.93.43l.74.88c.19.22.46.35.75.35h4.23c.69 0 1.25.56 1.25 1.25v5.84c0 .69-.56 1.25-1.25 1.25H3.25C2.56 13 2 12.44 2 11.75V4.25Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/></svg>';
const SVG_HOME =
  '<svg width="14" height="14" viewBox="0 0 16 16" fill="none"><path d="M2.5 7.4L8 2.8l5.5 4.6M4 6.5v6.25c0 .41.34.75.75.75h6.5c.41 0 .75-.34.75-.75V6.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const SVG_CHECK =
  '<svg width="13" height="13" viewBox="0 0 16 16" fill="none"><path d="M3.5 8.5L6.5 11.5L12.5 4.8" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>';

function updateFolderTriggerLabel(): void {
  if (!selectedFolderId) {
    folderTriggerLabel.textContent = '工作区根目录';
    folderTrigger.title = '工作区根目录';
    return;
  }
  const found = currentFolders.find((f) => f.id === selectedFolderId);
  if (found) {
    folderTriggerLabel.textContent = found.name;
    folderTrigger.title = found.pathLabel;
  } else {
    selectedFolderId = null;
    folderTriggerLabel.textContent = '工作区根目录';
    folderTrigger.title = '工作区根目录';
  }
}

function expandAncestorsOf(folderId: string | null): void {
  if (!folderId) return;
  const byId = new Map(currentFolders.map((f) => [f.id, f]));
  let cursor = byId.get(folderId)?.parentId ?? null;
  while (cursor) {
    expandedFolderIds.add(cursor);
    cursor = byId.get(cursor)?.parentId ?? null;
  }
}

function closeFolderPopover(): void {
  folderPopover.classList.add('hidden');
  folderTrigger.setAttribute('aria-expanded', 'false');
}

function openFolderPopover(): void {
  if (folderTrigger.disabled) return;
  folderPopover.classList.remove('hidden');
  folderTrigger.setAttribute('aria-expanded', 'true');
  renderFolderTree();
  folderSearch.focus();
}

function renderFolderTree(): void {
  const query = folderSearch.value.trim().toLowerCase();
  const byId = new Map(currentFolders.map((f) => [f.id, f]));
  folderTreeEl.innerHTML = '';

  const appendRow = (opts: {
    id: string | null;
    name: string;
    title: string;
    depth: number;
    hasChildren: boolean;
    expanded: boolean;
    icon?: string | null;
    isRoot?: boolean;
    pageCount?: number;
  }): void => {
    const row = document.createElement('div');
    row.className = 'tree-row' + (selectedFolderId === opts.id ? ' selected' : '');
    row.setAttribute('role', 'option');
    row.setAttribute('aria-selected', String(selectedFolderId === opts.id));
    row.style.paddingLeft = `${6 + opts.depth * 14}px`;
    row.title = opts.title;

    if (opts.hasChildren && opts.id) {
      const toggle = document.createElement('button');
      toggle.type = 'button';
      toggle.className = 'tree-toggle' + (opts.expanded ? ' expanded' : '');
      toggle.innerHTML = SVG_CHEVRON;
      toggle.title = opts.expanded ? '收起子文件夹' : '展开子文件夹';
      toggle.addEventListener('click', (e) => {
        e.stopPropagation();
        if (expandedFolderIds.has(opts.id!)) {
          expandedFolderIds.delete(opts.id!);
        } else {
          expandedFolderIds.add(opts.id!);
        }
        renderFolderTree();
      });
      row.appendChild(toggle);
    } else {
      const spacer = document.createElement('span');
      spacer.className = 'tree-spacer';
      row.appendChild(spacer);
    }

    const iconEl = document.createElement('span');
    iconEl.className = 'tree-icon';
    if (opts.icon) {
      iconEl.textContent = opts.icon;
    } else {
      iconEl.innerHTML = opts.isRoot ? SVG_HOME : SVG_FOLDER;
    }
    row.appendChild(iconEl);

    const nameEl = document.createElement('span');
    nameEl.className = 'tree-name';
    nameEl.textContent = opts.name;
    row.appendChild(nameEl);

    if (opts.pageCount && opts.pageCount > 0) {
      const countEl = document.createElement('span');
      countEl.className = 'tree-count';
      countEl.textContent = `${opts.pageCount}`;
      countEl.title = `包含 ${opts.pageCount} 篇页面`;
      row.appendChild(countEl);
    }

    if (selectedFolderId === opts.id) {
      const checkEl = document.createElement('span');
      checkEl.className = 'tree-check';
      checkEl.innerHTML = SVG_CHECK;
      row.appendChild(checkEl);
    }

    row.addEventListener('click', () => {
      selectedFolderId = opts.id;
      updateFolderTriggerLabel();
      closeFolderPopover();
    });

    folderTreeEl.appendChild(row);
  };

  if (!query || '工作区根目录'.includes(query)) {
    appendRow({
      id: null,
      name: '工作区根目录',
      title: '保存到工作区顶层',
      depth: 0,
      hasChildren: false,
      expanded: false,
      isRoot: true,
    });
  }

  let visibleIds: Set<string> | null = null;
  if (query) {
    visibleIds = new Set<string>();
    for (const folder of currentFolders) {
      if (folder.name.toLowerCase().includes(query) || folder.pathLabel.toLowerCase().includes(query)) {
        visibleIds.add(folder.id);
        let p = folder.parentId;
        while (p) {
          visibleIds.add(p);
          p = byId.get(p)?.parentId ?? null;
        }
      }
    }
  }

  let renderedCount = 0;
  for (const folder of currentFolders) {
    if (visibleIds) {
      if (!visibleIds.has(folder.id)) continue;
    } else {
      let hidden = false;
      let p = folder.parentId;
      while (p) {
        if (!expandedFolderIds.has(p)) {
          hidden = true;
          break;
        }
        p = byId.get(p)?.parentId ?? null;
      }
      if (hidden) continue;
    }

    renderedCount += 1;
    appendRow({
      id: folder.id,
      name: folder.name,
      title: folder.pageCount > 0 ? `${folder.pathLabel}（${folder.pageCount} 篇页面）` : folder.pathLabel,
      depth: folder.depth,
      hasChildren: folder.hasChildren,
      expanded: visibleIds ? true : expandedFolderIds.has(folder.id),
      icon: folder.icon,
      pageCount: folder.pageCount,
    });
  }

  if (query && renderedCount === 0 && !'工作区根目录'.includes(query)) {
    const empty = document.createElement('div');
    empty.className = 'tree-empty';
    empty.textContent = '未找到匹配的文件夹';
    folderTreeEl.appendChild(empty);
  }
}

function showStatus(kind: 'ok' | 'err' | 'warn', text: string, link?: { label: string; url: string }): void {
  statusBanner.className = `banner banner-${kind}`;
  statusBanner.textContent = '';
  const span = document.createElement('span');
  span.textContent = text;
  statusBanner.appendChild(span);
  if (link) {
    const a = document.createElement('a');
    a.href = '#';
    a.textContent = link.label;
    a.addEventListener('click', (e) => {
      e.preventDefault();
      void openUrlInNewTab(link.url);
    });
    statusBanner.appendChild(a);
  }
}

function clearStatus(): void {
  statusBanner.className = 'banner hidden';
  statusBanner.textContent = '';
}

function getActiveServer(): ServerProfile | null {
  if (!settings || settings.servers.length === 0) return null;
  return settings.servers.find((s) => s.id === settings.activeServerId) ?? settings.servers[0] ?? null;
}

function parseTags(): string[] {
  return tagsInput.value
    .split(/[,，\n]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

async function extractFromActiveTab(mode: ClipMode): Promise<ExtractedPage> {
  if (activeTabId === null) {
    throw new Error('未检测到当前活动标签页');
  }
  const api = getExtApi();
  if (!api?.scripting?.executeScript) {
    throw new Error('浏览器不支持 scripting API');
  }
  await api.scripting.executeScript({
    target: { tabId: activeTabId },
    files: ['content.js'],
  });
  const results = await api.scripting.executeScript({
    target: { tabId: activeTabId },
    func: (clipMode: ClipMode) => {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const fn = (globalThis as any).__micaClipperExtract;
      if (typeof fn !== 'function') throw new Error('提取脚本初始化失败');
      return fn(clipMode);
    },
    args: [mode],
  });
  const payload = results?.[0]?.result as ExtractedPage | undefined;
  if (!payload) {
    throw new Error('当前页面不允许剪藏（如浏览器内置页面或商店页）');
  }
  return payload;
}

const ADAPTER_LABELS: Record<string, string> = {
  wechat: '微信公众号',
  zhihu: '知乎',
  csdn: 'CSDN',
  juejin: '稀土掘金',
  feishu: '飞书文档',
};

function updateHighlightButton(): void {
  const count = pageHighlights.length;
  modeHighlightsBtn.disabled = count === 0;
  modeHighlightsBtn.textContent = count > 0 ? `高亮 (${count})` : '高亮';
}

async function renderExtractedPreview(page: ExtractedPage): Promise<void> {
  extracted = page;

  if (!titleInput.dataset.userEdited) {
    titleInput.value = page.title;
  }

  const baseAdapterId = page.adapterId.split(':')[0] ?? '';
  const badgeLabel = ADAPTER_LABELS[baseAdapterId];
  if (badgeLabel) {
    adapterBadge.textContent = badgeLabel;
    adapterBadge.classList.remove('hidden');
  } else {
    adapterBadge.classList.add('hidden');
  }

  modeSelectionBtn.disabled = !page.hasSelection;
  updateHighlightButton();

  if (page.warnings.length > 0) {
    warningBanner.textContent = page.warnings.map((w) => w.message).join(' ');
    warningBanner.classList.remove('hidden');
  } else {
    warningBanner.classList.add('hidden');
  }

  metaSite.textContent = page.siteName || '-';
  metaAuthor.textContent = page.author || '-';
  metaDate.textContent = page.publishedAt || '-';
  metaUrl.textContent = page.url;
  metaUrl.title = page.url;

  if (page.coverImage) {
    coverOptRow.classList.remove('hidden');
  } else {
    coverOptRow.classList.add('hidden');
    optCover.checked = false;
  }

  try {
    const engine = await ensureMdEngine();
    const md = composeClippedMarkdown(engine, page, {
      mode: currentMode,
      tags: parseTags(),
      includeCoverImage: optCover.checked,
      highlights: pageHighlights,
    });
    const charCount = md.replace(/\s+/g, '').length;
    const imgCount = currentMode === 'bookmark' || currentMode === 'highlights' ? 0 : page.imageUrls.length;
    clipStats.textContent =
      currentMode === 'highlights'
        ? `${pageHighlights.length} 条高亮 · ${charCount} 字`
        : `${charCount} 字 · ${imgCount} 图`;
  } catch (err) {
    clipStats.textContent = '引擎加载失败';
    showStatus('err', err instanceof Error ? err.message : String(err));
  }
}

async function loadFoldersForWorkspace(server: ServerProfile, workspaceId: string): Promise<void> {
  const seq = ++folderRequestSeq;
  currentFolders = [];
  selectedFolderId = null;
  expandedFolderIds.clear();
  closeFolderPopover();
  folderTriggerLabel.textContent = '加载文件夹…';
  folderTrigger.disabled = true;

  try {
    const res = await sendRuntimeMessage<{ ok: true; folders: FolderOption[] } | ErrorResponse>({
      type: 'GET_FOLDERS',
      payload: { serverId: server.id, workspaceId },
    });
    if (seq !== folderRequestSeq) return;
    if (!res.ok) throw new Error(res.error);

    currentFolders = res.folders;

    if (server.defaultWorkspaceId === workspaceId && server.defaultFolderId) {
      const exists = res.folders.some((f) => f.id === server.defaultFolderId);
      if (exists) {
        selectedFolderId = server.defaultFolderId;
        expandAncestorsOf(selectedFolderId);
      }
    }

    folderSearch.value = '';
    updateFolderTriggerLabel();
    folderTrigger.disabled = false;
  } catch (err) {
    if (seq !== folderRequestSeq) return;
    currentFolders = [];
    selectedFolderId = null;
    updateFolderTriggerLabel();
    folderTrigger.disabled = false;
    showStatus('err', err instanceof Error ? err.message : String(err));
  }
}

async function loadWorkspacesForServer(server: ServerProfile): Promise<void> {
  const seq = ++wsRequestSeq;
  workspaceSelect.innerHTML = '<option value="">加载工作区…</option>';
  workspaceSelect.disabled = true;
  currentFolders = [];
  selectedFolderId = null;
  closeFolderPopover();
  updateFolderTriggerLabel();
  folderTrigger.disabled = true;
  btnSave.disabled = true;

  const pattern = originPatternFromUrl(server.baseUrl);
  if (pattern && !(await hasOriginPermission(pattern))) {
    workspaceSelect.innerHTML = '<option value="">需授权访问该服务器</option>';
    showStatus('warn', `请授权扩展访问 ${new URL(server.baseUrl).origin}`, {
      label: '立即授权',
      url: '#grant',
    });
    // Replace link click with permission grant directly inside user gesture.
    const grantLink = statusBanner.querySelector('a');
    if (grantLink) {
      grantLink.onclick = async (e) => {
        e.preventDefault();
        const granted = await requestOriginPermission(pattern);
        if (granted) {
          clearStatus();
          await loadWorkspacesForServer(server);
        }
      };
    }
    return;
  }

  try {
    const res = await sendRuntimeMessage<{ ok: true; workspaces: WorkspaceSummary[] } | ErrorResponse>({
      type: 'GET_WORKSPACES',
      payload: { serverId: server.id },
    });
    if (seq !== wsRequestSeq) return;
    if (!res.ok) throw new Error(res.error);

    currentWorkspaces = res.workspaces;
    workspaceSelect.innerHTML = '';

    let firstWritableId: string | null = null;
    for (const ws of res.workspaces) {
      const opt = document.createElement('option');
      const isE2ee = ws.encryption_mode === 'e2ee_v1';
      opt.value = ws.id;
      opt.textContent = isE2ee ? `🔒 ${ws.name}（端到端加密，暂不支持直剪）` : ws.name;
      opt.disabled = isE2ee;
      if (!isE2ee && !firstWritableId) {
        firstWritableId = ws.id;
      }
      workspaceSelect.appendChild(opt);
    }

    if (!firstWritableId) {
      showStatus('warn', '当前账号下没有可用的明文工作区（端到端加密工作区暂不支持扩展直剪）。');
      return;
    }

    const preferred =
      server.defaultWorkspaceId &&
      res.workspaces.some((w) => w.id === server.defaultWorkspaceId && w.encryption_mode !== 'e2ee_v1')
        ? server.defaultWorkspaceId
        : firstWritableId;

    workspaceSelect.value = preferred;
    workspaceSelect.disabled = false;
    btnSave.disabled = !extracted;
    clearStatus();

    await loadFoldersForWorkspace(server, preferred);
  } catch (err) {
    if (seq !== wsRequestSeq) return;
    workspaceSelect.innerHTML = '<option value="">加载失败</option>';
    showStatus('err', err instanceof Error ? err.message : String(err));
  }
}

function renderServerSelector(): void {
  const active = getActiveServer();
  if (!active) {
    setupCard.classList.remove('hidden');
    destSection.classList.add('hidden');
    serverSelect.classList.add('hidden');
    btnSave.disabled = true;
    tagsInput.value = '剪藏';
    optRehost.checked = true;
    return;
  }

  setupCard.classList.add('hidden');
  destSection.classList.remove('hidden');
  tagsInput.value = active.defaultTags.join(', ');
  optRehost.checked = active.rehostImages;

  if (settings.servers.length > 1) {
    serverSelect.innerHTML = '';
    for (const srv of settings.servers) {
      const opt = document.createElement('option');
      opt.value = srv.id;
      opt.textContent = srv.name;
      serverSelect.appendChild(opt);
    }
    serverSelect.value = active.id;
    serverSelect.classList.remove('hidden');
  } else {
    serverSelect.classList.add('hidden');
  }
}

async function switchMode(mode: ClipMode): Promise<void> {
  currentMode = mode;
  for (const btn of modeButtons) {
    btn.classList.toggle('active', btn.dataset.mode === mode);
  }
  if (mode === 'highlights' && extracted) {
    await renderExtractedPreview(extracted);
    return;
  }
  try {
    const page = await extractFromActiveTab(mode);
    await renderExtractedPreview(page);
  } catch (err) {
    showStatus('err', err instanceof Error ? err.message : String(err));
  }
}

async function togglePageHighlighter(): Promise<void> {
  if (activeTabId === null) return;
  const api = getExtApi();
  if (!api?.scripting?.executeScript) return;
  try {
    await api.scripting.executeScript({
      target: { tabId: activeTabId },
      files: ['highlighter.js'],
    });
    window.close();
  } catch (err) {
    showStatus('err', `无法在此页面开启高亮：${err instanceof Error ? err.message : String(err)}`);
  }
}

async function copyMarkdownToClipboard(): Promise<void> {
  if (!extracted) return;
  try {
    const engine = await ensureMdEngine();
    const md = composeClippedMarkdown(engine, extracted, {
      mode: currentMode,
      tags: parseTags(),
      includeCoverImage: optCover.checked,
      highlights: pageHighlights,
    });
    await navigator.clipboard.writeText(md);
    const oldText = btnCopyMd.textContent;
    btnCopyMd.textContent = '已复制 ✓';
    setTimeout(() => {
      btnCopyMd.textContent = oldText || '复制 Markdown';
    }, 1800);
  } catch (err) {
    showStatus('err', `复制失败：${err instanceof Error ? err.message : String(err)}`);
  }
}

async function saveClip(): Promise<void> {
  const server = getActiveServer();
  if (!server || !extracted) return;
  const workspaceId = workspaceSelect.value;
  if (!workspaceId) {
    showStatus('err', '请选择目标工作区');
    return;
  }

  const wsName = currentWorkspaces.find((w) => w.id === workspaceId)?.name || '';
  btnSave.disabled = true;
  btnSave.textContent = '正在保存…';
  clearStatus();

  try {
    const engine = await ensureMdEngine();
    const markdown = composeClippedMarkdown(engine, extracted, {
      mode: currentMode,
      tags: parseTags(),
      includeCoverImage: optCover.checked,
      highlights: pageHighlights,
    });

    const res = await sendRuntimeMessage<SaveClipResponse | ErrorResponse>({
      type: 'SAVE_CLIP',
      payload: {
        serverId: server.id,
        workspaceId,
        workspaceName: wsName,
        parentFolderId: selectedFolderId,
        title: titleInput.value.trim() || extracted.title,
        icon: iconInput.value.trim() || settings.defaultIcon,
        sourceUrl: extracted.url,
        markdown,
        rehostImages: optRehost.checked && currentMode !== 'bookmark' && currentMode !== 'highlights',
      },
    });

    if (!res.ok) throw new Error(res.error);

    const imgNote =
      optRehost.checked && res.totalImages > 0
        ? `（后台正在转存 ${res.totalImages} 张图片，可随时关闭弹窗）`
        : '';
    showStatus('ok', `已保存到「${wsName}」${imgNote}`, {
      label: '打开 Mica ↗',
      url: res.openUrl,
    });
    btnSave.textContent = '已保存 ✓';
  } catch (err) {
    showStatus('err', err instanceof Error ? err.message : String(err));
    btnSave.disabled = false;
    btnSave.textContent = '保存到 Mica';
  }
}

function openOptions(): void {
  const api = getExtApi();
  if (api?.runtime?.openOptionsPage) {
    api.runtime.openOptionsPage();
  }
}

async function init(): Promise<void> {
  settings = await loadSettings();
  iconInput.value = settings.defaultIcon || '🔖';
  renderServerSelector();

  btnHighlighter.addEventListener('click', () => void togglePageHighlighter());
  btnOptions.addEventListener('click', openOptions);
  btnGoSetup.addEventListener('click', openOptions);
  titleInput.addEventListener('input', () => {
    titleInput.dataset.userEdited = '1';
  });
  btnCopyMd.addEventListener('click', () => void copyMarkdownToClipboard());
  btnSave.addEventListener('click', () => void saveClip());

  for (const btn of modeButtons) {
    btn.addEventListener('click', () => {
      const m = btn.dataset.mode as ClipMode;
      if (m && !btn.disabled) void switchMode(m);
    });
  }

  optCover.addEventListener('change', () => {
    if (extracted) void renderExtractedPreview(extracted);
  });

  serverSelect.addEventListener('change', async () => {
    settings = await updateSettings((s) => ({ ...s, activeServerId: serverSelect.value }));
    const srv = getActiveServer();
    if (srv) {
      tagsInput.value = srv.defaultTags.join(', ');
      optRehost.checked = srv.rehostImages;
      await loadWorkspacesForServer(srv);
    }
  });

  workspaceSelect.addEventListener('change', () => {
    const srv = getActiveServer();
    if (srv && workspaceSelect.value) {
      void loadFoldersForWorkspace(srv, workspaceSelect.value);
    }
  });

  folderTrigger.addEventListener('click', (e) => {
    e.stopPropagation();
    if (folderPopover.classList.contains('hidden')) {
      openFolderPopover();
    } else {
      closeFolderPopover();
    }
  });

  folderSearch.addEventListener('input', () => {
    renderFolderTree();
  });

  folderPopover.addEventListener('click', (e) => {
    e.stopPropagation();
  });

  document.addEventListener('click', () => {
    if (!folderPopover.classList.contains('hidden')) {
      closeFolderPopover();
    }
  });

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !folderPopover.classList.contains('hidden')) {
      closeFolderPopover();
      folderTrigger.focus();
    }
  });

  const tab = await getActiveTab();
  activeTabId = tab?.id ?? null;

  // Kick off WASM preload + DOM extraction + server workspace fetch in parallel.
  const wasmTask = ensureMdEngine().catch(() => null);
  const activeServer = getActiveServer();
  const wsTask = activeServer ? loadWorkspacesForServer(activeServer) : Promise.resolve();

  try {
    const page = await extractFromActiveTab('article');
    if (tab?.url) {
      const hlRes = await sendRuntimeMessage<{ ok: true; highlights: PageHighlight[] } | ErrorResponse>({
        type: 'GET_PAGE_HIGHLIGHTS',
        payload: { url: tab.url },
      }).catch(() => null);
      if (hlRes && hlRes.ok) {
        pageHighlights = hlRes.highlights;
      }
    }
    await wasmTask;
    await renderExtractedPreview(page);
    if (activeServer && workspaceSelect.value && !workspaceSelect.disabled) {
      btnSave.disabled = false;
    }
  } catch (err) {
    clipStats.textContent = '不可提取';
    btnCopyMd.disabled = true;
    btnSave.disabled = true;
    showStatus('err', err instanceof Error ? err.message : String(err));
  }

  await wsTask;
}

void init();
