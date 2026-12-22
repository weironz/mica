import assert from 'node:assert/strict';
import test from 'node:test';

import { buildFolderOptions, deriveImageFileName } from '../dist/test-bundle/micaApi.js';
import { runClipStage1AndScheduleStage2 } from '../dist/test-bundle/pipeline.js';

test('buildFolderOptions enforces folder-only container invariant and computes tree metadata', () => {
  const options = buildFolderOptions([
    { id: 'f-inbox', workspace_id: 'w1', parent_view_id: null, object_id: 'o1', object_type: 'folder', name: '剪藏箱', position: 'a' },
    { id: 'f-sub', workspace_id: 'w1', parent_view_id: 'f-inbox', object_id: 'o2', object_type: 'folder', name: '公众号', position: 'a' },
    { id: 'p-leaf', workspace_id: 'w1', parent_view_id: 'f-inbox', object_id: 'o3', object_type: 'document', name: '普通页面', position: 'b' },
    { id: 'f-del', workspace_id: 'w1', parent_view_id: null, object_id: 'o4', object_type: 'folder', name: '已删除目录', is_deleted: true },
  ]);

  assert.deepEqual(
    options.map((f) => ({
      id: f.id,
      depth: f.depth,
      path: f.pathLabel,
      hasChildren: f.hasChildren,
      pageCount: f.pageCount,
    })),
    [
      { id: 'f-inbox', depth: 0, path: '剪藏箱', hasChildren: true, pageCount: 1 },
      { id: 'f-sub', depth: 1, path: '剪藏箱 / 公众号', hasChildren: false, pageCount: 0 },
    ],
  );
});

test('deriveImageFileName infers extension from Content-Type, wx_fmt, and WeChat mmbiz path', () => {
  assert.match(deriveImageFileName('https://mmbiz.qpic.cn/sz_mmbiz_png/abc/640', 'image/png'), /\.png$/);
  assert.match(deriveImageFileName('https://mmbiz.qpic.cn/sz_mmbiz_jpg/abc/640?wx_fmt=jpeg', null), /\.jpg$/);
  assert.match(deriveImageFileName('https://mmbiz.qpic.cn/sz_mmbiz_png/abc/640?from=appmsg', null), /\.png$/);
});

test('two-stage pipeline creates page immediately and rehosts via Channel A -> Channel B fallback', async () => {
  const calls = [];
  const server = {
    id: 'srv1',
    name: 'Mica',
    baseUrl: 'https://mica.example.com',
    token: 'pat_secret',
    defaultTags: ['剪藏'],
    rehostImages: true,
  };

  const mockFetch = async (url, init = {}) => {
    const u = String(url);
    calls.push({ url: u, method: init.method, hasBody: Boolean(init.body) });

    if (u.endsWith('/documents/import/markdown')) {
      const payload = JSON.parse(String(init.body));
      assert.equal(payload.icon, '🔖');
      return new Response(
        JSON.stringify({
          document: { id: 'doc-1' },
          view: { id: 'view-1' },
          snapshot: {
            payload: {
              blocks: [
                { id: 'blk-wx', kind: 'image', data: { url: 'https://mmbiz.qpic.cn/sz_mmbiz_png/ok/640' } },
                { id: 'blk-cdn', kind: 'image', data: { url: 'https://intranet.local/private.png' } },
                { id: 'blk-dead', kind: 'image', data: { url: 'https://dead.example.com/404.png' } },
              ],
            },
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }

    // Channel A: WeChat image succeeds via server fetch
    if (u.includes('block_id=blk-wx') && u.includes('source_url=')) {
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    }

    // Channel A: intranet image fails on server -> should trigger Channel B browser fetch + raw upload
    if (u.includes('block_id=blk-cdn') && u.includes('source_url=')) {
      return new Response(JSON.stringify({ message: 'unreachable from server' }), { status: 400 });
    }
    if (u === 'https://intranet.local/private.png') {
      return new Response(new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]), {
        status: 200,
        headers: { 'Content-Type': 'image/png' },
      });
    }
    if (u.includes('block_id=blk-cdn') && u.includes('file_name=')) {
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    }

    // Dead image fails both Channel A and Channel B -> recorded in failedImages without crashing
    if (u.includes('block_id=blk-dead') && u.includes('source_url=')) {
      return new Response(JSON.stringify({ message: '404' }), { status: 400 });
    }
    if (u === 'https://dead.example.com/404.png') {
      return new Response('not found', { status: 404 });
    }

    throw new Error(`Unexpected fetch: ${u}`);
  };

  const historySnapshots = [];
  const { historyItem, stage2Promise } = await runClipStage1AndScheduleStage2(
    server,
    {
      serverId: server.id,
      workspaceId: 'ws-1',
      workspaceName: '知识库',
      parentFolderId: 'f-inbox',
      title: '测试剪藏',
      icon: '🔖',
      sourceUrl: 'https://mp.weixin.qq.com/s?__biz=1',
      markdown: '# Hello',
      rehostImages: true,
    },
    true,
    {
      fetchImpl: mockFetch,
      onHistoryUpdate: (item) => historySnapshots.push(item),
      randomId: () => 'hist-1',
    },
  );

  // Stage 1 returns immediately while Stage 2 is still running
  assert.equal(historyItem.status, 'rehosting');
  assert.equal(historyItem.totalImages, 3);

  const finalItem = await stage2Promise;
  assert.equal(finalItem.status, 'partial');
  assert.equal(finalItem.rehostedImages, 2);
  assert.equal(finalItem.failedImages.length, 1);
  assert.equal(finalItem.failedImages[0].blockId, 'blk-dead');
  assert.ok(historySnapshots.length >= 2);
  assert.ok(calls.some((c) => c.url.includes('block_id=blk-cdn') && c.url.includes('file_name=')));
});
