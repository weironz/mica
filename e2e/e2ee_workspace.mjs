import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

async function fillNshInput(page, testId, value) {
  const host = page.locator(`[data-testid="${testId}"]`);
  await host.waitFor({ state: 'visible', timeout: 15000 });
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

/**
 * End-to-end black-box Playwright verification of Phase 1 Optional E2EE
 * Workspaces (`e2ee_v1`) running in real Chromium WebAssembly against live
 * Postgres + mica-api-server:
 *   1. Unified "+ 新建工作区" -> "启用端到端加密" checkbox hands name into wizard.
 *   2. Real Argon2id + XChaCha20-Poly1305 recovery code generation in WASM &
 *      server persistence (`POST /api/workspaces/e2ee`, zero plaintext workspace
 *      name on server, zero key/recovery-code leakage to `localStorage`).
 *      Then the page body syncs as ciphertext over the document WebSocket, and
 *      an image pasted into the split pane is declared to the server, and can
 *      still be opened after it was cut and pasted.
 *   3. Workspace Settings shows E2EE panel (members/sharing disabled) & manual lock.
 *   4. Full browser reload clears memory-only WMK -> shows `e2ee-locked-pane`;
 *      wrong recovery code rejected; valid recovery code unlocks via
 *      `GET /api/workspaces/{ws}/e2ee/key-info` and decrypts workspace name.
 *   5. Disabling "允许在浏览器（Web）中解锁" persists to server (`PATCH .../e2ee`)
 *      and blocks browser unlock once locked.
 */
export async function verifyE2eeWorkspaceLifecycle(browser, opts, headers, signInOnPage) {
  const stamp = String(Date.now()).slice(-6);
  const wsName = `E2EE-${stamp}`;
  const ctx = await browser.newContext({
    viewport: { width: 1280, height: 820 },
    permissions: ['clipboard-read', 'clipboard-write'],
  });
  const page = await ctx.newPage();
  const socketFrames = [];
  page.on('websocket', (socket) => {
    const record = ({ payload }) => {
      const raw = String(payload);
      let type = null;
      try {
        type = JSON.parse(raw).type;
      } catch {}
      socketFrames.push({ type, raw });
    };
    socket.on('framesent', record);
    socket.on('framereceived', record);
  });

  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);

    // 1. Unified entry under "+ 新建工作区" (no standalone encrypted menu row).
    await page.getByTestId('workspace-switcher-btn').click();
    await expect(page.getByTestId('ws-create-trigger')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('ws-create-e2ee-trigger')).toHaveCount(0);

    await page.getByTestId('ws-create-trigger').click();
    await fillNshInput(page, 'ws-create-input', wsName);
    await page.getByTestId('ws-create-e2ee-toggle').click();
    await expect(page.getByTestId('ws-create-confirm')).toContainText('下一步');
    await page.getByTestId('ws-create-confirm').click();

    // 2. E2EE wizard pre-fills workspace name; generate 256-bit recovery code in WASM.
    await expect(page.getByTestId('e2ee-create-modal')).toBeVisible({ timeout: 10000 });
    const nameField = page.getByTestId('e2ee-create-name-input').locator('input').first();
    if ((await nameField.count()) > 0) {
      await expect(nameField).toHaveValue(wsName);
    }
    await page.getByTestId('e2ee-create-next').click();
    const codeDisplay = page.getByTestId('e2ee-recovery-code-display');
    await expect(codeDisplay).toBeVisible({ timeout: 30000 });
    await expect(page.getByTestId('e2ee-download-recovery-btn')).toBeVisible();
    const recoveryCode = (await codeDisplay.innerText()).trim();
    assert(
      recoveryCode.length >= 24 && recoveryCode.includes('-'),
      `expected formatted 256-bit recovery code, got: ${JSON.stringify(recoveryCode)}`,
    );

    // Mandatory backup confirmation checkbox + server creation (`POST /api/workspaces/e2ee`).
    await page.getByTestId('e2ee-recovery-saved-checkbox').click();
    const [createResp] = await Promise.all([
      page.waitForResponse(
        (r) =>
          r.request().method() === 'POST' &&
          new URL(r.url()).pathname === '/api/workspaces/e2ee',
        { timeout: 20000 },
      ),
      page.getByTestId('e2ee-create-confirm').click(),
    ]);
    assert(
      createResp.status() === 200 || createResp.status() === 201,
      `expected POST /api/workspaces/e2ee -> 200/201, got ${createResp.status()}`,
    );
    const createdBody = await createResp.json().catch(() => ({}));
    const createdWsId = createdBody.workspace?.id || createdBody.id || null;
    await expect(page.getByTestId('e2ee-create-modal')).toHaveCount(0, { timeout: 15000 });

    // Verify server stores encrypted metadata ONLY (never plaintext workspace name).
    const listResp = await fetch(`${opts.base}/api/workspaces`, { headers });
    assert(listResp.ok, `GET /api/workspaces failed: HTTP ${listResp.status}`);
    const { workspaces } = await listResp.json();
    const encWs =
      (createdWsId ? workspaces.find((w) => w.id === createdWsId) : null) ||
      workspaces.find((w) => w.encryption_mode === 'e2ee_v1');
    assert(encWs, 'expected newly created e2ee_v1 workspace in GET /api/workspaces');
    assert(
      !String(encWs.name || '').includes(wsName),
      `server must not store plaintext E2EE workspace name, got: ${encWs.name}`,
    );
    assert(
      typeof encWs.encrypted_name === 'string' && encWs.encrypted_name.length > 16,
      'expected encrypted_name ciphertext envelope on server workspace record',
    );

    // Verify zero recovery code / key material persisted to localStorage.
    const leaked = await page.evaluate((code) => {
      const hits = [];
      for (let i = 0; i < localStorage.length; i += 1) {
        const k = localStorage.key(i) || '';
        const v = localStorage.getItem(k) || '';
        if (v.includes(code) || k.toLowerCase().includes('wmk')) {
          hits.push(k);
        }
      }
      return hits;
    }, recoveryCode);
    assert.equal(leaked.length, 0, `E2EE secret leaked to localStorage: ${JSON.stringify(leaked)}`);

    // 2b. Create an encrypted page inside the E2EE workspace -> verify server
    //     receives `encrypted_meta` with ZERO plaintext page title on the wire!
    const secretPageTitle = `绝密计划-${stamp}`;
    const [createDocResp] = await Promise.all([
      page.waitForResponse(
        (r) =>
          r.request().method() === 'POST' &&
          new URL(r.url()).pathname === `/api/workspaces/${encWs.id}/documents`,
        { timeout: 15000 },
      ),
      page.keyboard.press('Control+N'),
    ]);
    assert(
      createDocResp.status() === 200 || createDocResp.status() === 201,
      `expected POST .../documents -> 200/201, got ${createDocResp.status()}`,
    );
    const createdDocJson = await createDocResp.json();
    assert(
      !String(createdDocJson?.view?.name || '').trim(),
      `server view.name must be empty for e2ee_v1 doc, got: ${JSON.stringify(createdDocJson?.view?.name)}`,
    );
    assert(
      typeof createdDocJson?.view?.encrypted_meta === 'string' &&
        createdDocJson.view.encrypted_meta.length > 16,
      'expected MCE1 encrypted_meta on created e2ee_v1 document view',
    );
    // Rename the encrypted page title and confirm encrypted update hits server.
    await Promise.all([
      page.waitForResponse(
        (r) =>
          r.request().method() === 'PATCH' &&
          new URL(r.url()).pathname.startsWith(`/api/workspaces/${encWs.id}/views/`),
        { timeout: 15000 },
      ),
      fillNshInput(page, 'page-title-input', secretPageTitle),
    ]);

    // 2c. The body syncs over the encrypted socket: the server acknowledges the
    //     push, and the text never appears in a frame.
    const secretBody = `绝密正文-${stamp}`;
    const row0 = page.getByTestId('block-row-0');
    if (await row0.isVisible().catch(() => false)) {
      await row0.click();
    } else {
      await page.getByTestId('editor-bottom-append-zone').click();
    }
    await expect(page.getByTestId('block-row-0')).toBeVisible({ timeout: 10000 });
    await page.keyboard.type(secretBody, { delay: 15 });
    await expect
      .poll(() => socketFrames.some((f) => f.type === 'e2ee.ack'), { timeout: 15000 })
      .toBe(true);
    assert(
      !socketFrames.some((f) => f.raw.includes(secretBody)),
      'the page body must never be sent in the clear',
    );

    // 2d. Text typed into a split pane, with another page in the main editor,
    //     is saved too: encrypted, and without replacing the page.
    const splitText = `分屏补充-${stamp}`;
    await page.keyboard.press('Control+N');
    const secretRow = page.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: secretPageTitle });
    await expect(page.getByTestId(/^sidebar-row-\d+$/)).toHaveCount(2);
    await secretRow.hover();
    const rowId = await secretRow.getAttribute('data-testid');
    await page.getByTestId(rowId.replace('sidebar-row-', 'sidebar-row-menu-')).click();
    await page.getByTestId('ctx-open-split-pane').click();
    await page.getByTestId('split-pane-edit-toggle-btn').click();
    await page.getByTestId('split-pane-md-editor').click();
    await page.keyboard.press('Control+End');
    const [splitPush] = await Promise.all([
      page.waitForResponse(
        (r) =>
          r.request().method() === 'POST' &&
          new URL(r.url()).pathname.endsWith(`/${createdDocJson.view.object_id}/e2ee/updates`),
      ),
      page.keyboard.insertText(` ${splitText}`),
    ]);
    assert(splitPush.ok(), `split pane edit: HTTP ${splitPush.status()}`);
    assert(!splitPush.request().postData().includes(splitText), 'sent in the clear');

    // 2e. An image pasted there is declared to the server, which cannot read the
    //     page: undeclared images are deleted as unused after 30 days.
    await page.getByTestId('split-pane-rich-toggle-btn').click();
    await page.getByTestId('split-ed-root').getByText(splitText).click();
    await expect(page.getByTestId('split-ed-ime-sink')).toHaveCount(1);
    await page.evaluate(async () => {
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 8;
      const png = await new Promise((resolve) => canvas.toBlob(resolve, 'image/png'));
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': png })]);
    });
    const pushWithFiles = async (count, key) => {
      const [push] = await Promise.all([
        page.waitForResponse(
          (r) =>
            new URL(r.url()).pathname.endsWith(`/${createdDocJson.view.object_id}/e2ee/updates`) &&
            r.request().postDataJSON().added_file_ids?.length === count,
        ),
        page.keyboard.press(key),
      ]);
      assert(push.ok(), `split pane ${key}: HTTP ${push.status()}`);
    };
    await pushWithFiles(1, 'Control+V');

    // 2f. Cut and pasted, the image keeps the key that opens it (checked after the
    //     unlock below, when only the page can supply it). The clipboard never gets it.
    const pastedImage = page.getByTestId('split-ed-root').getByTestId('image-card');
    await expect(pastedImage).toBeVisible();
    await page.getByTestId('split-ed-root').getByText(splitText).click();
    await page.keyboard.press('Control+A');
    await page.keyboard.press('Control+A');
    await pushWithFiles(0, 'Control+X');
    await expect(pastedImage).toHaveCount(0);
    const clipboard = await page.evaluate(async () => {
      const [item] = await navigator.clipboard.read();
      return Promise.all(item.types.map(async (type) => (await item.getType(type)).text()));
    });
    assert(!clipboard.join().includes('dek_b64'), 'file key on the clipboard');
    await pushWithFiles(1, 'Control+V');
    await expect(pastedImage).toBeVisible();

    // 3. Workspace Settings shows E2EE panel (members disabled) & locks immediately.
    await page.getByTestId('open-ws-settings-btn').click();
    await expect(page.getByTestId('e2ee-workspace-settings-section')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('e2ee-members-disabled-notice')).toContainText(
      '暂不支持邀请成员',
    );
    await expect(page.getByTestId('e2ee-settings-keychain-toggle')).toHaveCount(0);
    await page.getByTestId('e2ee-settings-lock-btn').click();
    await expect(page.getByTestId('e2ee-locked-pane')).toBeVisible({ timeout: 10000 });

    // 4. Reload browser: memory-only WMK is gone; locked gate appears on encrypted workspace.
    await page.reload({ waitUntil: 'domcontentloaded' });
    await expect(page.getByTestId('workspace-switcher-btn')).toBeVisible({ timeout: 25000 });
    if (!(await page.getByTestId('e2ee-locked-pane').isVisible().catch(() => false))) {
      await page.getByTestId('workspace-switcher-btn').click();
      await page
        .getByTestId(/^workspace-item-\d+$/)
        .filter({ hasText: '🔒' })
        .first()
        .click();
    }
    await expect(page.getByTestId('e2ee-locked-pane')).toBeVisible({ timeout: 15000 });
    await expect(page.getByTestId('e2ee-remember-keychain-toggle')).toHaveCount(0);

    // On a phone the page fits, and other workspaces can still be reached.
    await page.setViewportSize({ width: 390, height: 844 });
    await expect
      .poll(async () => {
        const box = await page.getByTestId('e2ee-unlock-recovery-input').boundingBox();
        return box.x >= 16 && box.x + box.width <= 374;
      })
      .toBe(true);
    // The covered page header has the same button underneath.
    await page.getByTestId('toggle-sidebar-btn').last().click();
    await expect(page.getByTestId('workspace-switcher-btn')).toBeVisible();
    await page.setViewportSize({ width: 1280, height: 820 });

    // Wrong recovery code must be rejected and stay locked.
    await fillNshInput(page, 'e2ee-unlock-recovery-input', 'AAAA-BBBB-CCCC-DDDD');
    await page.getByTestId('e2ee-unlock-submit').click();
    await expect(page.getByTestId('e2ee-unlock-error')).toBeVisible({ timeout: 20000 });
    await expect(page.getByTestId('e2ee-locked-pane')).toBeVisible();

    // Correct recovery code fetches key-info, unwraps WMK in WASM, unlocks & restores name + decrypted views.
    await fillNshInput(page, 'e2ee-unlock-recovery-input', recoveryCode);
    await page.getByTestId('e2ee-unlock-submit').click();
    await expect(page.getByTestId('e2ee-locked-pane')).toHaveCount(0, { timeout: 30000 });
    await expect(page.getByTestId('workspace-switcher-btn')).toContainText(wsName, {
      timeout: 15000,
    });
    await expect(page.getByText(secretPageTitle).first()).toBeVisible({ timeout: 15000 });
    // This browser kept nothing: the body can only come back from the server.
    await page.getByText(secretPageTitle).first().click();
    await expect(page.getByText(secretBody).first()).toBeVisible({ timeout: 15000 });
    await expect(page.getByText(splitText).first()).toBeVisible();
    await expect
      .poll(() =>
        page
          .getByTestId('image-card')
          .locator('img')
          .evaluateAll((all) => all.map((img) => img.naturalWidth)),
      )
      .toEqual([8]);

    // 4b. Zero-knowledge guard: Workspace AI Q&A is strictly blocked on e2ee_v1 workspaces.
    await page.keyboard.press('Control+Shift+k');
    await expect(page.getByTestId('command-palette-modal')).toBeVisible({ timeout: 10000 });
    await fillNshInput(page, 'command-palette-input', '问答');
    const aiRequests = [];
    const onReq = (req) => {
      if (new URL(req.url()).pathname.startsWith('/api/ai')) aiRequests.push(req.url());
    };
    page.on('request', onReq);
    await page.getByTestId('cmd-palette-item-cmd-ai-qa').click();
    await expect(page.getByTestId('workspace-ai-qa-modal')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('ai-qa-e2ee-blocked-banner')).toBeVisible();
    await expect(page.getByTestId('ai-qa-input')).toHaveCount(0);
    await expect(page.getByTestId('ai-qa-submit-btn')).toHaveCount(0);
    await page.keyboard.press('Enter');
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    await expect(page.getByTestId('ai-qa-e2ee-blocked-banner')).toBeVisible();
    page.off('request', onReq);
    assert.equal(aiRequests.length, 0, `e2ee_v1 must never send /api/ai requests: ${JSON.stringify(aiRequests)}`);
    await expect(page.getByTestId('ai-qa-turn-0')).toHaveCount(0);
    await page.getByTestId('ai-qa-close-btn').click();
    await expect(page.getByTestId('workspace-ai-qa-modal')).toHaveCount(0, { timeout: 10000 });

    // 5. Disable browser unlock policy -> persists via PATCH .../e2ee & blocks Web unlock.
    await page.getByTestId('open-ws-settings-btn').click();
    await expect(page.getByTestId('e2ee-settings-web-unlock-toggle')).toBeVisible({
      timeout: 10000,
    });
    const [patchResp] = await Promise.all([
      page.waitForResponse(
        (r) =>
          r.request().method() === 'PATCH' &&
          new URL(r.url()).pathname === `/api/workspaces/${encWs.id}/e2ee`,
        { timeout: 15000 },
      ),
      page.getByTestId('e2ee-settings-web-unlock-toggle').click(),
    ]);
    assert(patchResp.ok(), `expected PATCH .../e2ee -> 200, got ${patchResp.status()}`);
    await page.getByTestId('e2ee-settings-lock-btn').click();
    await expect(page.getByTestId('e2ee-locked-pane')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('e2ee-web-unlock-blocked')).toBeVisible();
    await expect(page.getByTestId('e2ee-unlock-recovery-input')).toHaveCount(0);

    const kiResp = await fetch(`${opts.base}/api/workspaces/${encWs.id}/e2ee/key-info`, {
      headers,
    });
    assert(kiResp.ok, `GET key-info failed: HTTP ${kiResp.status}`);
    const ki = await kiResp.json();
    assert.equal(ki.allow_web_unlock, false, 'server key-info must persist allow_web_unlock=false');

    console.log('    E2EE workspace creation, reload lock, recovery unlock, and Web policy guard passed!');
  } finally {
    await ctx.close();
  }
}
