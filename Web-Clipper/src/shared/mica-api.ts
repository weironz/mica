/**
 * Thin HTTP client for Mica API Server endpoints used by Web Clipper.
 * Supports dependency-injected `fetchImpl` for deterministic unit tests.
 */

import type {
  FolderOption,
  ImageBlockRef,
  ServerProfile,
  ViewSummary,
  WorkspaceSummary,
} from './types.js';

export type FetchLike = typeof fetch;

export function normalizeBaseUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) throw new Error('请填写 Mica 服务器地址');
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error('服务器地址格式无效，请以 https:// 或 http:// 开头');
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('服务器地址仅支持 http:// 或 https://');
  }
  return parsed.origin + parsed.pathname.replace(/\/+$/, '');
}

async function parseErrorMessage(res: Response): Promise<string> {
  try {
    const data = (await res.json()) as { message?: string; code?: string };
    if (data?.message) return `${res.status}: ${data.message}`;
  } catch {
    // ignore JSON parse failure
  }
  return `HTTP ${res.status} ${res.statusText || ''}`.trim();
}

function authHeaders(token: string, extra?: Record<string, string>): Record<string, string> {
  return {
    Authorization: `Bearer ${token.trim()}`,
    ...extra,
  };
}

export async function checkServerHealth(
  baseUrl: string,
  token?: string,
  fetchImpl: FetchLike = fetch,
): Promise<{ version: string; authValid?: boolean; userEmail?: string }> {
  const cleanUrl = normalizeBaseUrl(baseUrl);
  const healthRes = await fetchImpl(`${cleanUrl}/api/health`, { method: 'GET' });
  if (!healthRes.ok) {
    throw new Error(`健康检查失败（${await parseErrorMessage(healthRes)}）`);
  }
  const health = (await healthRes.json()) as { version?: string; status?: string };
  const version = health.version || health.status || 'ok';

  if (!token?.trim()) {
    return { version };
  }

  const meRes = await fetchImpl(`${cleanUrl}/api/auth/me`, {
    method: 'GET',
    headers: authHeaders(token),
  });
  if (!meRes.ok) {
    throw new Error(`令牌验证失败（${await parseErrorMessage(meRes)}）`);
  }
  const me = (await meRes.json()) as { user?: { email?: string }; email?: string };
  return {
    version,
    authValid: true,
    userEmail: me.user?.email ?? me.email,
  };
}

export async function listWorkspaces(
  server: Pick<ServerProfile, 'baseUrl' | 'token'>,
  fetchImpl: FetchLike = fetch,
): Promise<WorkspaceSummary[]> {
  const baseUrl = normalizeBaseUrl(server.baseUrl);
  const res = await fetchImpl(`${baseUrl}/api/workspaces`, {
    method: 'GET',
    headers: authHeaders(server.token),
  });
  if (!res.ok) {
    throw new Error(`获取工作区失败（${await parseErrorMessage(res)}）`);
  }
  const data = (await res.json()) as { workspaces?: WorkspaceSummary[] } | WorkspaceSummary[];
  if (Array.isArray(data)) return data;
  return Array.isArray(data.workspaces) ? data.workspaces : [];
}

/**
 * Mica invariant: `folder` is the ONLY container, `page` is a leaf.
 * Filters `/views` strictly to live folders and produces an indented tree list.
 */
export function buildFolderOptions(views: ViewSummary[]): FolderOption[] {
  const liveViews = views.filter((v) => !v.is_deleted);
  const folders = liveViews.filter((v) => v.object_type === 'folder');
  const byParent = new Map<string | null, ViewSummary[]>();
  const pageCountByParent = new Map<string, number>();
  const idSet = new Set(folders.map((f) => f.id));

  for (const view of liveViews) {
    if (view.object_type !== 'folder' && view.parent_view_id && idSet.has(view.parent_view_id)) {
      pageCountByParent.set(view.parent_view_id, (pageCountByParent.get(view.parent_view_id) ?? 0) + 1);
    }
  }

  for (const folder of folders) {
    const parentKey = folder.parent_view_id && idSet.has(folder.parent_view_id) ? folder.parent_view_id : null;
    const list = byParent.get(parentKey) ?? [];
    list.push(folder);
    byParent.set(parentKey, list);
  }

  for (const list of byParent.values()) {
    list.sort((a, b) => (a.position ?? '').localeCompare(b.position ?? '') || a.name.localeCompare(b.name));
  }

  const out: FolderOption[] = [];
  const visited = new Set<string>();

  function walk(parentId: string | null, depth: number, prefix: string[]): void {
    const children = byParent.get(parentId) ?? [];
    for (const child of children) {
      if (visited.has(child.id)) continue;
      visited.add(child.id);
      const label = child.name.trim() || '未命名文件夹';
      const trail = [...prefix, label];
      const subFolders = byParent.get(child.id) ?? [];
      out.push({
        id: child.id,
        name: label,
        icon: child.icon ?? null,
        parentId,
        depth,
        pathLabel: trail.join(' / '),
        hasChildren: subFolders.length > 0,
        pageCount: pageCountByParent.get(child.id) ?? 0,
      });
      walk(child.id, depth + 1, trail);
    }
  }

  walk(null, 0, []);
  return out;
}

export async function listFolders(
  server: Pick<ServerProfile, 'baseUrl' | 'token'>,
  workspaceId: string,
  fetchImpl: FetchLike = fetch,
): Promise<FolderOption[]> {
  const baseUrl = normalizeBaseUrl(server.baseUrl);
  const res = await fetchImpl(`${baseUrl}/api/workspaces/${encodeURIComponent(workspaceId)}/views`, {
    method: 'GET',
    headers: authHeaders(server.token),
  });
  if (!res.ok) {
    throw new Error(`获取目录树失败（${await parseErrorMessage(res)}）`);
  }
  const data = (await res.json()) as { views?: ViewSummary[] } | ViewSummary[];
  const views = Array.isArray(data) ? data : Array.isArray(data.views) ? data.views : [];
  return buildFolderOptions(views);
}

interface SnapshotBlock {
  id?: string;
  kind?: string;
  data?: {
    url?: string;
    src?: string;
    file_id?: string;
  };
}

export function extractExternalImageBlocks(snapshotPayload: unknown): ImageBlockRef[] {
  if (!snapshotPayload || typeof snapshotPayload !== 'object') return [];
  const blocks = (snapshotPayload as { blocks?: SnapshotBlock[] }).blocks;
  if (!Array.isArray(blocks)) return [];
  const refs: ImageBlockRef[] = [];
  for (const block of blocks) {
    if (block?.kind !== 'image' || typeof block.id !== 'string') continue;
    if (block.data?.file_id && block.data.file_id.trim()) continue;
    const rawUrl = (block.data?.url || block.data?.src || '').trim();
    if (/^https?:\/\//i.test(rawUrl)) {
      refs.push({ blockId: block.id, url: rawUrl });
    }
  }
  return refs;
}

export async function importDocumentMarkdown(
  server: Pick<ServerProfile, 'baseUrl' | 'token'>,
  workspaceId: string,
  input: {
    name: string;
    parentViewId: string | null;
    markdown: string;
    icon?: string;
  },
  fetchImpl: FetchLike = fetch,
): Promise<{
  documentId: string;
  viewId: string;
  imageBlocks: ImageBlockRef[];
}> {
  const baseUrl = normalizeBaseUrl(server.baseUrl);
  const body: Record<string, unknown> = {
    name: input.name.trim() || '未命名剪藏',
    markdown: input.markdown,
  };
  if (input.parentViewId) {
    body.parent_view_id = input.parentViewId;
  }
  if (input.icon?.trim()) {
    body.icon = input.icon.trim();
  }

  const res = await fetchImpl(
    `${baseUrl}/api/workspaces/${encodeURIComponent(workspaceId)}/documents/import/markdown`,
    {
      method: 'POST',
      headers: authHeaders(server.token, { 'Content-Type': 'application/json' }),
      body: JSON.stringify(body),
    },
  );
  if (!res.ok) {
    throw new Error(`创建页面失败（${await parseErrorMessage(res)}）`);
  }
  const data = (await res.json()) as {
    document: { id: string };
    view: { id: string };
    snapshot?: { payload?: unknown };
  };
  return {
    documentId: data.document.id,
    viewId: data.view.id,
    imageBlocks: extractExternalImageBlocks(data.snapshot?.payload),
  };
}

/**
 * Channel A (default least-privilege): ask Mica server to fetch the image URL
 * directly (no third-party Referer, SSRF-guarded, SHA-256 deduplicated) and
 * atomically update the image block. Works out-of-the-box for WeChat
 * `mmbiz.qpic.cn` images.
 */
export async function rehostImageViaServer(
  server: Pick<ServerProfile, 'baseUrl' | 'token'>,
  workspaceId: string,
  documentId: string,
  blockId: string,
  sourceUrl: string,
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  const baseUrl = normalizeBaseUrl(server.baseUrl);
  const qs = new URLSearchParams({
    block_id: blockId,
    source_url: sourceUrl,
  });
  const res = await fetchImpl(
    `${baseUrl}/api/workspaces/${encodeURIComponent(workspaceId)}/documents/${encodeURIComponent(documentId)}/rehost-image?${qs.toString()}`,
    {
      method: 'POST',
      headers: authHeaders(server.token),
    },
  );
  if (!res.ok) {
    throw new Error(await parseErrorMessage(res));
  }
}

/**
 * Channel B (fallback): browser extension fetches image bytes directly and
 * uploads raw bytes to Mica's `rehost-image` endpoint.
 */
export async function rehostImageViaBytes(
  server: Pick<ServerProfile, 'baseUrl' | 'token'>,
  workspaceId: string,
  documentId: string,
  blockId: string,
  fileName: string,
  bytes: Uint8Array,
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  const baseUrl = normalizeBaseUrl(server.baseUrl);
  const qs = new URLSearchParams({
    block_id: blockId,
    file_name: fileName,
  });
  const bodyBuffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer;
  const res = await fetchImpl(
    `${baseUrl}/api/workspaces/${encodeURIComponent(workspaceId)}/documents/${encodeURIComponent(documentId)}/rehost-image?${qs.toString()}`,
    {
      method: 'POST',
      headers: authHeaders(server.token, { 'Content-Type': 'application/octet-stream' }),
      body: bodyBuffer,
    },
  );
  if (!res.ok) {
    throw new Error(await parseErrorMessage(res));
  }
}

export function deriveImageFileName(url: string, contentType?: string | null): string {
  const ct = (contentType || '').split(';')[0]?.trim().toLowerCase() ?? '';
  const mimeExtMap: Record<string, string> = {
    'image/png': 'png',
    'image/jpeg': 'jpg',
    'image/jpg': 'jpg',
    'image/webp': 'webp',
    'image/gif': 'gif',
    'image/svg+xml': 'svg',
    'image/avif': 'avif',
  };
  let ext = mimeExtMap[ct];

  if (!ext) {
    try {
      const parsed = new URL(url);
      const wxFmt = parsed.searchParams.get('wx_fmt')?.toLowerCase();
      if (wxFmt && /^[a-z0-9]{2,5}$/.test(wxFmt)) {
        ext = wxFmt === 'jpeg' ? 'jpg' : wxFmt;
      } else if (/mmbiz_png/i.test(parsed.pathname)) {
        ext = 'png';
      } else if (/mmbiz_jpg|mmbiz_jpeg/i.test(parsed.pathname)) {
        ext = 'jpg';
      } else if (/mmbiz_gif/i.test(parsed.pathname)) {
        ext = 'gif';
      } else {
        const m = parsed.pathname.match(/\.([a-z0-9]{2,5})$/i);
        if (m?.[1]) ext = m[1].toLowerCase();
      }
    } catch {
      // fallback below
    }
  }

  return `clip-${Date.now()}.${ext || 'png'}`;
}
