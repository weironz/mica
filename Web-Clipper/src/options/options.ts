import {
  originPatternFromUrl,
  requestOriginPermission,
  sendRuntimeMessage,
} from '../shared/browser.js';
import { normalizeBaseUrl } from '../shared/mica-api.js';
import {
  deleteServerProfile,
  loadSettings,
  updateSettings,
  upsertServerProfile,
} from '../shared/storage.js';
import type {
  ClipHistoryItem,
  ErrorResponse,
  ExtensionSettings,
  ServerProfile,
} from '../shared/types.js';

const $ = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;

const form = $<HTMLFormElement>('server-form');
const formBanner = $<HTMLDivElement>('form-banner');
const srvId = $<HTMLInputElement>('srv-id');
const srvName = $<HTMLInputElement>('srv-name');
const srvUrl = $<HTMLInputElement>('srv-url');
const srvToken = $<HTMLInputElement>('srv-token');
const srvTags = $<HTMLInputElement>('srv-tags');
const srvRehost = $<HTMLInputElement>('srv-rehost');
const btnWebAuth = $<HTMLButtonElement>('btn-web-auth');
const btnLocalDesktop = $<HTMLButtonElement>('btn-local-desktop');
const btnTest = $<HTMLButtonElement>('btn-test');
const btnCancelEdit = $<HTMLButtonElement>('btn-cancel-edit');
const serverList = $<HTMLDivElement>('server-list');
const historyList = $<HTMLDivElement>('history-list');
const btnRefreshHistory = $<HTMLButtonElement>('btn-refresh-history');
const optBrowserFallback = $<HTMLInputElement>('opt-browser-fallback');

let settings: ExtensionSettings;

function setBanner(kind: 'ok' | 'err' | 'warn', message: string): void {
  formBanner.className = `banner banner-${kind}`;
  formBanner.textContent = message;
}

function clearBanner(): void {
  formBanner.className = 'banner hidden';
  formBanner.textContent = '';
}

function resetForm(): void {
  srvId.value = '';
  srvName.value = '';
  srvUrl.value = '';
  srvToken.value = '';
  srvTags.value = '剪藏';
  srvRehost.checked = true;
  btnCancelEdit.classList.add('hidden');
}

function renderServers(): void {
  serverList.innerHTML = '';
  if (settings.servers.length === 0) {
    serverList.className = 'list-empty';
    serverList.textContent = '尚未添加任何 Mica 服务器。';
    return;
  }

  serverList.className = '';
  for (const srv of settings.servers) {
    const row = document.createElement('div');
    row.className = 'item-row';

    const main = document.createElement('div');
    main.className = 'item-main';
    const title = document.createElement('div');
    title.className = 'item-title';
    title.textContent = srv.name;
    if (srv.id === settings.activeServerId) {
      const pill = document.createElement('span');
      pill.className = 'pill';
      pill.textContent = '当前默认';
      title.appendChild(pill);
    }
    const sub = document.createElement('div');
    sub.className = 'item-sub';
    sub.textContent = `${srv.baseUrl} · 默认标签: ${srv.defaultTags.join(', ') || '无'}`;
    main.append(title, sub);

    const actions = document.createElement('div');
    actions.className = 'item-actions';

    if (srv.id !== settings.activeServerId) {
      const btnUse = document.createElement('button');
      btnUse.className = 'btn btn-secondary btn-sm';
      btnUse.textContent = '设为默认';
      btnUse.onclick = async () => {
        settings = await updateSettings((s) => ({ ...s, activeServerId: srv.id }));
        renderServers();
      };
      actions.appendChild(btnUse);
    }

    const btnEdit = document.createElement('button');
    btnEdit.className = 'btn btn-secondary btn-sm';
    btnEdit.textContent = '编辑';
    btnEdit.onclick = () => {
      srvId.value = srv.id;
      srvName.value = srv.name;
      srvUrl.value = srv.baseUrl;
      srvToken.value = srv.token;
      srvTags.value = srv.defaultTags.join(', ');
      srvRehost.checked = srv.rehostImages;
      btnCancelEdit.classList.remove('hidden');
      clearBanner();
      srvName.focus();
    };

    const btnDel = document.createElement('button');
    btnDel.className = 'btn btn-danger btn-sm';
    btnDel.textContent = '删除';
    btnDel.onclick = async () => {
      settings = await deleteServerProfile(srv.id);
      if (srvId.value === srv.id) resetForm();
      renderServers();
    };

    actions.append(btnEdit, btnDel);
    row.append(main, actions);
    serverList.appendChild(row);
  }
}

function renderHistory(items: ClipHistoryItem[]): void {
  historyList.innerHTML = '';
  if (items.length === 0) {
    historyList.className = 'list-empty';
    historyList.textContent = '暂无剪藏记录。';
    return;
  }

  historyList.className = '';
  for (const item of items) {
    const row = document.createElement('div');
    row.className = 'item-row';

    const main = document.createElement('div');
    main.className = 'item-main';
    const title = document.createElement('div');
    title.className = 'item-title';
    title.textContent = item.title;

    const pill = document.createElement('span');
    if (item.status === 'done') {
      pill.className = 'pill pill-ok';
      pill.textContent = item.totalImages > 0 ? `图片 ${item.rehostedImages}/${item.totalImages}` : '已完成';
    } else if (item.status === 'rehosting') {
      pill.className = 'pill';
      pill.textContent = `转存中 ${item.rehostedImages}/${item.totalImages}`;
    } else if (item.status === 'partial') {
      pill.className = 'pill pill-warn';
      pill.textContent = `部分失败 (${item.rehostedImages}/${item.totalImages})`;
    } else {
      pill.className = 'pill pill-warn';
      pill.textContent = item.status;
    }
    title.appendChild(pill);

    const sub = document.createElement('div');
    sub.className = 'item-sub';
    const when = new Date(item.createdAt).toLocaleString();
    sub.textContent = `${when} · ${item.workspaceName || item.workspaceId} · ${item.sourceUrl}`;
    main.append(title, sub);

    const actions = document.createElement('div');
    actions.className = 'item-actions';

    if (item.failedImages.length > 0) {
      const retryBtn = document.createElement('button');
      retryBtn.className = 'btn btn-secondary btn-sm';
      retryBtn.textContent = `重试 ${item.failedImages.length} 张图`;
      retryBtn.onclick = async () => {
        retryBtn.disabled = true;
        retryBtn.textContent = '重试中…';
        try {
          await sendRuntimeMessage({ type: 'RETRY_FAILED_IMAGES', payload: { historyId: item.id } });
          settings = await loadSettings();
          renderHistory(settings.history);
        } catch (err) {
          setBanner('err', err instanceof Error ? err.message : String(err));
        }
      };
      actions.appendChild(retryBtn);
    }

    row.append(main, actions);
    historyList.appendChild(row);
  }
}

async function ensurePermissionForUrl(url: string): Promise<boolean> {
  const pattern = originPatternFromUrl(url);
  if (!pattern) throw new Error('无效的服务器 URL');
  const granted = await requestOriginPermission(pattern);
  if (!granted) {
    throw new Error(`未获得浏览器访问 ${pattern} 的权限，请在弹窗中点击允许。`);
  }
  return true;
}

async function testCurrentForm(): Promise<void> {
  clearBanner();
  btnTest.disabled = true;
  btnTest.textContent = '正在测试…';
  try {
    const cleanUrl = normalizeBaseUrl(srvUrl.value);
    await ensurePermissionForUrl(cleanUrl);
    const res = await sendRuntimeMessage<
      { ok: true; version: string; authValid?: boolean; userEmail?: string } | ErrorResponse
    >({
      type: 'CHECK_SERVER_HEALTH',
      payload: { baseUrl: cleanUrl, token: srvToken.value.trim() },
    });
    if (!res.ok) throw new Error(res.error);
    const who = res.userEmail ? ` · 登录身份：${res.userEmail}` : '';
    setBanner('ok', `连接成功！服务器版本：${res.version}${who}`);
  } catch (err) {
    setBanner('err', err instanceof Error ? err.message : String(err));
  } finally {
    btnTest.disabled = false;
    btnTest.textContent = '测试连接与令牌';
  }
}

form.addEventListener('submit', async (e) => {
  e.preventDefault();
  clearBanner();
  try {
    const cleanUrl = normalizeBaseUrl(srvUrl.value);
    const token = srvToken.value.trim();
    if (!token) throw new Error('请填写 API 令牌（PAT）');
    await ensurePermissionForUrl(cleanUrl);

    const existing = settings.servers.find((s) => s.id === srvId.value);
    const profile: ServerProfile = {
      id: srvId.value || `srv_${Date.now().toString(36)}`,
      name: srvName.value.trim() || new URL(cleanUrl).host,
      baseUrl: cleanUrl,
      token,
      defaultWorkspaceId: existing?.defaultWorkspaceId,
      defaultFolderId: existing?.defaultFolderId ?? null,
      defaultTags: srvTags.value
        .split(/[,，]/)
        .map((s) => s.trim())
        .filter(Boolean),
      rehostImages: srvRehost.checked,
    };

    settings = await upsertServerProfile(profile);
    resetForm();
    renderServers();
    setBanner('ok', `已保存服务器「${profile.name}」并完成域名权限授权。`);
  } catch (err) {
    setBanner('err', err instanceof Error ? err.message : String(err));
  }
});

btnWebAuth.addEventListener('click', async () => {
  clearBanner();
  try {
    const cleanUrl = normalizeBaseUrl(srvUrl.value || 'https://mica.cloudcele.com');
    srvUrl.value = cleanUrl;
    await ensurePermissionForUrl(cleanUrl);
    const res = await sendRuntimeMessage<{ ok: true; tabId: number } | ErrorResponse>({
      type: 'START_WEB_AUTH',
      payload: { baseUrl: cleanUrl, name: srvName.value.trim() || undefined },
    });
    if (!res.ok) throw new Error(res.error);
    setBanner('ok', '已打开 Mica 授权确认页：请在新标签页点击「确认授权并连接」，完成后本页将自动更新。');
    const poll = setInterval(async () => {
      const latest = await loadSettings();
      if (latest.servers.some((s) => s.baseUrl === cleanUrl)) {
        clearInterval(poll);
        settings = latest;
        renderServers();
        setBanner('ok', `已完成一键授权并添加服务器「${cleanUrl}」！`);
      }
    }, 1500);
    setTimeout(() => clearInterval(poll), 120000);
  } catch (err) {
    setBanner('err', err instanceof Error ? err.message : String(err));
  }
});

btnLocalDesktop.addEventListener('click', () => {
  clearBanner();
  srvName.value = '本地桌面端 (离线库)';
  srvUrl.value = 'http://127.0.0.1:27124';
  srvToken.focus();
  setBanner('warn', '请在 Mica 桌面端「设置 → 浏览器剪藏本地桥接」开启服务并复制配对令牌粘贴到下方，然后点击保存。');
});

btnTest.addEventListener('click', () => void testCurrentForm());
btnCancelEdit.addEventListener('click', () => {
  resetForm();
  clearBanner();
});

btnRefreshHistory.addEventListener('click', async () => {
  settings = await loadSettings();
  renderHistory(settings.history);
});

optBrowserFallback.addEventListener('change', async () => {
  if (optBrowserFallback.checked) {
    const ok = await requestOriginPermission('https://*/*');
    if (!ok) {
      optBrowserFallback.checked = false;
      setBanner('warn', '未授予按需跨域抓图权限，将继续使用默认的服务端转存模式。');
      return;
    }
  }
  const allowBrowserImageFallback = optBrowserFallback.checked;
  settings = await updateSettings((s) => ({ ...s, allowBrowserImageFallback }));
});

async function init(): Promise<void> {
  settings = await loadSettings();
  optBrowserFallback.checked = settings.allowBrowserImageFallback;
  renderServers();
  renderHistory(settings.history);
}

void init();
