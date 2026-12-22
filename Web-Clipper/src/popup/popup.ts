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
import { loadSettings, saveSettings } from '../shared/storage.js';
import type {
  ClipMode,
  ErrorResponse,
  ExtractedPage,
  ExtensionSettings,
  FolderOption,
  SaveClipResponse,
  ServerProfile,
  WorkspaceSummary,
} from '../shared/types.js';

const $ = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;

const serverSelect = $<HTMLSelectElement>('server-select');
const adapterBadge = $<HTMLSpanElement>('adapter-badge');
const btnOptions = $<HTMLButtonElement>('btn-options');
const btnGoSetup = $<HTMLButtonElement>('btn-go-setup');
const setupCard = $<HTMLDivElement>('setup-card');
const destSection = $<HTMLElement>('destination-section');
const statusBanner = $<HTMLDivElement>('status-banner');
const warningBanner = $<HTMLDivElement>('warning-banner');
const titleInput = $<HTMLInputElement>('title-input');
const iconInput = $<HTMLInputElement>('icon-input');
const workspaceSelect = $<HTMLSelectElement>('workspace-select');
const folderSelect = $<HTMLSelectElement>('folder-select');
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
const modeButtons = Array.from(document.querySelectorAll<HTMLButtonElement>('.seg-btn'));

let settings: ExtensionSettings;
let activeTabId: number | null = null;
let currentMode: ClipMode = 'article';
let extracted: ExtractedPage | null = null;
let currentWorkspaces: WorkspaceSummary[] = [];
let wsRequestSeq = 0;
let folderRequestSeq = 0;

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

async function renderExtractedPreview(page: ExtractedPage): Promise<void> {
  extracted = page;

  if (!titleInput.dataset.userEdited) {
    titleInput.value = page.title;
  }

  if (page.adapterId.startsWith('wechat')) {
    adapterBadge.textContent = '微信公众号';
    adapterBadge.classList.remove('hidden');
  } else {
    adapterBadge.classList.add('hidden');
  }

  modeSelectionBtn.disabled = !page.hasSelection;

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
    });
    const charCount = md.replace(/\s+/g, '').length;
    const imgCount = currentMode === 'bookmark' ? 0 : page.imageUrls.length;
    clipStats.textContent = `${charCount} 字 · ${imgCount} 图`;
  } catch (err) {
    clipStats.textContent = '引擎加载失败';
    showStatus('err', err instanceof Error ? err.message : String(err));
  }
}

async function loadFoldersForWorkspace(server: ServerProfile, workspaceId: string): Promise<void> {
  const seq = ++folderRequestSeq;
  folderSelect.innerHTML = '<option value="">加载文件夹…</option>';
  folderSelect.disabled = true;

  try {
    const res = await sendRuntimeMessage<{ ok: true; folders: FolderOption[] } | ErrorResponse>({
      type: 'GET_FOLDERS',
      payload: { serverId: server.id, workspaceId },
    });
    if (seq !== folderRequestSeq) return;
    if (!res.ok) throw new Error(res.error);

    folderSelect.innerHTML = '';
    const rootOpt = document.createElement('option');
    rootOpt.value = '';
    rootOpt.textContent = '工作区根目录';
    folderSelect.appendChild(rootOpt);

    for (const folder of res.folders) {
      const opt = document.createElement('option');
      opt.value = folder.id;
      const prefix = folder.depth > 0 ? `${'　'.repeat(folder.depth)}└ ` : '';
      opt.textContent = `${prefix}${folder.name}`;
      opt.title = folder.pathLabel;
      folderSelect.appendChild(opt);
    }

    if (server.defaultWorkspaceId === workspaceId && server.defaultFolderId) {
      const exists = res.folders.some((f) => f.id === server.defaultFolderId);
      if (exists) folderSelect.value = server.defaultFolderId;
    }
    folderSelect.disabled = false;
  } catch (err) {
    if (seq !== folderRequestSeq) return;
    folderSelect.innerHTML = '<option value="">工作区根目录</option>';
    folderSelect.disabled = false;
    showStatus('err', err instanceof Error ? err.message : String(err));
  }
}

async function loadWorkspacesForServer(server: ServerProfile): Promise<void> {
  const seq = ++wsRequestSeq;
  workspaceSelect.innerHTML = '<option value="">加载工作区…</option>';
  workspaceSelect.disabled = true;
  folderSelect.innerHTML = '<option value="">工作区根目录</option>';
  folderSelect.disabled = true;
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
  try {
    const page = await extractFromActiveTab(mode);
    await renderExtractedPreview(page);
  } catch (err) {
    showStatus('err', err instanceof Error ? err.message : String(err));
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
    });

    const res = await sendRuntimeMessage<SaveClipResponse | ErrorResponse>({
      type: 'SAVE_CLIP',
      payload: {
        serverId: server.id,
        workspaceId,
        workspaceName: wsName,
        parentFolderId: folderSelect.value || null,
        title: titleInput.value.trim() || extracted.title,
        icon: iconInput.value.trim() || settings.defaultIcon,
        sourceUrl: extracted.url,
        markdown,
        rehostImages: optRehost.checked && currentMode !== 'bookmark',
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
    settings = await saveSettings({ ...settings, activeServerId: serverSelect.value });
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

  const tab = await getActiveTab();
  activeTabId = tab?.id ?? null;

  // Kick off WASM preload + DOM extraction + server workspace fetch in parallel.
  const wasmTask = ensureMdEngine().catch(() => null);
  const activeServer = getActiveServer();
  const wsTask = activeServer ? loadWorkspacesForServer(activeServer) : Promise.resolve();

  try {
    const page = await extractFromActiveTab('article');
    await wasmTask;
    // If user selected text on the page, keep article as default but enable selection mode.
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
