/**
 * Two-stage asynchronous clipping pipeline:
 *   Stage 1 — Immediate `POST .../documents/import/markdown` (returns in <500ms)
 *   Stage 2 — Background concurrent image rehosting:
 *             Channel A (server-side SSRF-guarded empty-Referer fetch, works
 *             out-of-the-box for WeChat `mmbiz.qpic.cn` with zero extra browser
 *             permissions) -> Channel B (optional browser-side fetch + raw bytes
 *             upload fallback for intranet / auth-gated / unreachable CDNs).
 */

import {
  deriveImageFileName,
  importDocumentMarkdown,
  normalizeBaseUrl,
  rehostImageViaBytes,
  rehostImageViaServer,
  type FetchLike,
} from '../shared/mica-api.js';
import type {
  ClipHistoryItem,
  FailedImageRecord,
  ImageBlockRef,
  SaveClipRequest,
  ServerProfile,
} from '../shared/types.js';

const REHOST_CONCURRENCY = 4;

export interface PipelineDeps {
  fetchImpl?: FetchLike;
  onHistoryUpdate?: (item: ClipHistoryItem) => Promise<void> | void;
  now?: () => Date;
  randomId?: () => string;
}

export interface RehostBatchOptions {
  server: Pick<ServerProfile, 'baseUrl' | 'token'>;
  workspaceId: string;
  documentId: string;
  blocks: ImageBlockRef[];
  allowBrowserFallback: boolean;
  fetchImpl?: FetchLike;
  onItemSettled?: (rehostedDelta: number, failed?: FailedImageRecord) => Promise<void> | void;
}

async function fetchImageBytesInBrowser(
  url: string,
  fetchImpl: FetchLike,
): Promise<{ bytes: Uint8Array; fileName: string }> {
  const res = await fetchImpl(url, {
    method: 'GET',
    referrerPolicy: 'no-referrer',
    credentials: 'omit',
  });
  if (!res.ok) {
    throw new Error(`浏览器抓取失败 HTTP ${res.status}`);
  }
  const ct = res.headers.get('content-type') || '';
  if (ct && !ct.toLowerCase().startsWith('image/') && !ct.toLowerCase().startsWith('application/octet-stream')) {
    throw new Error(`非图片响应类型: ${ct}`);
  }
  const buf = await res.arrayBuffer();
  if (buf.byteLength === 0) {
    throw new Error('图片内容为空');
  }
  return {
    bytes: new Uint8Array(buf),
    fileName: deriveImageFileName(url, ct),
  };
}

export async function rehostImageBatch(opts: RehostBatchOptions): Promise<{
  rehosted: number;
  failed: FailedImageRecord[];
}> {
  const fetchImpl = opts.fetchImpl ?? fetch;
  const queue = [...opts.blocks];
  let rehosted = 0;
  const failed: FailedImageRecord[] = [];

  async function worker(): Promise<void> {
    while (queue.length > 0) {
      const next = queue.shift();
      if (!next) return;

      try {
        // Channel A: server-side fetch (no third-party Referer, SSRF-guarded).
        await rehostImageViaServer(
          opts.server,
          opts.workspaceId,
          opts.documentId,
          next.blockId,
          next.url,
          fetchImpl,
        );
        rehosted += 1;
        await opts.onItemSettled?.(1);
        continue;
      } catch (serverErr) {
        if (!opts.allowBrowserFallback) {
          const rec: FailedImageRecord = {
            blockId: next.blockId,
            url: next.url,
            error: serverErr instanceof Error ? serverErr.message : String(serverErr),
          };
          failed.push(rec);
          await opts.onItemSettled?.(0, rec);
          continue;
        }

        // Channel B: browser-side fetch + raw bytes upload fallback.
        try {
          const { bytes, fileName } = await fetchImageBytesInBrowser(next.url, fetchImpl);
          await rehostImageViaBytes(
            opts.server,
            opts.workspaceId,
            opts.documentId,
            next.blockId,
            fileName,
            bytes,
            fetchImpl,
          );
          rehosted += 1;
          await opts.onItemSettled?.(1);
        } catch (browserErr) {
          const serverMsg = serverErr instanceof Error ? serverErr.message : String(serverErr);
          const browserMsg = browserErr instanceof Error ? browserErr.message : String(browserErr);
          const rec: FailedImageRecord = {
            blockId: next.blockId,
            url: next.url,
            error: `服务端(${serverMsg}); 浏览器回退(${browserMsg})`,
          };
          failed.push(rec);
          await opts.onItemSettled?.(0, rec);
        }
      }
    }
  }

  const workerCount = Math.min(REHOST_CONCURRENCY, Math.max(1, queue.length));
  await Promise.all(Array.from({ length: workerCount }, () => worker()));
  return { rehosted, failed };
}

export function buildMicaOpenUrl(baseUrl: string): string {
  return normalizeBaseUrl(baseUrl);
}

export async function runClipStage1AndScheduleStage2(
  server: ServerProfile,
  req: SaveClipRequest,
  allowBrowserFallback: boolean,
  deps: PipelineDeps = {},
): Promise<{
  historyItem: ClipHistoryItem;
  openUrl: string;
  stage2Promise: Promise<ClipHistoryItem>;
}> {
  const fetchImpl = deps.fetchImpl ?? fetch;
  const now = deps.now ?? (() => new Date());
  const historyId = deps.randomId?.() ?? `clip_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;

  const imported = await importDocumentMarkdown(
    server,
    req.workspaceId,
    {
      name: req.title,
      parentViewId: req.parentFolderId,
      markdown: req.markdown,
      icon: req.icon,
    },
    fetchImpl,
  );

  const shouldRehost = req.rehostImages && imported.imageBlocks.length > 0;
  let current: ClipHistoryItem = {
    id: historyId,
    createdAt: now().toISOString(),
    serverId: server.id,
    serverBaseUrl: normalizeBaseUrl(server.baseUrl),
    workspaceId: req.workspaceId,
    workspaceName: req.workspaceName,
    documentId: imported.documentId,
    viewId: imported.viewId,
    title: req.title,
    sourceUrl: req.sourceUrl,
    totalImages: imported.imageBlocks.length,
    rehostedImages: 0,
    failedImages: [],
    status: shouldRehost ? 'rehosting' : 'done',
  };

  await deps.onHistoryUpdate?.(current);

  const stage2Promise = shouldRehost
    ? (async () => {
        const result = await rehostImageBatch({
          server,
          workspaceId: req.workspaceId,
          documentId: imported.documentId,
          blocks: imported.imageBlocks,
          allowBrowserFallback,
          fetchImpl,
          onItemSettled: async (delta, failedRec) => {
            current = {
              ...current,
              rehostedImages: current.rehostedImages + delta,
              failedImages: failedRec ? [...current.failedImages, failedRec] : current.failedImages,
            };
            await deps.onHistoryUpdate?.(current);
          },
        });
        current = {
          ...current,
          rehostedImages: result.rehosted,
          failedImages: result.failed,
          status: result.failed.length > 0 ? 'partial' : 'done',
        };
        await deps.onHistoryUpdate?.(current);
        return current;
      })()
    : Promise.resolve(current);

  return {
    historyItem: current,
    openUrl: buildMicaOpenUrl(server.baseUrl),
    stage2Promise,
  };
}
