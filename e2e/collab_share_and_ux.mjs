import assert from 'node:assert/strict';
import http from 'node:http';
import { expect } from '@playwright/test';

async function fillTestInput(page, testId, value) {
  const host = page.locator(`[data-testid="${testId}"]`);
  await host.waitFor({ state: 'visible', timeout: 20000 });
  const field = host.locator('input, textarea').first();
  if ((await field.count()) > 0) {
    await field.click();
    await field.fill(value);
  } else {
    await host.click();
    await page.keyboard.press('Control+A');
    await page.keyboard.type(value);
  }
}

async function readInputValue(page, testId) {
  const host = page.locator(`[data-testid="${testId}"]`);
  const field = host.locator('input, textarea').first();
  if ((await field.count()) > 0) {
    return field.inputValue();
  }
  return host.innerText();
}

async function waitForSyncBadge(page, timeoutMs = 20000) {
  await page
    .locator('[data-testid="ed-sync-status-synced"]')
    .waitFor({ state: 'visible', timeout: timeoutMs });
}

async function firstWorkspaceId(base, headers) {
  const resp = await fetch(`${base}/api/workspaces`, { headers });
  assert(resp.ok, `list workspaces failed: HTTP ${resp.status}`);
  const data = await resp.json();
  const list = Array.isArray(data) ? data : (data.workspaces || []);
  assert(list.length > 0, 'expected at least one workspace');
  return list[0].id;
}

async function readIdbDocs(page) {
  return page.evaluate(async () => {
    return new Promise((resolve) => {
      const req = indexedDB.open('mica_sync_v1', 1);
      req.onerror = () => resolve({ entries: [] });
      req.onsuccess = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains('docs')) {
          db.close();
          resolve({ entries: [] });
          return;
        }
        const tx = db.transaction('docs', 'readonly');
        const store = tx.objectStore('docs');
        const keysReq = store.getAllKeys();
        const valsReq = store.getAll();
        tx.oncomplete = () => {
          const keys = keysReq.result || [];
          const vals = valsReq.result || [];
          db.close();
          resolve({
            entries: keys.map((k, i) => ({ key: String(k), value: String(vals[i] ?? '') })),
          });
        };
        tx.onerror = () => {
          db.close();
          resolve({ entries: [] });
        };
      };
    });
  });
}

function startMockOpenAiSseServer() {
  const server = http.createServer((req, res) => {
    if (req.method === 'GET' && req.url?.includes('/models')) {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ object: 'list', data: [{ id: 'mock-gpt', object: 'model' }] }));
      return;
    }
    if (req.method === 'POST' && req.url?.includes('/chat/completions')) {
      let body = '';
      req.on('data', (chunk) => {
        body += chunk;
      });
      req.on('end', () => {
        let parsed = {};
        try {
          parsed = JSON.parse(body);
        } catch {}
        if (parsed.stream) {
          res.writeHead(200, {
            'Content-Type': 'text/event-stream; charset=utf-8',
            'Cache-Control': 'no-cache',
            Connection: 'keep-alive',
          });
          const chunks = ['MOCK-AI-', 'STREAM-', 'OK 协作流式生成通过'];
          let idx = 0;
          const sendNext = () => {
            if (idx < chunks.length) {
              const payload = JSON.stringify({
                id: 'chatcmpl-e2e',
                object: 'chat.completion.chunk',
                choices: [{ index: 0, delta: { content: chunks[idx] }, finish_reason: null }],
              });
              res.write(`data: ${payload}\n\n`);
              idx += 1;
              setTimeout(sendNext, 25);
            } else {
              res.write(
                `data: ${JSON.stringify({
                  id: 'chatcmpl-e2e',
                  object: 'chat.completion.chunk',
                  choices: [{ index: 0, delta: {}, finish_reason: 'stop' }],
                })}\n\n`,
              );
              res.write('data: [DONE]\n\n');
              res.end();
            }
          };
          sendNext();
        } else {
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(
            JSON.stringify({
              id: 'chatcmpl-e2e',
              object: 'chat.completion',
              choices: [
                {
                  index: 0,
                  message: { role: 'assistant', content: 'MOCK-AI-STREAM-OK 协作流式生成通过' },
                  finish_reason: 'stop',
                },
              ],
            }),
          );
        }
      });
      return;
    }
    res.writeHead(404);
    res.end('not found');
  });

  return new Promise((resolve, reject) => {
    server.on('error', reject);
    server.listen(0, '0.0.0.0', () => {
      const addr = server.address();
      resolve({ server, port: addr.port });
    });
  });
}

async function resolveReachableMockBaseUrl(base, headers, port) {
  const candidates = ['127.0.0.1', 'host.docker.internal', '172.17.0.1'];
  for (const host of candidates) {
    const candidateUrl = `http://${host}:${port}/v1`;
    const probe = await fetch(`${base}/api/ai/models`, {
      method: 'POST',
      headers,
      body: JSON.stringify({
        provider: 'openai',
        base_url: candidateUrl,
        api_key: 'sk-e2e-mock-key',
      }),
    }).catch(() => null);
    if (probe && probe.ok) {
      return candidateUrl;
    }
  }
  return `http://127.0.0.1:${port}/v1`;
}

/**
 * [14] Folder public sharing `/s/{token}`:
 * left directory tree, `?view=db&status=...` readonly DB filter, subpage
 * sticky right TOC `#sec-1`, strict subtree 404 isolation, and revoke 404.
 */
async function verifyFolderPublicSharing(browser, opts, headers) {
  console.log('==> [14] Folder public sharing /s/{token} (tree, readonly DB, right TOC, subtree 404)...');
  const wsId = await firstWorkspaceId(opts.base, headers);
  const stamp = Date.now();
  const folderName = `公开目录-${stamp}`;

  const fResp = await fetch(`${opts.base}/api/workspaces/${wsId}/folders`, {
    method: 'POST',
    headers,
    body: JSON.stringify({ name: folderName }),
  });
  assert(fResp.ok, `create shared folder failed: HTTP ${fResp.status}`);
  const fData = await fResp.json();
  const folderId = fData.view?.id || fData.id;
  assert(folderId, `missing folder view id: ${JSON.stringify(fData)}`);

  const importUrl = `${opts.base}/api/workspaces/${wsId}/documents/import/markdown`;
  const p1Resp = await fetch(importUrl, {
    method: 'POST',
    headers,
    body: JSON.stringify({
      name: `Q4路线图-${stamp}`,
      parent_view_id: folderId,
      markdown:
        '---\nstatus: 进行中\ntags:\n  - 架构\n---\n\n# Q4 路线图\n\n## 背景目标\n\n核心目标说明。\n\n### 核心里程碑\n\n验收通过。\n',
    }),
  });
  assert(p1Resp.ok, `import folder subpage 1 failed: HTTP ${p1Resp.status}`);

  const p2Resp = await fetch(importUrl, {
    method: 'POST',
    headers,
    body: JSON.stringify({
      name: `交付清单-${stamp}`,
      parent_view_id: folderId,
      markdown: '---\nstatus: 已完成\n---\n\n已交付项。\n',
    }),
  });
  assert(p2Resp.ok, `import folder subpage 2 failed: HTTP ${p2Resp.status}`);

  const outsideResp = await fetch(importUrl, {
    method: 'POST',
    headers,
    body: JSON.stringify({
      name: `外部私密-${stamp}`,
      markdown: '# 私密草稿\n\n绝不能从文件夹分享页泄漏。\n',
    }),
  });
  assert(outsideResp.ok, `import outside page failed: HTTP ${outsideResp.status}`);
  const outsideData = await outsideResp.json();
  const outsideDocId = outsideData.view?.object_id || outsideData.document?.id;

  const shareResp = await fetch(`${opts.base}/api/workspaces/${wsId}/views/${folderId}/share`, {
    method: 'POST',
    headers,
  });
  assert(shareResp.ok, `create folder share failed: HTTP ${shareResp.status}`);
  const shareData = await shareResp.json();
  assert(shareData.shared && shareData.token, `expected share token, got ${JSON.stringify(shareData)}`);
  const shareUrl = `${opts.base}/s/${shareData.token}`;

  const anonCtx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
  try {
    const page = await anonCtx.newPage();
    await page.goto(shareUrl, { waitUntil: 'domcontentloaded' });
    await expect(page.locator('aside.mica-tree')).toBeVisible({ timeout: 10000 });
    await expect(page.getByText(folderName, { exact: false }).first()).toBeVisible();
    await expect(page.getByText(`Q4路线图-${stamp}`, { exact: false }).first()).toBeVisible();
    await expect(page.getByText(`外部私密-${stamp}`, { exact: false })).toHaveCount(0);

    // Switch to readonly DB mode filtered by status=进行中.
    await page.goto(`${shareUrl}?view=db&status=${encodeURIComponent('进行中')}`, {
      waitUntil: 'domcontentloaded',
    });
    await expect(page.getByText(`Q4路线图-${stamp}`, { exact: false }).first()).toBeVisible();
    await expect(page.locator('table')).toBeVisible();
    await expect(page.locator('table').getByText(`交付清单-${stamp}`, { exact: false })).toHaveCount(0);

    // Click into the subpage and verify sticky right-side TOC (`aside.mica-toc`).
    await page.locator('table a', { hasText: `Q4路线图-${stamp}` }).first().click();
    await expect(page.locator('aside.mica-toc')).toBeVisible({ timeout: 10000 });
    await expect(page.locator('aside.mica-toc a[href="#sec-1"]')).toBeVisible();
    await expect(page.locator('aside.mica-toc').getByText('背景目标')).toBeVisible();
    await expect(page.locator('aside.mica-toc').getByText('核心里程碑')).toBeVisible();

    // Outside-subtree document must return 404.
    const isoResp = await fetch(`${shareUrl}?page=${outsideDocId}`);
    assert.equal(isoResp.status, 404, `outside subtree page must return 404, got ${isoResp.status}`);
  } finally {
    await anonCtx.close();
  }

  // Revoke folder share -> 404.
  const delResp = await fetch(`${opts.base}/api/workspaces/${wsId}/views/${folderId}/share`, {
    method: 'DELETE',
    headers,
  });
  assert(delResp.ok, `revoke folder share failed: HTTP ${delResp.status}`);
  const afterRevoke = await fetch(shareUrl);
  assert.equal(afterRevoke.status, 404, `revoked folder share must return 404, got ${afterRevoke.status}`);
  console.log('    Folder public share tree, readonly DB filter, right TOC, subtree isolation & revoke passed!');
}

/**
 * [15] Multi-user `@mention` notifications unread badge & workspace activity feed.
 */
async function verifyMentionNotificationsAndActivity(browser, opts, aliceHeaders, loginApiHeaders, signInOnPage) {
  console.log('==> [15] Multi-user @mention notifications unread badge & workspace activity feed...');
  const wsId = await firstWorkspaceId(opts.base, aliceHeaders);

  if (!opts.bobEmail || !opts.bobPassword) {
    // Fallback check on single-user instance: verify bell modal + activity tab mount cleanly.
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
    try {
      const page = await ctx.newPage();
      await signInOnPage(page, opts.base, opts.email, opts.password);
      await page.getByTestId('account-menu-btn').click();
      await page.getByTestId('account-menu-notifications-btn').click();
      await expect(page.getByTestId('notifications-panel-modal')).toBeVisible({ timeout: 10000 });
      await page.getByTestId('notif-tab-activity').click();
      await page.getByTestId('notif-close-btn').click();
      await expect(page.getByTestId('notifications-panel-modal')).toHaveCount(0);
    } finally {
      await ctx.close();
    }
    console.log('    Notifications modal & activity tab verified (pass --bob-email for full 2-user @mention test).');
    return;
  }

  const bobHeaders = await loginApiHeaders(opts.base, opts.bobEmail, opts.bobPassword);
  const bobMeResp = await fetch(`${opts.base}/api/auth/me`, { headers: bobHeaders });
  assert(bobMeResp.ok, `GET /api/auth/me for Bob failed: HTTP ${bobMeResp.status}`);
  const bobMe = await bobMeResp.json();
  const bobUserId = bobMe.user?.id || bobMe.id;
  assert(bobUserId, `missing Bob user id: ${JSON.stringify(bobMe)}`);

  // Invite Bob if not yet a member, then accept as Bob.
  const invResp = await fetch(`${opts.base}/api/workspaces/${wsId}/members`, {
    method: 'POST',
    headers: aliceHeaders,
    body: JSON.stringify({ email: opts.bobEmail, role: 'editor' }),
  });
  if (invResp.ok) {
    const recResp = await fetch(`${opts.base}/api/invitations`, { headers: bobHeaders });
    assert(recResp.ok, `Bob list invitations failed: HTTP ${recResp.status}`);
    const recData = await recResp.json();
    const invs = Array.isArray(recData) ? recData : (recData.invitations || []);
    const pending = invs.find((x) => x.workspace_id === wsId);
    if (pending) {
      const acc = await fetch(`${opts.base}/api/invitations/${pending.id}/accept`, {
        method: 'POST',
        headers: bobHeaders,
      });
      assert(acc.ok, `Bob accept invitation failed: HTTP ${acc.status}`);
    }
  } else {
    assert(
      [409, 400].includes(invResp.status),
      `unexpected invite status HTTP ${invResp.status}: ${await invResp.text().catch(() => '')}`,
    );
  }

  // Create a document as Alice and post a comment mentioning `@Bob`.
  const stamp = Date.now();
  const docResp = await fetch(`${opts.base}/api/workspaces/${wsId}/documents/import/markdown`, {
    method: 'POST',
    headers: aliceHeaders,
    body: JSON.stringify({
      name: `评审文档-${stamp}`,
      markdown: '这里是一段待评审的架构方案说明。',
    }),
  });
  assert(docResp.ok, `create doc for mention failed: HTTP ${docResp.status}`);
  const docData = await docResp.json();
  const docId = docData.view?.object_id || docData.document?.id;

  // Fetch outline to obtain the real Yrs block ID for anchoring the comment thread.
  const outResp = await fetch(`${opts.base}/api/workspaces/${wsId}/documents/${docId}/outline`, {
    headers: aliceHeaders,
  });
  assert(outResp.ok, `outline doc for comment failed: HTTP ${outResp.status}`);
  const outData = await outResp.json();
  const anchorBlockId = (outData.block_ids && outData.block_ids[0]) || outData.headings?.[0]?.block_id;
  assert(anchorBlockId, `missing block_id from outline: ${JSON.stringify(outData)}`);

  const cResp = await fetch(`${opts.base}/api/workspaces/${wsId}/documents/${docId}/comments`, {
    method: 'POST',
    headers: aliceHeaders,
    body: JSON.stringify({
      start_block: anchorBlockId,
      start_offset: 0,
      end_block: anchorBlockId,
      end_offset: 4,
      quote: '这里是一',
      body: `请 @Bob 评审架构细节 (${stamp})`,
      mentioned_user_ids: [bobUserId],
    }),
  });
  assert(cResp.ok, `create @mention comment failed: HTTP ${cResp.status} ${await cResp.text().catch(() => '')}`);

  // Open real Chromium as Bob -> verify unread badge, inbox mention, activity tab & mark-all-read!
  const bobCtx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
  try {
    const page = await bobCtx.newPage();
    await signInOnPage(page, opts.base, opts.bobEmail, opts.bobPassword);

    // Ensure Bob is on Alice's workspace (wait briefly for initial notifications fetch
    // before assuming Bob needs to switch away from another workspace).
    const badge = page.getByTestId('notifications-unread-badge');
    const initiallyVisible = await badge
      .waitFor({ state: 'visible', timeout: 5000 })
      .then(() => true)
      .catch(() => false);
    if (!initiallyVisible) {
      const wsBtn = page.getByTestId('workspace-switcher-btn');
      if (await wsBtn.isVisible().catch(() => false)) {
        await wsBtn.click();
        const pop = page.locator('[data-testid="workspace-switcher-popover"]');
        await pop.waitFor({ state: 'visible', timeout: 8000 }).catch(() => {});
        const wsItem = pop.getByText('E2E Workspace', { exact: false }).first();
        if (await wsItem.isVisible().catch(() => false)) {
          await wsItem.click();
          await waitForSyncBadge(page, 15000);
        }
      }
    }

    await expect(badge).toBeVisible({ timeout: 15000 });
    await page.getByTestId('account-menu-btn').click();
    await page.getByTestId('account-menu-notifications-btn').click();
    await expect(page.getByTestId('notifications-panel-modal')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('notif-item-0')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('notif-item-0')).toContainText(String(stamp));

    await page.getByTestId('notif-tab-activity').click();
    await expect(page.getByTestId('activity-item-0')).toBeVisible({ timeout: 10000 });

    await page.getByTestId('notif-tab-inbox').click();
    await page.getByTestId('notif-mark-all-read-btn').click();
    await expect(badge).toHaveCount(0, { timeout: 10000 });
    await page.getByTestId('notif-close-btn').click();
    await expect(page.getByTestId('notifications-panel-modal')).toHaveCount(0);
    console.log('    Two-user @Bob mention badge, inbox item, activity feed & mark-all-read passed!');
  } finally {
    await bobCtx.close();
  }
}

/**
 * [16] Reading mode top-bar toggle & Ctrl+Alt+R + symmetric Title Enter split / Line-1 Backspace merge.
 */
async function verifyReadingModeAndTitleBodySymmetry(page) {
  console.log('==> [16] Reading mode (header toggle + Ctrl+Alt+R) & Title Enter split / Line-1 Backspace merge...');
  await Promise.all([
    page
      .waitForResponse(
        (r) =>
          r.request().method() === 'POST' &&
          /\/api\/workspaces\/[^/]+\/documents$/.test(new URL(r.url()).pathname),
        { timeout: 15000 },
      )
      .catch(() => null),
    page.getByTestId('new-page-btn').click(),
  ]);
  await waitForSyncBadge(page, 15000);

  // Header button enters Reading Mode; Ctrl+Alt+R toggles off and back on; pill exits.
  await page.getByTestId('ed-reading-mode-btn').click();
  await expect(page.getByTestId('exit-reading-mode')).toBeVisible({ timeout: 8000 });
  await page.keyboard.press('Control+Alt+r');
  await expect(page.getByTestId('exit-reading-mode')).toHaveCount(0, { timeout: 8000 });
  await page.keyboard.press('Control+Alt+r');
  await expect(page.getByTestId('exit-reading-mode')).toBeVisible({ timeout: 8000 });
  await page.getByTestId('exit-reading-mode').click();
  await expect(page.getByTestId('exit-reading-mode')).toHaveCount(0, { timeout: 8000 });

  // Title Enter split: "AlphaBeta" with caret after "Alpha" -> Enter -> title="Alpha", line1="Beta".
  const titleHost = page.getByTestId('page-title-input');
  await titleHost.waitFor({ state: 'visible', timeout: 10000 });
  const titleField = titleHost.locator('input, textarea').first();
  await titleField.click();
  await titleField.fill('AlphaBeta');
  await page.keyboard.press('End');
  for (let i = 0; i < 4; i += 1) {
    await page.keyboard.press('ArrowLeft');
  }
  await page.keyboard.press('Enter');

  await expect.poll(async () => (await readInputValue(page, 'page-title-input')).trim(), { timeout: 8000 }).toBe('Alpha');
  await expect(page.getByTestId('block-text-0')).toContainText('Beta', { timeout: 8000 });

  // Line-1 start Backspace merge: caret at offset 0 of line 1 -> Backspace -> title="AlphaBeta".
  await page.getByTestId('block-text-0').click();
  await page.keyboard.press('Home');
  await page.keyboard.press('Backspace');
  await expect
    .poll(async () => (await readInputValue(page, 'page-title-input')).trim(), { timeout: 8000 })
    .toBe('AlphaBeta');
  console.log('    Reading mode (button + Ctrl+Alt+R) and Title Enter split / Line-1 Backspace merge passed!');
}

/**
 * [17] Embedded ` ```mica-db ` database block + Relation chips + Rollup badge.
 */
async function verifyEmbeddedDatabaseBlock(page, opts, headers) {
  console.log('==> [17] Embedded ```mica-db database block + Relation & Rollup...');
  const wsId = await firstWorkspaceId(opts.base, headers);
  const stamp = Date.now();
  const folderName = `项目集-${stamp}`;
  const taskTitle = `联调任务-${stamp}`;
  const milestoneTitle = `里程碑总览-${stamp}`;

  const fResp = await fetch(`${opts.base}/api/workspaces/${wsId}/folders`, {
    method: 'POST',
    headers,
    body: JSON.stringify({ name: folderName }),
  });
  assert(fResp.ok, `create embedded-db folder failed: HTTP ${fResp.status}`);
  const fData = await fResp.json();
  const folderId = fData.view?.id || fData.id;
  assert(folderId, `missing folder id for embedded-db: ${JSON.stringify(fData)}`);

  const importUrl = `${opts.base}/api/workspaces/${wsId}/documents/import/markdown`;

  const tResp = await fetch(importUrl, {
    method: 'POST',
    headers,
    body: JSON.stringify({
      name: taskTitle,
      parent_view_id: folderId,
      markdown: '---\nstatus: 已完成\n工时: 8\n---\n\n任务已交付。',
    }),
  });
  assert(tResp.ok, `import relation task page failed: HTTP ${tResp.status}`);

  const mResp = await fetch(importUrl, {
    method: 'POST',
    headers,
    body: JSON.stringify({
      name: milestoneTitle,
      parent_view_id: folderId,
      markdown: [
        '---',
        'status: 进行中',
        'related:',
        `  - ${taskTitle}`,
        '---',
        '',
        `关联任务：[[${taskTitle}]]`,
        '',
        '```mica-db',
        `{"title":"E2E里程碑视图","view":"table","source":"folder:${folderId}","rollup":"done_percent"}`,
        '```',
      ].join('\n'),
    }),
  });
  assert(mResp.ok, `import embedded db milestone page failed: HTTP ${mResp.status}`);

  await page.reload({ waitUntil: 'domcontentloaded' });
  await waitForSyncBadge(page, 25000);
  // Open the folder in sidebar, visit the target task page once so its cloud
  // markdown hydrates into the browser store, then open the milestone page.
  await page.getByText(folderName, { exact: true }).first().click();
  const taskLink = page.getByText(taskTitle, { exact: true }).first();
  await expect(taskLink).toBeVisible({ timeout: 10000 });
  await taskLink.click();
  await waitForSyncBadge(page, 15000);
  await page.getByText(milestoneTitle, { exact: true }).first().click();
  await waitForSyncBadge(page, 15000);

  await expect(page.getByTestId('embedded-db-block')).toBeVisible({ timeout: 15000 });
  await expect(page.getByTestId('embedded-db-table')).toBeVisible({ timeout: 10000 });
  await expect(page.getByTestId('embedded-db-block')).toContainText('E2E里程碑视图');
  await expect(page.getByTestId('embedded-db-block')).toContainText('1/1 完成 (100%)', {
    timeout: 10000,
  });

  // Switch embedded view between Board, Gallery, and Table.
  await page.getByTestId('embedded-db-mode-board').click();
  await expect(page.getByTestId('embedded-db-board')).toBeVisible({ timeout: 8000 });
  await page.getByTestId('embedded-db-mode-gallery').click();
  await expect(page.getByTestId('embedded-db-gallery')).toBeVisible({ timeout: 8000 });
  await page.getByTestId('embedded-db-mode-table').click();
  await expect(page.getByTestId('embedded-db-table')).toBeVisible({ timeout: 8000 });
  console.log('    Embedded ```mica-db table/board/gallery, Relation chip & 100% Rollup badge passed!');
}

/**
 * [18] CAP-13-04/05 real browser streaming AI against a loopback OpenAI SSE
 * server + CAP-09-05 server-confirmed offline reconnect CRDT convergence.
 */
async function verifyStreamingAiAndOfflineConvergence(browser, opts, headers, signInOnPage) {
  console.log('==> [18] CAP-13-04/05 real streaming AI (mock OpenAI SSE) + CAP-09-05 server-confirmed offline convergence...');
  const wsId = await firstWorkspaceId(opts.base, headers);
  const { server, port } = await startMockOpenAiSseServer();
  const providerId = 'e2e-mock-openai';
  try {
    // Configure admin AI provider pointing to our local loopback/host OpenAI SSE server.
    const mockBaseUrl = await resolveReachableMockBaseUrl(opts.base, headers, port);
    const patchAi = await fetch(`${opts.base}/api/ai/settings`, {
      method: 'PATCH',
      headers,
      body: JSON.stringify({
        provider_id: providerId,
        provider: 'openai',
        base_url: mockBaseUrl,
        model: 'mock-gpt',
        api_key: 'sk-e2e-mock-key',
      }),
    });
    if (!patchAi.ok) {
      assert.fail(`PATCH /api/ai/settings failed: HTTP ${patchAi.status} ${await patchAi.text().catch(() => '')}`);
    }
    const aiCfg = await patchAi.json();
    assert.equal(aiCfg.configured, true, 'AI settings must report configured=true');
    assert.equal(aiCfg.has_key, true, 'AI settings must report has_key=true');

    const ctx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
    try {
      const page = await ctx.newPage();
      await signInOnPage(page, opts.base, opts.email, opts.password);

      const stamp = Date.now();
      const pageTitle = `AI-OFFLINE-${stamp}`;
      await Promise.all([
        page
          .waitForResponse(
            (r) =>
              r.request().method() === 'POST' &&
              /\/api\/workspaces\/[^/]+\/documents$/.test(new URL(r.url()).pathname),
            { timeout: 15000 },
          )
          .catch(() => null),
        page.getByTestId('new-page-btn').click(),
      ]);
      await waitForSyncBadge(page, 15000);
      await Promise.all([
        page
          .waitForResponse(
            (r) =>
              r.request().method() === 'PATCH' &&
              /\/api\/workspaces\/[^/]+\/views\//.test(new URL(r.url()).pathname),
            { timeout: 10000 },
          )
          .catch(() => null),
        (async () => {
          await fillTestInput(page, 'page-title-input', pageTitle);
          await page.keyboard.press('Enter');
        })(),
      ]);
      await expect(page.getByTestId('block-row-0')).toBeVisible({ timeout: 10000 });

      // Trigger `/ai` slash command -> opens Inline AI dialog -> streams SSE over `/ws/ai`.
      await page.getByTestId('block-row-0').click();
      await page.keyboard.type('/ai', { delay: 20 });
      await expect(page.getByTestId('slash-ai')).toBeVisible({ timeout: 8000 });
      await page.getByTestId('slash-ai').click();

      await expect(page.getByTestId('inline-ai-dialog')).toBeVisible({ timeout: 10000 });
      await fillTestInput(page, 'inline-ai-prompt', '生成一段架构摘要');
      await page.getByTestId('inline-ai-generate').click();

      await expect(page.getByTestId('inline-ai-output')).toContainText('MOCK-AI-STREAM-OK', {
        timeout: 15000,
      });
      await page.getByTestId('inline-ai-insert-below').click();
      await expect(page.getByTestId('inline-ai-dialog')).toHaveCount(0, { timeout: 8000 });
      await expect(page.locator('.nsh-run', { hasText: 'MOCK-AI-STREAM-OK' }).first()).toBeVisible({
        timeout: 10000,
      });

      // Focus the inserted block and verify atomic undo (`Ctrl+Z`) reverts the AI insertion cleanly.
      await page.locator('.nsh-run', { hasText: 'MOCK-AI-STREAM-OK' }).first().click();
      await page.keyboard.press('Control+z');
      await expect(page.locator('.nsh-run', { hasText: 'MOCK-AI-STREAM-OK' })).toHaveCount(0, {
        timeout: 8000,
      });
      console.log('    CAP-13-04/05 real SSE streaming AI (/ws/ai -> insert -> atomic undo) passed!');

      // CAP-09-05: offline edit -> IDB outbox -> close tab -> back online -> fresh reload -> confirmed on Postgres!
      const viewsResp = await fetch(`${opts.base}/api/workspaces/${wsId}/views`, { headers });
      const viewsData = await viewsResp.json();
      const views = Array.isArray(viewsData) ? viewsData : (viewsData.views || []);
      const targetView = views.find((v) => v.name === pageTitle && !v.deleted_at);
      assert(targetView, `expected created page ${pageTitle} in workspace views`);

      const offlineMarker = `CAP0905-SERVER-CONVERGE-${stamp}`;
      await ctx.setOffline(true);
      await page.waitForFunction(() => navigator.onLine === false, { timeout: 5000 });
      await page.getByTestId('block-row-0').click();
      await page.keyboard.type(offlineMarker, { delay: 15 });

      let prevOutbox = '';
      let stableSince = 0;
      await expect
        .poll(
          async () => {
            const idb = await readIdbDocs(page);
            const parts = [];
            for (const e of idb.entries) {
              try {
                const parsed = JSON.parse(e.value);
                if (Array.isArray(parsed.outbox) && parsed.outbox.length > 0) {
                  parts.push(`${e.key}:${e.value.length}`);
                }
              } catch {
                // ignore non-JSON entries
              }
            }
            const cur = parts.sort().join('|');
            if (!cur) {
              prevOutbox = '';
              stableSince = 0;
              return false;
            }
            if (cur !== prevOutbox) {
              prevOutbox = cur;
              stableSince = Date.now();
              return false;
            }
            return Date.now() - stableSince >= 600;
          },
          { timeout: 10000 },
        )
        .toBe(true);

      await page.close();
      await ctx.setOffline(false);

      const page2 = await ctx.newPage();
      await page2.goto(`${opts.base}/`, { waitUntil: 'domcontentloaded' });
      await waitForSyncBadge(page2, 25000);
      const row = page2.getByText(pageTitle, { exact: false }).first();
      if (await row.isVisible().catch(() => false)) {
        await row.click();
        await waitForSyncBadge(page2, 15000);
      }
      await expect(page2.locator('.nsh-run', { hasText: offlineMarker }).first()).toBeVisible({
        timeout: 15000,
      });

      // Poll direct Postgres-backed Markdown API until server confirms persistence!
      const docMdUrl = `${opts.base}/api/workspaces/${wsId}/documents/${targetView.object_id}/markdown`;
      let converged = false;
      const deadline = Date.now() + 15000;
      while (Date.now() < deadline) {
        const mdResp = await fetch(docMdUrl, { headers });
        if (mdResp.ok) {
          const { markdown } = await mdResp.json();
          if (markdown && markdown.includes(offlineMarker)) {
            converged = true;
            break;
          }
        }
        await new Promise((r) => setTimeout(r, 300));
      }
      assert(converged, `CAP-09-05 offline edit ${offlineMarker} did not converge on server within 15s`);
      console.log('    CAP-09-05 offline edit -> IDB outbox -> reload -> Postgres server convergence passed!');
    } finally {
      await ctx.close();
    }
  } finally {
    await fetch(`${opts.base}/api/ai/providers/${providerId}`, {
      method: 'DELETE',
      headers,
    }).catch(() => {});
    await new Promise((r) => server.close(r));
  }
}

export async function verifyCollabShareAndUx(browser, opts, headers, loginApiHeaders, signInOnPage) {
  await verifyFolderPublicSharing(browser, opts, headers);
  await verifyMentionNotificationsAndActivity(browser, opts, headers, loginApiHeaders, signInOnPage);

  const ctx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
  try {
    const page = await ctx.newPage();
    await signInOnPage(page, opts.base, opts.email, opts.password);
    await verifyReadingModeAndTitleBodySymmetry(page);
    await verifyEmbeddedDatabaseBlock(page, opts, headers);
  } finally {
    await ctx.close();
  }

  await verifyStreamingAiAndOfflineConvergence(browser, opts, headers, signInOnPage);
}
